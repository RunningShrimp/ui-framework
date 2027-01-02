//! 零借用生命周期(`<'a>`)的 DSL v2 响应式与回调上下文(`SPEC-V2-02` §4.1)。
//!
//! [`ViewContext`] 以值语义共享 [`ReactiveGraph`],将临时渲染期回调与持久命令/
//! 动作处理器分离存储,并直接委托内核的 P3–P7 写守卫(`check_write_guard`)。

use std::cell::{Cell, RefCell};
use std::rc::Rc;

use forma_kernel::{
    CommandId, Effect, EnvKey, EnvironmentScope, FormaError, Memo, Owner, ReactiveContext,
    ReactiveGraph, RiskTier, Signal,
};
use forma_runtime::CallbackId;

type CallbackFn = Box<dyn FnMut()>;

/// 已注册 Agent 动作的元数据快照(供宿主 / `CommandRegistry` 投影与 HITL 审批接入)。
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct AgentActionMeta {
    /// 由动作名经 FNV-1a 64-bit 派生的稳定命令标识。
    pub id: CommandId,
    /// 机器可读唯一动作名。
    pub name: String,
    /// 人类/AI 可读的动作描述。
    pub description: String,
    /// 风险分级(`RiskTier::Destructive` 必挂 HITL 审批闸门)。
    pub risk: RiskTier,
}

#[inline(never)]
fn find_u64_idx<T>(entries: &[(u64, T)], key: u64) -> Result<usize, usize> {
    entries.binary_search_by_key(&key, |(k, _)| *k)
}

fn upsert_u64<T>(entries: &mut Vec<(u64, T)>, key: u64, val: T) {
    match find_u64_idx(entries, key) {
        Ok(idx) => {
            entries[idx].1 = val;
        }
        Err(idx) => entries.insert(idx, (key, val)),
    }
}

fn remove_u64<T>(entries: &mut Vec<(u64, T)>, key: u64) -> Option<T> {
    let idx = find_u64_idx(entries, key).ok()?;
    Some(entries.remove(idx).1)
}

fn insert_u64_if_absent<T>(entries: &mut Vec<(u64, T)>, key: u64, val: T) {
    if let Err(idx) = find_u64_idx(entries, key) {
        entries.insert(idx, (key, val));
    }
}

struct ViewContextInner {
    owner: Owner,
    ctx: ReactiveContext,
    next_callback_id: Cell<u32>,
    // 清除渲染期回调时递增,防止回调执行中重入 clear 后被错误回填。
    render_gen: Cell<u64>,
    render_callbacks: RefCell<Vec<(u64, CallbackFn)>>,
    persistent_callbacks: RefCell<Vec<(u64, CallbackFn)>>,
    command_handlers: RefCell<Vec<(u64, CallbackFn)>>,
    agent_actions: RefCell<Vec<(u64, AgentActionMeta)>>,
    last_error: Rc<RefCell<Option<FormaError>>>,
    disposed: Cell<bool>,
}

/// 零借用生命周期的 DSL v2 响应式与回调上下文(`SPEC-V2-02` §4.1)。
///
/// 直接持有可廉价克隆的 [`ReactiveGraph`](不再套一层 `Rc`),句柄按 `ADR-013`
/// 实现 `Clone` 而非 `Copy`。
#[derive(Clone)]
pub struct ViewContext {
    graph: ReactiveGraph,
    inner: Rc<ViewContextInner>,
}

impl ViewContext {
    /// 基于给定 [`ReactiveGraph`] 创建持有独立 [`Owner`] 的视图上下文。
    #[must_use]
    pub fn new(graph: ReactiveGraph) -> Self {
        let owner = graph.owner();
        let ctx = graph.context();
        Self {
            graph,
            inner: Rc::new(ViewContextInner {
                owner,
                ctx,
                next_callback_id: Cell::new(1),
                render_gen: Cell::new(0),
                render_callbacks: RefCell::new(Vec::new()),
                persistent_callbacks: RefCell::new(Vec::new()),
                command_handlers: RefCell::new(Vec::new()),
                agent_actions: RefCell::new(Vec::new()),
                last_error: Rc::new(RefCell::new(None)),
                disposed: Cell::new(false),
            }),
        }
    }

    /// 返回底层 [`ReactiveGraph`] 的克隆句柄。
    #[must_use]
    pub fn graph(&self) -> ReactiveGraph {
        self.graph.clone()
    }

    /// 返回绑定到当前 [`Owner`] 的环境作用域句柄。
    #[must_use]
    pub fn env(&self) -> EnvironmentScope {
        self.inner.owner.env()
    }

    /// 沿 [`Owner`] 父链读取环境键值;在响应式闭包内调用会自动建立依赖边。
    pub fn env_get<T: Clone + PartialEq + 'static>(
        &self,
        key: &EnvKey<T>,
    ) -> Result<T, FormaError> {
        self.inner.owner.env().get(&self.inner.ctx, key)
    }

    /// 新建源 [`SignalHandle`];等值写入不触发下游。
    pub fn signal<T: PartialEq + Clone + 'static>(
        &self,
        initial: T,
    ) -> Result<SignalHandle<T>, FormaError> {
        let signal = self.inner.owner.signal(initial)?;
        Ok(SignalHandle {
            signal,
            ctx: self.inner.ctx.clone(),
            last_error: Rc::clone(&self.inner.last_error),
        })
    }

    /// 新建惰性派生 [`MemoHandle`];依赖边经句柄内部共享上下文自动记录。
    pub fn memo<T: PartialEq + Clone + 'static>(
        &self,
        mut compute: impl FnMut() -> Result<T, FormaError> + 'static,
    ) -> Result<MemoHandle<T>, FormaError> {
        let memo = self.inner.owner.memo(move |_ctx| compute())?;
        Ok(MemoHandle {
            memo,
            ctx: self.inner.ctx.clone(),
        })
    }

    /// 新建副作用 [`Effect`];创建即脏,由 [`Self::flush`] 在 P1 运行。
    pub fn effect(
        &self,
        mut run: impl FnMut() -> Result<(), FormaError> + 'static,
    ) -> Result<Effect, FormaError> {
        self.inner.owner.effect(move |_ctx| run())
    }

    fn alloc_callback_id(&self) -> CallbackId {
        let id = self.inner.next_callback_id.get();
        // 与持久回调共享同一单调计数器并跳过 0,保证两张表之间永不冲突。
        let next = if id == u32::MAX { 1 } else { id + 1 };
        self.inner.next_callback_id.set(next);
        CallbackId(id)
    }

    /// 注册渲染期临时回调(在每次响应式重建前由 [`Self::clear_render_callbacks`] 清空)。
    pub fn register_render_callback(&self, handler: impl FnMut() + 'static) -> CallbackId {
        let id = self.alloc_callback_id();
        if !self.inner.disposed.get() {
            upsert_u64(
                &mut self.inner.render_callbacks.borrow_mut(),
                u64::from(id.0),
                Box::new(handler),
            );
        }
        id
    }

    /// 清空全部渲染期临时回调,不影响持久回调与命令处理器。
    pub fn clear_render_callbacks(&self) {
        self.inner
            .render_gen
            .set(self.inner.render_gen.get().wrapping_add(1));
        self.inner.render_callbacks.borrow_mut().clear();
    }

    /// 注册持久回调(跨重渲染保留,直至 [`Self::dispose`])。
    pub fn register_persistent_callback(&self, handler: impl FnMut() + 'static) -> CallbackId {
        let id = self.alloc_callback_id();
        if !self.inner.disposed.get() {
            upsert_u64(
                &mut self.inner.persistent_callbacks.borrow_mut(),
                u64::from(id.0),
                Box::new(handler),
            );
        }
        id
    }

    /// 调用指定回调(先查渲染期表,再查持久表)。
    ///
    /// 调用前取出闭包并释放 `RefCell` 借用,避免处理器重入上下文时 panic。
    pub fn invoke_callback(&self, id: CallbackId) -> bool {
        let render_gen = self.inner.render_gen.get();
        let render_cb = remove_u64(
            &mut self.inner.render_callbacks.borrow_mut(),
            u64::from(id.0),
        );
        if let Some(mut handler) = render_cb {
            handler();
            if !self.inner.disposed.get() && self.inner.render_gen.get() == render_gen {
                insert_u64_if_absent(
                    &mut self.inner.render_callbacks.borrow_mut(),
                    u64::from(id.0),
                    handler,
                );
            }
            return true;
        }

        let persistent_cb = remove_u64(
            &mut self.inner.persistent_callbacks.borrow_mut(),
            u64::from(id.0),
        );
        if let Some(mut handler) = persistent_cb {
            handler();
            if !self.inner.disposed.get() {
                insert_u64_if_absent(
                    &mut self.inner.persistent_callbacks.borrow_mut(),
                    u64::from(id.0),
                    handler,
                );
            }
            return true;
        }
        false
    }

    /// 注册持久命令处理器(按 [`CommandId`] 索引,跨重渲染保留直至 [`Self::dispose`])。
    pub fn on_command(&self, id: CommandId, handler: impl FnMut() + 'static) {
        if !self.inner.disposed.get() {
            upsert_u64(
                &mut self.inner.command_handlers.borrow_mut(),
                id.0,
                Box::new(handler),
            );
        }
    }

    /// 调用指定命令处理器;未注册返回 `false`。
    pub fn invoke_command(&self, id: CommandId) -> bool {
        let command_cb = remove_u64(&mut self.inner.command_handlers.borrow_mut(), id.0);
        if let Some(mut handler) = command_cb {
            handler();
            if !self.inner.disposed.get() {
                insert_u64_if_absent(&mut self.inner.command_handlers.borrow_mut(), id.0, handler);
            }
            return true;
        }
        false
    }

    /// 注册 Agent 动作处理器与元数据并返回其确定性 [`CommandId`]。
    ///
    /// 元数据跨重渲染保留直至 [`Self::dispose`],供宿主 / `CommandRegistry` 投影与
    /// HITL 审批接入([`Self::agent_actions`])。
    pub fn register_agent_action(
        &self,
        name: impl Into<String>,
        description: impl Into<String>,
        risk: RiskTier,
        handler: impl FnMut() + 'static,
    ) -> CommandId {
        let name = name.into();
        let description = description.into();
        let id = CommandId::from_name(&name);
        if !self.inner.disposed.get() {
            upsert_u64(
                &mut self.inner.agent_actions.borrow_mut(),
                id.0,
                AgentActionMeta {
                    id,
                    name,
                    description,
                    risk,
                },
            );
            self.on_command(id, handler);
        }
        id
    }

    /// 返回当前已注册 Agent 动作的元数据快照(零借用生命周期,按 [`CommandId`] 排序)。
    #[must_use]
    pub fn agent_actions(&self) -> Vec<AgentActionMeta> {
        self.inner
            .agent_actions
            .borrow()
            .iter()
            .map(|(_, v)| v.clone())
            .collect()
    }

    /// 校验当前帧相位是否允许写入 Signal(直接委托内核 P3–P7 写守卫)。
    pub fn check_signal_write(&self) -> Result<(), FormaError> {
        self.graph.check_write_guard()
    }

    /// 取走最近一次由 [`SignalHandle::set`] 记录的错误。
    #[must_use]
    pub fn take_last_error(&self) -> Option<FormaError> {
        self.inner.last_error.borrow_mut().take()
    }

    /// P1 冲刷:将所有脏 Effect 拉到稳定。
    pub fn flush(&self) -> Result<(), FormaError> {
        self.graph.flush()
    }

    /// 原子释放本上下文持有的回调表与 [`Owner`] 子树。
    pub fn dispose(self) -> Result<(), FormaError> {
        self.inner.disposed.set(true);
        self.inner
            .render_gen
            .set(self.inner.render_gen.get().wrapping_add(1));
        self.inner.render_callbacks.borrow_mut().clear();
        self.inner.persistent_callbacks.borrow_mut().clear();
        self.inner.command_handlers.borrow_mut().clear();
        self.inner.agent_actions.borrow_mut().clear();
        self.inner.owner.dispose()
    }
}

/// 源 Signal 句柄(`ADR-013`: `Clone`, 非 `Copy`)。
pub struct SignalHandle<T> {
    signal: Signal<T>,
    ctx: ReactiveContext,
    last_error: Rc<RefCell<Option<FormaError>>>,
}

impl<T> Clone for SignalHandle<T> {
    fn clone(&self) -> Self {
        Self {
            signal: self.signal.clone(),
            ctx: self.ctx.clone(),
            last_error: Rc::clone(&self.last_error),
        }
    }
}

impl<T: Clone + 'static> SignalHandle<T> {
    /// 读取当前值并在响应式闭包内自动记录依赖边。
    pub fn get(&self) -> Result<T, FormaError> {
        self.signal.get(&self.ctx)
    }

    /// 尝试写入新值;返回是否实际发生变化。
    pub fn try_set(&self, value: T) -> Result<bool, FormaError> {
        self.signal.set(value)
    }

    /// 供 UI 事件闭包使用的无 panic 写入:失败时记录到所属 [`ViewContext::take_last_error`]。
    pub fn set(&self, value: T) {
        if let Err(err) = self.signal.set(value) {
            *self.last_error.borrow_mut() = Some(err);
        }
    }

    /// 就地读-改-写并按 `PartialEq` 判变。
    pub fn update(&self, f: impl FnOnce(&mut T)) -> Result<bool, FormaError> {
        let mut value = self.get()?;
        f(&mut value);
        self.try_set(value)
    }
}

/// [`SignalHandle<T>`] 的 DSL 语义别名(`SPEC-V2-02` §4.1)。
pub type Binding<T> = SignalHandle<T>;

/// 惰性派生 Memo 句柄(`ADR-013`: `Clone`, 非 `Copy`)。
pub struct MemoHandle<T> {
    memo: Memo<T>,
    ctx: ReactiveContext,
}

impl<T> Clone for MemoHandle<T> {
    fn clone(&self) -> Self {
        Self {
            memo: self.memo.clone(),
            ctx: self.ctx.clone(),
        }
    }
}

impl<T: Clone + 'static> MemoHandle<T> {
    /// 读取派生值;上游变脏时按需重算。
    pub fn get(&self) -> Result<T, FormaError> {
        self.memo.get(&self.ctx)
    }
}

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used, clippy::expect_used)]

    use core::cell::Cell;
    use std::rc::Rc;

    use forma_kernel::{
        CommandId, Density, ENV_DENSITY, FormaError, FramePhase, ReactiveGraph, RiskTier,
    };

    use super::*;

    fn assert_static_clone<T: Clone + 'static>() {}

    #[test]
    fn view_context_signal_memo_effect_glitch_free_and_non_copy() {
        assert_static_clone::<ViewContext>();
        assert_static_clone::<SignalHandle<u32>>();
        assert_static_clone::<MemoHandle<u32>>();
        assert_static_clone::<Binding<u32>>();

        let graph = ReactiveGraph::new();
        let cx = ViewContext::new(graph);
        let source = cx.signal(2u32).unwrap();

        let s_left = source.clone();
        let left = cx.memo(move || Ok(s_left.get()? + 1)).unwrap();

        let s_right = source.clone();
        let right = cx.memo(move || Ok(s_right.get()? * 2)).unwrap();

        let diamond_evals = Rc::new(Cell::new(0u32));
        let evals_in = Rc::clone(&diamond_evals);
        let l_in = left.clone();
        let r_in = right.clone();
        let sum = cx
            .memo(move || {
                evals_in.set(evals_in.get() + 1);
                Ok(l_in.get()? + r_in.get()?)
            })
            .unwrap();

        let effect_values = Rc::new(std::cell::RefCell::new(Vec::new()));
        let vals_in = Rc::clone(&effect_values);
        let sum_in = sum.clone();
        cx.effect(move || {
            vals_in.borrow_mut().push(sum_in.get()?);
            Ok(())
        })
        .unwrap();

        // 首次 flush: 2 -> (3 + 4) = 7, 菱形 Memo 仅求值一次。
        cx.flush().unwrap();
        assert_eq!(diamond_evals.get(), 1);
        assert_eq!(*effect_values.borrow(), vec![7]);

        // 等值写入不触发下游。
        assert!(!source.try_set(2).unwrap());
        cx.flush().unwrap();
        assert_eq!(diamond_evals.get(), 1);
        assert_eq!(*effect_values.borrow(), vec![7]);

        // 更新为 5 -> (6 + 10) = 16, 仅再求值一次且无中间态。
        assert!(source.try_set(5).unwrap());
        cx.flush().unwrap();
        assert_eq!(diamond_evals.get(), 2);
        assert_eq!(*effect_values.borrow(), vec![7, 16]);

        // update 读-改-写。
        assert!(source.update(|v| *v += 1).unwrap());
        assert_eq!(source.get().unwrap(), 6);

        // dispose 后调用 infallible `set` 不 panic,而是记录 `FormaError::Disposed`。
        let cx_after = cx.clone();
        cx.dispose().unwrap();
        source.set(99);
        assert_eq!(cx_after.take_last_error(), Some(FormaError::Disposed));
        assert_eq!(cx_after.take_last_error(), None);
    }

    #[test]
    fn view_context_separates_ephemeral_render_callbacks_from_persistent_handlers() {
        let graph = ReactiveGraph::new();
        let cx = ViewContext::new(graph);

        let render_hits = Rc::new(Cell::new(0u32));
        let persist_hits = Rc::new(Cell::new(0u32));
        let cmd_hits = Rc::new(Cell::new(0u32));
        let agent_hits = Rc::new(Cell::new(0u32));

        let rh = Rc::clone(&render_hits);
        let r = cx.register_render_callback(move || rh.set(rh.get() + 1));

        let ph = Rc::clone(&persist_hits);
        let p = cx.register_persistent_callback(move || ph.set(ph.get() + 1));
        assert_ne!(r, p, "render and persistent callback IDs must not collide");

        let c = CommandId::from_name("app.save");
        let ch = Rc::clone(&cmd_hits);
        cx.on_command(c, move || ch.set(ch.get() + 1));

        let ah = Rc::clone(&agent_hits);
        let a = cx.register_agent_action(
            "app.delete",
            "Delete selected record",
            RiskTier::Destructive,
            move || {
                ah.set(ah.get() + 1);
            },
        );
        let expected_meta = AgentActionMeta {
            id: a,
            name: "app.delete".to_string(),
            description: "Delete selected record".to_string(),
            risk: RiskTier::Destructive,
        };
        assert_eq!(cx.agent_actions(), vec![expected_meta.clone()]);

        assert!(cx.invoke_callback(r));
        assert!(cx.invoke_callback(p));
        assert!(cx.invoke_command(c));
        assert!(cx.invoke_command(a));
        assert_eq!(render_hits.get(), 1);
        assert_eq!(persist_hits.get(), 1);
        assert_eq!(cmd_hits.get(), 1);
        assert_eq!(agent_hits.get(), 1);

        cx.clear_render_callbacks();
        assert!(!cx.invoke_callback(r));
        assert!(cx.invoke_callback(p));
        assert!(cx.invoke_command(c));
        assert!(cx.invoke_command(a));
        assert_eq!(cx.agent_actions(), vec![expected_meta]);
        assert_eq!(render_hits.get(), 1);
        assert_eq!(persist_hits.get(), 2);
        assert_eq!(cmd_hits.get(), 2);
        assert_eq!(agent_hits.get(), 2);

        let cx_after = cx.clone();
        cx.dispose().unwrap();
        assert!(cx_after.agent_actions().is_empty());
        assert!(!cx_after.invoke_command(a));
        assert_eq!(
            cx_after.register_agent_action(
                "app.late",
                "Should not register after dispose",
                RiskTier::ReadOnly,
                || {},
            ),
            CommandId::from_name("app.late")
        );
        assert!(cx_after.agent_actions().is_empty());
    }

    #[test]
    fn view_context_env_get_and_check_signal_write_delegate_to_kernel() {
        let graph = ReactiveGraph::new();
        let cx = ViewContext::new(graph);

        assert_eq!(cx.env_get(&ENV_DENSITY).unwrap(), Density::Comfortable);
        cx.env().provide(&ENV_DENSITY, Density::Compact).unwrap();
        assert_eq!(cx.env_get(&ENV_DENSITY).unwrap(), Density::Compact);

        assert_eq!(cx.check_signal_write(), Ok(()));
        cx.graph()
            .set_write_guard(Some(FramePhase::LayoutTextCoPass));
        assert_eq!(
            cx.check_signal_write(),
            Err(FormaError::GuardViolation(FramePhase::LayoutTextCoPass))
        );
        cx.graph().set_write_guard(None);
        assert_eq!(cx.check_signal_write(), Ok(()));
    }

    #[test]
    fn view_context_dispose_invalidates_signals() {
        let graph = ReactiveGraph::new();
        let cx = ViewContext::new(graph);
        let sig = cx.signal(42u32).unwrap();
        assert_eq!(sig.get().unwrap(), 42);
        cx.dispose().unwrap();
        assert_eq!(sig.get(), Err(FormaError::Disposed));
    }
}
