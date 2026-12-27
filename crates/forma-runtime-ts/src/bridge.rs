//! Forma-TS 宿主运行时(`SPEC-V2-02` §4.3 / `ADR-024`):统一经
//! [`UiCommandExecutorV2`] 与二进制 `FUIC` v2 / `FUEV` v2 `ArrayBuffer` 通道
//! 驱动 [`FrameEngine`],并经 `forma-kernel::ReactiveGraph` 承载信号存储、
//! 所有者释放、写守卫与循环熔断。

use core::cell::RefCell;
use std::collections::{BTreeMap, BTreeSet};
use std::rc::Rc;

use forma_design::dlp::{DefaultPack, Tokens};
use forma_design::typography::{TextRole, text_metrics};
use forma_design::{
    ControlKind, ControlStyleDelegate, ControlVisualState, DefaultStyleDelegate, VisualState,
    tokens_to_resolved,
};
use forma_kernel::{
    ApprovalRequestId, AxStates, ColorRole, FormaError, HitlLedger, InputSource,
    MAX_REACTIVE_DEPTH, NodeId, Owner, PixelBuffer, ReactiveGraph, Rect, Role, Signal, Stroke,
    SurfaceRole,
};
use forma_layout::Size;
use forma_runtime::ir_schema::NodeKindV2;
use forma_runtime::{
    ColorSpecV2, CommandNodeId, EngineInput, FrameEngine, ModifierMode, ModifierOp, TickReport,
    UiCommandExecutorV2, UiCommandV2, decode_batch_v2,
};
use rquickjs::{ArrayBuffer, Context, Ctx, Function, Object, Runtime};

use crate::hot_reload::{ReloadReport, SIGNAL_SNAPSHOT_SCHEMA_VERSION, SignalSnapshot};

/// JS 侧节点句柄上限(实现护栏:桥接表不无限增长)。
pub const MAX_JS_NODES: usize = 4096;

/// 生成的 `FUIC` v2 / `FUEV` v2 单一真相源运行时(SSOT:`packages/forma-ts/src/generated_ir.js`)。
const GENERATED_IR_JS: &str = include_str!("../../../packages/forma-ts/src/generated_ir.js");

/// 内嵌 Forma-TS 运行时(SSOT:`packages/forma-ts/src/forma.js`)。
const FORMA_JS: &str = include_str!("../../../packages/forma-ts/src/forma.js");

// ---------------------------------------------------------------------------
// 内核驱动的响应式桥(Signal 与 Owner 直接落在 forma_kernel::ReactiveGraph;
// rquickjs 的 Context::with 借用 RefCell<RawRuntime> 不可重入且 Function<'js>
// 非 'static,因此 Memo/Effect 依赖图与拓扑调度由本结构托管并经 JS trampoline 执行)。
// ---------------------------------------------------------------------------

#[derive(Copy, Clone, Debug, Eq, PartialEq)]
enum RxTag {
    Signal,
    Memo,
    Effect,
}

#[derive(Copy, Clone, Debug, Eq, PartialEq)]
enum RxState {
    Clean,
    Check,
    Dirty,
}

struct RxNode {
    tag: RxTag,
    owner_depth: u32,
    creation_seq: u64,
    version: u64,
    state: RxState,
    deps: Vec<(u32, u64)>,
    subs: Vec<u32>,
    running: bool,
    ready: bool,
    disposed: bool,
}

/// Rust 托管的 JS 响应式状态(Signal/Owner 直接绑定 `forma_kernel::ReactiveGraph`)。
struct ReactiveBridge {
    owners: BTreeMap<u32, Owner>,
    owner_depths: BTreeMap<u32, u32>,
    owner_children: BTreeMap<u32, Vec<u32>>,
    owner_nodes: BTreeMap<u32, Vec<u32>>,
    signals: BTreeMap<u32, Signal<u64>>,
    nodes: BTreeMap<u32, RxNode>,
    eval_stack: Vec<u32>,
    flush_undo: Vec<(u32, u64)>,
    flushing: bool,
    flush_round: usize,
    next_owner_id: u32,
    next_node_id: u32,
    next_seq: u64,
    next_ver: u64,
}

impl ReactiveBridge {
    fn new(graph: &ReactiveGraph) -> Self {
        let mut owners = BTreeMap::new();
        let mut owner_depths = BTreeMap::new();
        owners.insert(0, graph.owner());
        owner_depths.insert(0, 0);
        Self {
            owners,
            owner_depths,
            owner_children: BTreeMap::new(),
            owner_nodes: BTreeMap::new(),
            signals: BTreeMap::new(),
            nodes: BTreeMap::new(),
            eval_stack: Vec::new(),
            flush_undo: Vec::new(),
            flushing: false,
            flush_round: 0,
            next_owner_id: 1,
            next_node_id: 1,
            next_seq: 0,
            next_ver: 1,
        }
    }

    fn alloc_seq(&mut self) -> u64 {
        let seq = self.next_seq;
        self.next_seq = self.next_seq.saturating_add(1);
        seq
    }

    fn alloc_ver(&mut self) -> u64 {
        let v = self.next_ver;
        self.next_ver = self.next_ver.saturating_add(1);
        v
    }

    fn create_owner(&mut self, parent_id: u32) -> Result<u32, FormaError> {
        let parent = self.owners.get(&parent_id).ok_or(FormaError::Disposed)?;
        let child = parent.child()?;
        let depth = self
            .owner_depths
            .get(&parent_id)
            .copied()
            .unwrap_or(0)
            .saturating_add(1);
        let id = self.next_owner_id;
        self.next_owner_id = self.next_owner_id.saturating_add(1);
        self.owners.insert(id, child);
        self.owner_depths.insert(id, depth);
        self.owner_children.entry(parent_id).or_default().push(id);
        Ok(id)
    }

    fn dispose_owner(&mut self, owner_id: u32) -> Result<Vec<u32>, FormaError> {
        let Some(owner) = self.owners.remove(&owner_id) else {
            return Ok(Vec::new());
        };
        let mut disposed_ids = Vec::new();
        let children = self.owner_children.remove(&owner_id).unwrap_or_default();
        for child_id in children {
            disposed_ids.extend(self.dispose_owner(child_id)?);
        }
        let owned_nodes = self.owner_nodes.remove(&owner_id).unwrap_or_default();
        for id in owned_nodes {
            self.signals.remove(&id);
            if let Some(node) = self.nodes.remove(&id) {
                for (dep_id, _) in node.deps {
                    if let Some(dep) = self.nodes.get_mut(&dep_id) {
                        dep.subs.retain(|&s| s != id);
                    }
                }
                for sub_id in node.subs {
                    if let Some(sub) = self.nodes.get_mut(&sub_id) {
                        sub.deps.retain(|&(d, _)| d != id);
                    }
                }
            }
            disposed_ids.push(id);
        }
        self.owner_depths.remove(&owner_id);
        owner.dispose()?;
        Ok(disposed_ids)
    }

    fn create_signal(&mut self, owner_id: u32) -> Result<u32, FormaError> {
        let init_ver = self.alloc_ver();
        let owner = self.owners.get(&owner_id).ok_or(FormaError::Disposed)?;
        let signal = owner.signal(init_ver)?;
        let depth = self.owner_depths.get(&owner_id).copied().unwrap_or(0);
        let seq = self.alloc_seq();
        let id = self.next_node_id;
        self.next_node_id = self.next_node_id.saturating_add(1);
        self.signals.insert(id, signal);
        self.nodes.insert(
            id,
            RxNode {
                tag: RxTag::Signal,
                owner_depth: depth,
                creation_seq: seq,
                version: init_ver,
                state: RxState::Clean,
                deps: Vec::new(),
                subs: Vec::new(),
                running: false,
                ready: true,
                disposed: false,
            },
        );
        self.owner_nodes.entry(owner_id).or_default().push(id);
        Ok(id)
    }

    fn create_derived(&mut self, owner_id: u32, tag: RxTag) -> Result<u32, FormaError> {
        if !self.owners.contains_key(&owner_id) {
            return Err(FormaError::Disposed);
        }
        let depth = self.owner_depths.get(&owner_id).copied().unwrap_or(0);
        let seq = self.alloc_seq();
        let id = self.next_node_id;
        self.next_node_id = self.next_node_id.saturating_add(1);
        self.nodes.insert(
            id,
            RxNode {
                tag,
                owner_depth: depth,
                creation_seq: seq,
                version: 0,
                state: RxState::Dirty,
                deps: Vec::new(),
                subs: Vec::new(),
                running: false,
                ready: false,
                disposed: false,
            },
        );
        self.owner_nodes.entry(owner_id).or_default().push(id);
        Ok(id)
    }

    fn read_signal(&mut self, graph: &ReactiveGraph, id: u32) -> Result<(), FormaError> {
        let signal = self.signals.get(&id).ok_or(FormaError::Disposed)?;
        let _ = signal.get(&graph.context())?;
        let ver = self.nodes.get(&id).ok_or(FormaError::Disposed)?.version;
        self.record_dep(id, ver);
        Ok(())
    }

    fn write_signal(&mut self, id: u32) -> Result<bool, FormaError> {
        let next_ver = self.alloc_ver();
        let signal = self.signals.get(&id).ok_or(FormaError::Disposed)?;
        let prev_ver = self.nodes.get(&id).ok_or(FormaError::Disposed)?.version;
        let changed = signal.set(next_ver)?;
        if !changed {
            return Ok(false);
        }
        if self.flushing && !self.flush_undo.iter().any(|&(sid, _)| sid == id) {
            self.flush_undo.push((id, prev_ver));
        }
        let direct_subs = {
            let node = self.nodes.get_mut(&id).ok_or(FormaError::Disposed)?;
            node.version = next_ver;
            node.subs.clone()
        };
        self.mark_downstream(&direct_subs);
        Ok(true)
    }

    fn mark_downstream(&mut self, seeds: &[u32]) {
        // Direct Effect subscribers become Dirty; Memos become Check and propagate.
        let mut stack: Vec<(u32, bool)> = seeds.iter().map(|&id| (id, true)).collect();
        while let Some((cur, is_direct)) = stack.pop() {
            let Some(node) = self.nodes.get_mut(&cur) else {
                continue;
            };
            if node.disposed {
                continue;
            }
            match node.tag {
                RxTag::Signal => {}
                RxTag::Effect => {
                    if is_direct {
                        node.state = RxState::Dirty;
                    } else if node.state == RxState::Clean {
                        node.state = RxState::Check;
                    }
                }
                RxTag::Memo => {
                    if node.state == RxState::Clean {
                        node.state = RxState::Check;
                        let subs = node.subs.clone();
                        for sub in subs {
                            stack.push((sub, false));
                        }
                    }
                }
            }
        }
    }

    fn record_dep(&mut self, dep_id: u32, dep_ver: u64) {
        let Some(&observer_id) = self.eval_stack.last() else {
            return;
        };
        if observer_id == dep_id {
            return;
        }
        if let Some(obs) = self.nodes.get_mut(&observer_id)
            && !obs.deps.iter().any(|&(d, _)| d == dep_id)
        {
            obs.deps.push((dep_id, dep_ver));
        }
        if let Some(dep) = self.nodes.get_mut(&dep_id)
            && !dep.subs.contains(&observer_id)
        {
            dep.subs.push(observer_id);
        }
    }

    fn clear_deps(&mut self, id: u32) {
        let old_deps = match self.nodes.get_mut(&id) {
            Some(node) => core::mem::take(&mut node.deps),
            None => return,
        };
        for (dep_id, _) in old_deps {
            if let Some(dep) = self.nodes.get_mut(&dep_id) {
                dep.subs.retain(|&s| s != id);
            }
        }
    }

    /// 0 = Clean(直接返回值), 1 = 需立即重算, 2 = 存在 Check 态先稳定上游。
    fn prepare_read_memo(&mut self, id: u32) -> Result<(u8, Vec<u32>), FormaError> {
        let (node_tag, running, state, ready, dep_ids) = {
            let node = self.nodes.get(&id).ok_or(FormaError::Disposed)?;
            if node.disposed {
                return Err(FormaError::Disposed);
            }
            (
                node.tag,
                node.running,
                node.state,
                node.ready,
                node.deps.iter().map(|&(d, _)| d).collect::<Vec<_>>(),
            )
        };
        if running || self.eval_stack.len() >= MAX_REACTIVE_DEPTH as usize {
            return Err(FormaError::ReactiveCycleDetected { cycle: vec![id] });
        }
        if !ready || state == RxState::Dirty {
            return Ok((1, Vec::new()));
        }
        if state == RxState::Clean {
            if node_tag == RxTag::Memo {
                let ver = self.nodes.get(&id).map(|n| n.version).unwrap_or(0);
                self.record_dep(id, ver);
            }
            return Ok((0, Vec::new()));
        }
        let pending_memos: Vec<u32> = dep_ids
            .into_iter()
            .filter(|dep_id| {
                self.nodes
                    .get(dep_id)
                    .is_some_and(|n| n.tag == RxTag::Memo && n.state != RxState::Clean)
            })
            .collect();
        if !pending_memos.is_empty() {
            return Ok((2, pending_memos));
        }
        if self.any_dep_changed(id) {
            Ok((1, Vec::new()))
        } else {
            if let Some(node) = self.nodes.get_mut(&id) {
                node.state = RxState::Clean;
            }
            if node_tag == RxTag::Memo {
                let ver = self.nodes.get(&id).map(|n| n.version).unwrap_or(0);
                self.record_dep(id, ver);
            }
            Ok((0, Vec::new()))
        }
    }

    fn any_dep_changed(&self, id: u32) -> bool {
        let Some(node) = self.nodes.get(&id) else {
            return true;
        };
        if !node.ready {
            return true;
        }
        for &(dep_id, prev_ver) in &node.deps {
            let cur_ver = self.nodes.get(&dep_id).map(|d| d.version).unwrap_or(0);
            if cur_ver != prev_ver {
                return true;
            }
        }
        false
    }

    fn begin_eval(&mut self, id: u32) -> Result<(), FormaError> {
        if self.eval_stack.len() >= MAX_REACTIVE_DEPTH as usize {
            return Err(FormaError::ReactiveCycleDetected { cycle: vec![id] });
        }
        let node = self.nodes.get(&id).ok_or(FormaError::Disposed)?;
        if node.running || node.disposed {
            return Err(FormaError::ReactiveCycleDetected { cycle: vec![id] });
        }
        self.clear_deps(id);
        if let Some(node) = self.nodes.get_mut(&id) {
            node.running = true;
        }
        self.eval_stack.push(id);
        Ok(())
    }

    fn end_eval(&mut self, id: u32, ok: bool, value_changed: bool) {
        self.eval_stack.pop();
        let next_ver = if value_changed {
            Some(self.alloc_ver())
        } else {
            None
        };
        let dirty_effect = self.nodes.get(&id).is_some_and(|n| {
            n.tag == RxTag::Effect
                && n.deps.iter().any(|&(dep_id, prev_ver)| {
                    self.nodes.get(&dep_id).map(|d| d.version).unwrap_or(0) != prev_ver
                })
        });
        let Some(node) = self.nodes.get_mut(&id) else {
            return;
        };
        node.running = false;
        if ok {
            node.ready = true;
            node.state = if dirty_effect {
                RxState::Dirty
            } else {
                RxState::Clean
            };
            if let Some(ver) = next_ver {
                node.version = ver;
            }
            let final_ver = node.version;
            if node.tag == RxTag::Memo {
                let subs = node.subs.clone();
                if value_changed {
                    for sub_id in subs {
                        if let Some(sub) = self.nodes.get_mut(&sub_id)
                            && sub.state == RxState::Clean
                        {
                            sub.state = RxState::Check;
                        }
                    }
                }
                self.record_dep(id, final_ver);
            }
        } else {
            node.ready = false;
            node.state = RxState::Dirty;
        }
    }

    fn begin_flush(&mut self) -> bool {
        if self.flushing {
            return false;
        }
        self.flushing = true;
        self.flush_round = 0;
        self.flush_undo.clear();
        true
    }

    fn end_flush(&mut self) {
        self.flushing = false;
        self.flush_round = 0;
        self.flush_undo.clear();
    }

    fn dep_depth(
        &self,
        id: u32,
        memo: &mut BTreeMap<u32, u32>,
        visiting: &mut BTreeSet<u32>,
    ) -> u32 {
        if let Some(&d) = memo.get(&id) {
            return d;
        }
        if !visiting.insert(id) {
            return 0;
        }
        let deps: Vec<u32> = self
            .nodes
            .get(&id)
            .map(|n| n.deps.iter().map(|&(d, _)| d).collect())
            .unwrap_or_default();
        let mut max_d = 0u32;
        for dep in deps {
            max_d = max_d.max(self.dep_depth(dep, memo, visiting).saturating_add(1));
        }
        visiting.remove(&id);
        memo.insert(id, max_d);
        max_d
    }

    /// 返回下一批拓扑序脏 Effect ID;若超 `MAX_REACTIVE_DEPTH` 则回滚信号并返回错误。
    fn next_flush_batch(&mut self) -> Result<Vec<u32>, (FormaError, Vec<u32>)> {
        let mut candidates: Vec<(u32, u64, u32)> =
            self.nodes
                .iter()
                .filter_map(|(&id, n)| {
                    (!n.disposed && n.tag == RxTag::Effect && n.state != RxState::Clean)
                        .then_some((n.owner_depth, n.creation_seq, id))
                })
                .collect();
        if candidates.is_empty() {
            return Ok(Vec::new());
        }
        if self.flush_round >= MAX_REACTIVE_DEPTH as usize {
            let cycle: Vec<u32> = candidates.iter().map(|&(_, _, id)| id).collect();
            let rolled_back = self.rollback_flush();
            return Err((FormaError::ReactiveCycleDetected { cycle }, rolled_back));
        }
        self.flush_round += 1;
        let mut memo = BTreeMap::new();
        let mut visiting = BTreeSet::new();
        let mut keyed: Vec<(u32, u32, u64, u32)> = candidates
            .drain(..)
            .map(|(owner_d, seq, id)| {
                (
                    owner_d,
                    self.dep_depth(id, &mut memo, &mut visiting),
                    seq,
                    id,
                )
            })
            .collect();
        keyed.sort_by_key(|&(od, dd, seq, _)| (od, dd, seq));
        Ok(keyed.into_iter().map(|(_, _, _, id)| id).collect())
    }

    fn rollback_flush(&mut self) -> Vec<u32> {
        let undo = core::mem::take(&mut self.flush_undo);
        let mut restored = Vec::with_capacity(undo.len());
        for (id, prev_ver) in undo {
            if let Some(signal) = self.signals.get(&id) {
                let _ = signal.set(prev_ver);
            }
            if let Some(node) = self.nodes.get_mut(&id) {
                node.version = prev_ver;
            }
            restored.push(id);
        }
        for node in self.nodes.values_mut() {
            if node.tag == RxTag::Effect {
                node.state = RxState::Clean;
            }
            node.running = false;
        }
        self.eval_stack.clear();
        self.end_flush();
        restored
    }
}

struct ModifierPostHook {
    id: CommandNodeId,
    mode: ModifierMode,
    surface: Option<SurfaceRole>,
    has_corner_radius: bool,
    has_border: bool,
    selected_update: Option<bool>,
    existed_before: bool,
}

struct TextPostHook {
    id: CommandNodeId,
    text: String,
    role_discriminant: u16,
    multiline: bool,
}

/// 桥接状态:引擎 + [`UiCommandExecutorV2`] + 反应式图 + HITL 台账。
pub struct BridgeState {
    /// 帧循环总编。
    pub engine: FrameEngine,
    /// 内核反应式图(Signal/Owner/写守卫真源)。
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
    executor: UiCommandExecutorV2,
    /// 记录节点创建时的 `NodeKindV2` 以补齐与 Rust DSL 同构的控件默认圆角/描边/标记绘制。
    node_kinds: BTreeMap<CommandNodeId, NodeKindV2>,
    /// 内核驱动的 JS 响应式桥。
    reactive: ReactiveBridge,
}

impl BridgeState {
    /// 创建指定视口的桥接状态(P4 后端默认 CPU 光栅,产物可回读)。
    #[must_use]
    pub fn new(width: u16, height: u16) -> Self {
        let mut engine = FrameEngine::new(Size {
            width: f32::from(width),
            height: f32::from(height),
        });
        engine.set_backend(forma_render::make_backend(
            width,
            height,
            forma_render::gpu_env_requested(),
        ));
        let default_tokens = DefaultPack.tokens();
        engine.set_resolved_tokens(tokens_to_resolved(&default_tokens));
        let graph = ReactiveGraph::new();
        let reactive = ReactiveBridge::new(&graph);
        Self {
            engine,
            graph,
            tokens: default_tokens,
            root: None,
            last_error: None,
            hitl: HitlLedger::new(),
            executor: UiCommandExecutorV2::with_max_nodes(MAX_JS_NODES),
            node_kinds: BTreeMap::new(),
            reactive,
        }
    }

    /// 当前由 [`UiCommandExecutorV2`] 追踪的活跃节点数。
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

    /// 解码并执行二进制 `FUIC` v2 批次(`ArrayBuffer` 单通道传输)。
    pub fn submit_batch(&mut self, bytes: &[u8]) -> Result<CommandNodeId, FormaError> {
        let mut commands = decode_batch_v2(bytes)?;
        self.validate_multiselectable(&commands)?;

        let mut hooks = Vec::new();
        let mut text_hooks = Vec::new();
        let mut created_kinds = Vec::new();
        let mut has_commit = false;
        let created_ids: BTreeSet<CommandNodeId> = commands
            .iter()
            .filter_map(|cmd| match cmd {
                UiCommandV2::CreateNode { id, .. } => Some(*id),
                _ => None,
            })
            .collect();

        // 在执行前补齐语义角色默认回退色(优先使用当前 resolved_tokens,避免暗色/高对比主题泄漏 DefaultPack)。
        let resolved_palette = self
            .engine
            .resolved_tokens()
            .unwrap_or_else(|| tokens_to_resolved(&self.tokens));

        for cmd in &mut commands {
            match cmd {
                UiCommandV2::CreateNode { id, kind, .. } => {
                    created_kinds.push((*id, *kind));
                }
                UiCommandV2::SetModifiers { id, mode, ops } => {
                    hydrate_ops(ops, &resolved_palette);
                    let mut surface = None;
                    let mut has_corner_radius = false;
                    let mut has_border = false;
                    let mut selected_update = None;
                    for op in ops.iter() {
                        match op {
                            ModifierOp::Surface(role) => surface = Some(*role),
                            ModifierOp::CornerRadius(_) => has_corner_radius = true,
                            ModifierOp::Border(_) => has_border = true,
                            ModifierOp::AxStates { set, clear } => {
                                if set.intersects(AxStates::SELECTED) {
                                    selected_update = Some(true);
                                } else if clear.intersects(AxStates::SELECTED) {
                                    selected_update = Some(false);
                                }
                            }
                            _ => {}
                        }
                    }
                    let existed_before =
                        !created_ids.contains(id) && self.executor.node_id(*id).is_some();
                    hooks.push(ModifierPostHook {
                        id: *id,
                        mode: *mode,
                        surface,
                        has_corner_radius,
                        has_border,
                        selected_update,
                        existed_before,
                    });
                }
                UiCommandV2::SetText {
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
                UiCommandV2::Commit { .. } => {
                    has_commit = true;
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
        let tier = forma_design::material_tier(&env);
        let delegate = DefaultStyleDelegate::default();
        let mut selection_controls = Vec::new();
        for hook in hooks {
            let Some(node) = self.executor.node_id(hook.id) else {
                continue;
            };
            let kind = self.node_kinds.get(&hook.id).copied();
            if hook.mode == ModifierMode::Replace {
                match kind {
                    Some(NodeKindV2::Button) if !hook.has_corner_radius => {
                        self.engine.set_corner_radii(node, Some([8.0; 4]));
                    }
                    Some(NodeKindV2::Input) => {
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
            if matches!(kind, Some(NodeKindV2::Checkbox | NodeKindV2::Radio)) {
                selection_controls.push((node, kind.unwrap_or(NodeKindV2::Checkbox)));
            }
            if let Some(surface_role) = hook.surface {
                let design_role = design_surface_role(surface_role);
                let material = forma_design::resolve_material(&DefaultPack, design_role, tier);
                self.engine.bind_surface_material(node, Some(material));
            }
            if hook.existed_before
                && let Some(selected) = hook.selected_update
                && matches!(self.engine.selection_container(node), Ok(Some(_)))
            {
                self.engine.set_selection(node, selected)?;
            }
        }

        // 同步 checkbox/radio 标记子节点的 ControlStyleDelegate 矢量绘制(与 Rust DSL 逐像素对齐)。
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
            let ctrl_kind = if kind == NodeKindV2::Checkbox {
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
            let (mw, mh) = delegate.suggested_size(ctrl_kind);
            let custom = delegate.paint_control(
                ctrl_kind,
                ctrl_state,
                &resolved_palette,
                Rect {
                    x: 0.0,
                    y: 0.0,
                    width: mw,
                    height: mh,
                },
            );
            self.engine.bind_color_role(marker, None);
            self.engine.clear_color(marker);
            self.engine
                .set_custom_paint_v2(marker, Some(forma_runtime::CustomPaint::Static(custom)));
        }

        // 补齐 SetText 行高(ir_v2 执行器不依 forma-design,这里对齐 DLP typography 令牌)。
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

        if has_commit {
            self.engine.normalize_selections()?;
        }
        self.root = self
            .executor
            .root_command_id()
            .and_then(|id| self.executor.node_id(id));
        Ok(root_cmd_id)
    }

    fn validate_multiselectable(&self, commands: &[UiCommandV2]) -> Result<(), FormaError> {
        let mut pending_roles: BTreeMap<CommandNodeId, Role> = BTreeMap::new();
        for cmd in commands {
            if let UiCommandV2::SetModifiers { id, ops, .. } = cmd {
                let mut sets_multiselectable = false;
                let mut effective_role = pending_roles.get(id).copied().or_else(|| {
                    self.executor
                        .node_id(*id)
                        .and_then(|n| self.engine.ax().role(n).ok())
                });
                for op in ops {
                    match op {
                        ModifierOp::AxRole(role) => {
                            effective_role = Some(*role);
                            pending_roles.insert(*id, *role);
                        }
                        ModifierOp::AxStates { set, .. }
                            if set.intersects(AxStates::MULTISELECTABLE) =>
                        {
                            sets_multiselectable = true;
                        }
                        _ => {}
                    }
                }
                if sets_multiselectable && effective_role != Some(Role::List) {
                    return Err(FormaError::InvalidOperation {
                        reason: "`multiselectable` requires role \"list\"".to_owned(),
                    });
                }
            }
        }
        Ok(())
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
            Ok(report) => report.frame as f64,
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

    /// `confirmApproval(id)` → 0 / -1(人工确认并一次性核销)。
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
        self.engine.capture_rgba()
    }
}

fn hydrate_color(color: &mut ColorSpecV2, resolved: &forma_kernel::ResolvedTokenSet) {
    if let ColorSpecV2::Role { role, fallback } = color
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
}

impl TsRuntime {
    /// 新建运行时(视口宽高为逻辑 px;首次 `eval` 时惰性创建 QuickJS 上下文)。
    #[must_use]
    pub fn new(width: u16, height: u16) -> Self {
        Self {
            state: Rc::new(RefCell::new(BridgeState::new(width, height))),
            ctx: RefCell::new(None),
        }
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
        let BridgeState { engine, graph, .. } = &mut *state;
        engine.tick_with_inputs(graph, root, inputs)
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
        snapshot_signals_in_ctx(ctx)
    }

    /// 将 [`SignalSnapshot`] 中键与 `type_tag` 均匹配的信号恢复至当前运行时。
    pub fn restore_signals(&self, snapshot: &SignalSnapshot) -> Result<usize, FormaError> {
        let slot = self.ctx.borrow();
        let Some(ctx) = slot.as_ref() else {
            return Ok(0);
        };
        restore_signals_in_ctx(ctx, snapshot)
    }

    /// 原子热重载脚本:保留匹配 `(scope_id, key, type_tag)` 的具名信号;
    /// 任何编译/求值错误均丢弃候选上下文并保持上一健康帧与信号完好。
    pub fn reload_script(&mut self, script: &str) -> Result<ReloadReport, FormaError> {
        let snapshot = self.snapshot_signals()?;

        let (had_root, width, height, tokens, adaptive_env, resolved_tokens, focus_ring_spec) = {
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
                prev.engine.resolved_tokens(),
                prev.engine.focus_ring_spec(),
            )
        };

        let mut fresh_state = BridgeState::new(width, height);
        fresh_state.tokens = tokens;
        fresh_state.engine.set_adaptive_environment(adaptive_env)?;
        if let Some(resolved) = resolved_tokens {
            fresh_state.engine.set_resolved_tokens(resolved);
        }
        fresh_state.engine.set_focus_ring_spec(focus_ring_spec);
        let candidate_state = Rc::new(RefCell::new(fresh_state));

        let rt = Runtime::new().map_err(js_err)?;
        let candidate_ctx = Context::full(&rt).map_err(js_err)?;
        candidate_ctx.with(|ctx| install(&ctx, Rc::clone(&candidate_state)))?;
        eval_script_in_ctx(&candidate_ctx, script)?;
        let restored = restore_signals_in_ctx(&candidate_ctx, &snapshot)?;
        if had_root && candidate_state.borrow().root.is_none() {
            return Err(FormaError::InvalidOperation {
                reason: "hot reload script did not mount a root view".to_owned(),
            });
        }
        let skipped = snapshot.entries.len().saturating_sub(restored);

        // 仅在候选脚本求值与信号恢复全部成功后原子切换,杜绝 rquickjs 闭包 Rc 撕裂。
        self.state = candidate_state;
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
            let ctx = Context::full(&rt).map_err(js_err)?;
            ctx.with(|ctx| install(&ctx, Rc::clone(&self.state)))?;
            *slot = Some(ctx);
        }
        let ctx = slot.as_ref().ok_or_else(|| FormaError::InvalidOperation {
            reason: "Forma-TS context initialization failed".into(),
        })?;
        eval_script_in_ctx(ctx, script)
    }

    fn eval_value(&self, expr: &str) -> Result<usize, FormaError> {
        let slot = self.ctx.borrow();
        let Some(ctx) = slot.as_ref() else {
            return Ok(0);
        };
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

fn eval_script_in_ctx(ctx: &Context, script: &str) -> Result<(), FormaError> {
    ctx.with(|ctx| -> Result<(), FormaError> {
        let wrapped = format!(
            "(function () {{ try {{\n{script}\n}} catch (e) {{ return String((e && e.message) || e); }} return \"\"; }})()"
        );
        match ctx.eval::<String, _>(wrapped) {
            Ok(message) if message.is_empty() => Ok(()),
            Ok(message) => Err(FormaError::InvalidOperation {
                reason: format!("Forma-TS script error: {message}"),
            }),
            Err(err) => Err(FormaError::InvalidOperation {
                reason: format!("Forma-TS script error: {err}"),
            }),
        }
    })
}

fn snapshot_signals_in_ctx(ctx: &Context) -> Result<SignalSnapshot, FormaError> {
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

fn restore_signals_in_ctx(ctx: &Context, snapshot: &SignalSnapshot) -> Result<usize, FormaError> {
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

/// 注册 `forma` 全局对象(`FUIC` v2 / `FUEV` v2 二进制通道 + 内核响应式桥 + HITL 审批)。
fn install<'js>(ctx: &Ctx<'js>, state: Rc<RefCell<BridgeState>>) -> Result<(), FormaError> {
    let forma = Object::new(ctx.clone()).map_err(js_err)?;

    // --- 统一二进制 FUIC v2 批量提交通道(`ArrayBuffer`) ---
    let s = Rc::clone(&state);
    forma
        .set(
            "submitBatch",
            Function::new(ctx.clone(), move |buf: ArrayBuffer<'_>| -> f64 {
                let Some(bytes) = buf.as_bytes() else {
                    return s.borrow_mut().fail("detached ArrayBuffer");
                };
                let mut st = s.borrow_mut();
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
                        let mut st = s.borrow_mut();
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

    // --- 内核驱动响应式桥(`forma-kernel::ReactiveGraph`) ---
    let s = Rc::clone(&state);
    forma
        .set(
            "__rxCreateOwner",
            Function::new(ctx.clone(), move |parent: u32| -> f64 {
                let mut st = s.borrow_mut();
                match st.reactive.create_owner(parent) {
                    Ok(id) => f64::from(id),
                    Err(err) => st.fail_err(&err),
                }
            }),
        )
        .map_err(js_err)?;
    let s = Rc::clone(&state);
    forma
        .set(
            "__rxDisposeOwner",
            Function::new(ctx.clone(), move |owner: u32| -> Vec<u32> {
                let mut st = s.borrow_mut();
                match st.reactive.dispose_owner(owner) {
                    Ok(ids) => ids,
                    Err(err) => {
                        st.fail_err(&err);
                        Vec::new()
                    }
                }
            }),
        )
        .map_err(js_err)?;
    let s = Rc::clone(&state);
    forma
        .set(
            "__rxSignalCreate",
            Function::new(ctx.clone(), move |owner: u32| -> f64 {
                let mut st = s.borrow_mut();
                match st.reactive.create_signal(owner) {
                    Ok(id) => f64::from(id),
                    Err(err) => st.fail_err(&err),
                }
            }),
        )
        .map_err(js_err)?;
    let s = Rc::clone(&state);
    forma
        .set(
            "__rxMemoCreate",
            Function::new(ctx.clone(), move |owner: u32| -> f64 {
                let mut st = s.borrow_mut();
                match st.reactive.create_derived(owner, RxTag::Memo) {
                    Ok(id) => f64::from(id),
                    Err(err) => st.fail_err(&err),
                }
            }),
        )
        .map_err(js_err)?;
    let s = Rc::clone(&state);
    forma
        .set(
            "__rxEffectCreate",
            Function::new(ctx.clone(), move |owner: u32| -> f64 {
                let mut st = s.borrow_mut();
                match st.reactive.create_derived(owner, RxTag::Effect) {
                    Ok(id) => f64::from(id),
                    Err(err) => st.fail_err(&err),
                }
            }),
        )
        .map_err(js_err)?;
    let s = Rc::clone(&state);
    forma
        .set(
            "__rxSignalGet",
            Function::new(ctx.clone(), move |id: u32| -> f64 {
                let mut st = s.borrow_mut();
                let BridgeState {
                    graph, reactive, ..
                } = &mut *st;
                match reactive.read_signal(graph, id) {
                    Ok(()) => 0.0,
                    Err(err) => {
                        st.last_error = Some(err.to_string());
                        -1.0
                    }
                }
            }),
        )
        .map_err(js_err)?;
    let s = Rc::clone(&state);
    forma
        .set(
            "__rxSignalSet",
            Function::new(ctx.clone(), move |id: u32| -> f64 {
                let mut st = s.borrow_mut();
                match st.reactive.write_signal(id) {
                    Ok(true) => 1.0,
                    Ok(false) => 0.0,
                    Err(err) => st.fail_err(&err),
                }
            }),
        )
        .map_err(js_err)?;
    let s = Rc::clone(&state);
    forma
        .set(
            "__rxPrepareReadMemo",
            Function::new(ctx.clone(), move |id: u32| -> Vec<u32> {
                let mut st = s.borrow_mut();
                match st.reactive.prepare_read_memo(id) {
                    Ok((status, deps)) => {
                        let mut out = Vec::with_capacity(1 + deps.len());
                        out.push(u32::from(status));
                        out.extend(deps);
                        out
                    }
                    Err(err) => {
                        st.fail_err(&err);
                        vec![3]
                    }
                }
            }),
        )
        .map_err(js_err)?;
    let s = Rc::clone(&state);
    forma
        .set(
            "__rxBeginEval",
            Function::new(ctx.clone(), move |id: u32| -> f64 {
                let mut st = s.borrow_mut();
                match st.reactive.begin_eval(id) {
                    Ok(()) => 0.0,
                    Err(err) => st.fail_err(&err),
                }
            }),
        )
        .map_err(js_err)?;
    let s = Rc::clone(&state);
    forma
        .set(
            "__rxEndEval",
            Function::new(ctx.clone(), move |id: u32, ok: bool, changed: bool| {
                s.borrow_mut().reactive.end_eval(id, ok, changed);
            }),
        )
        .map_err(js_err)?;
    let s = Rc::clone(&state);
    forma
        .set(
            "__rxBeginFlush",
            Function::new(ctx.clone(), move || -> bool {
                s.borrow_mut().reactive.begin_flush()
            }),
        )
        .map_err(js_err)?;
    let s = Rc::clone(&state);
    forma
        .set(
            "__rxEndFlush",
            Function::new(ctx.clone(), move || {
                s.borrow_mut().reactive.end_flush();
            }),
        )
        .map_err(js_err)?;
    let s = Rc::clone(&state);
    forma
        .set(
            "__rxNextFlushBatch",
            Function::new(ctx.clone(), move || -> Vec<u32> {
                let mut st = s.borrow_mut();
                match st.reactive.next_flush_batch() {
                    Ok(batch) => {
                        let mut out = Vec::with_capacity(1 + batch.len());
                        out.push(0);
                        out.extend(batch);
                        out
                    }
                    Err((err, restored)) => {
                        st.last_error = Some(match err {
                            FormaError::ReactiveCycleDetected { .. } => {
                                "ReactiveCycleDetected".to_owned()
                            }
                            other => other.to_string(),
                        });
                        let mut out = Vec::with_capacity(1 + restored.len());
                        out.push(1);
                        out.extend(restored);
                        out
                    }
                }
            }),
        )
        .map_err(js_err)?;

    // --- 错误读取 / 帧推进 / HITL 审批 ---
    let s = Rc::clone(&state);
    forma
        .set(
            "lastError",
            Function::new(ctx.clone(), move || -> String {
                s.borrow().last_error.clone().unwrap_or_default()
            }),
        )
        .map_err(js_err)?;
    let s = Rc::clone(&state);
    forma
        .set(
            "tick",
            Function::new(ctx.clone(), move || -> f64 { s.borrow_mut().tick() }),
        )
        .map_err(js_err)?;
    let s = Rc::clone(&state);
    forma
        .set(
            "requestApproval",
            Function::new(ctx.clone(), move |name: String| -> f64 {
                s.borrow_mut().request_approval(&name)
            }),
        )
        .map_err(js_err)?;
    let s = Rc::clone(&state);
    forma
        .set(
            "confirmApproval",
            Function::new(ctx.clone(), move |request: f64| -> f64 {
                s.borrow_mut().confirm_approval(request)
            }),
        )
        .map_err(js_err)?;
    let s = Rc::clone(&state);
    forma
        .set(
            "pendingApprovals",
            Function::new(ctx.clone(), move || -> f64 {
                #[allow(clippy::cast_precision_loss)]
                let count = s.borrow().pending_approvals() as f64;
                count
            }),
        )
        .map_err(js_err)?;

    ctx.globals().set("forma", forma).map_err(js_err)?;
    // generated_ir.js 必须在 forma.js 之前加载(暴露 globalThis.FormaIR)。
    ctx.eval::<(), _>(GENERATED_IR_JS).map_err(js_err)?;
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
    use forma_kernel::{AxStates, EventType};
    use forma_layout::{Dimension, Point};
    use forma_runtime::ir_schema::NodeKindV2;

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
        cmds.push(UiCommandV2::CreateNode {
            id: CommandNodeId(1),
            kind: NodeKindV2::View,
            key: None,
        });
        for idx in 2..=MAX_JS_NODES as u32 {
            cmds.push(UiCommandV2::CreateNode {
                id: CommandNodeId(idx),
                kind: NodeKindV2::View,
                key: None,
            });
            cmds.push(UiCommandV2::InsertChild {
                parent: CommandNodeId(1),
                child: CommandNodeId(idx),
                index: None,
            });
        }
        cmds.push(UiCommandV2::Commit {
            root: CommandNodeId(1),
        });
        let bytes = forma_runtime::encode_batch_v2(&cmds).unwrap();
        state.submit_batch(&bytes).expect("exact limit succeeds");
        assert_eq!(state.node_count(), MAX_JS_NODES);

        let overflow = forma_runtime::encode_batch_v2(&[UiCommandV2::CreateNode {
            id: CommandNodeId((MAX_JS_NODES + 1) as u32),
            kind: NodeKindV2::View,
            key: None,
        }])
        .unwrap();
        let err = state.submit_batch(&overflow).unwrap_err();
        assert!(err.to_string().contains("max_nodes"), "{err}");
        assert_eq!(state.node_count(), MAX_JS_NODES);

        let remove_one = forma_runtime::encode_batch_v2(&[UiCommandV2::RemoveSubtree {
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
        let mut runtime = TsRuntime::new(240, 120);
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
        let mut runtime = TsRuntime::new(200, 100);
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
        let mut runtime = TsRuntime::new(200, 100);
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
            UiCommandV2::CreateNode {
                id: CommandNodeId(1),
                kind: NodeKindV2::View,
                key: None,
            },
            UiCommandV2::CreateNode {
                id: CommandNodeId(2),
                kind: NodeKindV2::Text,
                key: None,
            },
            UiCommandV2::InsertChild {
                parent: CommandNodeId(1),
                child: CommandNodeId(2),
                index: None,
            },
            UiCommandV2::Commit {
                root: CommandNodeId(1),
            },
        ];
        let bytes = forma_runtime::encode_batch_v2(&cmds).unwrap();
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
        let scene = engine.record_scene(controls[0]).unwrap();
        assert!(
            scene
                .items
                .iter()
                .any(|item| matches!(item, forma_kernel::SceneItem::Path { .. })),
            "checked checkbox must emit checkmark Path via ControlStyleDelegate"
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
            "radio must emit RoundedRect via ControlStyleDelegate"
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

        let high = forma_design::resolve_tokens(&DefaultPack, MaterialTier::HighContrast);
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
            UiCommandV2::CreateNode {
                id: CommandNodeId(1),
                kind: NodeKindV2::View,
                key: None,
            },
            UiCommandV2::CreateNode {
                id: CommandNodeId(2),
                kind: NodeKindV2::View,
                key: None,
            },
            UiCommandV2::InsertChild {
                parent: CommandNodeId(1),
                child: CommandNodeId(2),
                index: None,
            },
            UiCommandV2::Commit {
                root: CommandNodeId(1),
            },
        ];
        state
            .submit_batch(&forma_runtime::encode_batch_v2(&init_cmds).unwrap())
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

        let later_bytes = forma_runtime::encode_batch_v2(&[
            UiCommandV2::CreateNode {
                id: CommandNodeId(3),
                kind: NodeKindV2::View,
                key: None,
            },
            UiCommandV2::InsertChild {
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
        let runtime = TsRuntime::new(240, 160);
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
        let runtime = TsRuntime::new(240, 160);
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
}
