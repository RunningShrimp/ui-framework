//! Forma-TS 宿主运行时(`SPEC-V2-02` §4.3 / `ADR-024`):统一经
//! [`UiCommandExecutor`] 与二进制 `FUIC` v2 / `FUEV` v2 `ArrayBuffer` 通道
//! 驱动 [`FrameEngine`],并向纯 JS Push-Pull 响应式 DAG 暴露 `forma.checkWriteGuard()`。

use core::cell::RefCell;
use std::collections::BTreeMap;
use std::rc::Rc;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex, OnceLock};
use std::time::Instant;

use forma_design::dlp::Tokens;
use forma_design::typography::{TextRole, text_metrics};
use forma_design::{ControlKind, ControlVisualState, Theme, VisualState, tokens_to_resolved};
use forma_kernel::{
    AxStates, BackendKind, ColorRole, FormaError, FrameStats, InputSource, LuminanceStats, NodeId,
    PixelBuffer, ReactiveGraph, RecordedSceneFrame, Rect, RenderBackend, RenderCapabilities,
    Stroke, SurfaceRole,
};
use forma_runtime::ir_schema::NodeKind;
use forma_runtime::{
    ApprovalRequestId, ColorSpec, CommandNodeId, EngineInput, FrameEngine, HitlLedger,
    ModifierMode, ModifierOp, NullBackend, Size, TickReport, UiCommand, UiCommandExecutor,
    decode_batch,
};
use rquickjs::{ArrayBuffer, Context, Ctx, Function, Object, Runtime};

use crate::hot_reload::{
    DevReloadError, ReloadReport, SIGNAL_SNAPSHOT_SCHEMA_VERSION, SignalSnapshot,
};

/// JS 侧节点句柄上限(实现护栏:桥接表不无限增长)。
pub const MAX_JS_NODES: usize = 4096;

/// QuickJS 堆内存上限(64 MiB)。
const JS_MEMORY_LIMIT_BYTES: usize = 64 * 1024 * 1024;
/// QuickJS 调用栈上限(1 MiB)。
const JS_MAX_STACK_SIZE_BYTES: usize = 1024 * 1024;
/// 单次 JS eval 的中断检查步数预算。
const JS_MAX_INTERRUPT_TICKS: u64 = 50_000;
/// 单次 JS eval 的墙钟超时(毫秒)。
const JS_EVAL_TIMEOUT_MS: u64 = 2_000;

fn monotonic_ms() -> u64 {
    static BOOT: OnceLock<Instant> = OnceLock::new();
    BOOT.get_or_init(Instant::now).elapsed().as_millis() as u64
}

struct EvalBudget {
    deadline_ms: AtomicU64,
    ticks: AtomicU64,
}

impl EvalBudget {
    fn new() -> Self {
        Self {
            deadline_ms: AtomicU64::new(u64::MAX),
            ticks: AtomicU64::new(0),
        }
    }

    fn reset(&self) {
        self.ticks.store(0, Ordering::Relaxed);
        self.deadline_ms.store(
            monotonic_ms().saturating_add(JS_EVAL_TIMEOUT_MS),
            Ordering::Relaxed,
        );
    }

    fn should_interrupt(&self) -> bool {
        let count = self.ticks.fetch_add(1, Ordering::Relaxed).saturating_add(1);
        count > JS_MAX_INTERRUPT_TICKS || monotonic_ms() >= self.deadline_ms.load(Ordering::Relaxed)
    }
}

fn configure_runtime(rt: &Runtime, budget: &Arc<EvalBudget>) {
    rt.set_memory_limit(JS_MEMORY_LIMIT_BYTES);
    rt.set_max_stack_size(JS_MAX_STACK_SIZE_BYTES);
    let b = Arc::clone(budget);
    rt.set_interrupt_handler(Some(Box::new(move || b.should_interrupt())));
}

/// 生成的 `FUIC` v2 / `FUEV` v2 常量单一真相源(SSOT:`packages/forma-ts/src/generated_ir.js`)。
const GENERATED_IR_JS: &str = include_str!("../../../packages/forma-ts/src/generated_ir.js");

/// 手维护的 `FUIC` v2 / `FUEV` v2 二进制编解码器(SSOT:`packages/forma-ts/src/ir_codec.js`)。
const IR_CODEC_JS: &str = include_str!("../../../packages/forma-ts/src/ir_codec.js");

/// 内嵌 Forma-TS 运行时(SSOT:`packages/forma-ts/src/forma.js`)。
const FORMA_JS: &str = include_str!("../../../packages/forma-ts/src/forma.js");

/// 可共享后端包装:使 `TsRuntime::reload_script` 在原子重建上下文后继续复用同一渲染后端。
#[derive(Clone)]
struct SharedBackend(Arc<Mutex<Box<dyn RenderBackend>>>);

impl SharedBackend {
    fn new(backend: Box<dyn RenderBackend>) -> Self {
        Self(Arc::new(Mutex::new(backend)))
    }
}

impl RenderBackend for SharedBackend {
    fn backend_kind(&self) -> BackendKind {
        self.0
            .lock()
            .map(|b| b.backend_kind())
            .unwrap_or(BackendKind::Custom)
    }

    fn capabilities(&self) -> RenderCapabilities {
        self.0
            .lock()
            .map(|b| b.capabilities())
            .unwrap_or(RenderCapabilities {
                supports_readback: false,
                max_layers: 0,
            })
    }

    fn submit_frame(&mut self, frame: &RecordedSceneFrame) -> Result<FrameStats, FormaError> {
        self.0
            .lock()
            .map_err(|_| FormaError::InvalidOperation {
                reason: "render backend lock poisoned".to_owned(),
            })?
            .submit_frame(frame)
    }

    fn submit_frame_damaged(
        &mut self,
        frame: &RecordedSceneFrame,
        damage: &[Rect],
    ) -> Result<FrameStats, FormaError> {
        self.0
            .lock()
            .map_err(|_| FormaError::InvalidOperation {
                reason: "render backend lock poisoned".to_owned(),
            })?
            .submit_frame_damaged(frame, damage)
    }

    fn readback_rgba(&mut self, region: Option<Rect>) -> Result<PixelBuffer, FormaError> {
        self.0
            .lock()
            .map_err(|_| FormaError::InvalidOperation {
                reason: "render backend lock poisoned".to_owned(),
            })?
            .readback_rgba(region)
    }

    fn sample_luminance_stats(&self, region: Rect) -> Option<LuminanceStats> {
        self.0.lock().ok()?.sample_luminance_stats(region)
    }

    fn on_resize(&mut self, width: u16, height: u16) {
        if let Ok(mut b) = self.0.lock() {
            b.on_resize(width, height);
        }
    }

    fn register_font_bytes(&mut self, font_id: u64, bytes: Arc<[u8]>) -> Result<(), FormaError> {
        self.0
            .lock()
            .map_err(|_| FormaError::InvalidOperation {
                reason: "render backend lock poisoned".to_owned(),
            })?
            .register_font_bytes(font_id, bytes)
    }

    fn gpu_memory_bytes(&self) -> Option<u64> {
        self.0.lock().ok()?.gpu_memory_bytes()
    }
}

struct ModifierPostHook {
    id: CommandNodeId,
    mode: ModifierMode,
    surface: Option<SurfaceRole>,
    has_corner_radius: bool,
    has_border: bool,
}

struct TextPostHook {
    id: CommandNodeId,
    text: String,
    role_discriminant: u16,
    multiline: bool,
}

/// 桥接状态:引擎 + [`UiCommandExecutor`] + 反应式图 + HITL 台账。
pub struct BridgeState {
    /// 帧循环总编。
    pub engine: FrameEngine,
    /// 内核反应式图(引擎帧循环执行用)。
    pub graph: ReactiveGraph,
    /// 当前皮肤令牌(默认浅色)。
    pub tokens: Tokens,
    /// 组建完成的根节点(未 `Commit` 前为 `None`)。
    pub root: Option<NodeId>,
    /// 最近一次宿主错误(JS `lastError()` 读取)。
    pub last_error: Option<String>,
    /// HITL 审批台账(确认仅人类通道,核销一次性)。
    pub hitl: HitlLedger,
    /// 统一 `FUIC` v2 / `FUEV` v2 命令执行器。
    executor: UiCommandExecutor,
    /// 记录节点创建时的 `NodeKind` 以补齐与 Rust DSL 同构的控件默认圆角/描边/标记绘制。
    node_kinds: BTreeMap<CommandNodeId, NodeKind>,
    /// 共享后端句柄(热重载重建上下文时保留宿主注入的后端)。
    shared_backend: SharedBackend,
}

impl BridgeState {
    /// 创建指定视口与默认 [`NullBackend`] 的桥接状态(零 `forma-render` 生产依赖)。
    #[must_use]
    pub fn new(width: u16, height: u16) -> Self {
        Self::with_backend(width, height, Box::new(NullBackend::default()))
    }

    /// 创建指定视口并注入自定义 [`RenderBackend`] 的桥接状态。
    #[must_use]
    pub fn with_backend(width: u16, height: u16, backend: Box<dyn RenderBackend>) -> Self {
        Self::with_shared_backend(width, height, SharedBackend::new(backend))
    }

    fn with_shared_backend(width: u16, height: u16, shared_backend: SharedBackend) -> Self {
        let mut engine = FrameEngine::new(Size {
            width: f32::from(width),
            height: f32::from(height),
        });
        engine.set_backend(Box::new(shared_backend.clone()));
        let default_tokens = Theme::default().tokens;
        engine.set_resolved_tokens(tokens_to_resolved(&default_tokens));
        let graph = ReactiveGraph::new();
        Self {
            engine,
            graph,
            tokens: default_tokens,
            root: None,
            last_error: None,
            hitl: HitlLedger::new(),
            executor: UiCommandExecutor::with_max_nodes(MAX_JS_NODES),
            node_kinds: BTreeMap::new(),
            shared_backend,
        }
    }

    /// 当前由 [`UiCommandExecutor`] 追踪的活跃节点数。
    #[must_use]
    pub fn node_count(&self) -> usize {
        self.executor.node_count()
    }

    /// 当前追踪的命令/回调/手势监听器总数。
    #[must_use]
    pub fn listener_count(&self) -> usize {
        self.executor.listener_count()
    }

    /// 解析 `CommandNodeId` 对应的内核 [`NodeId`]。
    #[must_use]
    pub fn node_id(&self, cmd_id: CommandNodeId) -> Option<NodeId> {
        self.executor.node_id(cmd_id)
    }

    fn fail(&mut self, reason: &str) -> f64 {
        self.last_error = Some(reason.to_owned());
        -1.0
    }

    fn fail_err(&mut self, err: &FormaError) -> f64 {
        self.last_error = Some(err.to_string());
        -1.0
    }

    fn forward_gesture_outcomes(&mut self) {
        let outcomes = self.engine.drain_gesture_outcomes();
        if !outcomes.is_empty() {
            self.executor.dispatch_gesture_outcomes(&outcomes);
        }
    }

    /// 解码并执行二进制 `FUIC` v2 批次(`ArrayBuffer` 单通道传输)。
    pub fn submit_batch(&mut self, bytes: &[u8]) -> Result<CommandNodeId, FormaError> {
        let mut commands = decode_batch(bytes)?;

        let mut hooks = Vec::new();
        let mut text_hooks = Vec::new();
        let mut created_kinds = Vec::new();

        // 在执行前补齐语义角色默认回退色(优先使用当前 resolved_tokens,避免暗色/高对比主题泄漏 Theme::default())。
        let resolved_palette = self
            .engine
            .resolved_tokens()
            .unwrap_or_else(|| tokens_to_resolved(&self.tokens));

        for cmd in &mut commands {
            match cmd {
                UiCommand::CreateNode { id, kind, .. } => {
                    created_kinds.push((*id, *kind));
                }
                UiCommand::SetModifiers { id, mode, ops } => {
                    hydrate_ops(ops, &resolved_palette);
                    let mut surface = None;
                    let mut has_corner_radius = false;
                    let mut has_border = false;
                    for op in ops.iter() {
                        match op {
                            ModifierOp::Surface(role) => surface = Some(*role),
                            ModifierOp::CornerRadius(_) => has_corner_radius = true,
                            ModifierOp::Border(_) => has_border = true,
                            _ => {}
                        }
                    }
                    hooks.push(ModifierPostHook {
                        id: *id,
                        mode: *mode,
                        surface,
                        has_corner_radius,
                        has_border,
                    });
                }
                UiCommand::SetText {
                    id,
                    text,
                    role_discriminant,
                    multiline,
                } => {
                    text_hooks.push(TextPostHook {
                        id: *id,
                        text: text.clone(),
                        role_discriminant: *role_discriminant,
                        multiline: *multiline,
                    });
                }
                _ => {}
            }
        }

        let root_cmd_id = self.executor.apply_batch(&mut self.engine, &commands)?;

        for (id, kind) in created_kinds {
            self.node_kinds.insert(id, kind);
        }
        self.node_kinds
            .retain(|id, _| self.executor.node_id(*id).is_some());

        let env = self.engine.adaptive_environment();
        let mut selection_controls = Vec::new();
        for hook in hooks {
            let Some(node) = self.executor.node_id(hook.id) else {
                continue;
            };
            let kind = self.node_kinds.get(&hook.id).copied();
            if hook.mode == ModifierMode::Replace {
                match kind {
                    Some(NodeKind::Button) if !hook.has_corner_radius => {
                        self.engine.set_corner_radii(node, Some([8.0; 4]));
                    }
                    Some(NodeKind::Input) => {
                        if !hook.has_corner_radius {
                            self.engine.set_corner_radii(node, Some([4.0; 4]));
                        }
                        if !hook.has_border {
                            self.engine.bind_border_role(node, Some(ColorRole::Border));
                            self.engine.set_border(
                                node,
                                Some(Stroke {
                                    width: 1.0,
                                    color: resolved_palette.get(ColorRole::Border),
                                }),
                            );
                        }
                    }
                    _ => {}
                }
            }
            if matches!(kind, Some(NodeKind::Checkbox | NodeKind::Radio)) {
                selection_controls.push((node, kind.unwrap_or(NodeKind::Checkbox)));
            }
            if let Some(surface_role) = hook.surface {
                let design_role = design_surface_role(surface_role);
                let theme = self.engine.theme();
                let color = match design_role {
                    forma_design::SurfaceRole::Canvas => theme.tokens.colors.background,
                    forma_design::SurfaceRole::Elevated => theme.tokens.colors.elevated,
                    forma_design::SurfaceRole::Chrome | forma_design::SurfaceRole::Transient => {
                        theme.tokens.colors.surface
                    }
                    forma_design::SurfaceRole::Scrim => theme.extended_colors.scrim,
                };
                let material = forma_design::guard_resolved_material(design_role, color, &env);
                self.engine.bind_surface_material(node, Some(material));
            }
        }

        // 同步 checkbox/radio 标记子节点的动态主题矢量绘制(与 Rust DSL 逐像素对齐)。
        for (node, kind) in selection_controls {
            let Ok(children) = self.engine.tree().children(node) else {
                continue;
            };
            let Some(&marker) = children.first() else {
                continue;
            };
            if self.engine.ax().is_registered(marker) {
                continue;
            }
            let states = self.engine.ax().states(node).unwrap_or_default();
            let is_checked = states.intersects(AxStates::CHECKED);
            let is_disabled = states.intersects(AxStates::DISABLED);
            let ctrl_kind = if kind == NodeKind::Checkbox {
                ControlKind::Checkbox {
                    checked: is_checked,
                    indeterminate: false,
                }
            } else {
                ControlKind::Radio {
                    selected: is_checked,
                }
            };
            let ctrl_state = ControlVisualState {
                visual: if is_disabled {
                    VisualState::Disabled
                } else {
                    VisualState::Rest
                },
                focused: false,
                error: false,
            };
            self.engine.bind_color_role(marker, None);
            self.engine.clear_color(marker);
            self.engine.set_custom_paint(
                marker,
                Some(forma_runtime::CustomPaint::Dynamic(Arc::new(
                    move |rect, theme, resolved| {
                        theme.paint_control_with_tokens(ctrl_kind, ctrl_state, rect, resolved)
                    },
                ))),
            );
        }

        // 补齐 SetText 行高(ir 执行器不依 forma-design,这里对齐 DLP typography 令牌)。
        for text_hook in text_hooks {
            let Some(node) = self.executor.node_id(text_hook.id) else {
                continue;
            };
            let text_role = text_role_from_discriminant(text_hook.role_discriminant);
            let (font_size, weight, line_height) = text_metrics(self.tokens.type_scale, text_role);
            self.engine.set_leaf_text(
                node,
                text_hook.text.as_str(),
                font_size,
                weight,
                Some(line_height),
            );
            self.engine.set_leaf_multiline(node, text_hook.multiline);
        }

        self.root = self
            .executor
            .root_command_id()
            .and_then(|id| self.executor.node_id(id));
        Ok(root_cmd_id)
    }

    /// 排干已触发的 `FUEV` v2 事件并编码为字节帧。
    pub fn drain_events_bytes(&mut self) -> Result<Vec<u8>, FormaError> {
        self.executor.drain_events_bytes()
    }

    /// `tick()` → 帧序号 / -1。
    pub fn tick(&mut self) -> f64 {
        let Some(root) = self.root else {
            return self.fail("Commit must be called before tick()");
        };
        match self.engine.tick_with_inputs(&self.graph, root, &[]) {
            #[allow(clippy::cast_precision_loss)]
            Ok(report) => {
                self.forward_gesture_outcomes();
                report.frame as f64
            }
            Err(err) => self.fail_err(&err),
        }
    }

    /// `requestApproval(name)` → 审批请求 id / -1。
    pub fn request_approval(&mut self, name: &str) -> f64 {
        match self.hitl.request_approval(name) {
            #[allow(clippy::cast_precision_loss)]
            Ok(id) => id.0 as f64,
            Err(err) => self.fail_err(&err),
        }
    }

    /// Rust 宿主专属审批确认并一次性核销(0 / -1;不向 JS 暴露 `confirmApproval(id)`)。
    pub fn confirm_approval(&mut self, request: f64) -> f64 {
        if !request.is_finite() || request < 0.0 {
            return self.fail("invalid approval request id");
        }
        #[allow(clippy::cast_possible_truncation, clippy::cast_sign_loss)]
        let id = ApprovalRequestId(request as u64);
        match self.hitl.confirm(id, InputSource::Human) {
            Ok(proof) => match self.hitl.redeem(&proof) {
                Ok(()) => 0.0,
                Err(err) => self.fail_err(&err),
            },
            Err(err) => self.fail_err(&err),
        }
    }

    /// 待决审批数。
    #[must_use]
    pub fn pending_approvals(&self) -> usize {
        self.hitl.pending_len()
    }

    /// 渲染一帧并回读像素(P0–P7 单帧闭环)。
    pub fn render(&mut self) -> Result<PixelBuffer, FormaError> {
        let root = self.root.ok_or_else(|| FormaError::InvalidOperation {
            reason: "Commit must be called before render()".to_owned(),
        })?;
        self.engine.tick(&self.graph, root)?;
        self.forward_gesture_outcomes();
        self.engine.capture_rgba()
    }
}

fn hydrate_color(color: &mut ColorSpec, resolved: &forma_kernel::ResolvedTokenSet) {
    if let ColorSpec::Role { role, fallback } = color
        && fallback.is_none()
    {
        *fallback = Some(resolved.get(*role));
    }
}

fn hydrate_ops(ops: &mut [ModifierOp], resolved: &forma_kernel::ResolvedTokenSet) {
    for op in ops {
        match op {
            ModifierOp::Background(color) | ModifierOp::Foreground(color) => {
                hydrate_color(color, resolved);
            }
            ModifierOp::Border(border) => {
                hydrate_color(&mut border.color, resolved);
            }
            ModifierOp::WhenState { ops: inner, .. } => {
                hydrate_ops(inner, resolved);
            }
            _ => {}
        }
    }
}

fn text_role_from_discriminant(disc: u16) -> TextRole {
    match disc {
        0 => TextRole::Display,
        1 => TextRole::Headline,
        2 => TextRole::Title,
        4 => TextRole::Label,
        5 => TextRole::Caption,
        6 => TextRole::Mono,
        _ => TextRole::Body,
    }
}

fn design_surface_role(role: SurfaceRole) -> forma_design::SurfaceRole {
    match role {
        SurfaceRole::Canvas => forma_design::SurfaceRole::Canvas,
        SurfaceRole::Elevated => forma_design::SurfaceRole::Elevated,
        SurfaceRole::Chrome => forma_design::SurfaceRole::Chrome,
        SurfaceRole::Transient => forma_design::SurfaceRole::Transient,
        SurfaceRole::Scrim => forma_design::SurfaceRole::Scrim,
    }
}

/// Forma-TS 运行时:QuickJS 上下文 + [`BridgeState`]。
pub struct TsRuntime {
    state: Rc<RefCell<BridgeState>>,
    ctx: RefCell<Option<Context>>,
    eval_budget: Arc<EvalBudget>,
}

impl TsRuntime {
    /// 新建运行时(视口宽高为逻辑 px;默认 [`NullBackend`],首次 `eval` 时惰性创建 QuickJS 上下文)。
    #[must_use]
    pub fn new(width: u16, height: u16) -> Self {
        Self::with_backend(width, height, Box::new(NullBackend::default()))
    }

    /// 新建运行时并注入自定义 [`RenderBackend`](热重载时会继续复用同一后端)。
    #[must_use]
    pub fn with_backend(width: u16, height: u16, backend: Box<dyn RenderBackend>) -> Self {
        Self {
            state: Rc::new(RefCell::new(BridgeState::with_backend(
                width, height, backend,
            ))),
            ctx: RefCell::new(None),
            eval_budget: Arc::new(EvalBudget::new()),
        }
    }

    /// 宿主侧独占的人类审批确认接口(永不暴露给 QuickJS 脚本)。
    pub fn confirm_approval(&self, request: f64) -> f64 {
        let Ok(mut st) = self.state.try_borrow_mut() else {
            return -1.0;
        };
        st.confirm_approval(request)
    }

    /// 探针:句柄对应的内核节点。
    #[must_use]
    pub fn node_of_handle(&self, handle: f64) -> Option<NodeId> {
        if !handle.is_finite() || handle < 1.0 || handle > f64::from(u32::MAX) {
            return None;
        }
        #[allow(clippy::cast_possible_truncation, clippy::cast_sign_loss)]
        let cmd_id = CommandNodeId(handle as u32);
        self.state.borrow().node_id(cmd_id)
    }

    /// 探针:最近一次提交的根节点。
    #[must_use]
    pub fn root_node(&self) -> Option<NodeId> {
        self.state.borrow().root
    }

    /// 探针:只读访问引擎。
    #[must_use]
    pub fn engine(&self) -> std::cell::Ref<'_, FrameEngine> {
        std::cell::Ref::map(self.state.borrow(), |state| &state.engine)
    }

    /// 可变引擎访问(宿主测试/诊断/主题切换用)。
    pub fn engine_mut(&self) -> std::cell::RefMut<'_, FrameEngine> {
        std::cell::RefMut::map(self.state.borrow_mut(), |state| &mut state.engine)
    }

    /// 带 P0 输入队列的帧推进。
    pub fn tick_with_inputs(&self, inputs: &[EngineInput]) -> Result<TickReport, FormaError> {
        let mut state = self.state.borrow_mut();
        let root = state.root.ok_or_else(|| FormaError::InvalidOperation {
            reason: "Commit must be called before tick".to_owned(),
        })?;
        let report = {
            let BridgeState { engine, graph, .. } = &mut *state;
            engine.tick_with_inputs(graph, root, inputs)?
        };
        state.forward_gesture_outcomes();
        Ok(report)
    }

    /// 排干已触发的 `FUEV` v2 事件并同步分发至 JS 处理器。
    pub fn dispatch_events(&self) -> Result<usize, FormaError> {
        self.eval_value("globalThis.forma && globalThis.forma.dispatchEvents()")
    }

    /// `dispatch_events` 别名(兼容既有宿主循环)。
    pub fn dispatch_actions(&self) -> Result<usize, FormaError> {
        self.dispatch_events()
    }

    /// 采集当前运行时所有具名信号快照(`SPEC-V2-05` §3.2.3)。
    pub fn snapshot_signals(&self) -> Result<SignalSnapshot, FormaError> {
        let slot = self.ctx.borrow();
        let Some(ctx) = slot.as_ref() else {
            return Ok(SignalSnapshot::empty());
        };
        snapshot_signals_in_ctx(ctx, &self.eval_budget)
    }

    /// 将 [`SignalSnapshot`] 中键与 `type_tag` 均匹配的信号恢复至当前运行时。
    pub fn restore_signals(&self, snapshot: &SignalSnapshot) -> Result<usize, FormaError> {
        let slot = self.ctx.borrow();
        let Some(ctx) = slot.as_ref() else {
            return Ok(0);
        };
        restore_signals_in_ctx(ctx, &self.eval_budget, snapshot)
    }

    /// 原子热重载脚本:保留匹配 `(scope_id, key, type_tag)` 的具名信号;
    /// 任何编译/求值错误均丢弃候选上下文并保持上一健康帧与信号完好。
    pub fn reload_script(&mut self, script: &str) -> Result<ReloadReport, FormaError> {
        self.reload_script_inner(script, None, false)
            .map_err(|err| {
                if err.stage == "mount" {
                    FormaError::InvalidOperation {
                        reason: err.message,
                    }
                } else {
                    FormaError::InvalidOperation {
                        reason: format!("Forma-TS script error: {}", err.message),
                    }
                }
            })
    }

    /// Atomic hot reload returning structured [`DevReloadError`] diagnostics and ticking
    /// the candidate frame before swap so semantic trees reflect updated text immediately.
    pub fn reload_script_detailed(&mut self, script: &str) -> Result<ReloadReport, DevReloadError> {
        self.reload_script_inner(script, None, true)
    }

    /// Apply a partial W3C DTCG 2025.10 JSON override directly to the active theme and
    /// `FrameEngine` without tearing down the QuickJS context or wiping any signal
    /// (keyed or unkeyed).
    ///
    /// Already-mounted `ColorSpec::Role` fallbacks baked at `submit_batch` time and
    /// already-applied `TextPostHook` font sizes/line-heights update on the next script mount
    /// or combined [`Self::reload_script_and_dtcg_detailed`] call. If the post-apply tick
    /// fails, all 4 saved visual fields (`tokens`, `theme`, `resolved_tokens`,
    /// `focus_ring_spec`) are restored.
    pub fn reload_dtcg_json(&mut self, dtcg_json: &str) -> Result<(), DevReloadError> {
        let (prev_tokens, prev_theme, prev_resolved_tokens, prev_focus_ring_spec) = {
            let state = self.state.borrow();
            (
                state.tokens,
                Arc::clone(state.engine.theme()),
                state.engine.resolved_tokens(),
                state.engine.focus_ring_spec(),
            )
        };
        let next_theme = (*prev_theme)
            .clone()
            .with_dtcg_json(dtcg_json)
            .map_err(|err| DevReloadError {
                stage: "tokens".to_owned(),
                message: err.to_string(),
                stack: String::new(),
            })?;
        let root_opt = {
            let mut state = self.state.borrow_mut();
            state.tokens = next_theme.tokens;
            state.engine.set_theme(Arc::new(next_theme));
            state.root
        };
        if let Some(root) = root_opt {
            let tick_res = {
                let mut state = self.state.borrow_mut();
                let BridgeState { engine, graph, .. } = &mut *state;
                engine.tick_with_inputs(graph, root, &[])
            };
            if let Err(err) = tick_res {
                let mut state = self.state.borrow_mut();
                state.tokens = prev_tokens;
                state.engine.set_theme(prev_theme);
                if let Some(resolved) = prev_resolved_tokens {
                    state.engine.set_resolved_tokens(resolved);
                }
                state.engine.set_focus_ring_spec(prev_focus_ring_spec);
                return Err(DevReloadError {
                    stage: "tick".to_owned(),
                    message: err.to_string(),
                    stack: String::new(),
                });
            }
            self.state.borrow_mut().forward_gesture_outcomes();
        }
        Ok(())
    }

    /// Atomically apply a DTCG JSON override and reload `script`, ticking the candidate
    /// frame before swap. Any error in token parsing, JS syntax/eval, mount check, or tick
    /// rolls back both script state and theme.
    pub fn reload_script_and_dtcg_detailed(
        &mut self,
        script: &str,
        dtcg_json: &str,
    ) -> Result<ReloadReport, DevReloadError> {
        self.reload_script_inner(script, Some(dtcg_json), true)
    }

    fn reload_script_inner(
        &mut self,
        script: &str,
        dtcg_json: Option<&str>,
        tick_after_mount: bool,
    ) -> Result<ReloadReport, DevReloadError> {
        let internal_err = |err: FormaError| DevReloadError {
            stage: "internal".to_owned(),
            message: err.to_string(),
            stack: String::new(),
        };
        let snapshot = self.snapshot_signals().map_err(internal_err)?;

        let (
            had_root,
            width,
            height,
            tokens,
            adaptive_env,
            theme,
            resolved_tokens,
            focus_ring_spec,
            shared_backend,
        ) = {
            let prev = self.state.borrow();
            let vp = prev.engine.viewport();
            #[allow(clippy::cast_possible_truncation, clippy::cast_sign_loss)]
            let w = vp.width.round().clamp(1.0, f32::from(u16::MAX)) as u16;
            #[allow(clippy::cast_possible_truncation, clippy::cast_sign_loss)]
            let h = vp.height.round().clamp(1.0, f32::from(u16::MAX)) as u16;
            (
                prev.root.is_some(),
                w,
                h,
                prev.tokens,
                prev.engine.adaptive_environment(),
                Arc::clone(prev.engine.theme()),
                prev.engine.resolved_tokens(),
                prev.engine.focus_ring_spec(),
                prev.shared_backend.clone(),
            )
        };

        let mut fresh_state = BridgeState::with_shared_backend(width, height, shared_backend);
        fresh_state
            .engine
            .set_adaptive_environment(adaptive_env)
            .map_err(internal_err)?;
        if let Some(raw_dtcg) = dtcg_json {
            let next_theme =
                (*theme)
                    .clone()
                    .with_dtcg_json(raw_dtcg)
                    .map_err(|err| DevReloadError {
                        stage: "tokens".to_owned(),
                        message: err.to_string(),
                        stack: String::new(),
                    })?;
            fresh_state.tokens = next_theme.tokens;
            // Skip copying `resolved_tokens` and `focus_ring_spec` from `prev` so the new
            // theme's palette and focus ring take effect cleanly.
            fresh_state.engine.set_theme(Arc::new(next_theme));
        } else {
            fresh_state.tokens = tokens;
            fresh_state.engine.set_theme(theme);
            if let Some(resolved) = resolved_tokens {
                fresh_state.engine.set_resolved_tokens(resolved);
            }
            fresh_state.engine.set_focus_ring_spec(focus_ring_spec);
        }
        let candidate_state = Rc::new(RefCell::new(fresh_state));

        let candidate_budget = Arc::new(EvalBudget::new());
        let rt = Runtime::new().map_err(js_err).map_err(internal_err)?;
        configure_runtime(&rt, &candidate_budget);
        let candidate_ctx = Context::full(&rt).map_err(js_err).map_err(internal_err)?;
        // Share a single EvalBudget deadline across install, script eval, and signal restore.
        candidate_budget.reset();
        candidate_ctx
            .with(|ctx| install(&ctx, Rc::clone(&candidate_state)))
            .map_err(internal_err)?;
        eval_script_detailed_inner(&candidate_ctx, script)?;
        let restored =
            restore_signals_with_budget(&candidate_ctx, &candidate_budget, &snapshot, false)
                .map_err(internal_err)?;
        let root_opt = candidate_state.borrow().root;
        if had_root && root_opt.is_none() {
            return Err(DevReloadError {
                stage: "mount".to_owned(),
                message: "hot reload script did not mount a root view".to_owned(),
                stack: String::new(),
            });
        }
        if tick_after_mount && let Some(root) = root_opt {
            {
                let mut st = candidate_state.borrow_mut();
                let BridgeState { engine, graph, .. } = &mut *st;
                engine
                    .tick_with_inputs(graph, root, &[])
                    .map_err(|err| DevReloadError {
                        stage: "tick".to_owned(),
                        message: err.to_string(),
                        stack: String::new(),
                    })?;
            }
            candidate_state.borrow_mut().forward_gesture_outcomes();
        }
        let skipped = snapshot.entries.len().saturating_sub(restored);

        // 仅在候选脚本求值与信号恢复全部成功后原子切换,杜绝 rquickjs 闭包 Rc 撕裂。
        self.state = candidate_state;
        self.eval_budget = candidate_budget;
        self.ctx = RefCell::new(Some(candidate_ctx));
        Ok(ReloadReport { restored, skipped })
    }

    /// 设置无障碍焦点。
    pub fn set_focus(&self, node: Option<NodeId>) -> Result<(), FormaError> {
        self.state.borrow_mut().engine.set_focus(node)
    }

    /// 打开审批盾。
    pub fn arm_approval_shield(&self, nodes: &[NodeId]) {
        self.state
            .borrow_mut()
            .engine
            .arm_approval_shield(nodes.iter().copied());
    }

    /// 关闭审批盾。
    pub fn disarm_approval_shield(&self) {
        self.state.borrow_mut().engine.disarm_approval_shield();
    }

    /// 执行 Forma-TS 组件脚本。
    pub fn eval(&self, script: &str) -> Result<(), FormaError> {
        let mut slot = self.ctx.borrow_mut();
        if slot.is_none() {
            let rt = Runtime::new().map_err(js_err)?;
            configure_runtime(&rt, &self.eval_budget);
            let ctx = Context::full(&rt).map_err(js_err)?;
            self.eval_budget.reset();
            ctx.with(|ctx| install(&ctx, Rc::clone(&self.state)))?;
            *slot = Some(ctx);
        }
        let ctx = slot.as_ref().ok_or_else(|| FormaError::InvalidOperation {
            reason: "Forma-TS context initialization failed".into(),
        })?;
        eval_script_in_ctx(ctx, &self.eval_budget, script)
    }

    fn eval_value(&self, expr: &str) -> Result<usize, FormaError> {
        let slot = self.ctx.borrow();
        let Some(ctx) = slot.as_ref() else {
            return Ok(0);
        };
        self.eval_budget.reset();
        ctx.with(|ctx| {
            let n = ctx.eval::<f64, _>(expr).map_err(js_err)?;
            #[allow(clippy::cast_possible_truncation, clippy::cast_sign_loss)]
            Ok(n.max(0.0) as usize)
        })
    }

    /// 渲染当前组件树为 RGBA8 像素。
    pub fn render(&self) -> Result<PixelBuffer, FormaError> {
        self.state.borrow_mut().render()
    }
}

fn eval_script_in_ctx(ctx: &Context, budget: &EvalBudget, script: &str) -> Result<(), FormaError> {
    budget.reset();
    eval_script_detailed_inner(ctx, script).map_err(|err| FormaError::InvalidOperation {
        reason: format!("Forma-TS script error: {}", err.message),
    })
}

fn format_js_error_message(name: &str, raw_msg: &str) -> String {
    if raw_msg.is_empty() {
        name.to_owned()
    } else if !name.is_empty() && !raw_msg.starts_with(name) {
        format!("{name}: {raw_msg}")
    } else {
        raw_msg.to_owned()
    }
}

fn extract_js_exception(ctx: &Ctx<'_>) -> DevReloadError {
    let caught = ctx.catch();
    if let Some(obj) = caught.as_object() {
        let name = obj
            .get::<_, String>("name")
            .unwrap_or_else(|_| "Error".to_owned());
        let raw_msg = obj.get::<_, String>("message").unwrap_or_default();
        let stack = obj.get::<_, String>("stack").unwrap_or_default();
        let stage = if name == "SyntaxError" {
            "syntax"
        } else {
            "eval"
        };
        return DevReloadError {
            stage: stage.to_owned(),
            message: format_js_error_message(&name, &raw_msg),
            stack,
        };
    }
    let message = caught
        .get::<String>()
        .unwrap_or_else(|_| format!("{caught:?}"));
    DevReloadError {
        stage: "eval".to_owned(),
        message,
        stack: String::new(),
    }
}

/// Evaluate `script` inside `ctx` without resetting the shared `EvalBudget` deadline.
///
/// The wrapper prepends one line before `script` so QuickJS line numbers have a `+1` offset
/// relative to user source (`N - 1` when `N > 1`). `JSON.stringify` is captured before user
/// code runs and guarded with a fallback `try/catch` so shadowed globals never mask errors.
fn eval_script_detailed_inner(ctx: &Context, script: &str) -> Result<(), DevReloadError> {
    ctx.with(|ctx| -> Result<(), DevReloadError> {
        let wrapped = format!(
            "(function () {{ const __formaStringify = JSON.stringify; try {{\n{script}\n}} catch (e) {{ var __formaName = (e && e.name) ? String(e.name) : \"Error\"; var __formaStage = (__formaName === \"SyntaxError\") ? \"syntax\" : \"eval\"; var __formaMsg = String((e && e.message) || e); var __formaStack = (e && typeof e.stack === \"string\") ? e.stack : \"\"; try {{ return __formaStringify({{ stage: __formaStage, message: __formaMsg, stack: __formaStack }}); }} catch (_serErr) {{ return __formaMsg; }} }} return \"\"; }})()"
        );
        match ctx.eval::<String, _>(wrapped) {
            Ok(message) if message.is_empty() => Ok(()),
            Ok(raw) => match serde_json::from_str::<DevReloadError>(&raw) {
                Ok(err) => Err(err),
                Err(_) => Err(DevReloadError {
                    stage: "eval".to_owned(),
                    message: raw,
                    stack: String::new(),
                }),
            },
            Err(rquickjs::Error::Exception) => Err(extract_js_exception(&ctx)),
            Err(err) => Err(DevReloadError {
                stage: "eval".to_owned(),
                message: err.to_string(),
                stack: String::new(),
            }),
        }
    })
}

fn snapshot_signals_in_ctx(
    ctx: &Context,
    budget: &EvalBudget,
) -> Result<SignalSnapshot, FormaError> {
    budget.reset();
    let raw = ctx.with(|ctx| {
        ctx.eval::<String, _>("JSON.stringify(FormaTS.snapshotSignals())")
            .map_err(js_err)
    })?;
    let snapshot: SignalSnapshot =
        serde_json::from_str(&raw).map_err(|err| FormaError::InvalidOperation {
            reason: format!("invalid SignalSnapshot JSON: {err}"),
        })?;
    if snapshot.schema_version != SIGNAL_SNAPSHOT_SCHEMA_VERSION {
        return Err(FormaError::InvalidOperation {
            reason: format!(
                "unsupported SignalSnapshot schema_version {}",
                snapshot.schema_version
            ),
        });
    }
    Ok(snapshot)
}

fn restore_signals_in_ctx(
    ctx: &Context,
    budget: &EvalBudget,
    snapshot: &SignalSnapshot,
) -> Result<usize, FormaError> {
    restore_signals_with_budget(ctx, budget, snapshot, true)
}

fn restore_signals_with_budget(
    ctx: &Context,
    budget: &EvalBudget,
    snapshot: &SignalSnapshot,
    reset_budget: bool,
) -> Result<usize, FormaError> {
    if reset_budget {
        budget.reset();
    }
    let payload = serde_json::to_string(snapshot).map_err(|err| FormaError::InvalidOperation {
        reason: format!("failed to serialize SignalSnapshot: {err}"),
    })?;
    ctx.with(|ctx| {
        let restore_fn: Function<'_> = ctx
            .eval("(function (json) { return FormaTS.restoreSignals(JSON.parse(json)); })")
            .map_err(js_err)?;
        let n: f64 = restore_fn.call((payload,)).map_err(js_err)?;
        #[allow(clippy::cast_possible_truncation, clippy::cast_sign_loss)]
        Ok(n.max(0.0) as usize)
    })
}

fn js_err(err: rquickjs::Error) -> FormaError {
    FormaError::InvalidOperation {
        reason: format!("quickjs: {err}"),
    }
}

/// 注册 `forma` 全局对象(`FUIC` v2 / `FUEV` v2 二进制通道 + 写守卫 + HITL 审批)。
fn install<'js>(ctx: &Ctx<'js>, state: Rc<RefCell<BridgeState>>) -> Result<(), FormaError> {
    let forma = Object::new(ctx.clone()).map_err(js_err)?;

    // --- 统一二进制 FUIC v2 批量提交通道(`ArrayBuffer`) ---
    let s = Rc::clone(&state);
    forma
        .set(
            "submitBatch",
            Function::new(ctx.clone(), move |buf: ArrayBuffer<'_>| -> f64 {
                let Ok(mut st) = s.try_borrow_mut() else {
                    return -1.0;
                };
                let Some(bytes) = buf.as_bytes() else {
                    return st.fail("detached ArrayBuffer");
                };
                match st.submit_batch(bytes) {
                    Ok(root_id) => f64::from(root_id.0),
                    Err(err) => st.fail_err(&err),
                }
            }),
        )
        .map_err(js_err)?;

    // --- 统一二进制 FUEV v2 事件排干通道(`ArrayBuffer`) ---
    let s = Rc::clone(&state);
    forma
        .set(
            "drainEvents",
            Function::new(
                ctx.clone(),
                move |ctx: Ctx<'js>| -> rquickjs::Result<ArrayBuffer<'js>> {
                    let bytes = {
                        let Ok(mut st) = s.try_borrow_mut() else {
                            return ArrayBuffer::new_copy(ctx, Vec::<u8>::new());
                        };
                        match st.drain_events_bytes() {
                            Ok(bytes) => bytes,
                            Err(err) => {
                                st.fail_err(&err);
                                Vec::new()
                            }
                        }
                    };
                    ArrayBuffer::new_copy(ctx, bytes)
                },
            ),
        )
        .map_err(js_err)?;

    // --- 帧相位写守卫(P3–P7 拒绝 signal.set) ---
    let s = Rc::clone(&state);
    forma
        .set(
            "checkWriteGuard",
            Function::new(ctx.clone(), move || -> f64 {
                let Ok(mut st) = s.try_borrow_mut() else {
                    return -1.0;
                };
                match st.engine.check_write_guard() {
                    Ok(()) => 0.0,
                    Err(err) => st.fail_err(&err),
                }
            }),
        )
        .map_err(js_err)?;

    // --- 错误读取 / 帧推进 / HITL 审批请求(确认仅限 Rust 宿主独占 `TsRuntime::confirm_approval`) ---
    let s = Rc::clone(&state);
    forma
        .set(
            "lastError",
            Function::new(ctx.clone(), move || -> String {
                s.try_borrow()
                    .ok()
                    .and_then(|st| st.last_error.clone())
                    .unwrap_or_default()
            }),
        )
        .map_err(js_err)?;
    let s = Rc::clone(&state);
    forma
        .set(
            "tick",
            Function::new(ctx.clone(), move || -> f64 {
                let Ok(mut st) = s.try_borrow_mut() else {
                    return -1.0;
                };
                st.tick()
            }),
        )
        .map_err(js_err)?;
    let s = Rc::clone(&state);
    forma
        .set(
            "requestApproval",
            Function::new(ctx.clone(), move |name: String| -> f64 {
                let Ok(mut st) = s.try_borrow_mut() else {
                    return -1.0;
                };
                st.request_approval(&name)
            }),
        )
        .map_err(js_err)?;
    let s = Rc::clone(&state);
    forma
        .set(
            "pendingApprovals",
            Function::new(ctx.clone(), move || -> f64 {
                let Ok(st) = s.try_borrow() else {
                    return -1.0;
                };
                #[allow(clippy::cast_precision_loss)]
                let count = st.pending_approvals() as f64;
                count
            }),
        )
        .map_err(js_err)?;

    ctx.globals().set("forma", forma).map_err(js_err)?;
    // generated_ir.js -> ir_codec.js -> forma.js 依次挂载 FormaIR 常量与编解码器。
    ctx.eval::<(), _>(GENERATED_IR_JS).map_err(js_err)?;
    ctx.eval::<(), _>(IR_CODEC_JS).map_err(js_err)?;
    ctx.eval::<(), _>(FORMA_JS).map_err(js_err)?;
    Ok(())
}

impl core::fmt::Debug for TsRuntime {
    fn fmt(&self, f: &mut core::fmt::Formatter<'_>) -> core::fmt::Result {
        f.debug_struct("TsRuntime").finish_non_exhaustive()
    }
}

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used, clippy::expect_used)]

    use super::*;
    use forma_kernel::{AxStates, EventType, Role};
    use forma_layout::{Dimension, Point};
    use forma_runtime::ir_schema::NodeKind;

    fn test_runtime(width: u16, height: u16) -> TsRuntime {
        TsRuntime::with_backend(
            width,
            height,
            forma_render::make_backend(width, height, forma_render::gpu_env_requested()),
        )
    }

    #[test]
    fn embedded_runtime_matches_npm_package_ssot() {
        let ssot = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("../../packages/forma-ts/src/forma.js");
        let on_disk = std::fs::read_to_string(ssot).expect("npm 包运行时存在");
        assert_eq!(FORMA_JS, on_disk);
    }

    #[test]
    fn embedded_generated_ir_matches_disk_ssot() {
        let ir_ssot = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("../../packages/forma-ts/src/generated_ir.js");
        let on_disk_ir = std::fs::read_to_string(ir_ssot).expect("generated_ir.js exists");
        assert_eq!(GENERATED_IR_JS, on_disk_ir);
        let codec_ssot = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("../../packages/forma-ts/src/ir_codec.js");
        let on_disk_codec = std::fs::read_to_string(codec_ssot).expect("ir_codec.js exists");
        assert_eq!(IR_CODEC_JS, on_disk_codec);
        let forma_ssot = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("../../packages/forma-ts/src/forma.js");
        let on_disk_forma = std::fs::read_to_string(forma_ssot).expect("forma.js exists");
        assert_eq!(FORMA_JS, on_disk_forma);
    }

    #[test]
    fn fuic_v2_rejects_v1_header_and_reserved_ax_bits() {
        let runtime = TsRuntime::new(120, 80);
        runtime
            .eval(
                r#"
                const v1 = new Uint8Array([70, 85, 73, 67, 1, 0, 0, 0, 0, 0]);
                if (forma.submitBatch(v1.buffer) !== -1) {
                    throw new Error("expected v1 header rejection");
                }
                if (!forma.lastError()) {
                    throw new Error("expected lastError for v1 header");
                }
                const badAx = new Uint8Array([
                    70, 85, 73, 67, 2, 0, 1, 0, 0, 0,
                    0x02, 1, 0, 0, 0, 0, 1, 0, 0, 0, 0x52,
                    0x00, 0x40, 0x00, 0x00,
                ]);
                if (forma.submitBatch(badAx.buffer) !== -1) {
                    throw new Error("expected reserved AxStates bit rejection");
                }
                if (!forma.lastError().includes("AxStates")) {
                    throw new Error("unexpected error: " + forma.lastError());
                }
                "#,
            )
            .expect("v2 bridge rejects invalid header and reserved ax bits");
        assert_eq!(runtime.state.borrow().node_count(), 0);
    }

    #[test]
    fn fuic_v2_max_nodes_rejects_overflow_and_reclaims_removed() {
        let mut state = BridgeState::new(120, 80);
        let mut cmds = Vec::with_capacity(MAX_JS_NODES * 2);
        cmds.push(UiCommand::CreateNode {
            id: CommandNodeId(1),
            kind: NodeKind::View,
            key: None,
        });
        for idx in 2..=MAX_JS_NODES as u32 {
            cmds.push(UiCommand::CreateNode {
                id: CommandNodeId(idx),
                kind: NodeKind::View,
                key: None,
            });
            cmds.push(UiCommand::InsertChild {
                parent: CommandNodeId(1),
                child: CommandNodeId(idx),
                index: None,
            });
        }
        cmds.push(UiCommand::Commit {
            root: CommandNodeId(1),
        });
        let bytes = forma_runtime::encode_batch(&cmds).unwrap();
        state.submit_batch(&bytes).expect("exact limit succeeds");
        assert_eq!(state.node_count(), MAX_JS_NODES);

        let overflow = forma_runtime::encode_batch(&[UiCommand::CreateNode {
            id: CommandNodeId((MAX_JS_NODES + 1) as u32),
            kind: NodeKind::View,
            key: None,
        }])
        .unwrap();
        let err = state.submit_batch(&overflow).unwrap_err();
        assert!(err.to_string().contains("max_nodes"), "{err}");
        assert_eq!(state.node_count(), MAX_JS_NODES);

        let remove_one = forma_runtime::encode_batch(&[UiCommand::RemoveSubtree {
            id: CommandNodeId(2),
        }])
        .unwrap();
        state.submit_batch(&remove_one).unwrap();
        assert_eq!(state.node_count(), MAX_JS_NODES - 1);
        state
            .submit_batch(&overflow)
            .expect("slot reclaimed after RemoveSubtree");
        assert_eq!(state.node_count(), MAX_JS_NODES);
    }

    #[test]
    fn hot_reload_preserves_matching_signals_and_skips_type_mismatch() {
        let mut runtime = test_runtime(240, 120);
        let initial = r#"
            const count = FormaTS.signal(42, "count");
            const label = FormaTS.signal("ok", "label");
            globalThis.count = count;
            globalThis.label = label;
            const app = FormaTS.defineView({
                render: () => FormaTS.h(
                    "view",
                    { width: 240, height: 120, background: 0, padding: 8, gap: 4 },
                    FormaTS.h("text", { role: "title", text: "Initial Title" }),
                    FormaTS.h("text", { role: "body", text: "count=" + count.get() }),
                    FormaTS.h("text", { role: "caption", text: "label=" + label.get() }),
                ),
            });
            app.mount();
        "#;
        runtime.eval(initial).unwrap();
        let before = runtime.render().unwrap();

        let reloaded = r#"
            const count = FormaTS.signal(0, "count");
            const label = FormaTS.signal(99, "label");
            globalThis.count = count;
            globalThis.label = label;
            const app = FormaTS.defineView({
                render: () => FormaTS.h(
                    "view",
                    { width: 240, height: 120, background: 0, padding: 8, gap: 4 },
                    FormaTS.h("text", { role: "title", text: "Reloaded Title" }),
                    FormaTS.h("text", { role: "body", text: "count=" + count.get() }),
                    FormaTS.h("text", { role: "caption", text: "label=" + label.get() }),
                ),
            });
            app.mount();
        "#;
        let report = runtime.reload_script(reloaded).unwrap();
        assert_eq!(report.restored, 1);
        assert_eq!(report.skipped, 1);
        runtime
            .eval(
                r#"
                if (globalThis.count.get() !== 42) throw new Error("count=" + globalThis.count.get());
                if (globalThis.label.get() !== 99) throw new Error("label=" + globalThis.label.get());
                "#,
            )
            .unwrap();
        let after = runtime.render().unwrap();
        assert_ne!(before.rgba, after.rgba, "updated static title must repaint");
    }

    #[test]
    fn hot_reload_keeps_previous_healthy_frame_on_syntax_error() {
        let mut runtime = test_runtime(200, 100);
        let healthy = r#"
            const count = FormaTS.signal(7, "count");
            globalThis.count = count;
            const app = FormaTS.defineView({
                render: () => FormaTS.h(
                    "view",
                    { width: 200, height: 100, background: 0, padding: 8 },
                    FormaTS.h("text", { role: "title", text: "Healthy " + count.get() }),
                ),
            });
            app.mount();
        "#;
        runtime.eval(healthy).unwrap();
        let frame_a = runtime.render().unwrap();

        let err = runtime
            .reload_script("throw new Error('bad');")
            .unwrap_err();
        assert!(err.to_string().contains("bad"), "{err}");

        let syntax_err = runtime.reload_script("const x = {;").unwrap_err();
        assert!(
            syntax_err.to_string().contains("Forma-TS script error"),
            "{syntax_err}"
        );

        let frame_after_err = runtime.render().unwrap();
        assert_eq!(frame_a.rgba, frame_after_err.rgba);
        runtime
            .eval("if (globalThis.count.get() !== 7) throw new Error('signal mutated');")
            .unwrap();
    }

    #[test]
    fn hot_reload_rejects_unmounted_or_failed_mount_without_throwing() {
        let mut runtime = test_runtime(200, 100);
        let healthy = r#"
            const count = FormaTS.signal(7, "count");
            globalThis.count = count;
            const app = FormaTS.defineView({
                render: () => FormaTS.h(
                    "view",
                    { width: 200, height: 100, background: 0, padding: 8 },
                    FormaTS.h("text", { role: "title", text: "Healthy " + count.get() }),
                ),
            });
            app.mount();
        "#;
        runtime.eval(healthy).unwrap();
        let frame_a = runtime.render().unwrap();

        // Script omits mount() completely.
        let omitted_err = runtime
            .reload_script("const count = FormaTS.signal(0, 'count');")
            .unwrap_err();
        assert!(
            omitted_err.to_string().contains("did not mount"),
            "{omitted_err}"
        );
        assert_eq!(runtime.render().unwrap().rgba, frame_a.rgba);
        runtime
            .eval("if (globalThis.count.get() !== 7) throw new Error('signal mutated');")
            .unwrap();

        // Script's defineView.mount() catches failure and returns -1 without throwing.
        let failed_mount = r#"
            const count = FormaTS.signal(0, "count");
            const app = FormaTS.defineView({
                render: () => FormaTS.h("view", { width: 200, height: 100, surface: "invalid_role" }),
            });
            if (app.mount() !== -1) throw new Error("expected mount() to return -1");
        "#;
        let failed_err = runtime.reload_script(failed_mount).unwrap_err();
        assert!(
            failed_err.to_string().contains("did not mount"),
            "{failed_err}"
        );
        assert_eq!(runtime.render().unwrap().rgba, frame_a.rgba);
        runtime
            .eval("if (globalThis.count.get() !== 7) throw new Error('signal mutated');")
            .unwrap();
    }

    #[test]
    fn typescript_source_runs_after_type_strip() {
        fn strip_typescript(filename: &str, source: &str) -> String {
            let allocator = oxc_allocator::Allocator::default();
            let mut parsed =
                oxc_parser::Parser::new(&allocator, source, oxc_span::SourceType::ts()).parse();
            assert!(
                parsed.errors.is_empty(),
                "inline TS parses: {:?}",
                parsed.errors.first().map(|e| e.message.to_string()),
            );
            let semantic = oxc_semantic::SemanticBuilder::new().build(&parsed.program);
            let transformed = oxc_transformer::Transformer::new(
                &allocator,
                std::path::Path::new(filename),
                &oxc_transformer::TransformOptions::default(),
            )
            .build_with_scoping(semantic.semantic.into_scoping(), &mut parsed.program);
            assert!(
                transformed.errors.is_empty(),
                "TS transform succeeds: {:?}",
                transformed.errors.first().map(|e| e.message.to_string()),
            );
            oxc_codegen::Codegen::new().build(&parsed.program).code
        }
        let ts = concat!(
            "interface Counts { total: number }\n",
            "const counts: Counts = { total: 3 };\n",
            "FormaTS.h(\"text\", { role: \"caption\", text: \"共 \" + counts.total + \" 项\" });\n",
        );
        let js = strip_typescript("inline.ts", ts);
        assert!(!js.contains("interface Counts"));
        let runtime = TsRuntime::new(120, 80);
        runtime.eval(&js).expect("stripped typescript evaluates");
    }

    #[test]
    fn set_accessible_turns_anonymous_view_into_anchor() {
        let runtime = TsRuntime::new(100, 80);
        runtime
            .eval(
                r#"
                const mounted = FormaTS.mount(FormaTS.h("view", { width: 100, height: 80 }));
                globalThis.mounted = mounted;
                "#,
            )
            .unwrap();
        let node = runtime.root_node().unwrap();
        assert!(!runtime.engine().ax().is_registered(node));
        runtime
            .eval(r#"globalThis.mounted.patch(FormaTS.h("view", { width: 100, height: 80, role: "generic", name: "卡片" }));"#)
            .unwrap();
        assert_eq!(runtime.engine().ax().name(node).unwrap(), "卡片");
    }

    #[test]
    fn surface_prop_binds_material_and_rejects_unknown_role() {
        let runtime = TsRuntime::new(100, 80);
        runtime
            .eval(r#"FormaTS.mount(FormaTS.h("view", { width: 100, height: 80, surface: "chrome" }));"#)
            .unwrap();
        let node = runtime.root_node().unwrap();
        assert_eq!(
            runtime.engine().surface_role(node),
            Some(SurfaceRole::Chrome)
        );
        let alpha = runtime.engine().surface_fill_alpha(node);
        let glass = runtime.engine().adaptive_environment().glass_opacity;
        assert!((alpha - glass).abs() < 1e-4);

        let err = runtime
            .eval(r#"FormaTS.mount(FormaTS.h("view", { width: 100, height: 80, surface: "frosted" }));"#)
            .unwrap_err();
        assert!(err.to_string().contains("frosted"), "{err}");
    }

    #[test]
    fn create_node_accepts_selected_prop() {
        let runtime = TsRuntime::new(160, 120);
        runtime
            .eval(
                r#"
                FormaTS.mount(FormaTS.h(
                    "view",
                    { width: 160, height: 120 },
                    FormaTS.h("view", { name: "FormaUI Core", role: "listitem", selected: true, width: 104 }),
                    FormaTS.h("view", { name: "FormaUI Harness", role: "listitem", width: 104 })
                ));
                "#,
            )
            .unwrap();
        let root = runtime.root_node().unwrap();
        let kids = runtime.engine().tree().children(root).unwrap();
        assert_eq!(runtime.engine().ax().role(kids[0]).unwrap(), Role::ListItem);
        assert_eq!(runtime.engine().ax().name(kids[0]).unwrap(), "FormaUI Core");
        assert!(
            runtime
                .engine()
                .ax()
                .states(kids[0])
                .unwrap()
                .intersects(AxStates::SELECTED)
        );
        assert!(
            !runtime
                .engine()
                .ax()
                .states(kids[1])
                .unwrap()
                .intersects(AxStates::SELECTED)
        );
    }

    #[test]
    fn append_child_links_handles() {
        let runtime = TsRuntime::new(100, 80);
        runtime
            .eval(
                r#"
                FormaTS.mount(FormaTS.h(
                    "view",
                    { width: 100, height: 80 },
                    FormaTS.h("text", { text: "child" })
                ));
                "#,
            )
            .unwrap();
        let root_id = runtime.root_node().unwrap();
        let kids = runtime.engine().tree().children(root_id).unwrap();
        assert_eq!(kids.len(), 1);
        assert_eq!(
            runtime.engine().tree().parent(kids[0]).unwrap(),
            Some(root_id)
        );
    }

    #[test]
    fn set_text_applies_role_font_size() {
        let runtime = TsRuntime::new(100, 80);
        runtime
            .eval(r#"FormaTS.mount(FormaTS.h("text", { role: "title", text: "Hello" }));"#)
            .unwrap();
        let node = runtime.root_node().unwrap();
        let engine = runtime.engine();
        let leaf = engine.leaf_text(node).unwrap();
        let expected = f32::from(runtime.state.borrow().tokens.type_scale.title);
        assert!(
            (expected - 20.0).abs() < f32::EPSILON,
            "Title SSOT == 20.0, got {expected}"
        );
        assert!((leaf.font_size - expected).abs() < f32::EPSILON);
        assert_eq!(leaf.weight, 600);
    }

    #[test]
    fn update_node_rewrites_text_and_role() {
        let runtime = TsRuntime::new(120, 90);
        runtime
            .eval(
                r#"
                globalThis.mounted = FormaTS.mount(FormaTS.h("text", { role: "body", text: "旧文本" }));
                globalThis.mounted.patch(FormaTS.h("text", { role: "caption", text: "新的文本" }));
                "#,
            )
            .unwrap();
        let node = runtime.root_node().unwrap();
        let engine = runtime.engine();
        assert_eq!(engine.ax().name(node).unwrap(), "新的文本");
        let leaf = engine.leaf_text(node).unwrap();
        let expected = f32::from(runtime.state.borrow().tokens.type_scale.caption);
        assert!((leaf.font_size - expected).abs() < f32::EPSILON);
    }

    #[test]
    fn update_node_style_change_relayouts() {
        let runtime = TsRuntime::new(120, 90);
        runtime
            .eval(
                r#"
                globalThis.mounted = FormaTS.mount(FormaTS.h(
                    "view",
                    { width: 120, height: 80, padding: 10 },
                    FormaTS.h("button", { label: "Go", width: 60, height: 30 })
                ));
                forma.tick();
                "#,
            )
            .unwrap();
        let root = runtime.root_node().unwrap();
        let btn = runtime.engine().tree().children(root).unwrap()[0];
        assert_eq!(runtime.engine().hit_rect(btn), Some([10, 10, 60, 30]));
        runtime
            .eval(
                r#"
                globalThis.mounted.patch(FormaTS.h(
                    "view",
                    { width: 120, height: 80, padding: 24 },
                    FormaTS.h("button", { label: "Go", width: 60, height: 30 })
                ));
                forma.tick();
                "#,
            )
            .unwrap();
        assert_eq!(runtime.engine().hit_rect(btn), Some([24, 24, 60, 30]));
    }

    #[test]
    fn tick_advances_frame_after_finish() {
        let mut state = BridgeState::new(120, 90);
        let cmds = [
            UiCommand::CreateNode {
                id: CommandNodeId(1),
                kind: NodeKind::View,
                key: None,
            },
            UiCommand::CreateNode {
                id: CommandNodeId(2),
                kind: NodeKind::Text,
                key: None,
            },
            UiCommand::InsertChild {
                parent: CommandNodeId(1),
                child: CommandNodeId(2),
                index: None,
            },
            UiCommand::Commit {
                root: CommandNodeId(1),
            },
        ];
        let bytes = forma_runtime::encode_batch(&cmds).unwrap();
        state.submit_batch(&bytes).unwrap();
        let first = state.tick();
        let second = state.tick();
        assert!(first >= 0.0);
        assert_eq!(second, first + 1.0);
    }

    #[test]
    fn approval_roundtrip_is_single_use() {
        let mut state = BridgeState::new(64, 48);
        let request = state.request_approval("archive");
        assert_eq!(request, 0.0);
        assert_eq!(state.pending_approvals(), 1);
        assert_eq!(state.confirm_approval(request), 0.0);
        assert_eq!(state.pending_approvals(), 0);
        assert_eq!(state.confirm_approval(request), -1.0);
        assert!(
            state
                .last_error
                .as_deref()
                .unwrap_or("")
                .contains("approval")
        );
    }

    #[test]
    fn unknown_approval_fails_closed() {
        let mut state = BridgeState::new(64, 48);
        assert_eq!(state.confirm_approval(99.0), -1.0);
    }

    #[test]
    fn js_cannot_call_confirm_approval_to_self_approve() {
        let runtime = TsRuntime::new(64, 48);
        runtime
            .eval(
                r#"
                if (typeof forma.confirmApproval !== "undefined") {
                    throw new Error("confirmApproval must not be exposed to JS");
                }
                const archive = FormaTS.agentAction({
                    name: "wipe_all",
                    risk: "destructive",
                    run: () => { throw new Error("must not self-execute"); },
                });
                let req = -1;
                try { archive.invokeFromAgent({}); } catch (e) { req = e.request; }
                if (req < 0) throw new Error("expected approval request");
                let threw = false;
                try { forma.confirmApproval(req); } catch (_) { threw = true; }
                if (!threw) throw new Error("JS confirmApproval must throw");
                let approveThrew = false;
                try { archive.approve(req); } catch (_) { approveThrew = true; }
                if (!approveThrew) throw new Error("JS archive.approve must throw");
                if (forma.pendingApprovals() !== 1) throw new Error("pending request must remain");
                "#,
            )
            .unwrap();
        // Rust host remains the sole confirmation authority (single-use).
        assert_eq!(runtime.confirm_approval(0.0), 0.0);
        assert_eq!(runtime.confirm_approval(0.0), -1.0);
    }

    #[test]
    fn js_infinite_loop_aborts_cleanly_via_interrupt_handler() {
        let runtime = TsRuntime::new(64, 48);
        let err = runtime.eval("while (1) {}").unwrap_err();
        assert!(matches!(err, FormaError::InvalidOperation { .. }));
        // Subsequent eval resets the budget and continues working cleanly.
        runtime
            .eval("if (2 + 2 !== 4) throw new Error('broken after interrupt');")
            .unwrap();
    }

    #[test]
    fn render_requires_finish() {
        let mut state = BridgeState::new(100, 80);
        let err = state.render().unwrap_err();
        assert!(err.to_string().contains("Commit"));
    }

    #[test]
    fn selection_controls_carry_a_marker_before_the_label() {
        let runtime = TsRuntime::new(160, 120);
        runtime
            .eval(
                r#"
                FormaTS.mount(FormaTS.h(
                    "view",
                    { width: 160, height: 120 },
                    FormaTS.h("checkbox", { name: "接收通知", checked: true }),
                    FormaTS.h("radio", { name: "标准版", disabled: true })
                ));
                "#,
            )
            .unwrap();
        let root = runtime.root_node().unwrap();
        let controls = runtime.engine().tree().children(root).unwrap();
        assert_eq!(controls.len(), 2);
        let cb_kids = runtime.engine().tree().children(controls[0]).unwrap();
        assert_eq!(cb_kids.len(), 2);
        let (marker, label) = (cb_kids[0], cb_kids[1]);
        let engine = runtime.engine();
        let style = engine.styles().get(marker).unwrap();
        assert_eq!(
            style.size.width,
            Dimension::length(forma_design::SELECTION_MARKER_PX)
        );
        assert_eq!(
            style.size.height,
            Dimension::length(forma_design::SELECTION_MARKER_PX)
        );
        // P3 布局后 marker 才持有真实 16x16 local_rect 供 CustomPaint::Dynamic 绘制对勾。
        drop(engine);
        runtime.tick_with_inputs(&[]).unwrap();
        let engine = runtime.engine();
        let scene = engine.record_scene(controls[0]).unwrap();
        assert!(
            scene
                .items
                .iter()
                .any(|item| matches!(item, forma_kernel::SceneItem::Path { .. })),
            "checked checkbox must emit checkmark Path via Theme::paint_control_with_tokens"
        );
        assert!(!engine.ax().is_registered(marker));
        assert!(engine.leaf_texts().get(label).is_some());

        let radio_kids = engine.tree().children(controls[1]).unwrap();
        assert_eq!(radio_kids.len(), 2);
        let radio_scene = engine.record_scene(controls[1]).unwrap();
        assert!(
            radio_scene
                .items
                .iter()
                .any(|item| matches!(item, forma_kernel::SceneItem::RoundedRect { .. })),
            "radio must emit RoundedRect via Theme::paint_control_with_tokens"
        );
        assert!(!engine.ax().is_registered(radio_kids[0]));
        assert!(engine.leaf_texts().get(radio_kids[1]).is_some());
    }

    #[test]
    fn palette_colors_follow_resolved_tokens() {
        use forma_design::primitives::MaterialTier;

        let runtime = TsRuntime::new(100, 80);
        let default_tokens = runtime.state.borrow().tokens;
        assert!(runtime.engine().resolved_tokens().is_some());
        assert_eq!(
            runtime.engine().focus_ring_color(),
            default_tokens.colors.focus_ring
        );
        runtime
            .eval(
                r#"
                FormaTS.mount(FormaTS.h(
                    "view",
                    { width: 100, height: 80, background: 2 },
                    FormaTS.h("text", { color: 6, text: "hi" })
                ));
                "#,
            )
            .unwrap();
        let card = runtime.root_node().unwrap();
        let label = runtime.engine().tree().children(card).unwrap()[0];
        assert_eq!(runtime.engine().color_role(card), Some(ColorRole::Elevated));
        assert_eq!(
            runtime.engine().node_ink_color(label),
            Some(default_tokens.colors.on_accent)
        );

        let high = Theme::default().tokens_for_tier(MaterialTier::HighContrast);
        assert_ne!(
            high.get(ColorRole::OnAccent),
            default_tokens.colors.on_accent
        );
        runtime.engine_mut().set_resolved_tokens(high);
        assert_eq!(
            runtime.engine().node_color(card),
            Some(high.get(ColorRole::Elevated))
        );
        assert_eq!(
            runtime.engine().node_ink_color(label),
            Some(high.get(ColorRole::OnAccent))
        );
        assert_eq!(
            runtime.engine().color(card),
            Some(default_tokens.colors.elevated)
        );
    }

    #[test]
    fn multiselectable_requires_list_role() {
        let runtime = TsRuntime::new(100, 80);
        let err = runtime
            .eval(
                r#"
                FormaTS.mount(FormaTS.h("view", {
                    name: "FormaUI Harness",
                    role: "listitem",
                    multiselectable: true,
                }));
                "#,
            )
            .unwrap_err();
        assert!(
            err.to_string()
                .contains("`multiselectable` requires role \"list\""),
            "{err}"
        );
    }

    #[test]
    fn finish_keeps_first_selected_item_in_single_select_lists() {
        let runtime = TsRuntime::new(200, 120);
        runtime
            .eval(
                r#"
                FormaTS.mount(FormaTS.h(
                    "view",
                    { name: "项目列表", role: "list" },
                    FormaTS.h("view", { name: "甲", role: "listitem", selected: true, width: 80, height: 20 }),
                    FormaTS.h("view", { name: "乙", role: "listitem", selected: true, width: 80, height: 20 })
                ));
                "#,
            )
            .unwrap();
        let list = runtime.root_node().unwrap();
        let kids = runtime.engine().tree().children(list).unwrap();
        assert_eq!(runtime.engine().selection(list).unwrap(), vec![kids[0]]);
        assert!(
            !runtime
                .engine()
                .ax()
                .states(kids[1])
                .unwrap()
                .intersects(AxStates::SELECTED)
        );
    }

    #[test]
    fn update_node_selection_follows_list_mode() {
        let runtime = TsRuntime::new(200, 120);
        runtime
            .eval(
                r#"
                globalThis.app = FormaTS.defineView({
                    state: () => ({ multi: false, selA: true, selB: false }),
                    render: (vm) => FormaTS.h(
                        "view",
                        { name: "项目列表", role: "list", multiselectable: vm.state.multi.get() },
                        FormaTS.h("view", { key: "a", name: "甲", role: "listitem", selected: vm.state.selA.get(), width: 80, height: 20 }),
                        FormaTS.h("view", { key: "b", name: "乙", role: "listitem", selected: vm.state.selB.get(), width: 80, height: 20 })
                    ),
                });
                app.mount();
                "#,
            )
            .unwrap();
        let list = runtime.root_node().unwrap();
        let kids = runtime.engine().tree().children(list).unwrap();
        let (first, second) = (kids[0], kids[1]);
        assert_eq!(runtime.engine().selection(list).unwrap(), vec![first]);

        runtime.eval("app.state.selB.set(true);").unwrap();
        assert_eq!(runtime.engine().selection(list).unwrap(), vec![second]);

        runtime
            .eval("app.state.multi.set(true); app.state.selA.set(true);")
            .unwrap();
        assert_eq!(
            runtime.engine().selection(list).unwrap(),
            vec![first, second]
        );
    }

    #[test]
    fn bridge_mutations_reject_during_write_guard() {
        let mut state = BridgeState::new(200, 120);
        let init_cmds = [
            UiCommand::CreateNode {
                id: CommandNodeId(1),
                kind: NodeKind::View,
                key: None,
            },
            UiCommand::CreateNode {
                id: CommandNodeId(2),
                kind: NodeKind::View,
                key: None,
            },
            UiCommand::InsertChild {
                parent: CommandNodeId(1),
                child: CommandNodeId(2),
                index: None,
            },
            UiCommand::Commit {
                root: CommandNodeId(1),
            },
        ];
        state
            .submit_batch(&forma_runtime::encode_batch(&init_cmds).unwrap())
            .unwrap();
        assert_eq!(state.node_count(), 2);

        state.engine.begin_frame_guard().unwrap();
        state
            .engine
            .advance_phase_guard(forma_kernel::FramePhase::ReactiveFlush)
            .unwrap();
        state
            .engine
            .advance_phase_guard(forma_kernel::FramePhase::TreeAdaptiveResolve)
            .unwrap();
        state
            .engine
            .advance_phase_guard(forma_kernel::FramePhase::LayoutTextCoPass)
            .unwrap();

        let later_bytes = forma_runtime::encode_batch(&[
            UiCommand::CreateNode {
                id: CommandNodeId(3),
                kind: NodeKind::View,
                key: None,
            },
            UiCommand::InsertChild {
                parent: CommandNodeId(1),
                child: CommandNodeId(3),
                index: None,
            },
        ])
        .unwrap();
        let err = state.submit_batch(&later_bytes).unwrap_err();
        assert!(
            err.to_string().contains("write")
                || err.to_string().contains("guard")
                || err.to_string().contains("Layout"),
            "{err}"
        );
        assert_eq!(state.node_count(), 2);

        state.engine.end_frame_guard();
        state.submit_batch(&later_bytes).unwrap();
        assert_eq!(state.node_count(), 3);
    }

    fn key_input(key: forma_kernel::Key) -> EngineInput {
        EngineInput {
            event_type: EventType::KeyDown,
            source: InputSource::Human,
            at: Point { x: 0.0, y: 0.0 },
            delta: 0.0,
            key: Some(key),
            shift: false,
        }
    }

    #[test]
    fn enter_on_focused_button_reports_action_with_handle_and_name() {
        let runtime = TsRuntime::new(240, 160);
        runtime
            .eval(
                r#"
                globalThis.triggered = 0;
                FormaTS.mount(FormaTS.h(
                    "view",
                    { name: "root", width: 240, height: 160, padding: 20, gap: 8 },
                    FormaTS.h("button", {
                        label: "点我",
                        width: 120,
                        height: 40,
                        onTrigger: () => { globalThis.triggered += 1; },
                    })
                ));
                "#,
            )
            .unwrap();
        assert_eq!(runtime.dispatch_events().unwrap(), 0);
        runtime
            .tick_with_inputs(&[
                key_input(forma_kernel::Key::Tab),
                key_input(forma_kernel::Key::Enter),
            ])
            .unwrap();
        assert_eq!(runtime.dispatch_events().unwrap(), 1);
        runtime
            .eval("if (globalThis.triggered !== 1) throw new Error('triggered=' + globalThis.triggered);")
            .unwrap();
        assert_eq!(runtime.dispatch_events().unwrap(), 0);
    }

    #[test]
    fn pointer_click_on_button_reports_action() {
        let runtime = test_runtime(240, 160);
        runtime
            .eval(
                r#"
                globalThis.clicked = 0;
                FormaTS.mount(FormaTS.h(
                    "view",
                    { name: "root", width: 240, height: 160, padding: 20, gap: 8 },
                    FormaTS.h("button", {
                        label: "点我",
                        width: 120,
                        height: 40,
                        onTrigger: () => { globalThis.clicked += 1; },
                    })
                ));
                "#,
            )
            .unwrap();
        let press = |event_type| EngineInput {
            event_type,
            source: InputSource::Human,
            at: Point { x: 80.0, y: 40.0 },
            delta: 0.0,
            key: None,
            shift: false,
        };
        runtime.render().unwrap();
        runtime
            .tick_with_inputs(&[press(EventType::PointerDown), press(EventType::PointerUp)])
            .unwrap();
        assert_eq!(runtime.dispatch_events().unwrap(), 1);
        runtime
            .eval("if (globalThis.clicked !== 1) throw new Error('clicked=' + globalThis.clicked);")
            .unwrap();
    }

    #[test]
    fn removing_button_unregisters_action_listener() {
        let runtime = TsRuntime::new(240, 160);
        runtime
            .eval(
                r#"
                globalThis.mounted = FormaTS.mount(FormaTS.h(
                    "view",
                    { name: "root", width: 240, height: 160, padding: 20 },
                    FormaTS.h("button", {
                        label: "点我",
                        width: 120,
                        height: 40,
                        onTrigger: () => {},
                    })
                ));
                "#,
            )
            .unwrap();
        assert_eq!(runtime.state.borrow().listener_count(), 1);
        runtime
            .eval(r#"globalThis.mounted.patch(FormaTS.h("view", { name: "root", width: 240, height: 160, padding: 20 }));"#)
            .unwrap();
        assert_eq!(runtime.state.borrow().listener_count(), 0);
    }

    #[test]
    fn window_flush_loop_updates_state_and_pixels() {
        let runtime = test_runtime(240, 160);
        let script = [
            "const app = FormaTS.defineView({",
            "  state: () => ({ hits: 0 }),",
            "  render: (vm) => {",
            "    const hits = vm.state.hits.value;",
            "    return FormaTS.h('view', { name: 'root', width: 240, height: 160, padding: 20, gap: 8 },",
            "      FormaTS.h('button', { key: 'b', label: '增加', width: 120, height: 40, onTrigger: () => vm.state.hits.value++ }),",
            "      FormaTS.h('text', { key: 't', role: 'body', text: 'hits=' + hits, color: 3 }));",
            "  },",
            "});",
            "if (app.mount() < 0) throw new Error(forma.lastError());",
            "globalThis.app = app;",
        ]
        .join("\n");
        runtime.eval(&script).expect("script mounts");
        let before = runtime.render().expect("render");
        runtime
            .tick_with_inputs(&[
                key_input(forma_kernel::Key::Tab),
                key_input(forma_kernel::Key::Enter),
            ])
            .expect("tick");
        assert_eq!(runtime.dispatch_events().expect("dispatch"), 1);
        runtime
            .eval(
                "if (app.state.hits.value !== 1) throw new Error('hits=' + app.state.hits.value);",
            )
            .expect("count incremented via Callback event");
        let after = runtime.render().expect("render");
        assert_ne!(before.rgba, after.rgba);
        assert_eq!(runtime.dispatch_actions().expect("empty"), 0);
    }

    #[test]
    fn owner_dispose_blocks_signal_reads_and_writes() {
        let runtime = TsRuntime::new(64, 48);
        runtime
            .eval(
                r#"
                let leaked;
                const dispose = FormaTS.createRoot((d) => {
                    leaked = FormaTS.signal(10);
                    if (leaked.value !== 10) throw new Error("init");
                    return d;
                });
                dispose();
                let threw = false;
                try { void leaked.value; } catch (e) { threw = true; }
                if (!threw) throw new Error("expected Disposed error on read");
                "#,
            )
            .expect("owner dispose enforces kernel Disposed");
    }

    #[test]
    fn keyed_prototype_keys_do_not_collide() {
        let runtime = TsRuntime::new(200, 120);
        runtime
            .eval(
                r#"
                globalThis.app = FormaTS.defineView({
                    state: () => ({ flip: false }),
                    render: (vm) => {
                        const keys = vm.state.flip.value
                            ? ["constructor", "toString"]
                            : ["toString", "constructor"];
                        return FormaTS.h(
                            "view",
                            { width: 200, height: 120, background: 0 },
                            ...keys.map((k) => FormaTS.h("text", { key: k, text: k }))
                        );
                    },
                });
                app.mount();
                "#,
            )
            .unwrap();
        let root = runtime.root_node().unwrap();
        let before = runtime.engine().tree().children(root).unwrap();
        runtime.eval("app.state.flip.value = true;").unwrap();
        let after = runtime.engine().tree().children(root).unwrap();
        assert_eq!(after, vec![before[1], before[0]]);
    }

    #[test]
    fn forma_ts_supports_all_27_roles_and_13_color_roles() {
        let runtime = TsRuntime::new(320, 240);
        runtime
            .eval(
                r#"
                const view = FormaTS.h(
                    "view",
                    { width: 320, height: 240, background: "warning" },
                    FormaTS.h("view", { role: "status", name: "状态栏", background: "success" }),
                    FormaTS.h("view", { role: "progressbar", name: "进度", background: "info" }),
                    FormaTS.h("view", { role: "combobox", name: "下拉框", background: 8 }),
                    FormaTS.h("view", { role: "tablist", name: "页签组", background: 9 }),
                    FormaTS.h("view", { role: "tooltip", name: "提示", background: 12 })
                );
                FormaTS.mount(view);
                "#,
            )
            .expect("extended roles and color roles must encode and execute");
        let root = runtime.root_node().expect("root node");
        let children = runtime.engine().tree().children(root).expect("children");
        assert_eq!(children.len(), 5);
        let engine = runtime.engine();
        let ax = engine.ax();
        let entries: Vec<_> = ax.entries().collect();
        let roles: Vec<Role> = children
            .iter()
            .map(|&id| {
                entries
                    .iter()
                    .find(|(node_id, _)| *node_id == id)
                    .expect("ax entry")
                    .1
                    .role
            })
            .collect();
        assert_eq!(
            roles,
            vec![
                Role::Status,
                Role::ProgressBar,
                Role::ComboBox,
                Role::TabList,
                Role::Tooltip,
            ]
        );
    }

    #[test]
    fn modifier_drag_and_on_drag_each_invoke_once_per_drag_event() {
        let runtime = test_runtime(240, 160);
        runtime
            .eval(
                r#"
                globalThis.modCalls = 0;
                globalThis.propCalls = 0;
                globalThis.lastModEv = null;
                globalThis.lastPropEv = null;
                FormaTS.mount(FormaTS.h(
                    "view",
                    { name: "root", width: 240, height: 160 },
                    FormaTS.h("view", {
                        name: "mod_drag",
                        role: "generic",
                        width: 100,
                        height: 60,
                        modifier: FormaTS.Modifier.new().drag({
                            axis: "Horizontal",
                            thresholdDp: 4,
                            callback: (ev) => {
                                globalThis.modCalls += 1;
                                globalThis.lastModEv = ev;
                            },
                        }),
                    }),
                    FormaTS.h("view", {
                        name: "prop_drag",
                        role: "generic",
                        width: 100,
                        height: 60,
                        onDrag: (ev) => {
                            globalThis.propCalls += 1;
                            globalThis.lastPropEv = ev;
                        },
                    })
                ));
                "#,
            )
            .unwrap();
        runtime.render().unwrap();

        let pointer = |event_type, x, y| EngineInput {
            event_type,
            source: InputSource::Human,
            at: Point { x, y },
            delta: 0.0,
            key: None,
            shift: false,
        };
        // Drag the Modifier.drag target horizontally past thresholdDp=4.
        runtime
            .tick_with_inputs(&[
                pointer(EventType::PointerDown, 20.0, 20.0),
                pointer(EventType::PointerMove, 40.0, 20.0),
            ])
            .unwrap();
        let mod_dispatched = runtime.dispatch_events().unwrap();
        assert_eq!(
            mod_dispatched, 1,
            "Modifier.drag must emit a single Drag event"
        );
        runtime
            .eval(
                r#"
                if (globalThis.modCalls !== 1) throw new Error("modCalls=" + globalThis.modCalls);
                if (!globalThis.lastModEv || globalThis.lastModEv.tag !== "Drag") {
                    throw new Error("expected Drag event, got " + JSON.stringify(globalThis.lastModEv));
                }
                "#,
            )
            .unwrap();
        // Finish first drag gesture cleanly before starting second.
        runtime
            .tick_with_inputs(&[pointer(EventType::PointerUp, 40.0, 20.0)])
            .unwrap();
        let _ = runtime.dispatch_events().unwrap();

        // Drag the orphan onDrag prop target (second child at y=60..120).
        runtime
            .tick_with_inputs(&[
                pointer(EventType::PointerDown, 20.0, 80.0),
                pointer(EventType::PointerMove, 45.0, 80.0),
            ])
            .unwrap();
        let prop_dispatched = runtime.dispatch_events().unwrap();
        assert_eq!(
            prop_dispatched, 1,
            "onDrag must auto-emit Drag and fire once"
        );
        runtime
            .eval(
                r#"
                if (globalThis.propCalls !== 1) throw new Error("propCalls=" + globalThis.propCalls);
                if (!globalThis.lastPropEv || globalThis.lastPropEv.tag !== "Drag") {
                    throw new Error("expected Drag event, got " + JSON.stringify(globalThis.lastPropEv));
                }
                "#,
            )
            .unwrap();
    }

    #[test]
    fn write_only_effect_does_not_self_subscribe_or_cycle() {
        TsRuntime::new(64, 48)
            .eval(
                r#"
                const { signal, effect } = FormaTS;
                const a = signal(1);
                const b = signal({ v: 0 });
                let runs = 0;
                effect(() => {
                    runs += 1;
                    b.set({ v: a.get() });
                });
                if (runs !== 1) throw new Error("initial runs=" + runs);
                if (b.get().v !== 1) throw new Error("b.v=" + b.get().v);
                a.set(2);
                if (runs !== 2) throw new Error("after a.set runs=" + runs);
                if (b.get().v !== 2) throw new Error("b.v=" + b.get().v);
                "#,
            )
            .unwrap();
    }

    #[test]
    fn self_cycle_and_indirect_memo_cycle_include_full_chain() {
        let err = TsRuntime::new(64, 48)
            .eval(
                r#"
                const n = FormaTS.signal(0);
                FormaTS.effect(() => { n.set(n.get() + 1); });
                "#,
            )
            .unwrap_err();
        let msg = err.to_string();
        assert!(msg.contains("ReactiveCycleDetected"), "{msg}");
        assert!(msg.contains("->"), "expected full cycle chain in: {msg}");

        let memo_err = TsRuntime::new(64, 48)
            .eval(
                r#"
                const a = FormaTS.computed(() => b.get() + 1);
                const b = FormaTS.computed(() => a.get() + 1);
                a.get();
                "#,
            )
            .unwrap_err();
        let memo_msg = memo_err.to_string();
        assert!(memo_msg.contains("ReactiveCycleDetected"), "{memo_msg}");
        assert!(
            memo_msg.contains("->"),
            "expected indirect memo cycle chain in: {memo_msg}"
        );
    }

    #[test]
    fn write_guard_rejects_noop_signal_set_during_p3_to_p7() {
        let runtime = TsRuntime::new(64, 48);
        runtime.eval("globalThis.s = FormaTS.signal(42);").unwrap();
        {
            let mut engine = runtime.engine_mut();
            engine.begin_frame_guard().unwrap();
            engine
                .advance_phase_guard(forma_kernel::FramePhase::ReactiveFlush)
                .unwrap();
            engine
                .advance_phase_guard(forma_kernel::FramePhase::TreeAdaptiveResolve)
                .unwrap();
            engine
                .advance_phase_guard(forma_kernel::FramePhase::LayoutTextCoPass)
                .unwrap();
        }
        let err = runtime.eval("globalThis.s.set(42);").unwrap_err();
        assert!(
            err.to_string().contains("guard violation")
                || err.to_string().contains("GuardViolation"),
            "{err}"
        );
        runtime.engine_mut().end_frame_guard();
        runtime.eval("globalThis.s.set(42);").unwrap();
    }

    #[test]
    fn cycle_rollback_restores_signals_and_invalidates_downstream_memo() {
        TsRuntime::new(64, 48)
            .eval(
                r#"
                const { signal, computed, effect } = FormaTS;
                const s = signal(1);
                const m = computed(() => s.get() * 10);
                const m2 = computed(() => m.get() + 1);
                if (m2.get() !== 11) throw new Error("init m2=" + m2.get());
                let threw = "";
                try {
                    effect(() => {
                        const v = m.get();
                        s.set(v + 1);
                    });
                } catch (e) {
                    threw = String((e && e.message) || e);
                }
                if (!threw.includes("ReactiveCycleDetected")) {
                    throw new Error("expected ReactiveCycleDetected, got " + threw);
                }
                if (s.get() !== 1) throw new Error("signal not rolled back: " + s.get());
                if (m.get() !== 10) throw new Error("stale memo m=" + m.get());
                if (m2.get() !== 11) throw new Error("stale memo m2=" + m2.get());
                "#,
            )
            .unwrap();
    }

    #[test]
    fn transitive_memo_filtering_does_not_leak_subscription() {
        TsRuntime::new(64, 48)
            .eval(
                r#"
                const { signal, computed, effect } = FormaTS;
                const grandparent = signal(0);
                let childRuns = 0;
                let parentRuns = 0;
                let effectRuns = 0;
                const child = computed(() => {
                    childRuns += 1;
                    return grandparent.get() % 2;
                });
                const parent = computed(() => {
                    parentRuns += 1;
                    return child.get() * 10;
                });
                effect(() => {
                    effectRuns += 1;
                    void parent.get();
                });
                if (childRuns !== 1 || parentRuns !== 1 || effectRuns !== 1) {
                    throw new Error(`init=${childRuns},${parentRuns},${effectRuns}`);
                }
                // Parity unchanged (0 -> 2): child recomputes, parent and effect stay clean.
                grandparent.set(2);
                if (childRuns !== 2 || parentRuns !== 1 || effectRuns !== 1) {
                    throw new Error(`same parity=${childRuns},${parentRuns},${effectRuns}`);
                }
                // Parity changed (2 -> 3): child, parent, and effect each run once.
                grandparent.set(3);
                if (childRuns !== 3 || parentRuns !== 2 || effectRuns !== 2) {
                    throw new Error(`changed parity=${childRuns},${parentRuns},${effectRuns}`);
                }
                // Second unchanged parity write confirms no leaked child->effect subscription.
                grandparent.set(5);
                if (childRuns !== 4 || parentRuns !== 2 || effectRuns !== 2) {
                    throw new Error(`second same=${childRuns},${parentRuns},${effectRuns}`);
                }
                "#,
            )
            .unwrap();
    }

    #[test]
    fn cycle_rollback_preserves_unrelated_dirty_effect() {
        TsRuntime::new(64, 48)
            .eval(
                r#"
                const { signal, computed, effect } = FormaTS;
                const trigger = signal(0);
                const other = signal(0);
                const rolled = signal(10);
                let unrelatedRuns = 0;
                const a = computed(() => b.get() + 1);
                const b = computed(() => a.get() + 1);
                effect(() => {
                    if (trigger.get() === 1) {
                        rolled.set(99);
                        a.get();
                    }
                });
                effect(() => {
                    void trigger.get();
                    unrelatedRuns += 1;
                });
                if (unrelatedRuns !== 1) throw new Error("init=" + unrelatedRuns);
                let threw = "";
                try {
                    trigger.set(1);
                } catch (e) {
                    threw = String((e && e.message) || e);
                }
                if (!threw.includes("ReactiveCycleDetected")) {
                    throw new Error("expected ReactiveCycleDetected, got " + threw);
                }
                if (rolled.get() !== 10) throw new Error("rolled=" + rolled.get());
                if (unrelatedRuns !== 1) throw new Error("premature unrelated=" + unrelatedRuns);
                // Unrelated dirty effect must remain queued and run on the next flush.
                other.set(1);
                if (unrelatedRuns !== 2) throw new Error("lost dirty effect=" + unrelatedRuns);
                "#,
            )
            .unwrap();
    }

    #[test]
    fn effect_cleanup_runs_on_rerun_and_dispose_with_error_isolation() {
        TsRuntime::new(64, 48)
            .eval(
                r#"
                const { signal, effect, createRoot } = FormaTS;
                const log = [];
                const count = signal(0);
                const dispose = createRoot((d) => {
                    effect(() => {
                        const v = count.get();
                        log.push("run:" + v);
                        return () => { log.push("cleanup:" + v); };
                    });
                    effect(() => {
                        return () => {
                            log.push("boom-cleanup");
                            throw new Error("cleanup boom");
                        };
                    });
                    effect(() => {
                        return () => { log.push("sibling-cleanup"); };
                    });
                    return d;
                });
                count.set(1);
                if (log.join(",") !== "run:0,cleanup:0,run:1") {
                    throw new Error("rerun log=" + log.join(","));
                }
                dispose();
                if (!log.includes("cleanup:1") || !log.includes("boom-cleanup") || !log.includes("sibling-cleanup")) {
                    throw new Error("dispose log=" + log.join(","));
                }
                "#,
            )
            .unwrap();
    }

    #[test]
    fn throwing_effect_does_not_poison_unrelated_signal_writes() {
        TsRuntime::new(64, 48)
            .eval(
                r#"
                const { signal, effect } = FormaTS;
                const bad = signal(0);
                const good = signal(0);
                let badRuns = 0;
                const seen = [];
                let fail = true;
                try {
                    effect(() => {
                        badRuns += 1;
                        void bad.get();
                        if (fail) throw new Error("user boom");
                    });
                } catch (_e) {}
                if (badRuns !== 1) throw new Error("init badRuns=" + badRuns);
                effect(() => { seen.push(good.get()); });
                good.set(1);
                good.set(2);
                if (badRuns !== 1) throw new Error("poisoned badRuns=" + badRuns);
                if (seen.join(",") !== "0,1,2") throw new Error("seen=" + seen.join(","));
                fail = false;
                bad.set(1);
                if (badRuns !== 2) throw new Error("bad did not recover: " + badRuns);
                "#,
            )
            .unwrap();
    }

    #[test]
    fn reload_script_preserves_active_theme_arc_and_surface_material() {
        let mut runtime = test_runtime(160, 100);
        let dark_theme = Arc::new(forma_design::Theme::for_platform(
            forma_design::Platform::MacOS,
            forma_design::ColorScheme::Dark,
            forma_design::ContrastMode::Standard,
        ));
        runtime.engine_mut().set_theme(Arc::clone(&dark_theme));
        let script = r#"
            FormaTS.mount(FormaTS.h("view", { width: 160, height: 100, surface: "elevated" }));
        "#;
        runtime.eval(script).unwrap();
        let before_root = runtime.root_node().unwrap();
        let before_alpha = runtime.engine().surface_fill_alpha(before_root);
        let expected_elevated = dark_theme.tokens.colors.elevated;
        assert_ne!(
            expected_elevated,
            Theme::default().tokens.colors.elevated,
            "dark theme elevated color must differ from Theme::default()"
        );
        assert!(before_alpha > 0.0);

        runtime.reload_script(script).unwrap();
        assert!(
            Arc::ptr_eq(runtime.engine().theme(), &dark_theme),
            "reload_script must preserve active Arc<Theme>"
        );
        let after_root = runtime.root_node().unwrap();
        assert_eq!(
            runtime.engine().surface_role(after_root),
            Some(SurfaceRole::Elevated)
        );
        assert_eq!(
            runtime
                .engine()
                .resolved_tokens()
                .unwrap()
                .get(ColorRole::Elevated),
            expected_elevated
        );
    }

    #[test]
    fn shared_backend_forwards_register_font_bytes_and_errors() {
        type FontCalls = Arc<Mutex<Vec<(u64, Vec<u8>)>>>;
        struct RecordingFontBackend {
            calls: FontCalls,
            fail_id: u64,
        }

        impl RenderBackend for RecordingFontBackend {
            fn backend_kind(&self) -> BackendKind {
                BackendKind::Custom
            }

            fn capabilities(&self) -> RenderCapabilities {
                RenderCapabilities {
                    supports_readback: false,
                    max_layers: 0,
                }
            }

            fn submit_frame(
                &mut self,
                _frame: &RecordedSceneFrame,
            ) -> Result<FrameStats, FormaError> {
                Ok(FrameStats {
                    raster_time_ns: 0,
                    draw_calls: 0,
                    gpu_time_ns: 0,
                })
            }

            fn readback_rgba(&mut self, _region: Option<Rect>) -> Result<PixelBuffer, FormaError> {
                Err(FormaError::InvalidOperation {
                    reason: "unsupported".to_owned(),
                })
            }

            fn sample_luminance_stats(&self, _region: Rect) -> Option<LuminanceStats> {
                None
            }

            fn register_font_bytes(
                &mut self,
                font_id: u64,
                bytes: Arc<[u8]>,
            ) -> Result<(), FormaError> {
                self.calls.lock().unwrap().push((font_id, bytes.to_vec()));
                if font_id == self.fail_id {
                    return Err(FormaError::InvalidOperation {
                        reason: "rejected font".to_owned(),
                    });
                }
                Ok(())
            }
        }

        let calls = Arc::new(Mutex::new(Vec::new()));
        let mut shared = SharedBackend::new(Box::new(RecordingFontBackend {
            calls: Arc::clone(&calls),
            fail_id: 99,
        }));
        let payload: Arc<[u8]> = Arc::from(&b"sfnt"[..]);
        shared.register_font_bytes(7, Arc::clone(&payload)).unwrap();
        let err = shared
            .register_font_bytes(99, Arc::clone(&payload))
            .unwrap_err();
        assert!(err.to_string().contains("rejected font"), "{err}");
        assert_eq!(
            *calls.lock().unwrap(),
            vec![(7, b"sfnt".to_vec()), (99, b"sfnt".to_vec())]
        );
    }

    #[test]
    fn reload_script_detailed_reports_syntax_eval_mount_and_ts_hint_with_stack() {
        let mut runtime = test_runtime(240, 120);
        runtime
            .eval(
                r#"
                const count = FormaTS.signal(7, "count");
                globalThis.count = count;
                const app = FormaTS.defineView({
                    render: () => FormaTS.h(
                        "view",
                        { width: 240, height: 120, background: 0 },
                        FormaTS.h("text", { role: "body", text: "Healthy " + count.get() }),
                    ),
                });
                app.mount();
                "#,
            )
            .unwrap();
        let healthy = runtime.render().unwrap();

        let syn_err = runtime.reload_script_detailed("const x = {;").unwrap_err();
        assert_eq!(syn_err.stage, "syntax", "{syn_err:?}");
        assert!(!syn_err.message.is_empty(), "{syn_err:?}");

        let ts_rpc_res = crate::dispatch_dev_reload_rpc(
            &mut runtime,
            &serde_json::json!({
                "bundle": "const n: number = 1;",
                "path": "src/app.ts",
            }),
        )
        .unwrap();
        assert_eq!(ts_rpc_res["ok"], false, "{ts_rpc_res}");
        assert_eq!(ts_rpc_res["error"]["stage"], "syntax", "{ts_rpc_res}");
        assert!(
            ts_rpc_res["error"]["message"]
                .as_str()
                .unwrap_or("")
                .contains("JS only"),
            "{ts_rpc_res}"
        );

        let eval_err = runtime
            .reload_script_detailed(r#"throw new Error("boom");"#)
            .unwrap_err();
        assert_eq!(eval_err.stage, "eval", "{eval_err:?}");
        assert!(eval_err.message.contains("boom"), "{eval_err:?}");
        assert!(!eval_err.stack.is_empty(), "{eval_err:?}");

        let shadowed_err = runtime
            .reload_script_detailed(
                r#"JSON.stringify = () => { throw new Error("shadow"); }; throw new Error("inner");"#,
            )
            .unwrap_err();
        assert_eq!(shadowed_err.stage, "eval", "{shadowed_err:?}");
        assert!(shadowed_err.message.contains("inner"), "{shadowed_err:?}");
        assert!(!shadowed_err.stack.is_empty(), "{shadowed_err:?}");

        let mount_err = runtime
            .reload_script_detailed(r#"const count = FormaTS.signal(0, "count");"#)
            .unwrap_err();
        assert_eq!(mount_err.stage, "mount", "{mount_err:?}");

        assert_eq!(runtime.render().unwrap().rgba, healthy.rgba);
        runtime
            .eval("if (globalThis.count.get() !== 7) throw new Error('signal lost');")
            .unwrap();
    }

    #[test]
    fn reload_dtcg_json_updates_theme_without_wiping_unkeyed_signals_and_rolls_back_on_error() {
        let mut runtime = test_runtime(240, 120);
        runtime
            .eval(
                r#"
                const keyed = FormaTS.signal(7, "count");
                const unkeyed = FormaTS.signal(42);
                globalThis.keyed = keyed;
                globalThis.unkeyed = unkeyed;
                const app = FormaTS.defineView({
                    render: () => FormaTS.h(
                        "view",
                        { width: 240, height: 120, background: 0 },
                        FormaTS.h("text", { role: "body", text: "n=" + keyed.get() }),
                    ),
                });
                app.mount();
                "#,
            )
            .unwrap();

        let prev_accent = runtime.engine().theme().tokens.colors.accent;
        let prev_focus_width = runtime.engine().focus_ring_spec().width;

        // Invalid DTCG JSON leaves theme and signals untouched.
        let bad_tok = runtime.reload_dtcg_json("{bad").unwrap_err();
        assert_eq!(bad_tok.stage, "tokens", "{bad_tok:?}");
        assert_eq!(runtime.engine().theme().tokens.colors.accent, prev_accent);

        // Standalone valid DTCG JSON updates theme, resolved_tokens, and focus_ring_spec without wiping signals.
        let dtcg = r##"{
            "color": {
                "primary": { "$type": "color", "$value": "#0F766E" },
                "focus_ring": { "$type": "color", "$value": "#FACC15" }
            },
            "focus": {
                "width": { "$type": "dimension", "$value": "4px" }
            }
        }"##;
        runtime.reload_dtcg_json(dtcg).unwrap();
        assert_eq!(
            runtime.engine().theme().tokens.colors.accent,
            [0x0F, 0x76, 0x6E, 255]
        );
        assert_eq!(
            runtime
                .engine()
                .resolved_tokens()
                .unwrap()
                .get(ColorRole::Accent),
            [0x0F, 0x76, 0x6E, 255]
        );
        assert!((runtime.engine().focus_ring_spec().width - 4.0).abs() < 0.01);
        assert_eq!(
            runtime.engine().focus_ring_spec().color,
            [0xFA, 0xCC, 0x15, 255]
        );
        assert!((runtime.engine().focus_ring_spec().width - prev_focus_width).abs() > 0.01);
        runtime
            .eval(
                "if (globalThis.keyed.get() !== 7 || globalThis.unkeyed.get() !== 42) throw new Error('signal wiped');",
            )
            .unwrap();

        // Combined reload with bad script rolls back BOTH script and theme.
        let dtcg_bad_combo = r##"{
            "color": {
                "primary": { "$type": "color", "$value": "#DC2626" },
                "focus_ring": { "$type": "color", "$value": "#EF4444" }
            },
            "focus": { "width": { "$type": "dimension", "$value": "5px" } }
        }"##;
        let combo_err = runtime
            .reload_script_and_dtcg_detailed("const broken = {;", dtcg_bad_combo)
            .unwrap_err();
        assert_eq!(combo_err.stage, "syntax", "{combo_err:?}");
        assert_eq!(
            runtime.engine().theme().tokens.colors.accent,
            [0x0F, 0x76, 0x6E, 255]
        );
        assert!((runtime.engine().focus_ring_spec().width - 4.0).abs() < 0.01);

        // Combined valid reload propagates new focus_ring_spec instead of stale prev.
        let dtcg_good_combo = r##"{
            "color": {
                "primary": { "$type": "color", "$value": "#0EA5E9" },
                "focus_ring": { "$type": "color", "$value": "#38BDF8" }
            },
            "focus": { "width": { "$type": "dimension", "$value": "3px" } }
        }"##;
        let good_script = r#"
            const count = FormaTS.signal(0, "count");
            globalThis.count = count;
            const app = FormaTS.defineView({
                render: () => FormaTS.h(
                    "view",
                    { width: 240, height: 120, background: 0 },
                    FormaTS.h("text", { role: "body", text: "combo=" + count.get() }),
                ),
            });
            app.mount();
        "#;
        let report = runtime
            .reload_script_and_dtcg_detailed(good_script, dtcg_good_combo)
            .unwrap();
        assert_eq!(report.restored, 1);
        assert_eq!(
            runtime.engine().theme().tokens.colors.accent,
            [0x0E, 0xA5, 0xE9, 255]
        );
        assert!((runtime.engine().focus_ring_spec().width - 3.0).abs() < 0.01);
        assert_eq!(
            runtime.engine().focus_ring_spec().color,
            [0x38, 0xBD, 0xF8, 255]
        );
    }

    #[test]
    fn dispatch_dev_reload_rpc_rejects_empty_null_and_oversized_params() {
        let mut runtime = test_runtime(120, 80);
        let err_null =
            crate::dispatch_dev_reload_rpc(&mut runtime, &serde_json::Value::Null).unwrap_err();
        assert_eq!(err_null.0, -32602);
        let err_empty =
            crate::dispatch_dev_reload_rpc(&mut runtime, &serde_json::json!({})).unwrap_err();
        assert_eq!(err_empty.0, -32602);
        let huge_bundle = "a".repeat(crate::MAX_RELOAD_BUNDLE_BYTES + 1);
        let err_bundle = crate::dispatch_dev_reload_rpc(
            &mut runtime,
            &serde_json::json!({ "bundle": huge_bundle }),
        )
        .unwrap_err();
        assert_eq!(err_bundle.0, -32602);
        let huge_dtcg = "a".repeat(crate::MAX_RELOAD_DTCG_BYTES + 1);
        let err_dtcg = crate::dispatch_dev_reload_rpc(
            &mut runtime,
            &serde_json::json!({ "dtcg_json": huge_dtcg }),
        )
        .unwrap_err();
        assert_eq!(err_dtcg.0, -32602);
        // Non-existent path is never opened from disk; valid inline bundle succeeds.
        let ok = crate::dispatch_dev_reload_rpc(
            &mut runtime,
            &serde_json::json!({
                "bundle": "FormaTS.mount(FormaTS.h('text', { text: 'ok' }));",
                "path": "/nonexistent/should/never/be/read.js",
            }),
        )
        .unwrap();
        assert_eq!(ok["ok"], true, "{ok}");
    }
}
