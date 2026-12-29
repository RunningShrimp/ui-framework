//! Push-Pull 三态 DAG(core-engine §4.2,M1 惰性求值模型)。
//!
//! - **Push 零计算**:`Signal::set` 先 `PartialEq` 判变;值变才 `version+1` 并沿
//!   订阅边标记——直接订阅者 Effect→`Dirty`,Memo 由 Clean 升 `Check` 并继续
//!   下传(已是 `Check`/`Dirty` 剪枝)。全程不求值。
//! - **Pull 惰性**:`Memo::get` 对 `Check/Dirty` 重算;`Check` 先回溯上游版本号,
//!   全部未变则剪枝(值不变版本号不动,下游保持 Clean);重算前断旧依赖边,
//!   闭包内所有 `get` 自动重录边。
//! - **Glitch-Free 菱形**:冲刷按槽序拉取 Effect,递归先把上游 Memo 各稳定一次。
//! - **熔断**:重入(节点 `try_borrow_mut` 失败)或嵌套深度 ≥ [`MAX_REACTIVE_DEPTH`]
//!   → `ReactiveCycleDetected`;Effect 闭环自写导致冲刷轮次超限 → 同错误并中止。
//! - **panic 隔离**:`std` 特性下 `catch_unwind` 包住 compute,记
//!   `ReactiveComputeFailed`、保留旧值;no_std 直接传播(错误走 `Result` 路径)。
//!
//! 实现注:依赖边表(`deps`/`subs`)按槽索引放在图侧而不是节点体内,避免重算
//! 持有节点 `RefMut` 期间记录依赖边的重入借用冲突。反应式句柄是 `Clone` 而非
//! `Copy`:句柄按 ADR-013 弱引用所属图,规范的 Copy 代际句柄指树 [`crate::NodeId`]。

use alloc::boxed::Box;
use alloc::collections::{BTreeMap, BTreeSet};
use alloc::rc::{Rc, Weak};
use alloc::vec::Vec;
use core::any::Any;
use core::cell::{Cell, RefCell};
use core::marker::PhantomData;

use crate::MAX_REACTIVE_DEPTH;
use crate::error::FormaError;
use crate::schedule::FramePhase;

type ComputeFn = Box<
    dyn FnMut(
            &ReactiveContext,
            Option<&dyn Any>,
        ) -> Result<(bool, Option<Box<dyn Any>>), FormaError>
        + 'static,
>;
type EqFn = fn(&dyn Any, &dyn Any) -> bool;
type NodeRef = Rc<RefCell<SlotNode>>;

fn eq_typed<T: PartialEq + 'static>(a: &dyn Any, b: &dyn Any) -> bool {
    a.downcast_ref::<T>() == b.downcast_ref::<T>()
}

struct FlushUndoEntry {
    key: Rid,
    value: Option<Box<dyn Any>>,
    version: u64,
}

/// 反应式槽内部键(代际句柄,与树 [`crate::NodeId`] 分域)。
#[derive(Copy, Clone, Debug, Eq, PartialEq)]
pub(crate) struct Rid {
    index: u32,
    generation: u32,
}

#[derive(Copy, Clone, Debug, Eq, PartialEq)]
enum NodeTag {
    Source,
    Memo,
    Effect,
}

#[derive(Copy, Clone, Debug, Eq, PartialEq)]
enum NodeState {
    Clean,
    Check,
    Dirty,
}

struct SlotNode {
    key: Rid,
    tag: NodeTag,
    state: NodeState,
    version: u64,
    owner_depth: u32,
    creation_seq: u64,
    disposed: bool,
    in_dirty_queue: bool,
    compute: Option<ComputeFn>,
    /// Plain function pointer (no heap allocation) used only by `Signal::set`,
    /// because `forma-rust-dsl::SignalHandle<T>` requires `T: Clone + 'static`
    /// without `PartialEq`. `Memo` compares `T: PartialEq` directly in its closure.
    eq_fn: Option<EqFn>,
    value: Option<Box<dyn Any>>,
}

/// 依赖边:某节点读取了 `key` 节点在 `version` 时刻的输出。
#[derive(Copy, Clone, Debug)]
struct DepEdge {
    key: Rid,
    version: u64,
}

struct Slot {
    generation: u32,
    node: Option<NodeRef>,
}

struct GraphTopo {
    slots: Vec<Slot>,
    free: Vec<u32>,
    /// 按槽索引并行的依赖边表:`deps[i]` = 节点 i 读取的上游列表。
    deps: Vec<Vec<DepEdge>>,
    /// 按槽索引并行的订阅边表:`subs[i]` = 订阅节点 i 的下游列表。
    subs: Vec<Vec<Rid>>,
    /// Pending dirty Effect queue (deduplicated via `SlotNode::in_dirty_queue`).
    dirty_effects: Vec<Rid>,
}

struct GraphState {
    /// 在算栈:递归重算的节点链,熔断时快照为依赖环路径(core-engine §4.2)。
    path: Vec<Rid>,
    /// 标记期因求值守卫占用而延迟的下游节点(core-engine §5:标记不得静默丢失,
    /// 由最外层 `pull` 收尾时冲销)。
    pending: Vec<Rid>,
    /// Nodes whose `Owner::dispose()` occurred while borrowed inside `pull_inner`.
    deferred_dispose: Vec<Rid>,
    errors: Vec<FormaError>,
    /// Pre-flush Signal snapshots recorded on first write per `Rid` during `flush()`.
    flush_undo: Vec<FlushUndoEntry>,
}

struct GraphCore {
    topo: RefCell<GraphTopo>,
    state: RefCell<GraphState>,
    /// 正在求值的节点(依赖自动记录目标)。
    current: Cell<Option<Rid>>,
    depth: Cell<u32>,
    write_guard: Cell<Option<FramePhase>>,
    flushing: Cell<bool>,
    /// Monotonic creation counter so slot reuse never inverts Effect execution order.
    next_seq: Cell<u64>,
}

impl GraphCore {
    fn new() -> Self {
        Self {
            topo: RefCell::new(GraphTopo {
                slots: Vec::new(),
                free: Vec::new(),
                deps: Vec::new(),
                subs: Vec::new(),
                dirty_effects: Vec::new(),
            }),
            state: RefCell::new(GraphState {
                path: Vec::new(),
                pending: Vec::new(),
                deferred_dispose: Vec::new(),
                errors: Vec::new(),
                flush_undo: Vec::new(),
            }),
            current: Cell::new(None),
            depth: Cell::new(0),
            write_guard: Cell::new(None),
            flushing: Cell::new(false),
            next_seq: Cell::new(0),
        }
    }

    fn next_creation_seq(&self) -> u64 {
        let seq = self.next_seq.get();
        self.next_seq.set(seq.saturating_add(1));
        seq
    }

    /// Compute dataflow depth from source nodes along `deps` (cycle-safe).
    fn dep_depth(
        &self,
        key: Rid,
        memo: &mut BTreeMap<u32, u32>,
        visiting: &mut BTreeSet<u32>,
    ) -> u32 {
        if let Some(&d) = memo.get(&key.index) {
            return d;
        }
        if !visiting.insert(key.index) {
            return 0;
        }
        let dep_keys: Vec<Rid> = self
            .topo
            .borrow()
            .deps
            .get(key.index as usize)
            .map(|list| list.iter().map(|d| d.key).collect())
            .unwrap_or_default();
        let mut max_d = 0u32;
        for dk in dep_keys {
            let d = self.dep_depth(dk, memo, visiting).saturating_add(1);
            if d > max_d {
                max_d = d;
            }
        }
        visiting.remove(&key.index);
        memo.insert(key.index, max_d);
        max_d
    }

    /// Restore all Signal values written during the aborted flush and reset only the
    /// matching generational Effect handles in `rolled_back`.
    fn rollback_flush(&self, rolled_back: &[Rid]) {
        let entries = core::mem::take(&mut self.state.borrow_mut().flush_undo);
        for entry in entries.into_iter().rev() {
            let Ok(rc) = self.slot_rc(entry.key) else {
                continue;
            };
            if let Ok(mut node) = rc.try_borrow_mut()
                && !node.disposed
            {
                node.value = entry.value;
                node.version = entry.version;
            }
            self.mark_check_downstream(entry.key);
        }
        self.state.borrow_mut().pending.clear();
        let to_clean: Vec<NodeRef> = {
            let mut topo = self.topo.borrow_mut();
            topo.dirty_effects.retain(|rid| !rolled_back.contains(rid));
            rolled_back
                .iter()
                .filter_map(|&rid| {
                    topo.slots
                        .get(rid.index as usize)
                        .filter(|slot| slot.generation == rid.generation)
                        .and_then(|s| s.node.clone())
                })
                .collect()
        };
        for rc in to_clean {
            if let Ok(mut node) = rc.try_borrow_mut()
                && !node.disposed
                && node.tag == NodeTag::Effect
            {
                node.state = NodeState::Clean;
                node.in_dirty_queue = false;
            }
        }
    }

    /// Re-queue unpulled dirty effects so an early abort never drops sibling work.
    fn requeue_effects(&self, effects: &[NodeRef]) {
        let mut topo = self.topo.borrow_mut();
        for rem in effects {
            if let Ok(mut node) = rem.try_borrow_mut()
                && !node.disposed
                && node.tag == NodeTag::Effect
                && node.state != NodeState::Clean
                && !node.in_dirty_queue
            {
                node.in_dirty_queue = true;
                topo.dirty_effects.push(node.key);
            }
        }
    }

    fn slot_rc(&self, key: Rid) -> Result<NodeRef, FormaError> {
        let topo = self.topo.borrow();
        match topo.slots.get(key.index as usize) {
            Some(slot) if slot.generation == key.generation => {
                slot.node.clone().ok_or(FormaError::Disposed)
            }
            _ => Err(FormaError::Disposed),
        }
    }

    fn alloc_slot(&self, node: SlotNode) -> Rid {
        let is_dirty_effect = node.tag == NodeTag::Effect && node.state != NodeState::Clean;
        let rc = Rc::new(RefCell::new(node));
        let key = {
            let mut topo = self.topo.borrow_mut();
            let key = if let Some(index) = topo.free.pop() {
                let index = index as usize;
                topo.slots[index].generation = topo.slots[index].generation.wrapping_add(1);
                topo.slots[index].node = Some(rc.clone());
                Rid {
                    index: index as u32,
                    generation: topo.slots[index].generation,
                }
            } else {
                let index = topo.slots.len() as u32;
                topo.slots.push(Slot {
                    generation: 0,
                    node: Some(rc.clone()),
                });
                topo.deps.push(Vec::new());
                topo.subs.push(Vec::new());
                Rid {
                    index,
                    generation: 0,
                }
            };
            if is_dirty_effect {
                topo.dirty_effects.push(key);
            }
            key
        };
        rc.borrow_mut().key = key;
        key
    }

    fn free_slot(&self, key: Rid) {
        self.detach_all_edges(key);
        let mut topo = self.topo.borrow_mut();
        if let Some(slot) = topo
            .slots
            .get_mut(key.index as usize)
            .filter(|slot| slot.generation == key.generation)
        {
            slot.node = None;
            topo.free.push(key.index);
        }
    }

    /// 双向摘除 `key` 的全部边(dispose 用)。
    fn detach_all_edges(&self, key: Rid) {
        let mut topo = self.topo.borrow_mut();
        let dep_keys: Vec<Rid> = topo.deps[key.index as usize]
            .drain(..)
            .map(|d| d.key)
            .collect();
        for dk in dep_keys {
            if let Some(list) = topo.subs.get_mut(dk.index as usize) {
                list.retain(|&s| s != key);
            }
        }
        let sub_keys: Vec<Rid> = core::mem::take(&mut topo.subs[key.index as usize]);
        for sk in sub_keys {
            if let Some(list) = topo.deps.get_mut(sk.index as usize) {
                list.retain(|d| d.key != key);
            }
        }
    }

    /// 断开 `key` 的全部出边(重算前调用;重录由闭包内 `get` 完成)。
    fn detach_deps(&self, key: Rid) {
        let mut topo = self.topo.borrow_mut();
        let dep_keys: Vec<Rid> = topo.deps[key.index as usize]
            .drain(..)
            .map(|d| d.key)
            .collect();
        for dk in dep_keys {
            if let Some(list) = topo.subs.get_mut(dk.index as usize) {
                list.retain(|&s| s != key);
            }
        }
    }

    fn record_error(&self, e: FormaError) {
        self.state.borrow_mut().errors.push(e);
    }

    fn queue_pending(&self, key: Rid) {
        let mut state = self.state.borrow_mut();
        if !state.pending.contains(&key) {
            state.pending.push(key);
        }
    }

    fn queue_deferred_dispose(&self, key: Rid) {
        let mut state = self.state.borrow_mut();
        if !state.deferred_dispose.contains(&key) {
            state.deferred_dispose.push(key);
        }
    }

    fn take_deferred_dispose(&self, key: Rid) -> bool {
        let mut state = self.state.borrow_mut();
        if let Some(pos) = state.deferred_dispose.iter().position(|&k| k == key) {
            state.deferred_dispose.swap_remove(pos);
            true
        } else {
            false
        }
    }

    /// 在算栈快照(加可选环尖节点)构造带完整依赖环节点链的熔断错误
    /// (core-engine §4.2:熔断必须输出完整依赖环路径;§6.1 同)。
    fn cycle_error(&self, tip: Option<Rid>) -> FormaError {
        let mut cycle: Vec<u32> = self
            .state
            .borrow()
            .path
            .iter()
            .map(|rid| rid.index)
            .collect();
        if let Some(t) = tip {
            cycle.push(t.index);
        }
        FormaError::ReactiveCycleDetected { cycle }
    }

    /// 记录 `current → target` 依赖边(读取时自动调用)。
    fn record_edge(&self, target: Rid) -> Result<(), FormaError> {
        let Some(cur) = self.current.get() else {
            return Ok(());
        };
        if cur == target {
            return Err(self.cycle_error(Some(target)));
        }
        let version = {
            let rc = self.slot_rc(target)?;
            let node = rc
                .try_borrow()
                .map_err(|_| self.cycle_error(Some(target)))?;
            node.version
        };
        let mut topo = self.topo.borrow_mut();
        let list = &mut topo.deps[cur.index as usize];
        let already = match list.iter_mut().find(|d| d.key == target) {
            Some(d) => {
                d.version = version;
                true
            }
            None => {
                list.push(DepEdge {
                    key: target,
                    version,
                });
                false
            }
        };
        if !already && let Some(sub_list) = topo.subs.get_mut(target.index as usize) {
            sub_list.push(cur);
        }
        Ok(())
    }

    /// Push 标记:Effect 与 Memo 均由 Clean 升 Check(不直接 Dirty),重算时经
    /// 上游版本验证裁决,输出未变的 Memo 不会拖动下游(core-engine §4 P1 剪枝)。
    fn mark_check_downstream(&self, key: Rid) {
        let subs: Vec<Rid> = self.topo.borrow().subs[key.index as usize].clone();
        for sk in subs {
            let Ok(sub_rc) = self.slot_rc(sk) else {
                continue;
            };
            let (recurse, enqueue) = {
                let mut node = match sub_rc.try_borrow_mut() {
                    Ok(n) => n,
                    // 该节点正被求值(守卫占用):延迟冲销,不得丢弃标记。
                    Err(_) => {
                        self.queue_pending(sk);
                        continue;
                    }
                };
                if node.disposed {
                    continue;
                }
                match node.tag {
                    NodeTag::Source => (false, false),
                    NodeTag::Effect | NodeTag::Memo => match node.state {
                        NodeState::Clean => {
                            node.state = NodeState::Check;
                            let eq = node.tag == NodeTag::Effect && !node.in_dirty_queue;
                            if eq {
                                node.in_dirty_queue = true;
                            }
                            (true, eq)
                        }
                        _ => (false, false),
                    },
                }
            };
            if enqueue {
                self.topo.borrow_mut().dirty_effects.push(sk);
            }
            if recurse {
                self.mark_check_downstream(sk);
            }
        }
    }

    /// 版本号已上跳:直接订阅者一律 Dirty(Memo 不再下传,等其重算裁决)。
    fn mark_dirty_downstream(&self, key: Rid) {
        let subs: Vec<Rid> = self.topo.borrow().subs[key.index as usize].clone();
        for sk in subs {
            let Ok(sub_rc) = self.slot_rc(sk) else {
                continue;
            };
            let enqueue = {
                let mut node = match sub_rc.try_borrow_mut() {
                    Ok(n) => n,
                    // 守卫占用:延迟冲销(降级为 Check 不损正确性,验证后仍会重算)。
                    Err(_) => {
                        self.queue_pending(sk);
                        continue;
                    }
                };
                if !node.disposed && node.tag != NodeTag::Source {
                    node.state = NodeState::Dirty;
                    if node.tag == NodeTag::Effect && !node.in_dirty_queue {
                        node.in_dirty_queue = true;
                        true
                    } else {
                        false
                    }
                } else {
                    false
                }
            };
            if enqueue {
                self.topo.borrow_mut().dirty_effects.push(sk);
            }
        }
    }

    /// 冲销延迟标记:逐个按 Check 补标并下传。单次遍历,仍不可借者留在队列,
    /// 由下一次最外层 `pull` 收尾再冲销(标记终不丢失)。
    fn flush_pending(&self) {
        let queued: Vec<Rid> = core::mem::take(&mut self.state.borrow_mut().pending);
        for key in queued {
            let Ok(rc) = self.slot_rc(key) else {
                continue;
            };
            let (recurse, enqueue) = {
                let mut node = match rc.try_borrow_mut() {
                    Ok(n) => n,
                    Err(_) => {
                        self.queue_pending(key);
                        continue;
                    }
                };
                if node.disposed {
                    continue;
                }
                match node.tag {
                    NodeTag::Source => (false, false),
                    NodeTag::Effect | NodeTag::Memo => match node.state {
                        NodeState::Clean => {
                            node.state = NodeState::Check;
                            let eq = node.tag == NodeTag::Effect && !node.in_dirty_queue;
                            if eq {
                                node.in_dirty_queue = true;
                            }
                            (true, eq)
                        }
                        _ => (false, false),
                    },
                }
            };
            if enqueue {
                self.topo.borrow_mut().dirty_effects.push(key);
            }
            if recurse {
                self.mark_check_downstream(key);
            }
        }
    }
}

// ---- 拉取机制(自由函数,持 Rc<GraphCore> 以便构造子上下文) ----

/// compute 调用的统一出口:`Ok(内层)` 正常返回,`Err(payload)` 为 panic 隔离。
#[cfg(feature = "std")]
type ComputeOutcome = Result<Result<(bool, Option<Box<dyn Any>>), FormaError>, Box<dyn Any + Send>>;
#[cfg(not(feature = "std"))]
type ComputeOutcome =
    Result<Result<(bool, Option<Box<dyn Any>>), FormaError>, core::convert::Infallible>;

fn run_compute(
    node: &mut SlotNode,
    old_value: Option<&dyn Any>,
    ctx: &ReactiveContext,
) -> ComputeOutcome {
    let Some(f) = node.compute.as_mut() else {
        return Ok(Err(FormaError::Disposed));
    };
    #[cfg(feature = "std")]
    let outcome = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| f(ctx, old_value)));
    #[cfg(not(feature = "std"))]
    let outcome = Ok(f(ctx, old_value));
    outcome
}

fn context_of(core: &Rc<GraphCore>) -> ReactiveContext {
    ReactiveContext {
        core: Rc::downgrade(core),
    }
}

/// 上游版本号回溯(Check 态剪枝依据):任一上游缺失或版本变化 → 需重算。
fn deps_stale(core: &Rc<GraphCore>, key: Rid) -> Result<bool, FormaError> {
    let snapshot: Vec<(Rid, u64)> = core.topo.borrow().deps[key.index as usize]
        .iter()
        .map(|d| (d.key, d.version))
        .collect();
    for (dk, recorded) in snapshot {
        let rc = match core.slot_rc(dk) {
            Ok(rc) => rc,
            Err(_) => return Ok(true),
        };
        pull(core, &rc, None)?;
        let node = rc.try_borrow().map_err(|_| core.cycle_error(None))?;
        if node.disposed || node.version != recorded {
            return Ok(true);
        }
    }
    Ok(false)
}

/// 求值入口;`tip` 为本次读取的目标槽位(重入熔断时并入环链,见 §4.2 完整依赖环)。
fn pull(core: &Rc<GraphCore>, rc: &NodeRef, tip: Option<Rid>) -> Result<(), FormaError> {
    if core.depth.get() >= MAX_REACTIVE_DEPTH {
        let e = core.cycle_error(tip);
        core.record_error(e.clone());
        return Err(e);
    }
    core.depth.set(core.depth.get() + 1);
    let result = pull_inner(core, rc, tip);
    core.depth.set(core.depth.get() - 1);
    // 最外层收尾冲销延迟标记:此时全部求值守卫已释放,补标不再撞借用。
    if core.depth.get() == 0 {
        core.flush_pending();
    }
    result
}

fn finalize_disposed_node(node: &mut SlotNode) {
    node.disposed = true;
    node.in_dirty_queue = false;
    node.state = NodeState::Clean;
    node.compute = None;
    node.eq_fn = None;
    node.value = None;
}

fn pull_inner(core: &Rc<GraphCore>, rc: &NodeRef, tip: Option<Rid>) -> Result<(), FormaError> {
    let (tag, state, disposed) = {
        let node = rc.try_borrow().map_err(|_| core.cycle_error(tip))?;
        (node.tag, node.state, node.disposed)
    };
    if disposed {
        return Err(FormaError::Disposed);
    }
    let needs_work = match (tag, state) {
        (NodeTag::Source, _) | (_, NodeState::Clean) => false,
        (NodeTag::Memo | NodeTag::Effect, NodeState::Check | NodeState::Dirty) => true,
    };
    if !needs_work {
        return Ok(());
    }
    let mut node = rc.try_borrow_mut().map_err(|_| core.cycle_error(tip))?;
    if node.disposed {
        return Err(FormaError::Disposed);
    }
    let key = node.key;
    if node.state == NodeState::Check {
        let stale = deps_stale(core, key);
        if core.take_deferred_dispose(key) || node.disposed {
            finalize_disposed_node(&mut node);
            drop(node);
            core.free_slot(key);
            return Err(FormaError::Disposed);
        }
        if !stale? {
            node.state = NodeState::Clean;
            return Ok(());
        }
    }
    core.detach_deps(key);
    // Drop deferred marks queued before this compute (e.g. from our own `deps_stale`
    // pull cascade) so freshly computed Clean nodes are not falsely downgraded to Check.
    // Writes occurring during `run_compute` itself enqueue after this point.
    core.state.borrow_mut().pending.retain(|&p| p != key);
    let prev = core.current.replace(Some(key));
    core.state.borrow_mut().path.push(key);
    let old_value = node.value.take();
    let ctx = context_of(core);
    let outcome = run_compute(&mut node, old_value.as_deref(), &ctx);
    core.state.borrow_mut().path.pop();
    core.current.set(prev);
    if core.take_deferred_dispose(key) || node.disposed {
        let tag = node.tag;
        finalize_disposed_node(&mut node);
        drop(node);
        core.free_slot(key);
        return match outcome {
            Ok(Ok(_)) if tag == NodeTag::Effect => Ok(()),
            Ok(Ok(_)) => Err(FormaError::Disposed),
            Ok(Err(e)) => {
                core.record_error(e.clone());
                Err(e)
            }
            Err(_payload) => {
                let e = FormaError::ReactiveComputeFailed;
                core.record_error(e.clone());
                Err(e)
            }
        };
    }
    match outcome {
        Ok(Ok((changed, new_value))) => {
            if changed {
                node.value = new_value;
                node.version = node.version.wrapping_add(1);
                core.mark_dirty_downstream(key);
            } else {
                node.value = old_value;
            }
            node.state = NodeState::Clean;
            Ok(())
        }
        Ok(Err(e)) => {
            node.value = old_value;
            node.state = NodeState::Dirty;
            core.record_error(e.clone());
            Err(e)
        }
        Err(_payload) => {
            node.value = old_value;
            node.state = NodeState::Dirty;
            let e = FormaError::ReactiveComputeFailed;
            core.record_error(e.clone());
            Err(e)
        }
    }
}

// ---- 公共句柄 ----

impl Default for GraphCore {
    fn default() -> Self {
        Self::new()
    }
}

/// 反应式图:M1 单线程,`Rc` 共享内部状态;Clone 廉价(仅引用计数)。
#[derive(Clone, Default)]
pub struct ReactiveGraph {
    core: Rc<GraphCore>,
}

struct FlushGuard<'a> {
    core: &'a GraphCore,
}

impl Drop for FlushGuard<'_> {
    fn drop(&mut self) {
        self.core.flushing.set(false);
        self.core.state.borrow_mut().flush_undo.clear();
    }
}

impl ReactiveGraph {
    /// 空图。
    #[must_use]
    pub fn new() -> Self {
        Self {
            core: Rc::new(GraphCore::new()),
        }
    }

    /// 新建所有者(生命周期单元;`dispose` 递归回收其下全部节点)。
    #[must_use]
    pub fn owner(&self) -> Owner {
        Owner {
            core: Rc::new(OwnerCell {
                graph: Rc::downgrade(&self.core),
                depth: 0,
                parent: None,
                children: RefCell::new(Vec::new()),
                nodes: RefCell::new(Vec::new()),
                env_slots: RefCell::new(BTreeMap::new()),
                disposed: Cell::new(false),
            }),
        }
    }

    /// 外部读取上下文(UI 层在帧外读值用)。
    #[must_use]
    pub fn context(&self) -> ReactiveContext {
        context_of(&self.core)
    }

    /// P1 冲刷:按拓扑深度(`owner_depth`, `dep_depth`, `creation_seq`)拉取脏 Effect,
    /// 递归先稳定上游;向上传播 Effect `pull` 错误;写循环超 64 轮熔断时将本帧写入的
    /// Signal 回滚至冲刷前状态,并以末轮仍脏的 Effect 槽位集合作为环路径输出(规范 §4.2)。
    pub fn flush(&self) -> Result<(), FormaError> {
        // Bail out before constructing FlushGuard so re-entrant flush() never clears
        // the outer flush's `flushing` flag or `flush_undo` snapshots.
        if self.core.flushing.get() {
            let err = self.core.cycle_error(None);
            self.core.record_error(err.clone());
            return Err(err);
        }
        self.core.state.borrow_mut().flush_undo.clear();
        self.core.flushing.set(true);
        let _guard = FlushGuard { core: &self.core };

        let mut last_dirty: Vec<Rid> = Vec::new();
        for _ in 0..MAX_REACTIVE_DEPTH {
            let queued = core::mem::take(&mut self.core.topo.borrow_mut().dirty_effects);
            if queued.is_empty() {
                return Ok(());
            }
            let mut candidates: Vec<(u32, u64, Rid, NodeRef)> = Vec::new();
            for key in queued {
                let Ok(rc) = self.core.slot_rc(key) else {
                    continue;
                };
                if let Ok(mut node) = rc.try_borrow_mut() {
                    node.in_dirty_queue = false;
                    if !node.disposed
                        && node.tag == NodeTag::Effect
                        && node.state != NodeState::Clean
                    {
                        candidates.push((
                            node.owner_depth,
                            node.creation_seq,
                            node.key,
                            rc.clone(),
                        ));
                    }
                } else {
                    // Keep `key` queued while its borrow is busy so `in_dirty_queue` stays in sync.
                    self.core.topo.borrow_mut().dirty_effects.push(key);
                }
            }
            if candidates.is_empty() {
                return Ok(());
            }
            let (dirty_keys, dirty): (Vec<Rid>, Vec<NodeRef>) = if candidates.len() > 1 {
                let mut memo = BTreeMap::new();
                let mut visiting = BTreeSet::new();
                let mut keyed: Vec<(u32, u32, u64, Rid, NodeRef)> = candidates
                    .drain(..)
                    .map(|(owner_depth, seq, key, rc)| {
                        let d_depth = self.core.dep_depth(key, &mut memo, &mut visiting);
                        (owner_depth, d_depth, seq, key, rc)
                    })
                    .collect();
                keyed.sort_by_key(|&(owner_d, dep_d, seq, _, _)| (owner_d, dep_d, seq));
                keyed
                    .into_iter()
                    .map(|(_, _, _, rid, rc)| (rid, rc))
                    .unzip()
            } else {
                candidates
                    .into_iter()
                    .map(|(_, _, key, rc)| (key, rc))
                    .unzip()
            };
            last_dirty = dirty_keys;
            for (idx, rc) in dirty.iter().enumerate() {
                if let Err(err) = pull(&self.core, rc, None) {
                    if matches!(err, FormaError::ReactiveCycleDetected { .. }) {
                        // Roll back only effects reached so far; untouched pre-flush dirty
                        // siblings stay queued for the next flush.
                        self.core.rollback_flush(&last_dirty[..=idx]);
                    }
                    self.core.requeue_effects(&dirty[idx + 1..]);
                    return Err(err);
                }
            }
        }
        self.core.rollback_flush(&last_dirty);
        let e = FormaError::ReactiveCycleDetected {
            cycle: last_dirty.iter().map(|rid| rid.index).collect(),
        };
        self.core.record_error(e.clone());
        Err(e)
    }

    /// 取走累积错误(宿主在帧末消费)。
    #[must_use]
    pub fn drain_errors(&self) -> Vec<FormaError> {
        core::mem::take(&mut self.core.state.borrow_mut().errors)
    }

    /// 置写守卫相位(`Some` 期内 `Signal::set` 被拒;由调度器在 P3 起同步)。
    pub fn set_write_guard(&self, phase: Option<FramePhase>) {
        self.core.write_guard.set(phase);
    }

    /// 校验当前写守卫相位(`Some(phase)` 时返回 [`FormaError::GuardViolation`])。
    pub fn check_write_guard(&self) -> Result<(), FormaError> {
        if let Some(phase) = self.core.write_guard.get() {
            return Err(FormaError::GuardViolation(phase));
        }
        Ok(())
    }
}

/// 闭包读取上下文:依赖自动记录的入口;由图构造,句柄 `get` 时使用。
#[derive(Clone)]
pub struct ReactiveContext {
    core: alloc::rc::Weak<GraphCore>,
}

impl ReactiveContext {
    fn read<T: Clone + 'static>(
        &self,
        graph: &alloc::rc::Weak<GraphCore>,
        key: Rid,
        kind: NodeTag,
    ) -> Result<T, FormaError> {
        // Rid 只在所属图内唯一；外图可能恰好持有同代、同类型的槽。
        if !self.core.ptr_eq(graph) {
            return Err(FormaError::Disposed);
        }
        let core = graph.upgrade().ok_or(FormaError::Disposed)?;
        let rc = core.slot_rc(key)?;
        if kind == NodeTag::Memo {
            pull(&core, &rc, Some(key))?;
        }
        let value = {
            let node = rc.try_borrow().map_err(|_| core.cycle_error(Some(key)))?;
            if node.disposed {
                return Err(FormaError::Disposed);
            }
            node.value
                .as_ref()
                .and_then(|b| b.downcast_ref::<T>())
                .ok_or(FormaError::ReactiveComputeFailed)?
                .clone()
        };
        core.record_edge(key)?;
        Ok(value)
    }
}

/// Signal 句柄（ADR-013）：弱引用所属图，跨图读取返回 `Disposed`。
pub struct Signal<T> {
    core: alloc::rc::Weak<GraphCore>,
    key: Rid,
    _marker: PhantomData<fn() -> T>,
}

impl<T> Clone for Signal<T> {
    fn clone(&self) -> Self {
        Self {
            core: self.core.clone(),
            key: self.key,
            _marker: PhantomData,
        }
    }
}

impl<T> Signal<T>
where
    T: Clone + 'static,
{
    /// 读值(信号即时有效;闭包内调用自动记录依赖边)。
    pub fn get(&self, ctx: &ReactiveContext) -> Result<T, FormaError> {
        ctx.read(&self.core, self.key, NodeTag::Source)
    }

    /// 校验信号所属图未释放且当前相位允许写入。
    pub fn check_writable(&self) -> Result<(), FormaError> {
        let core = self.core.upgrade().ok_or(FormaError::Disposed)?;
        if let Some(phase) = core.write_guard.get() {
            return Err(FormaError::GuardViolation(phase));
        }
        Ok(())
    }

    /// 写值:先 `PartialEq` 判变;值变才上版本号并 Push 标记。返回是否变化。
    pub fn set(&self, value: T) -> Result<bool, FormaError> {
        let core = self.core.upgrade().ok_or(FormaError::Disposed)?;
        if let Some(phase) = core.write_guard.get() {
            return Err(FormaError::GuardViolation(phase));
        }
        let rc = core.slot_rc(self.key)?;
        let changed = {
            let mut node = rc
                .try_borrow_mut()
                .map_err(|_| core.cycle_error(Some(self.key)))?;
            if node.disposed {
                return Err(FormaError::Disposed);
            }
            let changed = match (node.eq_fn, node.value.as_deref()) {
                (Some(eq), Some(old)) => !eq(old, &value),
                _ => true,
            };
            if changed {
                if core.flushing.get() {
                    let mut state = core.state.borrow_mut();
                    if !state.flush_undo.iter().any(|entry| entry.key == self.key) {
                        state.flush_undo.push(FlushUndoEntry {
                            key: self.key,
                            value: node.value.take(),
                            version: node.version,
                        });
                    }
                }
                node.value = Some(Box::new(value));
                node.version = node.version.wrapping_add(1);
            }
            changed
        };
        if changed {
            core.mark_check_downstream(self.key);
        }
        Ok(changed)
    }
}

/// Memo 句柄（ADR-013）：跨图读取返回 `Disposed`。`Check` 态先做上游版本回溯,可整棵剪枝。
pub struct Memo<T> {
    core: alloc::rc::Weak<GraphCore>,
    key: Rid,
    _marker: PhantomData<fn() -> T>,
}

impl<T> Clone for Memo<T> {
    fn clone(&self) -> Self {
        Self {
            core: self.core.clone(),
            key: self.key,
            _marker: PhantomData,
        }
    }
}

impl<T> Memo<T>
where
    T: Clone + 'static,
{
    /// 读值:`Check/Dirty` 时先拉取上游再按需重算。
    pub fn get(&self, ctx: &ReactiveContext) -> Result<T, FormaError> {
        ctx.read(&self.core, self.key, NodeTag::Memo)
    }
}

/// Effect 句柄:副作用节点,仅在 [`ReactiveGraph::flush`] 中运行。
pub struct Effect {
    core: alloc::rc::Weak<GraphCore>,
    key: Rid,
}

impl Clone for Effect {
    fn clone(&self) -> Self {
        Self {
            core: self.core.clone(),
            key: self.key,
        }
    }
}

pub(crate) struct OwnerCell {
    graph: alloc::rc::Weak<GraphCore>,
    depth: u32,
    pub(crate) parent: Option<alloc::rc::Weak<OwnerCell>>,
    children: RefCell<Vec<Rc<OwnerCell>>>,
    nodes: RefCell<Vec<(Rid, NodeRef)>>,
    pub(crate) env_slots: RefCell<BTreeMap<crate::env::EnvKeyId, crate::env::EnvSlot>>,
    pub(crate) disposed: Cell<bool>,
}

/// 所有者:生命周期单元。`dispose()` 递归回收子 Owner 与全部节点,
/// 双向摘边、槽位回收(代龄 +1),此后旧句柄一律 `Err(Disposed)`。
pub struct Owner {
    pub(crate) core: Rc<OwnerCell>,
}

impl Clone for Owner {
    fn clone(&self) -> Self {
        Self {
            core: self.core.clone(),
        }
    }
}

impl Owner {
    /// 子 Owner(父 dispose 时级联)。
    pub fn child(&self) -> Result<Owner, FormaError> {
        if self.core.disposed.get() {
            return Err(FormaError::Disposed);
        }
        let child = Rc::new(OwnerCell {
            graph: self.core.graph.clone(),
            depth: self.core.depth.saturating_add(1),
            parent: Some(Rc::downgrade(&self.core)),
            children: RefCell::new(Vec::new()),
            nodes: RefCell::new(Vec::new()),
            env_slots: RefCell::new(BTreeMap::new()),
            disposed: Cell::new(false),
        });
        self.core.children.borrow_mut().push(child.clone());
        Ok(Owner { core: child })
    }

    /// 获取当前 Owner 绑定的环境作用域句柄。
    #[must_use]
    pub fn env(&self) -> crate::env::EnvironmentScope {
        crate::env::EnvironmentScope::new(self.clone())
    }

    /// 是否已释放。
    #[must_use]
    pub fn is_disposed(&self) -> bool {
        self.core.disposed.get()
    }

    /// 新建源 Signal(初值即当前值,version 从 0 起)。
    pub fn signal<T>(&self, initial: T) -> Result<Signal<T>, FormaError>
    where
        T: PartialEq + Clone + 'static,
    {
        let core = self.core.graph.upgrade().ok_or(FormaError::Disposed)?;
        if self.core.disposed.get() {
            return Err(FormaError::Disposed);
        }
        let key = core.alloc_slot(SlotNode {
            key: Rid {
                index: 0,
                generation: 0,
            },
            tag: NodeTag::Source,
            state: NodeState::Clean,
            version: 0,
            owner_depth: self.core.depth,
            creation_seq: core.next_creation_seq(),
            disposed: false,
            in_dirty_queue: false,
            compute: None,
            eq_fn: Some(eq_typed::<T>),
            value: Some(Box::new(initial)),
        });
        self.core.nodes.borrow_mut().push((key, core.slot_rc(key)?));
        Ok(Signal {
            core: Rc::downgrade(&core),
            key,
            _marker: PhantomData,
        })
    }

    /// 新建 Memo(惰性;首次读取才计算,创建即 Dirty)。
    pub fn memo<T, F>(&self, mut compute: F) -> Result<Memo<T>, FormaError>
    where
        T: PartialEq + Clone + 'static,
        F: FnMut(&ReactiveContext) -> Result<T, FormaError> + 'static,
    {
        let core = self.core.graph.upgrade().ok_or(FormaError::Disposed)?;
        if self.core.disposed.get() {
            return Err(FormaError::Disposed);
        }
        let compute_fn: ComputeFn =
            Box::new(move |ctx: &ReactiveContext, old: Option<&dyn Any>| {
                let new_value = compute(ctx)?;
                let changed = old
                    .and_then(|v| v.downcast_ref::<T>())
                    .is_none_or(|prev| prev != &new_value);
                if changed {
                    Ok((true, Some(Box::new(new_value) as Box<dyn Any>)))
                } else {
                    Ok((false, None))
                }
            });
        let key = core.alloc_slot(SlotNode {
            key: Rid {
                index: 0,
                generation: 0,
            },
            tag: NodeTag::Memo,
            state: NodeState::Dirty,
            version: 0,
            owner_depth: self.core.depth,
            creation_seq: core.next_creation_seq(),
            disposed: false,
            in_dirty_queue: false,
            compute: Some(compute_fn),
            eq_fn: None,
            value: None,
        });
        self.core.nodes.borrow_mut().push((key, core.slot_rc(key)?));
        Ok(Memo {
            core: Rc::downgrade(&core),
            key,
            _marker: PhantomData,
        })
    }

    /// 新建 Effect(创建即 Dirty,首次 `flush` 运行)。
    pub fn effect<F>(&self, mut run: F) -> Result<Effect, FormaError>
    where
        F: FnMut(&ReactiveContext) -> Result<(), FormaError> + 'static,
    {
        let core = self.core.graph.upgrade().ok_or(FormaError::Disposed)?;
        if self.core.disposed.get() {
            return Err(FormaError::Disposed);
        }
        let compute_fn: ComputeFn =
            Box::new(move |ctx: &ReactiveContext, _old: Option<&dyn Any>| {
                run(ctx)?;
                Ok((true, None))
            });
        let key = core.alloc_slot(SlotNode {
            key: Rid {
                index: 0,
                generation: 0,
            },
            tag: NodeTag::Effect,
            state: NodeState::Dirty,
            version: 0,
            owner_depth: self.core.depth,
            creation_seq: core.next_creation_seq(),
            disposed: false,
            in_dirty_queue: true,
            compute: Some(compute_fn),
            eq_fn: None,
            value: None,
        });
        self.core.nodes.borrow_mut().push((key, core.slot_rc(key)?));
        Ok(Effect {
            core: Rc::downgrade(&core),
            key,
        })
    }

    /// 递归释放:子 Owner 先行;节点逐个双向摘边、清载荷、槽位回收。
    /// 图已释放时仍继续释放全部子 Owner 并清空各级 `env_slots`,最后返回首个错误。
    pub fn dispose(&self) -> Result<(), FormaError> {
        if self.core.disposed.get() {
            return Ok(());
        }
        self.core.disposed.set(true);
        let children: Vec<Rc<OwnerCell>> = self.core.children.borrow_mut().drain(..).collect();
        let mut first_err: Option<FormaError> = None;
        for child in children {
            if let Err(err) = (Owner { core: child }).dispose()
                && first_err.is_none()
            {
                first_err = Some(err);
            }
        }
        let result = if let Some(core) = self.core.graph.upgrade() {
            let nodes: Vec<(Rid, NodeRef)> = self.core.nodes.borrow_mut().drain(..).collect();
            for (key, rc) in nodes {
                if let Ok(mut node) = rc.try_borrow_mut() {
                    finalize_disposed_node(&mut node);
                    drop(node);
                    core.free_slot(key);
                } else {
                    // Self-dispose while `pull_inner` holds `RefMut`: defer until it releases.
                    core.queue_deferred_dispose(key);
                }
            }
            Ok(())
        } else {
            Err(FormaError::Disposed)
        };
        self.core.env_slots.borrow_mut().clear();
        if let Some(parent) = self.core.parent.as_ref().and_then(Weak::upgrade)
            && let Ok(mut siblings) = parent.children.try_borrow_mut()
        {
            siblings.retain(|c| !Rc::ptr_eq(c, &self.core));
        }
        first_err.map_or(result, Err)
    }
}

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used, clippy::expect_used)]
    use super::*;
    use alloc::rc::Rc;
    use core::cell::{Cell, RefCell};

    fn matches_cycle(e: &FormaError) -> bool {
        matches!(e, FormaError::ReactiveCycleDetected { .. })
    }

    #[test]
    fn signal_rejects_same_slot_in_another_graph() {
        let a = ReactiveGraph::new();
        let b = ReactiveGraph::new();
        let signal = a.owner().signal(11).unwrap();
        let _other = b.owner().signal(22).unwrap();
        assert_eq!(signal.get(&b.context()), Err(FormaError::Disposed));
    }

    #[test]
    fn memo_rejects_same_slot_in_another_graph() {
        let a = ReactiveGraph::new();
        let b = ReactiveGraph::new();
        let memo = a.owner().memo(|_| Ok(31)).unwrap();
        let _other = b.owner().memo(|_| Ok(42)).unwrap();
        assert_eq!(memo.get(&b.context()), Err(FormaError::Disposed));
    }

    #[test]
    fn set_marks_and_flush_runs_effect_once() {
        let g = ReactiveGraph::new();
        let o = g.owner();
        let s = o.signal(0i32).unwrap();
        let ran = Rc::new(Cell::new(0u32));
        let seen = Rc::new(RefCell::new(None::<i32>));
        let (r1, s1, s2) = (ran.clone(), seen.clone(), s.clone());
        let _eff = o
            .effect(move |ctx| {
                r1.set(r1.get() + 1);
                *s1.borrow_mut() = Some(s2.get(ctx)?);
                Ok(())
            })
            .unwrap();
        assert_eq!(g.flush(), Ok(()));
        assert_eq!(ran.get(), 1);
        assert_eq!(*seen.borrow(), Some(0));
        s.set(1).unwrap();
        assert_eq!(g.flush(), Ok(()));
        assert_eq!(ran.get(), 2);
        assert_eq!(*seen.borrow(), Some(1));
    }

    #[test]
    fn diamond_dependency_evaluates_each_node_once() {
        let g = ReactiveGraph::new();
        let o = g.owner();
        let ctx = g.context();
        let a = o.signal(1i32).unwrap();
        let bc = Rc::new(Cell::new(0u32));
        let (b_count, c_count) = (bc.clone(), bc.clone());
        let a2 = a.clone();
        let b = o
            .memo(move |ctx| {
                b_count.set(b_count.get() + 1);
                Ok(a2.get(ctx)? + 1)
            })
            .unwrap();
        let a3 = a.clone();
        let c = o
            .memo(move |ctx| {
                c_count.set(c_count.get() + 1);
                Ok(a3.get(ctx)? * 10)
            })
            .unwrap();
        let log = Rc::new(RefCell::new(Vec::<i32>::new()));
        let (b2, c2, log2) = (b.clone(), c.clone(), log.clone());
        let _d = o
            .effect(move |ctx| {
                let sum = b2.get(ctx)? + c2.get(ctx)?;
                log2.borrow_mut().push(sum);
                Ok(())
            })
            .unwrap();
        g.flush().unwrap();
        assert_eq!(bc.get(), 2, "B、C 各算一次");
        assert_eq!(*log.borrow(), vec![12]);
        a.set(2).unwrap();
        g.flush().unwrap();
        assert_eq!(bc.get(), 4, "再次冲刷仍各一次");
        assert_eq!(*log.borrow(), vec![12, 23]);
        assert_eq!(b.get(&ctx).unwrap(), 3);
    }

    #[test]
    fn memo_skips_downstream_when_output_equal() {
        let g = ReactiveGraph::new();
        let o = g.owner();
        let ctx = g.context();
        let a = o.signal(1i32).unwrap();
        let mc = Rc::new(Cell::new(0u32));
        let m1 = mc.clone();
        let a1 = a.clone();
        let m = o
            .memo(move |ctx| {
                m1.set(m1.get() + 1);
                Ok(a1.get(ctx)? % 2)
            })
            .unwrap();
        let ec = Rc::new(Cell::new(0u32));
        let (e1, mm) = (ec.clone(), m.clone());
        let _e = o
            .effect(move |ctx| {
                e1.set(e1.get() + 1);
                let _v = mm.get(ctx)?;
                Ok(())
            })
            .unwrap();
        g.flush().unwrap();
        assert_eq!(mc.get(), 1);
        assert_eq!(ec.get(), 1);
        a.set(3).unwrap();
        g.flush().unwrap();
        assert_eq!(mc.get(), 2, "M 重算(上游变了)");
        assert_eq!(ec.get(), 1, "输出未变,下游 Effect 被剪枝");
        assert_eq!(m.get(&ctx).unwrap(), 1);
    }

    #[test]
    fn multiple_writes_before_flush_trigger_single_pass() {
        let g = ReactiveGraph::new();
        let o = g.owner();
        let s = o.signal(0i32).unwrap();
        let ran = Rc::new(Cell::new(0u32));
        let s2 = s.clone();
        let r = ran.clone();
        let _e = o
            .effect(move |ctx| {
                r.set(r.get() + 1);
                let _ = s2.get(ctx)?;
                Ok(())
            })
            .unwrap();
        s.set(1).unwrap();
        s.set(2).unwrap();
        g.flush().unwrap();
        assert_eq!(ran.get(), 1, "两次写合并为一次冲刷");
        let ctx = g.context();
        assert_eq!(s.get(&ctx).unwrap(), 2);
    }

    #[test]
    fn self_referential_memos_report_cycle() {
        let g = ReactiveGraph::new();
        let o = g.owner();
        let cell: Rc<RefCell<Option<Memo<i32>>>> = Rc::new(RefCell::new(None));
        let c2 = cell.clone();
        let m = o
            .memo(move |ctx| {
                let inner = c2.borrow().clone().ok_or(FormaError::Disposed)?;
                inner.get(ctx)
            })
            .unwrap();
        *cell.borrow_mut() = Some(m.clone());
        let ctx = g.context();
        let err = m.get(&ctx).unwrap_err();
        assert!(matches_cycle(&err));
        assert!(!g.drain_errors().is_empty(), "循环错误已记录");
    }

    // 规范 §4.2:熔断必须携带完整依赖环节点链(自环链=[自身,自身],首尾相接)。
    #[test]
    fn cycle_error_carries_dependency_chain() {
        let g = ReactiveGraph::new();
        let o = g.owner();
        let cell: Rc<RefCell<Option<Memo<i32>>>> = Rc::new(RefCell::new(None));
        let c2 = cell.clone();
        let m = o
            .memo(move |ctx| {
                let inner = c2.borrow().clone().ok_or(FormaError::Disposed)?;
                inner.get(ctx)
            })
            .unwrap();
        *cell.borrow_mut() = Some(m.clone());
        let ctx = g.context();
        let err = m.get(&ctx).unwrap_err();
        let FormaError::ReactiveCycleDetected { cycle } = err else {
            panic!("expected ReactiveCycleDetected, got {err}");
        };
        assert_eq!(cycle, vec![0, 0], "链=[在算栈M, 环尖M]");
        assert_eq!(cycle.first(), cycle.last(), "首尾相接即闭环");
    }

    #[test]
    fn effect_write_loop_hits_depth_fuse() {
        let g = ReactiveGraph::new();
        let o = g.owner();
        let s = o.signal(0i32).unwrap();
        let s2 = s.clone();
        let _e = o
            .effect(move |ctx| {
                let v = s2.get(ctx)?;
                s2.set(v + 1)?;
                Ok(())
            })
            .unwrap();
        let err = g.flush().unwrap_err();
        assert!(matches_cycle(&err));
        // 写循环熔断链:末轮仍脏的 Effect 槽位集合(signal 占 0,自写 Effect 占 1)。
        let FormaError::ReactiveCycleDetected { cycle } = &err else {
            panic!("expected ReactiveCycleDetected");
        };
        assert_eq!(cycle, &[1]);
        assert!(!g.drain_errors().is_empty());
    }

    #[test]
    fn write_during_render_guard_rejected() {
        let g = ReactiveGraph::new();
        let o = g.owner();
        let s = o.signal(1i32).unwrap();
        g.set_write_guard(Some(FramePhase::LayoutTextCoPass));
        let err = s.set(2).unwrap_err();
        assert_eq!(
            err,
            FormaError::GuardViolation(FramePhase::LayoutTextCoPass)
        );
        g.set_write_guard(None);
        assert!(s.set(3).unwrap());
    }

    #[test]
    fn reactive_cycle_rolls_back_frame_state_and_reports_error() {
        let g = ReactiveGraph::new();
        let o = g.owner();
        let ctx = g.context();
        let s = o.signal(0i32).unwrap();
        let s2 = s.clone();
        let _looping = o
            .effect(move |ctx| {
                let v = s2.get(ctx)?;
                s2.set(v + 1)?;
                Ok(())
            })
            .unwrap();
        let err = g.flush().unwrap_err();
        assert!(matches_cycle(&err));
        assert_eq!(s.get(&ctx).unwrap(), 0, "熔断必须将本帧写入的信号回滚至 0");

        // 下一合法帧可正常运行。
        let ok_sig = o.signal(10i32).unwrap();
        let observed = Rc::new(Cell::new(0i32));
        let (ok_sig2, obs2) = (ok_sig.clone(), observed.clone());
        let _ok_eff = o
            .effect(move |ctx| {
                obs2.set(ok_sig2.get(ctx)?);
                Ok(())
            })
            .unwrap();
        assert_eq!(g.flush(), Ok(()));
        assert_eq!(observed.get(), 10);
        ok_sig.set(42).unwrap();
        assert_eq!(g.flush(), Ok(()));
        assert_eq!(observed.get(), 42);
    }

    #[test]
    fn flush_orders_effects_topologically_across_slot_reuse() {
        let g = ReactiveGraph::new();
        let root = g.owner();
        let child = root.child().unwrap();
        let log = Rc::new(RefCell::new(Vec::<&'static str>::new()));

        // Occupy slot 0 with a dummy effect, then free it so the child effect reuses slot 0.
        let temp = root.child().unwrap();
        let _dummy = temp.effect(|_| Ok(())).unwrap();
        let s = root.signal(0i32).unwrap();
        let (s_parent, log_parent) = (s.clone(), log.clone());
        let _parent_eff = root
            .effect(move |ctx| {
                let _ = s_parent.get(ctx)?;
                log_parent.borrow_mut().push("parent");
                Ok(())
            })
            .unwrap();
        temp.dispose().unwrap();

        let (s_child, log_child) = (s.clone(), log.clone());
        let child_eff = child
            .effect(move |ctx| {
                let _ = s_child.get(ctx)?;
                log_child.borrow_mut().push("child");
                Ok(())
            })
            .unwrap();
        assert_eq!(child_eff.key.index, 0, "子 Effect 确实复用了更早的槽位 0");

        g.flush().unwrap();
        assert_eq!(*log.borrow(), vec!["parent", "child"]);

        log.borrow_mut().clear();
        s.set(1).unwrap();
        g.flush().unwrap();
        assert_eq!(*log.borrow(), vec!["parent", "child"]);
    }

    #[test]
    fn panicking_effect_is_isolated_and_recorded() {
        let g = ReactiveGraph::new();
        let o = g.owner();
        let s = o.signal(1i32).unwrap();
        let s2 = s.clone();
        let bad_owner = o.child().unwrap();
        let _e = bad_owner
            .effect(move |ctx| {
                let _ = s2.get(ctx)?;
                panic!("boom");
            })
            .unwrap();
        assert_eq!(g.flush(), Err(FormaError::ReactiveComputeFailed));
        assert!(
            g.drain_errors()
                .iter()
                .any(|e| matches!(e, FormaError::ReactiveComputeFailed)),
            "panic 已隔离并记录"
        );
        bad_owner.dispose().unwrap();
        s.set(2).unwrap();
        assert!(g.flush().is_ok(), "图持续可用");
    }

    #[test]
    fn reentrant_flush_bails_without_clearing_outer_flush_state() {
        let g = ReactiveGraph::new();
        let o = g.owner();
        let s = o.signal(0i32).unwrap();
        let inner_err = Rc::new(RefCell::new(None::<FormaError>));
        let outer_still_flushing = Rc::new(Cell::new(false));
        let undo_kept = Rc::new(Cell::new(false));
        let (g_inner, s_inner, err_slot, flushing_flag, undo_flag) = (
            g.clone(),
            s.clone(),
            inner_err.clone(),
            outer_still_flushing.clone(),
            undo_kept.clone(),
        );
        let _eff = o
            .effect(move |_| {
                s_inner.set(42)?;
                *err_slot.borrow_mut() = g_inner.flush().err();
                flushing_flag.set(g_inner.core.flushing.get());
                undo_flag.set(!g_inner.core.state.borrow().flush_undo.is_empty());
                Ok(())
            })
            .unwrap();

        assert_eq!(g.flush(), Ok(()));
        assert!(
            matches!(
                *inner_err.borrow(),
                Some(FormaError::ReactiveCycleDetected { .. })
            ),
            "re-entrant flush must report ReactiveCycleDetected"
        );
        assert!(
            outer_still_flushing.get(),
            "outer flushing flag must remain true"
        );
        assert!(
            undo_kept.get(),
            "outer flush_undo snapshots must remain intact"
        );
        assert!(
            !g.core.flushing.get(),
            "outer FlushGuard clears flag on exit"
        );
    }

    #[test]
    fn cycle_rollback_preserves_unrelated_pre_flush_dirty_sibling() {
        let g = ReactiveGraph::new();
        let o = g.owner();
        let bad_owner = o.child().unwrap();
        let sibling_owner = o.child().unwrap();

        let cell: Rc<RefCell<Option<Memo<i32>>>> = Rc::new(RefCell::new(None));
        let c2 = cell.clone();
        let self_memo = bad_owner
            .memo(move |ctx| {
                let inner = c2.borrow().clone().ok_or(FormaError::Disposed)?;
                inner.get(ctx)
            })
            .unwrap();
        *cell.borrow_mut() = Some(self_memo.clone());

        let sibling_ran = Rc::new(Cell::new(0u32));
        let _bad = bad_owner
            .effect(move |ctx| {
                let _ = self_memo.get(ctx)?;
                Ok(())
            })
            .unwrap();
        let ran = sibling_ran.clone();
        let _sibling = sibling_owner
            .effect(move |_| {
                ran.set(ran.get() + 1);
                Ok(())
            })
            .unwrap();

        assert!(matches_cycle(&g.flush().unwrap_err()));
        assert_eq!(sibling_ran.get(), 0);

        bad_owner.dispose().unwrap();
        assert_eq!(g.flush(), Ok(()));
        assert_eq!(
            sibling_ran.get(),
            1,
            "unrelated pre-flush dirty sibling must stay queued after cycle rollback"
        );
    }

    #[test]
    fn rollback_flush_matches_generational_rid_after_slot_reuse() {
        let g = ReactiveGraph::new();
        let o1 = g.owner();
        let o2 = g.owner();
        let eff1 = o1.effect(|_| Ok(())).unwrap();
        let old_rid = eff1.key;
        o1.dispose().unwrap();

        let ran = Rc::new(Cell::new(0u32));
        let r = ran.clone();
        let eff2 = o2
            .effect(move |_| {
                r.set(r.get() + 1);
                Ok(())
            })
            .unwrap();
        assert_eq!(eff2.key.index, old_rid.index);
        assert_ne!(eff2.key.generation, old_rid.generation);

        g.core.rollback_flush(&[old_rid]);
        assert_eq!(g.flush(), Ok(()));
        assert_eq!(
            ran.get(),
            1,
            "stale Rid must not clean or dequeue a reused slot's new Effect"
        );
    }

    #[test]
    fn failing_effect_preserves_sibling_dirty_effect_for_next_flush() {
        let g = ReactiveGraph::new();
        let o = g.owner();
        let bad_owner = o.child().unwrap();
        let sibling_ran = Rc::new(Cell::new(0u32));
        // Both siblings share `owner_depth`, so `_bad` (lower creation_seq) runs first.
        let _bad = bad_owner
            .effect(|_| Err(FormaError::ReactiveComputeFailed))
            .unwrap();
        let sibling_owner = o.child().unwrap();
        let ran = sibling_ran.clone();
        let _sibling = sibling_owner
            .effect(move |_| {
                ran.set(ran.get() + 1);
                Ok(())
            })
            .unwrap();

        assert_eq!(g.flush(), Err(FormaError::ReactiveComputeFailed));
        bad_owner.dispose().unwrap();
        assert_eq!(sibling_ran.get(), 0);
        assert_eq!(g.flush(), Ok(()));
        assert_eq!(sibling_ran.get(), 1);
    }

    #[test]
    fn flush_propagates_effect_pull_errors() {
        let g = ReactiveGraph::new();
        let o = g.owner();
        let _e = o
            .effect(|_| Err(FormaError::ReactiveComputeFailed))
            .unwrap();
        assert_eq!(g.flush(), Err(FormaError::ReactiveComputeFailed));
        assert_eq!(g.drain_errors(), vec![FormaError::ReactiveComputeFailed]);
    }

    #[test]
    fn memo_error_keeps_last_good_value() {
        let g = ReactiveGraph::new();
        let o = g.owner();
        let ctx = g.context();
        let a = o.signal(5i32).unwrap();
        let a2 = a.clone();
        let m = o
            .memo(move |ctx| {
                let v = a2.get(ctx)?;
                if v == 0 {
                    Err(FormaError::ReactiveComputeFailed)
                } else {
                    Ok(v * 2)
                }
            })
            .unwrap();
        assert_eq!(m.get(&ctx).unwrap(), 10);
        a.set(0).unwrap();
        assert_eq!(m.get(&ctx), Err(FormaError::ReactiveComputeFailed));
        assert!(
            g.drain_errors()
                .iter()
                .any(|e| matches!(e, FormaError::ReactiveComputeFailed))
        );
        a.set(7).unwrap();
        assert_eq!(m.get(&ctx).unwrap(), 14, "恢复后拿到新好值");
    }

    #[test]
    fn dispose_owner_stops_effect_and_rejects_handles() {
        let g = ReactiveGraph::new();
        let o = g.owner();
        let ctx = g.context();
        let s = o.signal(1i32).unwrap();
        let m = o.memo::<i32, _>(|_ctx| Ok(1)).unwrap();
        let ran = Rc::new(Cell::new(0u32));
        let s2 = s.clone();
        let r = ran.clone();
        let _e = o
            .effect(move |ctx| {
                r.set(r.get() + 1);
                let _ = s2.get(ctx)?;
                Ok(())
            })
            .unwrap();
        g.flush().unwrap();
        assert_eq!(ran.get(), 1);
        assert_eq!(m.get(&ctx).unwrap(), 1);
        o.dispose().unwrap();
        g.flush().unwrap();
        assert_eq!(ran.get(), 1, "dispose 后 Effect 不再运行");
        assert!(matches!(s.set(5), Err(FormaError::Disposed)));
        assert!(
            matches!(m.get(&ctx), Err(FormaError::Disposed)),
            "memo 句柄同样失效"
        );
        assert!(o.is_disposed());
    }

    #[test]
    fn disposed_slot_is_reusable_and_handles_stay_typed() {
        let g = ReactiveGraph::new();
        let o1 = g.owner();
        let ctx = g.context();
        let s1 = o1.signal::<i32>(1).unwrap();
        let key1 = s1.key;
        o1.dispose().unwrap();
        let o2 = g.owner();
        let s2 = o2
            .signal::<alloc::string::String>(alloc::string::String::from("x"))
            .unwrap();
        assert_eq!(s2.key.index, key1.index, "槽位复用");
        assert_ne!(s2.key.generation, key1.generation, "代龄已更新");
        assert!(matches!(s1.set(2), Err(FormaError::Disposed)));
        s2.set(alloc::string::String::from("y")).unwrap();
        assert_eq!(s2.get(&ctx).unwrap(), alloc::string::String::from("y"));
    }

    #[test]
    fn memo_retracks_dependencies_after_branch_switch() {
        let g = ReactiveGraph::new();
        let o = g.owner();
        let ctx = g.context();
        let cond = o.signal(true).unwrap();
        let a = o.signal(10i32).unwrap();
        let b = o.signal(20i32).unwrap();
        let mc = Rc::new(Cell::new(0u32));
        let (m1, cond2, a2, b2) = (mc.clone(), cond.clone(), a.clone(), b.clone());
        let m = o
            .memo(move |ctx| {
                m1.set(m1.get() + 1);
                if cond2.get(ctx)? {
                    Ok(a2.get(ctx)?)
                } else {
                    Ok(b2.get(ctx)?)
                }
            })
            .unwrap();
        assert_eq!(m.get(&ctx).unwrap(), 10);
        assert_eq!(mc.get(), 1);
        cond.set(false).unwrap();
        a.set(100).unwrap();
        assert_eq!(m.get(&ctx).unwrap(), 20, "分支切换后读 b");
        assert_eq!(mc.get(), 2);
        a.set(200).unwrap();
        assert_eq!(m.get(&ctx).unwrap(), 20, "a 已不在依赖集,不触发重算");
        assert_eq!(mc.get(), 2);
        b.set(50).unwrap();
        assert_eq!(m.get(&ctx).unwrap(), 50);
        assert_eq!(mc.get(), 3);
    }

    #[test]
    fn dispose_after_graph_drop_disposes_all_children_and_clears_env_slots() {
        let g = ReactiveGraph::new();
        let parent = g.owner();
        let child_a = parent.child().unwrap();
        let child_b = parent.child().unwrap();
        let _ = parent
            .env()
            .provide(&crate::env::ENV_DENSITY, crate::env::Density::Compact)
            .unwrap();
        let _ = child_a
            .env()
            .provide(&crate::env::ENV_DENSITY, crate::env::Density::Spacious)
            .unwrap();
        let _ = child_b
            .env()
            .provide(&crate::env::ENV_DENSITY, crate::env::Density::Comfortable)
            .unwrap();

        drop(g);

        assert_eq!(parent.dispose(), Err(FormaError::Disposed));
        assert!(parent.is_disposed());
        assert!(child_a.is_disposed());
        assert!(child_b.is_disposed());
        assert!(parent.core.env_slots.borrow().is_empty());
        assert!(child_a.core.env_slots.borrow().is_empty());
        assert!(child_b.core.env_slots.borrow().is_empty());
    }

    #[test]
    fn check_write_guard_matches_active_frame_phase() {
        let g = ReactiveGraph::new();
        assert_eq!(g.check_write_guard(), Ok(()));
        g.set_write_guard(Some(FramePhase::LayoutTextCoPass));
        assert_eq!(
            g.check_write_guard(),
            Err(FormaError::GuardViolation(FramePhase::LayoutTextCoPass))
        );
        g.set_write_guard(None);
        assert_eq!(g.check_write_guard(), Ok(()));
    }

    #[test]
    fn owner_dispose_releases_child_from_parent_without_leaking() {
        let g = ReactiveGraph::new();
        let root = g.owner();
        let child = root.child().unwrap();
        let grandchild = child.child().unwrap();
        let weak_child = Rc::downgrade(&child.core);
        let weak_grandchild = Rc::downgrade(&grandchild.core);
        assert_eq!(root.core.children.borrow().len(), 1);

        child.dispose().unwrap();
        assert!(child.is_disposed());
        assert!(grandchild.is_disposed());
        drop(grandchild);
        drop(child);

        assert!(
            weak_grandchild.upgrade().is_none(),
            "grandchild OwnerCell must drop immediately on child dispose"
        );
        assert!(
            weak_child.upgrade().is_none(),
            "child OwnerCell must drop immediately without leaking on root"
        );
        assert!(root.core.children.borrow().is_empty());
    }

    #[test]
    fn self_disposing_effect_defers_cleanup_without_panic_or_slot_leak() {
        let g = ReactiveGraph::new();
        let root = g.owner();
        let child = root.child().unwrap();
        let child_for_effect = child.clone();
        let sibling_ran = Rc::new(Cell::new(false));
        let sibling_ran_c = sibling_ran.clone();
        let disposed_key = Rc::new(Cell::new(None::<Rid>));
        let e = child
            .effect(move |_| {
                child_for_effect.dispose()?;
                Ok(())
            })
            .unwrap();
        disposed_key.set(Some(e.key));
        let _sibling = root
            .effect(move |_| {
                sibling_ran_c.set(true);
                Ok(())
            })
            .unwrap();

        assert_eq!(g.flush(), Ok(()));
        assert!(child.is_disposed());
        assert!(sibling_ran.get(), "sibling effect must still run");
        assert!(
            g.core.state.borrow().deferred_dispose.is_empty(),
            "deferred_dispose must be drained on exit from pull_inner"
        );
        let key = disposed_key.get().unwrap();
        assert!(
            g.core.topo.borrow().free.contains(&key.index),
            "disposed effect slot must be returned to free list"
        );
        let fresh = root.signal(42i32).unwrap();
        assert_eq!(fresh.key.index, key.index, "freed slot must be reusable");
        assert_ne!(fresh.key.generation, key.generation);
    }

    #[test]
    fn self_disposing_memo_returns_disposed_and_frees_slot() {
        let g = ReactiveGraph::new();
        let root = g.owner();
        let ctx = g.context();
        let child = root.child().unwrap();
        let child_c = child.clone();
        let m = child
            .memo::<i32, _>(move |_| {
                child_c.dispose()?;
                Ok(7)
            })
            .unwrap();
        let key = m.key;

        assert_eq!(m.get(&ctx), Err(FormaError::Disposed));
        assert!(child.is_disposed());
        assert!(g.core.state.borrow().deferred_dispose.is_empty());
        assert!(g.core.topo.borrow().free.contains(&key.index));
        assert_eq!(m.get(&ctx), Err(FormaError::Disposed));
    }

    #[test]
    fn memo_error_and_panic_stay_dirty_for_retry() {
        let g = ReactiveGraph::new();
        let o = g.owner();
        let ctx = g.context();
        let attempts = Rc::new(Cell::new(0u32));
        let attempts_c = attempts.clone();
        let m_err = o
            .memo(move |_| {
                let n = attempts_c.get() + 1;
                attempts_c.set(n);
                if n == 1 {
                    Err(FormaError::ReactiveComputeFailed)
                } else {
                    Ok(n as i32 * 10)
                }
            })
            .unwrap();
        assert_eq!(m_err.get(&ctx), Err(FormaError::ReactiveComputeFailed));
        assert_eq!(
            m_err.get(&ctx),
            Ok(20),
            "errored memo must stay Dirty and re-evaluate on next read"
        );
        assert_eq!(attempts.get(), 2);

        #[cfg(feature = "std")]
        {
            let p_attempts = Rc::new(Cell::new(0u32));
            let p_c = p_attempts.clone();
            let m_panic = o
                .memo(move |_| {
                    let n = p_c.get() + 1;
                    p_c.set(n);
                    assert!(n > 1, "boom once");
                    Ok(99i32)
                })
                .unwrap();
            assert_eq!(m_panic.get(&ctx), Err(FormaError::ReactiveComputeFailed));
            assert_eq!(
                m_panic.get(&ctx),
                Ok(99),
                "panicking memo must stay Dirty and re-evaluate on next read"
            );
            assert_eq!(p_attempts.get(), 2);
        }
    }

    #[test]
    fn check_cascade_does_not_falsely_downgrade_freshly_pulled_chain() {
        let g = ReactiveGraph::new();
        let o = g.owner();
        let s = o.signal(1i32).unwrap();
        let s_c = s.clone();
        let m1 = o.memo(move |ctx| Ok(s_c.get(ctx)? * 2)).unwrap();
        let m1_c = m1.clone();
        let m2 = o.memo(move |ctx| Ok(m1_c.get(ctx)? + 1)).unwrap();
        let m2_c = m2.clone();
        let seen = Rc::new(Cell::new(0i32));
        let seen_c = seen.clone();
        let runs = Rc::new(Cell::new(0u32));
        let runs_c = runs.clone();
        let _e = o
            .effect(move |ctx| {
                seen_c.set(m2_c.get(ctx)?);
                runs_c.set(runs_c.get() + 1);
                Ok(())
            })
            .unwrap();

        g.flush().unwrap();
        assert_eq!(seen.get(), 3);
        assert_eq!(runs.get(), 1);

        s.set(5).unwrap();
        g.flush().unwrap();
        assert_eq!(seen.get(), 11);
        assert_eq!(runs.get(), 2);
        assert!(g.core.state.borrow().pending.is_empty());
        assert!(
            g.core.topo.borrow().dirty_effects.is_empty(),
            "freshly pulled effect chain must stay Clean without extra Check enqueue"
        );
    }
}
