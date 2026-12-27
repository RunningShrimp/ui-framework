//! 异步资源(`Resource<T>`)与 `AsyncBoundary` 语义绑定。
//!
//! 契约:
//! - 计算任务运行于 [`ComputePool`],严禁从工作线程直接变更 `FrameEngine` 或响应式 `Signal`。
//! - 状态提交仅通过 UI 线程调用 [`Resource::drain_p0`],自动丢弃过期代际结果。
//! - `Resource<T>` 实现 `Clone`(非 `Copy`,遵循 `ADR-013`),内部共享 `Rc<RefCell<...>>`。
//! - 由于 `Owner` 暂未提供 `on_cleanup` 回调钩子,[`Resource::refetch`] 与
//!   [`Resource::drain_p0`] 会在入口处惰性检查 `owner.is_disposed()`,并在已释放时取消
//!   全部在途任务;同时提供显式 [`Resource::dispose`]。

use std::cell::RefCell;
use std::rc::Rc;
use std::sync::Arc;

use forma_kernel::{AxStates, DirtyFlags, FormaError, NodeId, Owner, ReactiveContext, Signal};

use crate::compute::{
    CancellationToken, CommitReport, ComputeBridge, ComputeEvent, ComputePool, JobHandle,
    TaskPriority,
};
use crate::engine::FrameEngine;
use crate::reactor::AsyncSignal;

/// 异步资源状态机。
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum ResourceState<T> {
    /// 初始空闲态(尚未触发加载)。
    Idle,
    /// 加载中(无历史可用值)。
    Pending {
        /// 进度百分比(0..=100)。
        progress: Option<u8>,
        /// 可读进度说明。
        message: Option<String>,
    },
    /// 加载完成,持有最新可用值。
    Ready(T),
    /// 持有旧值并正在后台刷新(stale-while-revalidate)。
    Stale(T),
    /// 最近一次加载失败。
    Error {
        /// 错误原因。
        error: FormaError,
        /// 最近一次可用值(若有)。
        last_value: Option<T>,
        /// 当前累计尝试次数。
        attempt: u32,
    },
}

/// 异步资源重试策略。
#[derive(Copy, Clone, Debug, Eq, PartialEq)]
pub struct RetryPolicy {
    /// 最大尝试次数(含首次尝试)。
    pub max_attempts: u32,
    /// 重试退避毫秒数(策略元数据,供宿主调度参考)。
    pub backoff_ms: u64,
}

/// `AsyncBoundary` 语义边界配置。
#[derive(Copy, Clone, Debug, Eq, PartialEq)]
pub struct AsyncBoundarySpec {
    /// 承载 `AxStates::BUSY` 与语义脏位的宿主节点。
    pub host_node: NodeId,
    /// 是否在 [`Resource::sync_ax_busy`] 时自动切换 `AxStates::BUSY`。
    pub auto_busy_ax: bool,
    /// 重试策略。
    pub retry_policy: RetryPolicy,
}

type ResourceLoader<T> =
    Arc<dyn Fn(&CancellationToken) -> Result<T, FormaError> + Send + Sync + 'static>;

struct ResourceInner<T: Clone + PartialEq + Send + 'static> {
    owner: Owner,
    pool: Arc<ComputePool>,
    bridge: ComputeBridge<Result<T, FormaError>>,
    state: Signal<ResourceState<T>>,
    boundary: Option<AsyncBoundarySpec>,
    loader: ResourceLoader<T>,
    current_state: ResourceState<T>,
    last_value: Option<T>,
    attempt: u32,
    // 缓存当前忙碌位,使 `sync_ax_busy(&self, engine)` 无需传入 `&ReactiveContext`。
    current_busy: bool,
    disposed: bool,
}

impl<T: Clone + PartialEq + Send + 'static> ResourceInner<T> {
    fn is_disposed(&self) -> bool {
        self.disposed || self.owner.is_disposed()
    }

    fn dispose(&mut self) {
        self.disposed = true;
        self.bridge.advance_epoch();
        self.current_busy = false;
    }

    fn set_state(&mut self, next: ResourceState<T>) -> Result<(), FormaError> {
        let busy = matches!(
            &next,
            ResourceState::Pending { .. } | ResourceState::Stale(_)
        );
        let next_last_value = match &next {
            ResourceState::Ready(v) | ResourceState::Stale(v) => Some(v.clone()),
            ResourceState::Error { last_value, .. } => last_value.clone(),
            ResourceState::Idle | ResourceState::Pending { .. } => self.last_value.clone(),
        };
        let _ = self.state.set(next.clone())?;
        self.current_state = next;
        self.current_busy = busy;
        self.last_value = next_last_value;
        Ok(())
    }
}

/// 乐观更新回滚令牌。
///
/// 消费自身并在代际号仍匹配时恢复更新前的状态快照;若已有更新的代际介入,则安全忽略。
pub struct OptimisticRollback<T: Clone + PartialEq + Send + 'static> {
    inner: Rc<RefCell<ResourceInner<T>>>,
    epoch: u64,
    previous_state: ResourceState<T>,
    previous_last_value: Option<T>,
}

impl<T: Clone + PartialEq + Send + 'static> OptimisticRollback<T> {
    /// 若代际未变化,恢复乐观更新前的资源状态。
    ///
    /// # Errors
    /// 资源或所属 `Owner` 已释放,或当前处于禁写相位时返回 [`FormaError`]。
    pub fn rollback(self) -> Result<(), FormaError> {
        let mut inner = self.inner.borrow_mut();
        if inner.is_disposed() {
            inner.dispose();
            return Err(FormaError::Disposed);
        }
        if inner.bridge.current_epoch() != self.epoch {
            return Ok(());
        }
        let restore = match self.previous_state {
            ResourceState::Pending { .. } => ResourceState::Idle,
            ResourceState::Stale(v) => ResourceState::Ready(v),
            other => other,
        };
        let _ = inner.state.set(restore.clone())?;
        inner.current_state = restore;
        inner.current_busy = false;
        inner.last_value = self.previous_last_value;
        Ok(())
    }
}

/// 异步资源句柄(`Clone`,非 `Copy`,遵循 `ADR-013`)。
pub struct Resource<T: Clone + PartialEq + Send + 'static> {
    inner: Rc<RefCell<ResourceInner<T>>>,
}

impl<T: Clone + PartialEq + Send + 'static> Clone for Resource<T> {
    fn clone(&self) -> Self {
        Self {
            inner: Rc::clone(&self.inner),
        }
    }
}

impl<T: Clone + PartialEq + Send + 'static> Resource<T> {
    /// 构造绑定到 `owner` 与 `pool` 的异步资源(初始状态为 [`ResourceState::Idle`])。
    ///
    /// # Errors
    /// `owner` 已释放或底层信号分配失败时返回 [`FormaError`]。
    pub fn new(
        owner: &Owner,
        pool: Arc<ComputePool>,
        async_signal: Option<AsyncSignal>,
        boundary: Option<AsyncBoundarySpec>,
        loader: impl Fn(&CancellationToken) -> Result<T, FormaError> + Send + Sync + 'static,
    ) -> Result<Self, FormaError> {
        if owner.is_disposed() {
            return Err(FormaError::Disposed);
        }
        let state = owner.signal(ResourceState::Idle)?;
        Ok(Self {
            inner: Rc::new(RefCell::new(ResourceInner {
                owner: owner.clone(),
                pool,
                bridge: ComputeBridge::new(async_signal),
                state,
                boundary,
                loader: Arc::new(loader),
                current_state: ResourceState::Idle,
                last_value: None,
                attempt: 0,
                current_busy: false,
                disposed: false,
            })),
        })
    }

    /// 读取当前状态(在响应式闭包中调用会自动追踪依赖边)。
    ///
    /// # Errors
    /// 资源或所属 `Owner` 已释放时返回 [`FormaError::Disposed`]。
    pub fn state(&self, ctx: &ReactiveContext) -> Result<ResourceState<T>, FormaError> {
        let inner = self.inner.borrow();
        if inner.is_disposed() {
            return Err(FormaError::Disposed);
        }
        inner.state.get(ctx)
    }

    /// 推进代际、取消旧任务并向线程池提交新一轮加载。
    ///
    /// 已有历史值时进入 [`ResourceState::Stale`],否则进入 [`ResourceState::Pending`]。
    ///
    /// # Errors
    /// 资源已释放、线程池队列满或当前相位禁止写 Signal 时返回 [`FormaError`]。
    pub fn refetch(&self, priority: TaskPriority) -> Result<JobHandle, FormaError> {
        self.submit_inner(priority, true)
    }

    /// 按当前 [`RetryPolicy`] 发起重试。
    ///
    /// # Errors
    /// 资源已释放、达到重试上限、线程池队列满或当前相位禁止写 Signal 时返回 [`FormaError`]。
    pub fn retry(&self) -> Result<JobHandle, FormaError> {
        {
            let mut inner = self.inner.borrow_mut();
            if inner.is_disposed() {
                inner.dispose();
                return Err(FormaError::Disposed);
            }
            if let Some(spec) = inner.boundary
                && inner.attempt >= spec.retry_policy.max_attempts
            {
                return Err(FormaError::InvalidOperation {
                    reason: format!(
                        "resource retry limit reached (max_attempts={})",
                        spec.retry_policy.max_attempts
                    ),
                });
            }
        }
        self.submit_inner(TaskPriority::Normal, false)
    }

    fn submit_inner(
        &self,
        priority: TaskPriority,
        reset_attempt: bool,
    ) -> Result<JobHandle, FormaError> {
        let mut inner = self.inner.borrow_mut();
        if inner.is_disposed() {
            inner.dispose();
            return Err(FormaError::Disposed);
        }
        // Fail fast before advancing epoch or cancelling a valid prior in-flight job.
        inner.state.check_writable()?;
        let next_state = match inner.last_value.clone() {
            Some(value) => ResourceState::Stale(value),
            None => ResourceState::Pending {
                progress: None,
                message: None,
            },
        };
        let loader = Arc::clone(&inner.loader);
        let pool = Arc::clone(&inner.pool);
        let handle =
            inner
                .bridge
                .try_advance_and_submit_on(&pool, priority, move |tok, _progress| loader(tok))?;
        if let Err(err) = inner.set_state(next_state) {
            handle.cancel();
            return Err(err);
        }
        inner.attempt = if reset_attempt {
            1
        } else {
            inner.attempt.saturating_add(1)
        };
        Ok(handle)
    }

    /// 取消在途任务、清除历史值并重置为 [`ResourceState::Idle`]。
    ///
    /// # Errors
    /// 资源已释放或当前相位禁止写 Signal 时返回 [`FormaError`]。
    pub fn invalidate(&self) -> Result<(), FormaError> {
        let mut inner = self.inner.borrow_mut();
        if inner.is_disposed() {
            inner.dispose();
            return Err(FormaError::Disposed);
        }
        inner.bridge.advance_epoch();
        let _ = inner.state.set(ResourceState::Idle)?;
        inner.current_state = ResourceState::Idle;
        inner.last_value = None;
        inner.attempt = 0;
        inner.current_busy = false;
        Ok(())
    }

    /// 取消全部在途任务并将活跃忙碌状态收口至稳定态。
    pub fn cancel(&self) {
        let mut inner = self.inner.borrow_mut();
        inner.bridge.advance_epoch();
        if inner.is_disposed() {
            inner.current_busy = false;
            return;
        }
        let settled = match inner.current_state.clone() {
            ResourceState::Pending { .. } => Some(ResourceState::Idle),
            ResourceState::Stale(v) => Some(ResourceState::Ready(v)),
            _ => None,
        };
        if let Some(next) = settled {
            let _ = inner.set_state(next);
        } else {
            inner.current_busy = false;
        }
    }

    /// 立即应用乐观更新值并推进代际(取消旧在途请求),返回可回滚令牌。
    ///
    /// # Errors
    /// 资源已释放或当前相位禁止写 Signal 时返回 [`FormaError`]。
    pub fn optimistic_update(&self, next: T) -> Result<OptimisticRollback<T>, FormaError> {
        let mut inner = self.inner.borrow_mut();
        if inner.is_disposed() {
            inner.dispose();
            return Err(FormaError::Disposed);
        }
        let previous_state = inner.current_state.clone();
        let previous_last_value = inner.last_value.clone();
        let epoch = inner.bridge.advance_epoch();
        inner.set_state(ResourceState::Ready(next))?;
        Ok(OptimisticRollback {
            inner: Rc::clone(&self.inner),
            epoch,
            previous_state,
            previous_last_value,
        })
    }

    /// 在 UI 线程 P0/P1 阶段按时间预算排空计算结果并提交至响应式 `Signal`。
    ///
    /// 自动丢弃 `epoch < current_epoch` 的陈旧结果;若所属 `Owner` 已释放或当前相位禁止写 Signal,
    /// 会在出队前立即返回 `Err`,绝不静默丢弃事件。
    ///
    /// # Errors
    /// 资源已释放、当前相位禁止写 Signal 或底层状态写入失败时返回 [`FormaError`]。
    pub fn drain_p0(&self, budget_ns: u64) -> Result<CommitReport, FormaError> {
        let mut inner = self.inner.borrow_mut();
        if inner.is_disposed() {
            inner.dispose();
            return Err(FormaError::Disposed);
        }
        inner.state.check_writable()?;
        let ResourceInner {
            bridge,
            state,
            current_state,
            last_value,
            attempt,
            current_busy,
            ..
        } = &mut *inner;
        bridge.try_drain_budgeted(budget_ns, |ev| {
            let next = match &ev {
                ComputeEvent::Progress {
                    percent, message, ..
                } => {
                    if matches!(current_state, ResourceState::Stale(_)) {
                        return Ok(());
                    }
                    ResourceState::Pending {
                        progress: Some(*percent),
                        message: Some(message.clone()),
                    }
                }
                ComputeEvent::Completed { value: Ok(val), .. } => ResourceState::Ready(val.clone()),
                ComputeEvent::Completed {
                    value: Err(error), ..
                } => ResourceState::Error {
                    error: error.clone(),
                    last_value: last_value.clone(),
                    attempt: *attempt,
                },
                ComputeEvent::Cancelled { .. } => match last_value.clone() {
                    Some(v) => ResourceState::Ready(v),
                    None => ResourceState::Idle,
                },
            };
            let busy = matches!(
                &next,
                ResourceState::Pending { .. } | ResourceState::Stale(_)
            );
            let next_last_value = match &next {
                ResourceState::Ready(v) | ResourceState::Stale(v) => Some(v.clone()),
                ResourceState::Error { last_value, .. } => last_value.clone(),
                ResourceState::Idle | ResourceState::Pending { .. } => last_value.clone(),
            };
            if let Err(err) = state.set(next.clone()) {
                return Err((ev, err));
            }
            *current_state = next;
            *current_busy = busy;
            *last_value = next_last_value;
            Ok(())
        })
    }

    /// 根据缓存忙碌位同步 `AsyncBoundarySpec::host_node` 的 `AxStates::BUSY` 与 `SEMANTICS` 脏位。
    ///
    /// # Errors
    /// 资源已释放或无障碍节点查询/更新失败时返回 [`FormaError`]。
    pub fn sync_ax_busy(&self, engine: &mut FrameEngine) -> Result<(), FormaError> {
        let inner = self.inner.borrow();
        if inner.is_disposed() {
            return Err(FormaError::Disposed);
        }
        if let Some(spec) = inner.boundary
            && spec.auto_busy_ax
        {
            let current = engine.ax().states(spec.host_node)?;
            let next = if inner.current_busy {
                current.union(AxStates::BUSY)
            } else {
                current.minus(AxStates::BUSY)
            };
            if next != current {
                engine.set_ax_states(spec.host_node, next)?;
                engine.mark_node_dirty(spec.host_node, DirtyFlags::SEMANTICS)?;
            }
        }
        Ok(())
    }

    /// 查询当前资源是否处于加载忙碌态(`Pending` 或 `Stale`)。
    #[must_use]
    pub fn is_busy(&self, ctx: &ReactiveContext) -> bool {
        matches!(
            self.state(ctx),
            Ok(ResourceState::Pending { .. } | ResourceState::Stale(_))
        )
    }

    /// 显式释放资源并取消全部在途任务。
    pub fn dispose(&self) {
        self.inner.borrow_mut().dispose();
    }
}

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used, clippy::expect_used)]

    use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
    use std::sync::{Arc, Condvar, Mutex};
    use std::time::Duration;

    use forma_kernel::{AxStates, ReactiveGraph, Role};
    use forma_layout::Size;

    use super::*;
    use crate::compute::{ComputePool, TaskPriority};
    use crate::engine::FrameEngine;

    struct Gate {
        started: Mutex<bool>,
        started_cv: Condvar,
        release: Mutex<bool>,
        release_cv: Condvar,
    }

    impl Gate {
        fn new() -> Arc<Self> {
            Arc::new(Self {
                started: Mutex::new(false),
                started_cv: Condvar::new(),
                release: Mutex::new(false),
                release_cv: Condvar::new(),
            })
        }

        fn wait_for_release(&self) {
            {
                let mut s = self.started.lock().unwrap();
                *s = true;
                self.started_cv.notify_all();
            }
            let mut r = self.release.lock().unwrap();
            while !*r {
                r = self.release_cv.wait(r).unwrap();
            }
        }

        fn wait_started(&self) {
            let mut s = self.started.lock().unwrap();
            while !*s {
                let (g, t) = self
                    .started_cv
                    .wait_timeout(s, Duration::from_secs(2))
                    .unwrap();
                s = g;
                assert!(!t.timed_out(), "worker did not start");
            }
        }

        fn release(&self) {
            let mut r = self.release.lock().unwrap();
            *r = true;
            self.release_cv.notify_all();
        }
    }

    #[test]
    fn resource_drops_stale_epoch_and_toggles_ax_busy() {
        let graph = ReactiveGraph::new();
        let owner = graph.owner();
        let ctx = graph.context();
        let pool = Arc::new(ComputePool::new(2, 8));
        let mut engine = FrameEngine::new(Size {
            width: 320.0,
            height: 240.0,
        });
        let host = engine.create_node();
        engine
            .register_ax(host, Role::Generic, "Async content")
            .unwrap();

        let call_num = Arc::new(AtomicUsize::new(0));
        let gate1 = Gate::new();
        let gate2 = Gate::new();
        let first_cancelled = Arc::new(AtomicBool::new(false));

        let c_num = Arc::clone(&call_num);
        let g1 = Arc::clone(&gate1);
        let g2 = Arc::clone(&gate2);
        let fc = Arc::clone(&first_cancelled);

        let res = Resource::new(
            &owner,
            Arc::clone(&pool),
            None,
            Some(AsyncBoundarySpec {
                host_node: host,
                auto_busy_ax: true,
                retry_policy: RetryPolicy {
                    max_attempts: 3,
                    backoff_ms: 10,
                },
            }),
            move |tok| {
                let n = c_num.fetch_add(1, Ordering::SeqCst);
                if n == 0 {
                    g1.wait_for_release();
                    if tok.is_cancelled() {
                        fc.store(true, Ordering::Release);
                    }
                    Ok(101u32)
                } else {
                    g2.wait_for_release();
                    Ok(202u32)
                }
            },
        )
        .unwrap();

        let h1 = res.refetch(TaskPriority::Normal).unwrap();
        gate1.wait_started();
        assert!(res.is_busy(&ctx));
        res.sync_ax_busy(&mut engine).unwrap();
        assert!(engine.ax().states(host).unwrap().intersects(AxStates::BUSY));

        let _h2 = res.refetch(TaskPriority::Interactive).unwrap();
        assert!(h1.token.is_cancelled());
        gate2.wait_started();
        assert!(res.is_busy(&ctx));

        // Release epoch 2 first -> Ready(202) and clears BUSY.
        gate2.release();
        let deadline = std::time::Instant::now() + Duration::from_secs(2);
        while res.state(&ctx).unwrap() != ResourceState::Ready(202) {
            let _ = res.drain_p0(10_000_000).unwrap();
            assert!(
                std::time::Instant::now() < deadline,
                "timed out waiting for epoch 2"
            );
            std::thread::sleep(Duration::from_millis(2));
        }
        assert!(!res.is_busy(&ctx));
        res.sync_ax_busy(&mut engine).unwrap();
        assert!(!engine.ax().states(host).unwrap().intersects(AxStates::BUSY));

        // Release epoch 1 after -> dropped as stale, state stays Ready(202).
        gate1.release();
        let deadline = std::time::Instant::now() + Duration::from_secs(2);
        let mut total_dropped = 0usize;
        while total_dropped == 0 {
            let report = res.drain_p0(10_000_000).unwrap();
            assert_eq!(report.committed, 0);
            total_dropped += report.dropped_stale;
            assert!(
                std::time::Instant::now() < deadline,
                "timed out waiting for stale epoch 1"
            );
            std::thread::sleep(Duration::from_millis(2));
        }
        assert!(first_cancelled.load(Ordering::Acquire));
        assert_eq!(res.state(&ctx).unwrap(), ResourceState::Ready(202));

        // Optimistic update + rollback restores Ready(202).
        let token = res.optimistic_update(999).unwrap();
        assert_eq!(res.state(&ctx).unwrap(), ResourceState::Ready(999));
        token.rollback().unwrap();
        assert_eq!(res.state(&ctx).unwrap(), ResourceState::Ready(202));

        res.dispose();
        assert_eq!(res.state(&ctx), Err(FormaError::Disposed));
    }

    #[test]
    fn resource_transitions_ready_to_stale_and_enforces_owner_dispose_and_retry_limit() {
        let graph = ReactiveGraph::new();
        let owner = graph.owner();
        let ctx = graph.context();
        let pool = Arc::new(ComputePool::new(1, 4));
        let calls = Arc::new(AtomicUsize::new(0));
        let c = Arc::clone(&calls);

        let res = Resource::new(
            &owner,
            Arc::clone(&pool),
            None,
            Some(AsyncBoundarySpec {
                host_node: forma_kernel::NodeId {
                    index: 0,
                    generation: 0,
                },
                auto_busy_ax: false,
                retry_policy: RetryPolicy {
                    max_attempts: 2,
                    backoff_ms: 0,
                },
            }),
            move |_| {
                let n = c.fetch_add(1, Ordering::SeqCst);
                if n == 0 {
                    Ok(1u32)
                } else {
                    Err(FormaError::InvalidOperation {
                        reason: "transient".into(),
                    })
                }
            },
        )
        .unwrap();

        let _ = res.refetch(TaskPriority::Interactive).unwrap();
        let deadline = std::time::Instant::now() + Duration::from_secs(2);
        while res.state(&ctx).unwrap() != ResourceState::Ready(1) {
            let _ = res.drain_p0(10_000_000).unwrap();
            assert!(std::time::Instant::now() < deadline);
            std::thread::sleep(Duration::from_millis(1));
        }

        // Refetch from Ready enters Stale(1).
        let _ = res.refetch(TaskPriority::Interactive).unwrap();
        assert_eq!(res.state(&ctx).unwrap(), ResourceState::Stale(1));
        let deadline = std::time::Instant::now() + Duration::from_secs(2);
        while !matches!(res.state(&ctx).unwrap(), ResourceState::Error { .. }) {
            let _ = res.drain_p0(10_000_000).unwrap();
            assert!(std::time::Instant::now() < deadline);
            std::thread::sleep(Duration::from_millis(1));
        }
        assert!(matches!(
            res.state(&ctx).unwrap(),
            ResourceState::Error {
                last_value: Some(1),
                attempt: 1,
                ..
            }
        ));

        // Retry once succeeds (attempt 2 == max_attempts), next retry rejected.
        let _ = res.retry().unwrap();
        let err = res.retry().unwrap_err();
        assert!(matches!(err, FormaError::InvalidOperation { .. }));

        // Stale rollback after epoch change is a safe no-op.
        let rb = res.optimistic_update(77).unwrap();
        let _ = res.refetch(TaskPriority::Interactive).unwrap();
        rb.rollback().unwrap();
        assert!(matches!(
            res.state(&ctx).unwrap(),
            ResourceState::Stale(77) | ResourceState::Error { .. }
        ));

        // Disposing owner makes refetch/drain_p0 fail safely.
        owner.dispose().unwrap();
        assert_eq!(
            res.refetch(TaskPriority::Normal).err(),
            Some(FormaError::Disposed)
        );
        assert_eq!(res.drain_p0(10_000_000), Err(FormaError::Disposed));
    }

    #[test]
    fn resource_rollback_settles_busy_states_and_failed_submit_preserves_prior_job() {
        let graph = ReactiveGraph::new();
        let owner = graph.owner();
        let ctx = graph.context();
        let pool = Arc::new(ComputePool::new(1, 1));
        let gate = Gate::new();
        let g = Arc::clone(&gate);

        let res = Resource::new(&owner, Arc::clone(&pool), None, None, move |_| {
            g.wait_for_release();
            Ok(42u32)
        })
        .unwrap();

        // Optimistic rollback from Pending settles to Idle with current_busy = false.
        let h1 = res.refetch(TaskPriority::Normal).unwrap();
        gate.wait_started();
        assert!(res.is_busy(&ctx));
        let rb = res.optimistic_update(99).unwrap();
        rb.rollback().unwrap();
        assert_eq!(res.state(&ctx).unwrap(), ResourceState::Idle);
        assert!(!res.is_busy(&ctx));
        assert!(!res.inner.borrow().current_busy);
        gate.release();
        drop(h1);
        let deadline = std::time::Instant::now() + Duration::from_secs(2);
        while res.drain_p0(10_000_000).unwrap().dropped_stale == 0 {
            assert!(std::time::Instant::now() < deadline);
            std::thread::sleep(Duration::from_millis(1));
        }

        // Write guard active: submit_inner & drain_p0 fail without cancelling prior job or dropping events.
        let gate2 = Gate::new();
        let g2 = Arc::clone(&gate2);
        let res2 = Resource::new(&owner, Arc::clone(&pool), None, None, move |_| {
            g2.wait_for_release();
            Ok(7u32)
        })
        .unwrap();
        let active_job = res2.refetch(TaskPriority::Normal).unwrap();
        gate2.wait_started();
        let prior_epoch = res2.inner.borrow().bridge.current_epoch();

        graph.set_write_guard(Some(forma_kernel::FramePhase::LayoutTextCoPass));
        assert_eq!(
            res2.refetch(TaskPriority::Normal).err(),
            Some(FormaError::GuardViolation(
                forma_kernel::FramePhase::LayoutTextCoPass
            ))
        );
        assert!(!active_job.token.is_cancelled());
        assert_eq!(res2.inner.borrow().bridge.current_epoch(), prior_epoch);

        gate2.release();
        let deadline = std::time::Instant::now() + Duration::from_secs(2);
        while res2.inner.borrow().bridge.pending_events() == 0 {
            assert!(std::time::Instant::now() < deadline);
            std::thread::sleep(Duration::from_millis(1));
        }
        assert_eq!(
            res2.drain_p0(10_000_000),
            Err(FormaError::GuardViolation(
                forma_kernel::FramePhase::LayoutTextCoPass
            ))
        );
        // Event must remain queued until write guard lifts.
        assert_eq!(res2.inner.borrow().bridge.pending_events(), 1);
        graph.set_write_guard(None);
        let report = res2.drain_p0(10_000_000).unwrap();
        assert_eq!(report.committed, 1);
        assert_eq!(res2.state(&ctx).unwrap(), ResourceState::Ready(7));

        // Optimistic rollback from Stale(7) settles to Ready(7) with current_busy = false.
        let gate3 = Gate::new();
        let g3 = Arc::clone(&gate3);
        let res3 = Resource::new(&owner, Arc::clone(&pool), None, None, move |_| {
            g3.wait_for_release();
            Ok(10u32)
        })
        .unwrap();
        let _ = res3.optimistic_update(7).unwrap();
        let _h3 = res3.refetch(TaskPriority::Normal).unwrap();
        gate3.wait_started();
        assert_eq!(res3.state(&ctx).unwrap(), ResourceState::Stale(7));
        let rb3 = res3.optimistic_update(88).unwrap();
        rb3.rollback().unwrap();
        assert_eq!(res3.state(&ctx).unwrap(), ResourceState::Ready(7));
        assert!(!res3.is_busy(&ctx));
        assert!(!res3.inner.borrow().current_busy);
        gate3.release();
    }

    #[test]
    fn resource_queue_full_submit_preserves_prior_job_and_epoch() {
        let graph = ReactiveGraph::new();
        let owner = graph.owner();
        let ctx = graph.context();
        let pool = Arc::new(ComputePool::new(1, 1));
        let blocker_gate = Gate::new();
        let bg = Arc::clone(&blocker_gate);
        // Occupy the single worker thread and fill the 1-slot queue.
        let res = Resource::new(&owner, Arc::clone(&pool), None, None, move |_| {
            bg.wait_for_release();
            Ok(1u32)
        })
        .unwrap();
        let h1 = res.refetch(TaskPriority::Normal).unwrap();
        blocker_gate.wait_started();
        let _fill = pool
            .try_submit(TaskPriority::Background, 0, |_| ())
            .unwrap();
        let prior_epoch = res.inner.borrow().bridge.current_epoch();
        let err = res.refetch(TaskPriority::Normal).unwrap_err();
        assert!(matches!(err, FormaError::InvalidOperation { .. }));
        assert!(!h1.token.is_cancelled());
        assert_eq!(res.inner.borrow().bridge.current_epoch(), prior_epoch);
        assert_eq!(
            res.state(&ctx).unwrap(),
            ResourceState::Pending {
                progress: None,
                message: None
            }
        );
        blocker_gate.release();
    }
}
