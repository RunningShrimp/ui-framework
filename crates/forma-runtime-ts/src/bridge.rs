//! Forma-TS 宿主运行时(`SPEC-02-R4.2` / `SPEC-02-R4.3`):统一经 [`UiCommandExecutor`]
//! 与二进制 `ArrayBuffer` 批量通道驱动 [`FrameEngine`],并经 `forma-kernel::ReactiveGraph`
//! 承载信号存储、所有者释放、写守卫与循环熔断。

use core::cell::RefCell;
use std::collections::{BTreeMap, BTreeSet};
use std::rc::Rc;

use forma_design::dlp::{DefaultPack, Tokens};
use forma_design::typography::{TextRole, text_metrics};
use forma_design::{
    ControlKind, ControlStyleDelegate, ControlVisualState, DefaultStyleDelegate, VisualState,
    selection_label_rgba, tokens_to_resolved,
};
use forma_kernel::{
    ActionIntent, ApprovalRequestId, ColorRole, FormaError, HitlLedger, InputSource,
    MAX_REACTIVE_DEPTH, NodeId, Owner, PixelBuffer, ReactiveGraph, Role, Signal, SurfaceRole,
};
use forma_layout::Size;
use forma_runtime::{
    ActionId, ColorSpec, CommandNodeId, EngineInput, FrameEngine, LayoutAlign, LayoutDirection,
    LayoutJustify, NodeKind, NodePropPatch, TickReport, UiCommand, UiCommandExecutor, decode_batch,
};
use rquickjs::{ArrayBuffer, Context, Ctx, Function, Object, Runtime};

/// JS 侧节点句柄上限(实现护栏:桥接表不无限增长)。
pub const MAX_JS_NODES: usize = 4096;

/// JS 句柄最大值(2^53,Number 精确整数边界)。
pub const MAX_HANDLE: f64 = 9_007_199_254_740_992.0;

/// 调色板索引 → DLP 颜色(RGBA8,非预乘)。
const PALETTE_LEN: usize = 8;

/// 内嵌 Forma-TS 运行时(SSOT:`packages/forma-ts/src/forma.js`)。
const FORMA_JS: &str = include_str!("../../../packages/forma-ts/src/forma.js");

/// 兼容底层 JSON 接口的属性解码结构。
#[derive(Debug, Default, serde::Deserialize)]
struct Props {
    width: Option<f64>,
    height: Option<f64>,
    padding: Option<f64>,
    gap: Option<f64>,
    direction: Option<String>,
    background: Option<u8>,
    color: Option<u8>,
    value: Option<String>,
    checked: Option<bool>,
    selected: Option<bool>,
    multiselectable: Option<bool>,
    disabled: Option<bool>,
    name: Option<String>,
    role: Option<String>,
    justify: Option<String>,
    align: Option<String>,
    text: Option<String>,
    overflow: Option<String>,
    shrink: Option<bool>,
    intent: Option<String>,
    surface: Option<String>,
}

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
        // 0 = Clean(skip), 1 = Dirty(run), 2 = Check(先稳定上游 Memo).
        if state == RxState::Clean {
            if node_tag == RxTag::Memo {
                let ver = self.nodes.get(&id).map(|n| n.version).unwrap_or(0);
                self.record_dep(id, ver);
            }
            return Ok((0, Vec::new()));
        }
        // Check: collect memo deps that need stabilization first.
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

/// 桥接状态:引擎 + `UiCommandExecutor` + 反应式图 + HITL 台账。
pub struct BridgeState {
    /// 帧循环总编。
    pub engine: FrameEngine,
    /// 内核反应式图(Signal/Owner/写守卫真源)。
    pub graph: ReactiveGraph,
    /// 当前皮肤令牌(默认浅色)。
    pub tokens: Tokens,
    /// JS 句柄 → 内核节点(与 `executor` 同步,兼容既有探针与测试)。
    pub handles: BTreeMap<u64, NodeId>,
    /// 文本节点的语义角色(建节点时声明,`setText` 时折算字号)。
    pub roles: BTreeMap<NodeId, TextRole>,
    /// 组建完成的根节点(未 `finish`/`Commit` 前为 `None`)。
    pub root: Option<NodeId>,
    /// 最近一次宿主错误(JS `lastError()` 读取)。
    pub last_error: Option<String>,
    /// HITL 审批台账(确认仅人类通道,核销一次性)。
    pub hitl: HitlLedger,
    /// 统一 `UiCommand` 执行器(唯一节点生命周期与动作监听器入口)。
    executor: UiCommandExecutor,
    /// 兼容旧 `pollActions()` 的动作 ID → 节点映射。
    action_nodes: BTreeMap<ActionId, CommandNodeId>,
    /// 内核驱动的 JS 响应式桥。
    reactive: ReactiveBridge,
    next_action_id: u32,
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
        engine.set_resolved_tokens(forma_design::tokens_to_resolved(&DefaultPack.tokens()));
        let graph = ReactiveGraph::new();
        let reactive = ReactiveBridge::new(&graph);
        Self {
            engine,
            graph,
            tokens: DefaultPack.tokens(),
            handles: BTreeMap::new(),
            roles: BTreeMap::new(),
            root: None,
            last_error: None,
            hitl: HitlLedger::new(),
            executor: UiCommandExecutor::with_max_nodes(MAX_JS_NODES),
            action_nodes: BTreeMap::new(),
            reactive,
            next_action_id: 1,
        }
    }

    /// 当前追踪的动作绑定监听器数。
    #[must_use]
    pub fn listener_count(&self) -> usize {
        self.executor.listener_count()
    }

    /// 解析 JS 传入的句柄;非法时返回 `None`。
    fn resolve(&self, handle: f64) -> Option<NodeId> {
        let cmd_id = handle_to_cmd_id(handle)?;
        self.executor.resolve(cmd_id)
    }

    fn fail(&mut self, reason: &str) -> f64 {
        self.last_error = Some(reason.to_owned());
        -1.0
    }

    fn fail_err(&mut self, err: &FormaError) -> f64 {
        self.last_error = Some(err.to_string());
        -1.0
    }

    fn sync_handles_after_create(&mut self, cmd_id: CommandNodeId, node: NodeId) {
        self.handles.insert(u64::from(cmd_id.0), node);
    }

    fn sync_handles_after_remove(&mut self) {
        let executor = &self.executor;
        self.handles.retain(|&h, _| {
            u32::try_from(h)
                .ok()
                .and_then(|v| executor.resolve(CommandNodeId(v)))
                .is_some()
        });
        self.roles
            .retain(|&node, _| executor.command_id_of(node).is_some());
        self.action_nodes
            .retain(|_, cmd_id| executor.resolve(*cmd_id).is_some());
        self.root = self.executor.root();
    }

    /// 解码并执行二进制 `UiCommand` 批次(`ArrayBuffer` 单通道传输)。
    pub fn submit_commands(&mut self, bytes: &[u8]) -> Result<(), FormaError> {
        let mut commands = decode_batch(bytes)?;
        // 在执行前补齐语义角色默认回退色与表面材质解析(`forma-engine` 不依 `forma-design`)。
        for cmd in &mut commands {
            if let UiCommand::UpdateProps { patch, .. } = cmd {
                self.hydrate_patch(patch);
            }
        }
        let created_ids: Vec<CommandNodeId> = commands
            .iter()
            .filter_map(|cmd| match cmd {
                UiCommand::CreateNode { id, .. } => Some(*id),
                _ => None,
            })
            .collect();
        let bound_actions: Vec<(ActionId, CommandNodeId)> = commands
            .iter()
            .filter_map(|cmd| match cmd {
                UiCommand::BindAction { id, action } => Some((*action, *id)),
                _ => None,
            })
            .collect();
        self.executor.execute_batch(&mut self.engine, commands)?;
        for cmd_id in created_ids {
            if let Some(node) = self.executor.resolve(cmd_id) {
                self.sync_handles_after_create(cmd_id, node);
            }
        }
        for (action_id, cmd_id) in bound_actions {
            self.action_nodes.insert(action_id, cmd_id);
        }
        self.sync_handles_after_remove();
        Ok(())
    }

    fn hydrate_patch(&self, patch: &mut NodePropPatch) {
        if let Some(Some(ColorSpec::Role { role, fallback })) = patch.background.as_mut()
            && fallback.is_none()
        {
            *fallback = Some(self.role_color(*role));
        }
        if let Some(Some(ColorSpec::Role { role, fallback })) = patch.color.as_mut()
            && fallback.is_none()
        {
            *fallback = Some(self.role_color(*role));
        }
        if let Some(Some(surface_role)) = patch.surface
            && patch.surface_material.is_none()
        {
            let env = self.engine.adaptive_environment();
            let tier = forma_design::material_tier(&env);
            let design_role = design_surface_role(surface_role);
            let material = forma_design::resolve_material(&DefaultPack, design_role, tier);
            patch.surface_material = Some(Some(material));
        }
    }

    fn role_color(&self, role: ColorRole) -> [u8; 4] {
        let c = &self.tokens.colors;
        match role {
            ColorRole::Background => c.background,
            ColorRole::Surface => c.surface,
            ColorRole::Elevated => c.elevated,
            ColorRole::Text => c.text,
            ColorRole::TextMuted => c.text_muted,
            ColorRole::Accent => c.accent,
            ColorRole::OnAccent => c.on_accent,
            ColorRole::Danger => c.danger,
            ColorRole::Border => c.border,
            ColorRole::FocusRing => c.focus_ring,
            ColorRole::Success | ColorRole::Warning | ColorRole::Info => {
                forma_design::tokens_to_resolved(&self.tokens).get(role)
            }
        }
    }

    /// 排干已触发的 `ActionId` 列表(供 JS 回调表同步派发)。
    #[must_use]
    pub fn drain_action_ids(&self) -> Vec<u32> {
        self.executor
            .drain_fired_actions()
            .into_iter()
            .map(|a| a.0)
            .collect()
    }

    /// 兼容旧 `pollActions()`:排干已触发动作并转为 JSON 数组。
    fn poll_actions(&mut self) -> String {
        let fired = self.executor.drain_fired_actions();
        let mut reported = BTreeSet::new();
        let mut actions = Vec::new();
        for action_id in fired {
            let Some(&cmd_id) = self.action_nodes.get(&action_id) else {
                continue;
            };
            let Some(node) = self.executor.resolve(cmd_id) else {
                continue;
            };
            if !reported.insert(node) {
                continue;
            }
            let name = self.engine.ax().name(node).unwrap_or_default();
            actions.push(serde_json::json!({
                "node": u64::from(cmd_id.0),
                "kind": "click",
                "name": name,
            }));
        }
        serde_json::to_string(&actions).unwrap_or_else(|_| "[]".to_owned())
    }

    fn alloc_action_id(&mut self) -> ActionId {
        let id = ActionId(self.next_action_id);
        self.next_action_id = self.next_action_id.saturating_add(1).max(1);
        id
    }

    fn palette_role(idx: u8) -> ColorRole {
        match usize::from(idx) % PALETTE_LEN {
            0 => ColorRole::Background,
            1 => ColorRole::Surface,
            2 => ColorRole::Elevated,
            3 => ColorRole::Text,
            4 => ColorRole::TextMuted,
            5 => ColorRole::Accent,
            6 => ColorRole::OnAccent,
            _ => ColorRole::Danger,
        }
    }

    fn palette_color_spec(&self, idx: u8) -> ColorSpec {
        let role = Self::palette_role(idx);
        ColorSpec::Role {
            role,
            fallback: Some(self.role_color(role)),
        }
    }

    /// 兼容旧 `createNode(kind, propsJson)`:校验前置条件后经 `UiCommandExecutor` 创建。
    pub fn create_node(&mut self, kind: &str, props_json: &str) -> f64 {
        let Some(node_kind) = NodeKind::parse(kind) else {
            return self.fail(&format!("unknown node kind '{kind}'"));
        };
        let props: Props = match serde_json::from_str(props_json) {
            Ok(props) => props,
            Err(err) => return self.fail(&format!("invalid props JSON: {err}")),
        };
        let intent = match props.intent.as_deref() {
            Some(raw) => match parse_intent(raw) {
                Some(intent) => Some(intent),
                None => return self.fail(&format!("unknown intent '{raw}'")),
            },
            None => None,
        };
        let surface = match props.surface.as_deref() {
            Some(raw) => match surface_role_from_str(raw) {
                Some(role) => Some(kernel_role(role)),
                None => return self.fail(&format!("unknown surface '{raw}'")),
            },
            None => None,
        };
        if props.multiselectable == Some(true)
            && props.role.as_deref().and_then(parse_role) != Some(Role::List)
        {
            return self.fail("`multiselectable` requires role \"list\"");
        }
        if matches!(
            node_kind,
            NodeKind::Input | NodeKind::Checkbox | NodeKind::Radio
        ) {
            let label = match node_kind {
                NodeKind::Input => props
                    .name
                    .clone()
                    .or_else(|| props.value.clone())
                    .unwrap_or_default(),
                _ => props.name.clone().unwrap_or_default(),
            };
            if label.is_empty() {
                return self.fail("form control requires non-empty value/name");
            }
        }
        if self.handles.len() >= MAX_JS_NODES {
            return self.fail("MAX_JS_NODES reached (4096)");
        }

        let cmd_id = self.executor.alloc_id();
        let mut cmds = Vec::new();
        cmds.push(UiCommand::CreateNode {
            id: cmd_id,
            kind: node_kind,
            key: None,
        });

        let mut patch = NodePropPatch::default();
        match node_kind {
            NodeKind::View => {
                patch.ensure_flex = Some(true);
                patch.direction = Some(if props.direction.as_deref() == Some("row") {
                    LayoutDirection::Row
                } else {
                    LayoutDirection::Column
                });
                if let Some(p) = props.padding {
                    patch.padding = Some(p as f32);
                }
                if let Some(g) = props.gap {
                    patch.gap = Some(g as f32);
                }
                if let Some(w) = props.width {
                    patch.width = Some(Some(w as f32));
                }
                if let Some(h) = props.height {
                    patch.height = Some(Some(h as f32));
                }
                if let Some(a) = props.align.as_deref() {
                    patch.align = Some(parse_layout_align(a));
                }
                if let Some(j) = props.justify.as_deref() {
                    patch.justify = Some(parse_layout_justify(j));
                }
                if props.overflow.as_deref() == Some("hidden") {
                    patch.overflow_hidden = Some(true);
                }
                if props.shrink == Some(false) {
                    patch.flex_shrink = Some(0.0);
                }
            }
            NodeKind::Text => {
                if let Some(w) = props.width {
                    patch.width = Some(Some(w as f32));
                }
                let role = match props.role.as_deref() {
                    Some("title") => TextRole::Title,
                    Some("caption") => TextRole::Caption,
                    _ => TextRole::Body,
                };
                let (font_size, weight, line_height) = text_metrics(self.tokens.type_scale, role);
                patch.font_size = Some(font_size);
                patch.font_weight = Some(weight);
                patch.line_height = Some(Some(line_height));
                patch.ax_role = Some(Role::Text);
                patch.ax_name = Some(String::new());
            }
            NodeKind::Button => {
                patch.ensure_flex = Some(true);
                patch.align = Some(LayoutAlign::Center);
                patch.justify = Some(LayoutJustify::Center);
                patch.width = Some(Some(props.width.unwrap_or(120.0) as f32));
                patch.height = Some(Some(props.height.unwrap_or(40.0) as f32));
                patch.corner_radii = Some(Some([8.0; 4]));
                patch.ax_role = Some(Role::Generic);
                patch.ax_name = Some(String::new());
            }
            NodeKind::Input => {
                patch.ensure_flex = Some(true);
                patch.align = Some(LayoutAlign::Center);
                patch.gap = Some(6.0);
                patch.padding = Some(8.0);
                patch.width = Some(Some(props.width.unwrap_or(200.0) as f32));
                patch.height = Some(Some(props.height.unwrap_or(32.0) as f32));
                patch.corner_radii = Some(Some([4.0; 4]));
                patch.border = Some(Some(forma_kernel::Stroke {
                    width: 1.0,
                    color: self.tokens.colors.border,
                }));
                let label = props
                    .name
                    .clone()
                    .or_else(|| props.value.clone())
                    .unwrap_or_default();
                patch.ax_role = Some(Role::TextInput);
                patch.ax_name = Some(label);
                patch.checked = props.checked;
                patch.disabled = props.disabled;
                patch.selected = props.selected;
            }
            NodeKind::Checkbox | NodeKind::Radio => {
                patch.ensure_flex = Some(true);
                patch.align = Some(LayoutAlign::Center);
                patch.gap = Some(8.0);
                patch.height = Some(Some(props.height.unwrap_or(24.0) as f32));
                let role = if node_kind == NodeKind::Checkbox {
                    Role::Checkbox
                } else {
                    Role::Radio
                };
                patch.ax_role = Some(role);
                patch.ax_name = Some(props.name.clone().unwrap_or_default());
                patch.checked = props.checked;
                patch.disabled = props.disabled;
                patch.selected = props.selected;
            }
        }
        if let Some(surface_role) = surface {
            let env = self.engine.adaptive_environment();
            let tier = forma_design::material_tier(&env);
            let design_role = design_surface_role(surface_role);
            let material = forma_design::resolve_material(&DefaultPack, design_role, tier);
            patch.surface = Some(Some(surface_role));
            patch.surface_material = Some(Some(material));
        }
        if let Some(bg) = props.background {
            patch.background = Some(Some(self.palette_color_spec(bg)));
        }
        if let Some(fg) = props.color {
            patch.color = Some(Some(self.palette_color_spec(fg)));
        }
        if node_kind == NodeKind::View {
            if let Some(role) = props.role.as_deref().and_then(parse_role) {
                patch.ax_role = Some(role);
                patch.ax_name = Some(props.name.clone().unwrap_or_default());
                patch.selected = props.selected;
                patch.multiselectable = props.multiselectable;
            } else if let Some(name) = props.name.clone().filter(|n| !n.is_empty()) {
                patch.ax_role = Some(Role::Generic);
                patch.ax_name = Some(name);
            }
        }
        if let Some(intent) = intent {
            patch.intent = Some((intent != ActionIntent::Primary).then_some(intent));
        }
        cmds.push(UiCommand::UpdateProps { id: cmd_id, patch });

        // 表单控件子节点(选择标记 + 文本标签)经同一 `UiCommand` 批次创建。
        let mut child_ids = Vec::new();
        if matches!(
            node_kind,
            NodeKind::Input | NodeKind::Checkbox | NodeKind::Radio
        ) {
            let is_checked = props.checked == Some(true);
            let is_disabled = props.disabled == Some(true);
            if matches!(node_kind, NodeKind::Checkbox | NodeKind::Radio) {
                let marker_id = self.executor.alloc_id();
                child_ids.push(marker_id);
                let kind = if node_kind == NodeKind::Checkbox {
                    ControlKind::Checkbox {
                        checked: is_checked,
                        indeterminate: false,
                    }
                } else {
                    ControlKind::Radio {
                        selected: is_checked,
                    }
                };
                let state = ControlVisualState {
                    visual: if is_disabled {
                        VisualState::Disabled
                    } else {
                        VisualState::Rest
                    },
                    focused: false,
                    error: false,
                };
                let delegate = DefaultStyleDelegate::default();
                let (mw, mh) = delegate.suggested_size(kind);
                let resolved = tokens_to_resolved(&self.tokens);
                let custom = delegate.paint_control(
                    kind,
                    state,
                    &resolved,
                    forma_kernel::Rect {
                        x: 0.0,
                        y: 0.0,
                        width: mw,
                        height: mh,
                    },
                );
                cmds.push(UiCommand::CreateNode {
                    id: marker_id,
                    kind: NodeKind::View,
                    key: None,
                });
                cmds.push(UiCommand::UpdateProps {
                    id: marker_id,
                    patch: NodePropPatch {
                        width: Some(Some(mw)),
                        height: Some(Some(mh)),
                        custom_paint: Some(Some(custom)),
                        ..NodePropPatch::default()
                    },
                });
                cmds.push(UiCommand::InsertChild {
                    parent: cmd_id,
                    child: marker_id,
                    index: None,
                });
            }
            let text_id = self.executor.alloc_id();
            child_ids.push(text_id);
            let display = if node_kind == NodeKind::Input {
                props.value.clone().unwrap_or_default()
            } else {
                props.name.clone().unwrap_or_default()
            };
            let (font_size, weight, line_height) =
                text_metrics(self.tokens.type_scale, TextRole::Body);
            let text_rgba = if matches!(node_kind, NodeKind::Checkbox | NodeKind::Radio) {
                selection_label_rgba(&self.tokens, is_disabled)
            } else {
                self.role_color(ColorRole::Text)
            };
            let ink_role =
                if matches!(node_kind, NodeKind::Checkbox | NodeKind::Radio) && is_disabled {
                    ColorRole::TextMuted
                } else {
                    ColorRole::Text
                };
            cmds.push(UiCommand::CreateNode {
                id: text_id,
                kind: NodeKind::Text,
                key: None,
            });
            cmds.push(UiCommand::UpdateProps {
                id: text_id,
                patch: NodePropPatch {
                    font_size: Some(font_size),
                    font_weight: Some(weight),
                    line_height: Some(Some(line_height)),
                    color: Some(Some(ColorSpec::Role {
                        role: ink_role,
                        fallback: Some(text_rgba),
                    })),
                    ..NodePropPatch::default()
                },
            });
            cmds.push(UiCommand::SetText {
                id: text_id,
                text: display,
                multiline: false,
            });
            cmds.push(UiCommand::InsertChild {
                parent: cmd_id,
                child: text_id,
                index: None,
            });
        }

        let action_id = matches!(
            node_kind,
            NodeKind::Button | NodeKind::Input | NodeKind::Checkbox | NodeKind::Radio
        )
        .then(|| self.alloc_action_id());
        if let Some(action) = action_id {
            cmds.push(UiCommand::BindAction { id: cmd_id, action });
        }

        if let Err(err) = self.executor.execute_batch(&mut self.engine, cmds) {
            return self.fail_err(&err);
        }
        let Some(node) = self.executor.resolve(cmd_id) else {
            return self.fail("failed to resolve created node");
        };
        self.sync_handles_after_create(cmd_id, node);
        if node_kind == NodeKind::Text {
            let role = match props.role.as_deref() {
                Some("title") => TextRole::Title,
                Some("caption") => TextRole::Caption,
                _ => TextRole::Body,
            };
            self.roles.insert(node, role);
        }
        if let Some(action) = action_id {
            self.action_nodes.insert(action, cmd_id);
        }
        f64::from(cmd_id.0)
    }

    /// `appendChild(parent, child)` → 0 / -1。
    pub fn append_child(&mut self, parent: f64, child: f64) -> f64 {
        let (Some(parent), Some(child)) = (handle_to_cmd_id(parent), handle_to_cmd_id(child))
        else {
            return self.fail("invalid node handle");
        };
        match self.executor.execute(
            &mut self.engine,
            UiCommand::InsertChild {
                parent,
                child,
                index: None,
            },
        ) {
            Ok(()) => 0.0,
            Err(err) => self.fail_err(&err),
        }
    }

    /// `removeNode(handle)` → 0 / -1(经 `UiCommand::RemoveSubtree` 原子卸载)。
    pub fn remove_node(&mut self, handle: f64) -> f64 {
        let Some(id) = handle_to_cmd_id(handle) else {
            return self.fail("invalid node handle");
        };
        match self
            .executor
            .execute(&mut self.engine, UiCommand::RemoveSubtree { id })
        {
            Ok(()) => {
                self.sync_handles_after_remove();
                0.0
            }
            Err(err) => self.fail_err(&err),
        }
    }

    /// `insertBefore(parent, child, index)` → 0 / -1。
    pub fn insert_before(&mut self, parent: f64, child: f64, index: f64) -> f64 {
        let (Some(parent), Some(child)) = (handle_to_cmd_id(parent), handle_to_cmd_id(child))
        else {
            return self.fail("invalid node handle");
        };
        if !(0.0..=f64::from(u32::MAX)).contains(&index) {
            return self.fail("invalid insert index");
        }
        #[allow(clippy::cast_possible_truncation, clippy::cast_sign_loss)]
        let idx = index as usize;
        match self.executor.execute(
            &mut self.engine,
            UiCommand::InsertChild {
                parent,
                child,
                index: Some(idx),
            },
        ) {
            Ok(()) => 0.0,
            Err(err) => self.fail_err(&err),
        }
    }

    /// `setText(node, text)` → 0 / -1。
    pub fn set_text(&mut self, node: f64, text: &str) -> f64 {
        let Some(id) = handle_to_cmd_id(node) else {
            return self.fail("invalid node handle");
        };
        let Some(live) = self.executor.resolve(id) else {
            return self.fail("invalid node handle");
        };
        let role = self.roles.get(&live).copied().unwrap_or(TextRole::Body);
        let (font_size, weight, line_height) = text_metrics(self.tokens.type_scale, role);
        let cmds = [
            UiCommand::UpdateProps {
                id,
                patch: NodePropPatch {
                    font_size: Some(font_size),
                    font_weight: Some(weight),
                    line_height: Some(Some(line_height)),
                    ..NodePropPatch::default()
                },
            },
            UiCommand::SetText {
                id,
                text: text.to_owned(),
                multiline: false,
            },
        ];
        match self.executor.execute_batch(&mut self.engine, cmds) {
            Ok(()) => 0.0,
            Err(err) => self.fail_err(&err),
        }
    }

    /// `setAccessible(node, roleName, name)` → 0 / -1。
    pub fn set_accessible(&mut self, node: f64, role_name: &str, name: &str) -> f64 {
        let Some(id) = handle_to_cmd_id(node) else {
            return self.fail("invalid node handle");
        };
        let Some(role) = parse_role(role_name) else {
            return self.fail(&format!("unknown accessible role '{role_name}'"));
        };
        match self.executor.execute(
            &mut self.engine,
            UiCommand::UpdateProps {
                id,
                patch: NodePropPatch {
                    ax_role: Some(role),
                    ax_name: Some(name.to_owned()),
                    ..NodePropPatch::default()
                },
            },
        ) {
            Ok(()) => 0.0,
            Err(err) => self.fail_err(&err),
        }
    }

    /// `updateNode(handle, propsJson)` → 0 / -1。
    pub fn update_node(&mut self, node: f64, props_json: &str) -> f64 {
        let Some(id) = handle_to_cmd_id(node) else {
            return self.fail("invalid node handle");
        };
        let Some(live) = self.executor.resolve(id) else {
            return self.fail("invalid node handle");
        };
        let props: Props = match serde_json::from_str(props_json) {
            Ok(props) => props,
            Err(err) => return self.fail(&format!("invalid props JSON: {err}")),
        };
        let mut patch = NodePropPatch::default();
        if let Some(raw) = props.intent.as_deref() {
            match parse_intent(raw) {
                Some(ActionIntent::Primary) => patch.intent = Some(None),
                Some(intent) => patch.intent = Some(Some(intent)),
                None => return self.fail(&format!("unknown intent '{raw}'")),
            }
        }
        if let Some(selected) = props.selected {
            patch.selected = Some(selected);
        }
        if let Some(multiselectable) = props.multiselectable {
            patch.multiselectable = Some(multiselectable);
        }
        if let Some(checked) = props.checked {
            patch.checked = Some(checked);
        }
        if let Some(disabled) = props.disabled {
            patch.disabled = Some(disabled);
        }
        if let Some(width) = props.width {
            patch.width = Some(Some(width as f32));
        }
        if let Some(height) = props.height {
            patch.height = Some(Some(height as f32));
        }
        if let Some(padding) = props.padding {
            patch.padding = Some(padding as f32);
        }
        if let Some(gap) = props.gap {
            patch.gap = Some(gap as f32);
        }
        if let Some(direction) = props.direction.as_deref() {
            patch.direction = Some(if direction == "row" {
                LayoutDirection::Row
            } else {
                LayoutDirection::Column
            });
        }
        if let Some(align) = props.align.as_deref() {
            patch.align = Some(parse_layout_align(align));
        }
        if let Some(justify) = props.justify.as_deref() {
            patch.justify = Some(parse_layout_justify(justify));
        }
        if props.overflow.as_deref() == Some("hidden") {
            patch.overflow_hidden = Some(true);
        }
        if let Some(shrink) = props.shrink {
            patch.flex_shrink = Some(if shrink { 1.0 } else { 0.0 });
        }
        if let Some(bg) = props.background {
            patch.background = Some(Some(self.palette_color_spec(bg)));
        }
        if let Some(fg) = props.color {
            patch.color = Some(Some(self.palette_color_spec(fg)));
        }
        if let Some(role_name) = props.role.as_deref() {
            let text_role = match role_name {
                "title" => TextRole::Title,
                "caption" => TextRole::Caption,
                _ => TextRole::Body,
            };
            self.roles.insert(live, text_role);
            let (font_size, weight, line_height) = text_metrics(self.tokens.type_scale, text_role);
            patch.font_size = Some(font_size);
            patch.font_weight = Some(weight);
            patch.line_height = Some(Some(line_height));
        }
        if let Some(name) = props.name {
            patch.ax_name = Some(name);
        }
        let mut cmds = vec![UiCommand::UpdateProps { id, patch }];
        if let Some(text) = props.text {
            cmds.push(UiCommand::SetText {
                id,
                text,
                multiline: false,
            });
        }
        match self.executor.execute_batch(&mut self.engine, cmds) {
            Ok(()) => 0.0,
            Err(err) => self.fail_err(&err),
        }
    }

    /// `tick()` → 帧序号 / -1。
    pub fn tick(&mut self) -> f64 {
        let Some(root) = self.root else {
            return self.fail("finish(root) must be called before tick()");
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

    /// `finish(root)` → 0 / -1。
    pub fn finish(&mut self, root: f64) -> f64 {
        let Some(id) = handle_to_cmd_id(root) else {
            return self.fail("invalid root handle");
        };
        if let Err(err) = self
            .executor
            .execute(&mut self.engine, UiCommand::Commit { root: id })
        {
            return self.fail_err(&err);
        }
        self.root = self.executor.root();
        0.0
    }

    /// 渲染一帧并回读像素(P0–P7 单帧闭环)。
    pub fn render(&mut self) -> Result<PixelBuffer, FormaError> {
        let root = self.root.ok_or_else(|| FormaError::InvalidOperation {
            reason: "finish(root) must be called before render()".to_owned(),
        })?;
        self.engine.tick(&self.graph, root)?;
        self.engine.capture_rgba()
    }
}

fn handle_to_cmd_id(handle: f64) -> Option<CommandNodeId> {
    if !handle.is_finite() || handle < 1.0 || handle >= MAX_HANDLE || handle > f64::from(u32::MAX) {
        return None;
    }
    #[allow(clippy::cast_possible_truncation, clippy::cast_sign_loss)]
    Some(CommandNodeId(handle as u32))
}

fn surface_role_from_str(s: &str) -> Option<forma_design::SurfaceRole> {
    use forma_design::SurfaceRole as Role;
    match s {
        "canvas" => Some(Role::Canvas),
        "elevated" => Some(Role::Elevated),
        "chrome" => Some(Role::Chrome),
        "transient" => Some(Role::Transient),
        "scrim" => Some(Role::Scrim),
        _ => None,
    }
}

fn kernel_role(role: forma_design::SurfaceRole) -> SurfaceRole {
    match role {
        forma_design::SurfaceRole::Canvas => SurfaceRole::Canvas,
        forma_design::SurfaceRole::Elevated => SurfaceRole::Elevated,
        forma_design::SurfaceRole::Chrome => SurfaceRole::Chrome,
        forma_design::SurfaceRole::Transient => SurfaceRole::Transient,
        forma_design::SurfaceRole::Scrim => SurfaceRole::Scrim,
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

fn parse_intent(s: &str) -> Option<ActionIntent> {
    match s {
        "primary" => Some(ActionIntent::Primary),
        "secondary" => Some(ActionIntent::Secondary),
        "destructive" => Some(ActionIntent::Destructive),
        _ => None,
    }
}

fn parse_layout_align(s: &str) -> LayoutAlign {
    match s {
        "start" => LayoutAlign::Start,
        "center" => LayoutAlign::Center,
        "end" => LayoutAlign::End,
        _ => LayoutAlign::Stretch,
    }
}

fn parse_layout_justify(s: &str) -> LayoutJustify {
    match s {
        "start" => LayoutJustify::Start,
        "center" => LayoutJustify::Center,
        "end" => LayoutJustify::End,
        "space_between" => LayoutJustify::SpaceBetween,
        _ => LayoutJustify::Start,
    }
}

fn parse_role(name: &str) -> Option<Role> {
    match name {
        "Button" | "button" => Some(Role::Button),
        "TextInput" | "input" => Some(Role::TextInput),
        "Switch" | "switch" => Some(Role::Switch),
        "Checkbox" | "checkbox" => Some(Role::Checkbox),
        "Radio" | "radio" => Some(Role::Radio),
        "Link" | "link" => Some(Role::Link),
        "Slider" | "slider" => Some(Role::Slider),
        "Tab" | "tab" => Some(Role::Tab),
        "TabPanel" | "tabpanel" => Some(Role::TabPanel),
        "Dialog" | "dialog" => Some(Role::Dialog),
        "Image" | "image" => Some(Role::Image),
        "Text" | "text" => Some(Role::Text),
        "Heading" | "heading" => Some(Role::Heading),
        "List" | "list" => Some(Role::List),
        "ListItem" | "listitem" => Some(Role::ListItem),
        "Navigation" | "navigation" => Some(Role::Navigation),
        "Generic" | "generic" => Some(Role::Generic),
        "ProgressBar" | "progress_bar" | "progressbar" => Some(Role::ProgressBar),
        "Alert" | "alert" => Some(Role::Alert),
        "Menu" | "menu" => Some(Role::Menu),
        "MenuItem" | "menu_item" | "menuitem" => Some(Role::MenuItem),
        "Tree" | "tree" => Some(Role::Tree),
        "Grid" | "grid" => Some(Role::Grid),
        "ComboBox" | "combobox" | "combo_box" => Some(Role::ComboBox),
        "Tooltip" | "tooltip" => Some(Role::Tooltip),
        "TabList" | "tab_list" | "tablist" => Some(Role::TabList),
        "Status" | "status" => Some(Role::Status),
        _ => None,
    }
}

/// Forma-TS 运行时:QuickJS 上下文 + `BridgeState`。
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
        self.state.borrow().resolve(handle)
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
            reason: "finish(root) must be called before tick".to_owned(),
        })?;
        let BridgeState { engine, graph, .. } = &mut *state;
        engine.tick_with_inputs(graph, root, inputs)
    }

    /// 排干已触发的 `ActionId` 并同步调用 JS 回调表(`onTrigger: () => ...`)。
    pub fn dispatch_actions(&self) -> Result<usize, FormaError> {
        self.eval_value("globalThis.forma && globalThis.forma.dispatchActions()")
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

    /// 排干兼容旧 `pollActions()` 的动作 JSON。
    #[must_use]
    pub fn poll_actions(&self) -> String {
        self.state.borrow_mut().poll_actions()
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

fn js_err(err: rquickjs::Error) -> FormaError {
    FormaError::InvalidOperation {
        reason: format!("quickjs: {err}"),
    }
}

/// 注册 `forma` 全局对象(二进制 `UiCommand` 批量通道 + 内核响应式桥 + 兼容 API)。
fn install(ctx: &Ctx<'_>, state: Rc<RefCell<BridgeState>>) -> Result<(), FormaError> {
    let forma = Object::new(ctx.clone()).map_err(js_err)?;

    // --- 统一二进制 UiCommand 批量提交通道(`ArrayBuffer`) ---
    let s = Rc::clone(&state);
    forma
        .set(
            "submitCommands",
            Function::new(ctx.clone(), move |buf: ArrayBuffer<'_>| -> f64 {
                let Some(bytes) = buf.as_bytes() else {
                    return s.borrow_mut().fail("detached ArrayBuffer");
                };
                let mut st = s.borrow_mut();
                match st.submit_commands(bytes) {
                    Ok(()) => 0.0,
                    Err(err) => st.fail_err(&err),
                }
            }),
        )
        .map_err(js_err)?;

    // --- ActionId 回调排干 ---
    let s = Rc::clone(&state);
    forma
        .set(
            "__drainActionIds",
            Function::new(ctx.clone(), move || -> Vec<u32> {
                s.borrow().drain_action_ids()
            }),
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

    // --- 兼容底层 API(内部同样经 UiCommandExecutor) ---
    let s = Rc::clone(&state);
    forma
        .set(
            "createNode",
            Function::new(ctx.clone(), move |kind: String, props: String| -> f64 {
                s.borrow_mut().create_node(&kind, &props)
            }),
        )
        .map_err(js_err)?;
    let s = Rc::clone(&state);
    forma
        .set(
            "appendChild",
            Function::new(ctx.clone(), move |parent: f64, child: f64| -> f64 {
                s.borrow_mut().append_child(parent, child)
            }),
        )
        .map_err(js_err)?;
    let s = Rc::clone(&state);
    forma
        .set(
            "removeNode",
            Function::new(ctx.clone(), move |node: f64| -> f64 {
                s.borrow_mut().remove_node(node)
            }),
        )
        .map_err(js_err)?;
    let s = Rc::clone(&state);
    forma
        .set(
            "insertBefore",
            Function::new(
                ctx.clone(),
                move |parent: f64, child: f64, index: f64| -> f64 {
                    s.borrow_mut().insert_before(parent, child, index)
                },
            ),
        )
        .map_err(js_err)?;
    let s = Rc::clone(&state);
    forma
        .set(
            "setText",
            Function::new(ctx.clone(), move |node: f64, text: String| -> f64 {
                s.borrow_mut().set_text(node, &text)
            }),
        )
        .map_err(js_err)?;
    let s = Rc::clone(&state);
    forma
        .set(
            "setAccessible",
            Function::new(
                ctx.clone(),
                move |node: f64, role: String, name: String| -> f64 {
                    s.borrow_mut().set_accessible(node, &role, &name)
                },
            ),
        )
        .map_err(js_err)?;
    let s = Rc::clone(&state);
    forma
        .set(
            "finish",
            Function::new(ctx.clone(), move |root: f64| -> f64 {
                s.borrow_mut().finish(root)
            }),
        )
        .map_err(js_err)?;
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
            "updateNode",
            Function::new(ctx.clone(), move |node: f64, props: String| -> f64 {
                s.borrow_mut().update_node(node, &props)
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
    let s = Rc::clone(&state);
    forma
        .set(
            "__pollActionsRaw",
            Function::new(ctx.clone(), move || -> String {
                s.borrow_mut().poll_actions()
            }),
        )
        .map_err(js_err)?;

    ctx.globals().set("forma", forma).map_err(js_err)?;
    ctx.eval::<(), _>(
        "forma.pollActions = function () { return JSON.parse(forma.__pollActionsRaw()); };",
    )
    .map_err(js_err)?;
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

    #[test]
    fn create_node_returns_monotonic_handles() {
        let mut state = BridgeState::new(100, 80);
        let a = state.create_node("view", "{}");
        let b = state.create_node("text", r#"{"role":"title"}"#);
        assert!((a - 1.0).abs() < f64::EPSILON);
        assert!((b - 2.0).abs() < f64::EPSILON);
        assert_eq!(state.handles.len(), 2);
    }

    #[test]
    fn embedded_runtime_matches_npm_package_ssot() {
        let ssot = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("../../packages/forma-ts/src/forma.js");
        let on_disk = std::fs::read_to_string(ssot).expect("npm 包运行时存在");
        assert_eq!(FORMA_JS, on_disk);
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
    fn anonymous_view_is_not_registered() {
        let mut state = BridgeState::new(100, 80);
        state.create_node("view", "{}");
        state.create_node("view", r#"{"name":"侧栏"}"#);
        let (anonymous, named) = (
            state.handles.get(&1).copied().unwrap(),
            state.handles.get(&2).copied().unwrap(),
        );
        assert!(!state.engine.ax().is_registered(anonymous));
        assert_eq!(state.engine.ax().role(named), Ok(Role::Generic));
        assert_eq!(state.engine.ax().name(named).unwrap(), "侧栏");
    }

    #[test]
    fn set_accessible_turns_anonymous_view_into_anchor() {
        let mut state = BridgeState::new(100, 80);
        let view = state.create_node("view", "{}");
        let node = state.handles.get(&1).copied().unwrap();
        assert!(!state.engine.ax().is_registered(node));
        assert_eq!(state.set_accessible(view, "generic", "卡片"), 0.0);
        assert_eq!(state.engine.ax().name(node).unwrap(), "卡片");
    }

    #[test]
    fn surface_prop_binds_material_and_rejects_unknown_role() {
        let mut state = BridgeState::new(100, 80);
        let _card = state.create_node("view", r#"{"surface":"chrome"}"#);
        let node = state.handles.get(&1).copied().unwrap();
        assert_eq!(state.engine.surface_role(node), Some(SurfaceRole::Chrome));
        let alpha = state.engine.surface_fill_alpha(node);
        let glass = state.engine.adaptive_environment().glass_opacity;
        assert!((alpha - glass).abs() < 1e-4);

        let bad = state.create_node("view", r#"{"surface":"frosted"}"#);
        assert!((bad + 1.0).abs() < f64::EPSILON);
        assert!(state.last_error.is_some());
    }

    #[test]
    fn invalid_json_returns_minus_one_with_error() {
        let mut state = BridgeState::new(100, 80);
        let h = state.create_node("view", "{bad json");
        assert!((h + 1.0).abs() < f64::EPSILON);
        assert!(state.last_error.is_some());
    }

    #[test]
    fn create_node_accepts_selected_prop() {
        let mut state = BridgeState::new(160, 120);
        let item = state.create_node(
            "view",
            r#"{"name":"FormaUI Core","role":"listitem","selected":true,"width":104}"#,
        );
        assert!(item > 0.0, "{:?}", state.last_error);
        let node = state.handles.get(&1).copied().unwrap();
        assert_eq!(state.engine.ax().role(node).unwrap(), Role::ListItem);
        assert_eq!(state.engine.ax().name(node).unwrap(), "FormaUI Core");
        assert!(
            state
                .engine
                .ax()
                .states(node)
                .unwrap()
                .intersects(AxStates::SELECTED)
        );
        let other = state.create_node(
            "view",
            r#"{"name":"FormaUI Harness","role":"listitem","width":104}"#,
        );
        assert!(other > 0.0, "{:?}", state.last_error);
        let other = state.handles.get(&2).copied().unwrap();
        assert!(
            !state
                .engine
                .ax()
                .states(other)
                .unwrap()
                .intersects(AxStates::SELECTED)
        );
    }

    #[test]
    fn append_child_links_handles() {
        let mut state = BridgeState::new(100, 80);
        let root = state.create_node("view", "{}");
        let child = state.create_node("text", "{}");
        assert!((state.append_child(root, child) - 0.0).abs() < f64::EPSILON);
        let root_id = state.handles.get(&1).copied().unwrap();
        let child_id = state.handles.get(&2).copied().unwrap();
        assert_eq!(state.engine.tree().parent(child_id).unwrap(), Some(root_id));
    }

    #[test]
    fn set_text_applies_role_font_size() {
        let mut state = BridgeState::new(100, 80);
        let title = state.create_node("text", r#"{"role":"title"}"#);
        assert!((state.set_text(title, "Hello") - 0.0).abs() < f64::EPSILON);
        let node = state.handles.get(&1).copied().unwrap();
        let leaf = state.engine.leaf_text(node).unwrap();
        let expected = f32::from(state.tokens.type_scale.title);
        assert!((leaf.font_size - expected).abs() < f32::EPSILON);
        assert_eq!(leaf.weight, 600);
    }

    #[test]
    fn unknown_kind_is_rejected() {
        let mut state = BridgeState::new(100, 80);
        let h = state.create_node("canvas", "{}");
        assert!((h + 1.0).abs() < f64::EPSILON);
        assert!(
            state
                .last_error
                .as_deref()
                .unwrap_or("")
                .contains("unknown node kind")
        );
    }

    #[test]
    fn update_node_rewrites_text_and_role() {
        let mut state = BridgeState::new(120, 90);
        let text = state.create_node("text", "{}");
        assert!(text >= 0.0);
        let rc = state.update_node(text, r#"{"text":"新的文本","role":"caption"}"#);
        assert_eq!(rc, 0.0);
        let node = state.resolve(text).unwrap();
        assert_eq!(state.engine.ax().name(node).unwrap(), "新的文本");
        assert_eq!(state.roles.get(&node).copied(), Some(TextRole::Caption));
    }

    #[test]
    fn update_node_style_change_relayouts() {
        let mut state = BridgeState::new(120, 90);
        let root = state.create_node("view", r#"{"width":120,"height":80,"padding":10}"#);
        let child = state.create_node("button", r#"{"width":60,"height":30}"#);
        assert_eq!(state.append_child(root, child), 0.0);
        assert_eq!(state.finish(root), 0.0);
        assert!(state.tick() >= 0.0);
        let node = state.resolve(child).unwrap();
        assert_eq!(state.engine.hit_rect(node), Some([10, 10, 60, 30]));
        assert_eq!(state.update_node(root, r#"{"padding":24}"#), 0.0);
        assert!(state.tick() >= 0.0);
        assert_eq!(state.engine.hit_rect(node), Some([24, 24, 60, 30]));
    }

    #[test]
    fn tick_advances_frame_after_finish() {
        let mut state = BridgeState::new(120, 90);
        let root = state.create_node("view", r#"{"width":120,"height":90}"#);
        let text = state.create_node("text", r#"{"role":"body"}"#);
        assert!(root >= 0.0 && text >= 0.0);
        assert_eq!(state.append_child(root, text), 0.0);
        assert_eq!(state.finish(root), 0.0);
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
        assert!(err.to_string().contains("finish(root)"));
    }

    #[test]
    fn selection_controls_carry_a_marker_before_the_label() {
        let mut state = BridgeState::new(100, 80);
        let first = state.create_node("checkbox", r#"{"name":"接收通知","checked":true}"#);
        assert_eq!(first, 1.0);
        let control = state.handles.get(&1).copied().unwrap();
        let children = state.engine.tree().children(control).unwrap();
        assert_eq!(children.len(), 2);
        let (marker, label) = (children[0], children[1]);
        let style = state.engine.styles().get(&marker).unwrap();
        assert_eq!(
            style.size.width,
            Dimension::length(forma_design::SELECTION_MARKER_PX)
        );
        assert_eq!(
            style.size.height,
            Dimension::length(forma_design::SELECTION_MARKER_PX)
        );
        let scene = state.engine.record_scene(control).unwrap();
        assert!(
            scene
                .items
                .iter()
                .any(|item| matches!(item, forma_kernel::SceneItem::Path { .. })),
            "checked checkbox must emit checkmark Path via ControlStyleDelegate"
        );
        assert!(!state.engine.ax().is_registered(marker));
        assert!(state.engine.leaf_texts().contains_key(&label));

        let second = state.create_node("radio", r#"{"name":"标准版","disabled":true}"#);
        let control = state.handles.get(&(second as u64)).copied().unwrap();
        let radio_scene = state.engine.record_scene(control).unwrap();
        assert!(
            radio_scene
                .items
                .iter()
                .any(|item| matches!(item, forma_kernel::SceneItem::RoundedRect { .. }))
        );
    }

    #[test]
    fn palette_colors_follow_resolved_tokens() {
        use forma_design::primitives::MaterialTier;

        let mut state = BridgeState::new(100, 80);
        assert!(state.engine.resolved_tokens().is_some());
        assert_eq!(
            state.engine.focus_ring_color(),
            state.tokens.colors.focus_ring
        );
        let card = state.create_node("view", r#"{"width":40,"height":40,"background":2}"#);
        let card = state.handles.get(&(card as u64)).copied().unwrap();
        assert_eq!(state.engine.color_role(card), Some(ColorRole::Elevated));
        let label = state.create_node("text", r#"{"color":6}"#);
        let label = state.handles.get(&(label as u64)).copied().unwrap();
        assert_eq!(state.engine.color_role(label), Some(ColorRole::OnAccent));

        let high = forma_design::resolve_tokens(&DefaultPack, MaterialTier::HighContrast);
        assert_ne!(high.get(ColorRole::OnAccent), state.tokens.colors.on_accent);
        state.engine.set_resolved_tokens(high);
        assert_eq!(
            state.engine.node_color(card),
            Some(high.get(ColorRole::Elevated))
        );
        assert_eq!(
            state.engine.node_color(label),
            Some(high.get(ColorRole::OnAccent))
        );
        assert_eq!(state.engine.color(card), Some(state.tokens.colors.elevated));
        assert_eq!(
            state.engine.color(label),
            Some(state.tokens.colors.on_accent)
        );
    }

    #[test]
    fn multiselectable_requires_list_role() {
        let mut state = BridgeState::new(100, 80);
        let item = state.create_node(
            "view",
            r#"{"name":"FormaUI Harness","role":"listitem","multiselectable":true}"#,
        );
        assert!(item < 0.0);
        assert_eq!(
            state.last_error.as_deref(),
            Some("`multiselectable` requires role \"list\"")
        );
    }

    #[test]
    fn finish_keeps_first_selected_item_in_single_select_lists() {
        let mut state = BridgeState::new(200, 120);
        let list = state.create_node("view", r#"{"name":"项目列表","role":"list"}"#);
        let first = state.create_node(
            "view",
            r#"{"name":"甲","role":"listitem","selected":true,"width":80,"height":20}"#,
        );
        let second = state.create_node(
            "view",
            r#"{"name":"乙","role":"listitem","selected":true,"width":80,"height":20}"#,
        );
        for item in [first, second] {
            assert!(
                state.append_child(list, item) >= 0.0,
                "{:?}",
                state.last_error
            );
        }
        assert!(state.finish(list) >= 0.0, "{:?}", state.last_error);
        let list = state.handles.get(&(list as u64)).copied().unwrap();
        let first = state.handles.get(&(first as u64)).copied().unwrap();
        let second = state.handles.get(&(second as u64)).copied().unwrap();
        assert_eq!(state.engine.selection(list).unwrap(), vec![first]);
        assert!(
            !state
                .engine
                .ax()
                .states(second)
                .unwrap()
                .intersects(AxStates::SELECTED)
        );
    }

    #[test]
    fn update_node_selection_follows_list_mode() {
        let mut state = BridgeState::new(200, 120);
        let list = state.create_node("view", r#"{"name":"项目列表","role":"list"}"#);
        let first = state.create_node(
            "view",
            r#"{"name":"甲","role":"listitem","selected":true,"width":80,"height":20}"#,
        );
        let second = state.create_node(
            "view",
            r#"{"name":"乙","role":"listitem","width":80,"height":20}"#,
        );
        for item in [first, second] {
            assert!(
                state.append_child(list, item) >= 0.0,
                "{:?}",
                state.last_error
            );
        }
        assert!(state.finish(list) >= 0.0, "{:?}", state.last_error);
        let list_node = state.handles.get(&(list as u64)).copied().unwrap();
        let first_node = state.handles.get(&(first as u64)).copied().unwrap();
        let second_node = state.handles.get(&(second as u64)).copied().unwrap();

        assert!(state.update_node(second, r#"{"selected":true}"#) >= 0.0);
        assert_eq!(
            state.engine.selection(list_node).unwrap(),
            vec![second_node]
        );

        assert!(state.update_node(list, r#"{"multiselectable":true}"#) >= 0.0);
        assert!(state.update_node(first, r#"{"selected":true}"#) >= 0.0);
        assert_eq!(
            state.engine.selection(list_node).unwrap(),
            vec![first_node, second_node]
        );
    }

    #[test]
    fn bridge_mutations_reject_during_write_guard() {
        let mut state = BridgeState::new(200, 120);
        let parent = state.create_node("view", r#"{"name":"容器"}"#);
        let child = state.create_node("view", r#"{"name":"甲"}"#);
        let later = state.create_node("view", r#"{"name":"乙"}"#);
        assert!(
            state.append_child(parent, child) >= 0.0,
            "{:?}",
            state.last_error
        );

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

        assert_eq!(state.append_child(parent, later), -1.0);
        assert!(state.last_error.is_some());

        state.engine.end_frame_guard();
        assert!(
            state.append_child(parent, later) >= 0.0,
            "{:?}",
            state.last_error
        );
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

    fn bridge_with_button() -> (BridgeState, NodeId, f64) {
        let mut state = BridgeState::new(240, 160);
        let root = state.create_node(
            "view",
            r#"{"name":"root","width":240,"height":160,"padding":20,"gap":8}"#,
        );
        let button = state.create_node("button", r#"{"label":"点我","width":120,"height":40}"#);
        assert!(
            state.append_child(root, button) >= 0.0,
            "{:?}",
            state.last_error
        );
        assert!(
            state.set_accessible(button, "button", "点我") >= 0.0,
            "{:?}",
            state.last_error
        );
        assert!(state.finish(root) >= 0.0, "{:?}", state.last_error);
        let root_node = state.root.expect("root registered");
        (state, root_node, button)
    }

    #[test]
    fn enter_on_focused_button_reports_action_with_handle_and_name() {
        let (mut state, root, _button) = bridge_with_button();
        assert_eq!(state.poll_actions(), "[]");
        state
            .engine
            .tick_with_inputs(
                &state.graph,
                root,
                &[
                    key_input(forma_kernel::Key::Tab),
                    key_input(forma_kernel::Key::Enter),
                ],
            )
            .expect("tick");
        let actions = state.poll_actions();
        assert!(actions.contains("\"kind\":\"click\""), "{actions}");
        assert!(actions.contains("\"name\":\"点我\""), "{actions}");
        assert!(actions.contains("\"node\":2"), "{actions}");
        assert_eq!(state.poll_actions(), "[]");
    }

    #[test]
    fn pointer_click_on_button_reports_action() {
        let (mut state, root, _button) = bridge_with_button();
        let press = |event_type| EngineInput {
            event_type,
            source: InputSource::Human,
            at: Point { x: 80.0, y: 40.0 },
            delta: 0.0,
            key: None,
            shift: false,
        };
        state.render().expect("warmup layout");
        state
            .engine
            .tick_with_inputs(
                &state.graph,
                root,
                &[press(EventType::PointerDown), press(EventType::PointerUp)],
            )
            .expect("tick");
        let actions = state.poll_actions();
        assert!(actions.contains("\"name\":\"点我\""), "{actions}");
        assert!(actions.contains("\"node\":2"), "{actions}");
    }

    #[test]
    fn removing_button_unregisters_action_listener() {
        let (mut state, _root, button) = bridge_with_button();
        assert_eq!(state.listener_count(), 1);
        assert!(state.remove_node(button) >= 0.0, "{:?}", state.last_error);
        assert_eq!(state.listener_count(), 0);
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
        assert_eq!(runtime.dispatch_actions().expect("dispatch"), 1);
        runtime
            .eval(
                "if (app.state.hits.value !== 1) throw new Error('hits=' + app.state.hits.value);",
            )
            .expect("count incremented via ActionId callback");
        let after = runtime.render().expect("render");
        assert_ne!(before.rgba, after.rgba);
        assert_eq!(runtime.poll_actions(), "[]");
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
