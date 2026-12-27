//! libuv 风格六阶段单线程反应器(`Reactor`)。
//!
//! 执行顺序固定为:
//! 1. [`LoopPhase::Timers`][]: 排空到期定时器;
//! 2. [`LoopPhase::PendingAsync`]: 排空合并的 [`AsyncSignal`] 回调;
//! 3. [`LoopPhase::IdlePrepare`][]: 按剩余帧预算/空闲预算运行微任务与低优先级空闲回调;
//! 4. [`LoopPhase::PollWait`]: 计算精确超时并经 [`ReactorWaiter`] 零自旋阻塞;
//! 5. [`LoopPhase::CheckFrame`]: 刷新 [`EventCoalescer`] 并执行帧检查回调;
//! 6. [`LoopPhase::Close`][]: 迭代结束后安全销毁延迟关闭的句柄。

pub mod coalesce;
pub mod timer;
pub mod waiter;

use crate::engine::monotonic_now_ns;
use crate::platform::PlatformEvent;
use crate::surface::WindowId;
use std::collections::VecDeque;
use std::sync::Arc;

pub use coalesce::{CoalesceStats, EventCoalescer};
pub use timer::{TimerHeap, TimerId};
pub use waiter::{
    AsyncSignal, CondvarWaiter, ReactorWaiter, ReactorWaker, VirtualWaiter, WakeReason,
};

/// 反应器单轮 `run_once` 的六个阶段。
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum LoopPhase {
    /// 阶段 1:到期定时器。
    #[default]
    Timers,
    /// 阶段 2:合并后的跨线程异步信号。
    PendingAsync,
    /// 阶段 3:预算受限的微任务与空闲回调。
    IdlePrepare,
    /// 阶段 4:精确超时阻塞等待。
    PollWait,
    /// 阶段 5:刷新高频事件合并器并执行检查回调。
    CheckFrame,
    /// 阶段 6:安全回收延迟关闭的句柄。
    Close,
}

/// 反应器预算配置。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct ReactorConfig {
    /// 单帧总预算(纳秒,默认 `8_333_333` ≈ 120Hz)。
    pub frame_budget_ns: u64,
    /// 单帧低优先级空闲任务预算上限(纳秒,默认 `2_000_000` = 2ms)。
    pub idle_budget_ns: u64,
}

impl Default for ReactorConfig {
    fn default() -> Self {
        Self {
            frame_budget_ns: 8_333_333,
            idle_budget_ns: 2_000_000,
        }
    }
}

/// 单轮 [`Reactor::run_once`] 的统计报告。
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct ReactorTickStats {
    /// 本轮触发的定时器数。
    pub timers_fired: usize,
    /// 本轮触发的异步信号数。
    pub async_signals_fired: usize,
    /// 本轮执行的微任务数。
    pub microtasks_ran: usize,
    /// 本轮执行的空闲回调数。
    pub idle_ran: usize,
    /// 因预算耗尽顺延到下一帧的空闲回调数。
    pub idle_deferred: usize,
    /// 本轮合并前的事件增量。
    pub events_in: u64,
    /// 本轮合并后排空的事件数。
    pub events_after_coalesce: u64,
    /// 阶段 4 阻塞等待的墙钟时长(纳秒)。
    pub wait_ns: u64,
    /// 阶段 6 回收的延迟关闭句柄数。
    pub handles_closed: usize,
    /// 最后完成阶段(正常完成恒为 [`LoopPhase::Close`])。
    pub last_phase: LoopPhase,
}

type TimerHandler = Box<dyn FnMut(TimerId, u64)>;
type CheckHandler = Box<dyn FnMut(&[(WindowId, PlatformEvent)])>;
type CloseHandler = Box<dyn FnMut(u64)>;

/// 六阶段单线程事件反应器。
pub struct Reactor<W: ReactorWaiter> {
    config: ReactorConfig,
    waiter: W,
    waker: Arc<dyn ReactorWaker>,
    timers: TimerHeap,
    coalescer: EventCoalescer,
    async_signals: Vec<(AsyncSignal, Box<dyn FnMut()>)>,
    microtasks: VecDeque<Box<dyn FnOnce()>>,
    idle_tasks: VecDeque<Box<dyn FnOnce()>>,
    closing: Vec<u64>,
    last_fired_timers: Vec<(TimerId, u64)>,
    last_events: Vec<(WindowId, PlatformEvent)>,
    last_coalescer_events_in: u64,
    timer_handler: Option<TimerHandler>,
    check_handler: Option<CheckHandler>,
    close_handler: Option<CloseHandler>,
}

impl<W: ReactorWaiter> Reactor<W> {
    /// 以指定等待策略与预算配置构造反应器。
    #[must_use]
    pub fn new(waiter: W, config: ReactorConfig) -> Self {
        let waker = waiter.waker();
        Self {
            config,
            waiter,
            waker,
            timers: TimerHeap::new(),
            coalescer: EventCoalescer::new(),
            async_signals: Vec::new(),
            microtasks: VecDeque::new(),
            idle_tasks: VecDeque::new(),
            closing: Vec::new(),
            last_fired_timers: Vec::new(),
            last_events: Vec::new(),
            last_coalescer_events_in: 0,
            timer_handler: None,
            check_handler: None,
            close_handler: None,
        }
    }

    /// 只读访问定时器堆。
    #[must_use]
    pub fn timers(&self) -> &TimerHeap {
        &self.timers
    }

    /// 可变访问定时器堆。
    pub fn timers_mut(&mut self) -> &mut TimerHeap {
        &mut self.timers
    }

    /// 可变访问高频事件合并器。
    pub fn coalescer_mut(&mut self) -> &mut EventCoalescer {
        &mut self.coalescer
    }

    /// 只读访问底层等待器(便于测试检查虚拟时钟/统计)。
    #[must_use]
    pub fn waiter(&self) -> &W {
        &self.waiter
    }

    /// 获取可跨线程共享的反应器唤醒句柄。
    #[must_use]
    pub fn waker(&self) -> Arc<dyn ReactorWaker> {
        Arc::clone(&self.waker)
    }

    /// 注册一个与反应器唤醒句柄绑定的 [`AsyncSignal`] 及其消费回调。
    pub fn create_async_signal(&mut self, on_signal: impl FnMut() + 'static) -> AsyncSignal {
        let signal = AsyncSignal::new(Arc::clone(&self.waker));
        self.async_signals
            .push((signal.clone(), Box::new(on_signal)));
        signal
    }

    /// 设置定时器到期回调。
    pub fn set_timer_handler(&mut self, handler: impl FnMut(TimerId, u64) + 'static) {
        self.timer_handler = Some(Box::new(handler));
    }

    /// 设置帧检查阶段(`CheckFrame`)回调。
    pub fn set_check_handler(
        &mut self,
        handler: impl FnMut(&[(WindowId, PlatformEvent)]) + 'static,
    ) {
        self.check_handler = Some(Box::new(handler));
    }

    /// 设置句柄延迟回收阶段(`Close`)回调。
    pub fn set_close_handler(&mut self, handler: impl FnMut(u64) + 'static) {
        self.close_handler = Some(Box::new(handler));
    }

    /// 排入一个高优先级微任务(在阶段 3 优先于空闲任务执行)。
    pub fn push_microtask(&mut self, task: impl FnOnce() + 'static) {
        self.microtasks.push_back(Box::new(task));
    }

    /// 排入一个低优先级空闲回调(在阶段 3 严格受空闲预算限制)。
    pub fn push_idle(&mut self, task: impl FnOnce() + 'static) {
        self.idle_tasks.push_back(Box::new(task));
    }

    /// 将句柄标记为延迟关闭,统一在阶段 6 排空回收以避免重入。
    pub fn defer_close(&mut self, handle_id: u64) {
        self.closing.push(handle_id);
    }

    /// 返回最近一轮 [`Self::run_once`] 触发的定时器列表。
    #[must_use]
    pub fn last_fired_timers(&self) -> &[(TimerId, u64)] {
        &self.last_fired_timers
    }

    /// 返回最近一轮 [`Self::run_once`] 排空后的合并事件。
    #[must_use]
    pub fn last_events(&self) -> &[(WindowId, PlatformEvent)] {
        &self.last_events
    }

    /// 完整执行一轮 libuv 六阶段事件循环。
    pub fn run_once(
        &mut self,
        now_ns: u64,
        elapsed_in_frame_ns: u64,
        vsync_deadline_ns: Option<u64>,
    ) -> ReactorTickStats {
        let mut stats = ReactorTickStats {
            last_phase: LoopPhase::Timers,
            ..Default::default()
        };

        // 1. Timers
        self.last_fired_timers.clear();
        stats.timers_fired = self.timers.pop_expired(now_ns, &mut self.last_fired_timers);
        if let Some(handler) = self.timer_handler.as_mut() {
            for &(id, tag) in &self.last_fired_timers {
                handler(id, tag);
            }
        }

        // 2. PendingAsync
        stats.last_phase = LoopPhase::PendingAsync;
        for (signal, handler) in &mut self.async_signals {
            if signal.take() {
                handler();
                stats.async_signals_fired += 1;
            }
        }

        // 3. IdlePrepare(严格受 remaining frame / idle budget 限制)
        stats.last_phase = LoopPhase::IdlePrepare;
        let remaining_frame_ns = self
            .config
            .frame_budget_ns
            .saturating_sub(elapsed_in_frame_ns);
        let idle_budget_ns = remaining_frame_ns.min(self.config.idle_budget_ns);
        let phase3_start_ns = monotonic_now_ns();

        while let Some(task) = self.microtasks.pop_front() {
            if remaining_frame_ns == 0 {
                self.microtasks.push_front(task);
                break;
            }
            task();
            stats.microtasks_ran += 1;
            if monotonic_now_ns().saturating_sub(phase3_start_ns) >= remaining_frame_ns {
                break;
            }
        }

        while let Some(task) = self.idle_tasks.pop_front() {
            let within_budget = idle_budget_ns > 0
                && monotonic_now_ns().saturating_sub(phase3_start_ns) < idle_budget_ns;
            if !within_budget {
                self.idle_tasks.push_front(task);
                break;
            }
            task();
            stats.idle_ran += 1;
        }
        stats.idle_deferred = self.idle_tasks.len();

        // 4. PollWait(有待处理工作时不阻塞,否则取最近定时器与 vsync 的最小等待时长)
        stats.last_phase = LoopPhase::PollWait;
        let has_pending_work = !self.microtasks.is_empty()
            || !self.idle_tasks.is_empty()
            || !self.closing.is_empty()
            || !self.coalescer.is_empty()
            || self.async_signals.iter().any(|(sig, _)| sig.is_pending());
        let timeout_ns = if has_pending_work {
            Some(0)
        } else {
            let timer_delta = self
                .timers
                .next_deadline_ns()
                .map(|d| d.saturating_sub(now_ns));
            let vsync_delta = vsync_deadline_ns.map(|d| d.saturating_sub(now_ns));
            match (timer_delta, vsync_delta) {
                (Some(a), Some(b)) => Some(a.min(b)),
                (Some(a), None) => Some(a),
                (None, Some(b)) => Some(b),
                (None, None) => None,
            }
        };
        let wait_start_ns = monotonic_now_ns();
        let _ = self.waiter.wait_for(timeout_ns);
        stats.wait_ns = monotonic_now_ns().saturating_sub(wait_start_ns);

        // 5. CheckFrame
        stats.last_phase = LoopPhase::CheckFrame;
        self.last_events = self.coalescer.drain();
        let total_in = self.coalescer.stats().events_in;
        stats.events_in = if total_in < self.last_coalescer_events_in {
            total_in
        } else {
            total_in - self.last_coalescer_events_in
        };
        self.last_coalescer_events_in = total_in;
        stats.events_after_coalesce = self.last_events.len() as u64;
        if let Some(handler) = self.check_handler.as_mut() {
            handler(&self.last_events);
        }

        // 6. Close(交换本地Vec后排空,消除迭代期重入风险)
        stats.last_phase = LoopPhase::Close;
        let closing = std::mem::take(&mut self.closing);
        stats.handles_closed = closing.len();
        if let Some(handler) = self.close_handler.as_mut() {
            for handle_id in closing {
                handler(handle_id);
            }
        }

        stats
    }

    /// 执行一轮六阶段事件循环并一并返回本轮排空后的合并事件(供 [`crate::AppRunner`] 派发)。
    pub fn run_once_collecting(
        &mut self,
        now_ns: u64,
        elapsed_in_frame_ns: u64,
        vsync_deadline_ns: Option<u64>,
    ) -> (ReactorTickStats, Vec<(WindowId, PlatformEvent)>) {
        let stats = self.run_once(now_ns, elapsed_in_frame_ns, vsync_deadline_ns);
        let events = std::mem::take(&mut self.last_events);
        (stats, events)
    }
}

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used, clippy::expect_used)]

    use std::cell::RefCell;
    use std::rc::Rc;
    use std::time::Duration;

    use super::*;
    use crate::platform::PointerKind;

    #[test]
    fn executes_all_six_phases_in_libuv_order() {
        let trace = Rc::new(RefCell::new(Vec::new()));
        let mut reactor = Reactor::new(VirtualWaiter::new(0), ReactorConfig::default());

        let t = Rc::clone(&trace);
        reactor.set_timer_handler(move |_, tag| t.borrow_mut().push(format!("timer:{tag}")));

        let t = Rc::clone(&trace);
        let sig = reactor.create_async_signal(move || t.borrow_mut().push("async".into()));

        let t = Rc::clone(&trace);
        reactor.push_microtask(move || t.borrow_mut().push("microtask".into()));

        let t = Rc::clone(&trace);
        reactor.push_idle(move || t.borrow_mut().push("idle".into()));

        let t = Rc::clone(&trace);
        reactor.set_check_handler(move |evs| t.borrow_mut().push(format!("check:{}", evs.len())));

        let t = Rc::clone(&trace);
        reactor.set_close_handler(move |id| t.borrow_mut().push(format!("close:{id}")));

        let _ = reactor.timers_mut().schedule_once(10, 99);
        sig.send();
        reactor.coalescer_mut().push(
            WindowId(1),
            PlatformEvent::Pointer {
                id: 1,
                kind: PointerKind::Move,
                button: 0,
                x: 1.0,
                y: 2.0,
                scale: 1.0,
            },
        );
        reactor.defer_close(77);

        let stats = reactor.run_once(10, 0, None);
        assert_eq!(stats.last_phase, LoopPhase::Close);
        assert_eq!(stats.timers_fired, 1);
        assert_eq!(stats.async_signals_fired, 1);
        assert_eq!(stats.microtasks_ran, 1);
        assert_eq!(stats.idle_ran, 1);
        assert_eq!(stats.idle_deferred, 0);
        assert_eq!(stats.events_in, 1);
        assert_eq!(stats.events_after_coalesce, 1);
        assert_eq!(stats.handles_closed, 1);
        assert_eq!(
            *trace.borrow(),
            vec![
                "timer:99",
                "async",
                "microtask",
                "idle",
                "check:1",
                "close:77"
            ]
        );
    }

    #[test]
    fn defers_idle_tasks_when_frame_budget_is_exhausted() {
        let config = ReactorConfig {
            frame_budget_ns: 8_000_000,
            idle_budget_ns: 2_000_000,
        };
        let mut reactor = Reactor::new(VirtualWaiter::new(0), config);
        for _ in 0..3 {
            reactor.push_idle(|| {});
        }

        // 帧预算已耗尽:所有空闲回调必须顺延至下一帧。
        let stats = reactor.run_once(0, 8_000_000, None);
        assert_eq!(stats.idle_ran, 0);
        assert_eq!(stats.idle_deferred, 3);

        // 下一帧预算充足时全部执行完毕。
        let next = reactor.run_once(16_000_000, 0, None);
        assert_eq!(next.idle_ran, 3);
        assert_eq!(next.idle_deferred, 0);
    }

    #[test]
    fn defers_remaining_idle_tasks_after_time_budget_expires() {
        let config = ReactorConfig {
            frame_budget_ns: 8_000_000,
            idle_budget_ns: 2_000_000,
        };
        let mut reactor = Reactor::new(VirtualWaiter::new(0), config);
        reactor.push_idle(|| std::thread::sleep(Duration::from_millis(4)));
        reactor.push_idle(|| {});
        reactor.push_idle(|| {});

        let stats = reactor.run_once(0, 0, None);
        assert_eq!(stats.idle_ran, 1);
        assert_eq!(stats.idle_deferred, 2);
    }

    #[test]
    fn poll_wait_uses_nearest_deadline_between_timer_and_vsync() {
        let mut reactor = Reactor::new(VirtualWaiter::new(100), ReactorConfig::default());
        let _ = reactor.timers_mut().schedule_once(500, 1);
        let _ = reactor.run_once(100, 0, Some(300));
        // vsync 300 早于 timer 500,虚拟时钟仅推进 200ns。
        assert_eq!(reactor.waiter().now_ns(), 300);
    }

    #[test]
    fn close_handler_may_defer_more_closes_safely_for_next_tick() {
        let closed = Rc::new(RefCell::new(Vec::new()));
        let mut reactor = Reactor::new(VirtualWaiter::new(0), ReactorConfig::default());
        let c = Rc::clone(&closed);
        reactor.set_close_handler(move |id| c.borrow_mut().push(id));
        reactor.defer_close(1);
        reactor.defer_close(2);

        let stats = reactor.run_once(0, 0, None);
        assert_eq!(stats.handles_closed, 2);
        assert_eq!(*closed.borrow(), vec![1, 2]);
    }
}
