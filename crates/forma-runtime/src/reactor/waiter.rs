//! 反应器等待原语与 `uv_async_send` 风格无锁合并唤醒信号。

use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, Condvar, Mutex, PoisonError};
#[cfg(not(target_arch = "wasm32"))]
use std::time::{Duration, Instant};

/// [`ReactorWaiter::wait_for`] 的返回原因。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum WakeReason {
    /// 收到跨线程显式唤醒信号。
    Signaled,
    /// 等待到达超时截止时间。
    Timeout,
}

/// 跨线程反应器唤醒句柄。
pub trait ReactorWaker: Send + Sync {
    /// 立即唤醒关联的等待器。
    fn wake(&self);
}

/// 反应器阻塞等待策略(生产用 [`CondvarWaiter`],测试/CI 用 [`VirtualWaiter`])。
pub trait ReactorWaiter {
    /// 阻塞等待直到收到唤醒或经过 `timeout_ns`(`None` 表示无超时阻塞)。
    fn wait_for(&self, timeout_ns: Option<u64>) -> WakeReason;

    /// 获取可跨线程共享的唤醒句柄。
    fn waker(&self) -> Arc<dyn ReactorWaker>;
}

struct CondvarState {
    signaled: Mutex<bool>,
    cond: Condvar,
}

struct CondvarWaker {
    state: Arc<CondvarState>,
}

impl ReactorWaker for CondvarWaker {
    fn wake(&self) {
        let mut guard = self
            .state
            .signaled
            .lock()
            .unwrap_or_else(PoisonError::into_inner);
        *guard = true;
        drop(guard);
        self.state.cond.notify_one();
    }
}

/// 基于 `Mutex<bool>` + `Condvar` 的零 CPU 阻塞等待器。
///
/// 正确处理虚假唤醒以及进入等待前已到达的信号,绝不丢失唤醒。
pub struct CondvarWaiter {
    state: Arc<CondvarState>,
}

impl Default for CondvarWaiter {
    fn default() -> Self {
        Self::new()
    }
}

impl CondvarWaiter {
    /// 创建未置位信号的 `CondvarWaiter`。
    #[must_use]
    pub fn new() -> Self {
        Self {
            state: Arc::new(CondvarState {
                signaled: Mutex::new(false),
                cond: Condvar::new(),
            }),
        }
    }
}

impl ReactorWaiter for CondvarWaiter {
    fn wait_for(&self, timeout_ns: Option<u64>) -> WakeReason {
        let mut guard = self
            .state
            .signaled
            .lock()
            .unwrap_or_else(PoisonError::into_inner);
        if *guard {
            *guard = false;
            return WakeReason::Signaled;
        }
        let Some(ns) = timeout_ns else {
            #[cfg(target_arch = "wasm32")]
            {
                drop(guard);
                return WakeReason::Timeout;
            }
            #[cfg(not(target_arch = "wasm32"))]
            {
                while !*guard {
                    guard = self
                        .state
                        .cond
                        .wait(guard)
                        .unwrap_or_else(PoisonError::into_inner);
                }
                *guard = false;
                return WakeReason::Signaled;
            }
        };
        if ns == 0 {
            return WakeReason::Timeout;
        }
        #[cfg(target_arch = "wasm32")]
        {
            drop(guard);
            let _ = ns;
            WakeReason::Timeout
        }
        #[cfg(not(target_arch = "wasm32"))]
        {
            let deadline = Instant::now().checked_add(Duration::from_nanos(ns));
            loop {
                let remaining = match deadline {
                    Some(dl) => dl.saturating_duration_since(Instant::now()),
                    None => Duration::from_secs(u64::MAX),
                };
                if remaining.is_zero() {
                    return WakeReason::Timeout;
                }
                let (next_guard, result) = self
                    .state
                    .cond
                    .wait_timeout(guard, remaining)
                    .unwrap_or_else(PoisonError::into_inner);
                guard = next_guard;
                if *guard {
                    *guard = false;
                    return WakeReason::Signaled;
                }
                if result.timed_out() {
                    return WakeReason::Timeout;
                }
            }
        }
    }

    fn waker(&self) -> Arc<dyn ReactorWaker> {
        Arc::new(CondvarWaker {
            state: Arc::clone(&self.state),
        })
    }
}

struct VirtualState {
    signaled: AtomicBool,
    now_ns: AtomicU64,
    wait_calls: AtomicU64,
    total_waited_ns: AtomicU64,
}

struct VirtualWaker {
    state: Arc<VirtualState>,
}

impl ReactorWaker for VirtualWaker {
    fn wake(&self) {
        self.state.signaled.store(true, Ordering::Release);
    }
}

/// 确定性虚拟时钟等待器(供单元测试与 CI 使用,零真实睡眠)。
#[derive(Clone)]
pub struct VirtualWaiter {
    state: Arc<VirtualState>,
}

impl VirtualWaiter {
    /// 以指定初始虚拟时间戳(纳秒)构造。
    #[must_use]
    pub fn new(initial_ns: u64) -> Self {
        Self {
            state: Arc::new(VirtualState {
                signaled: AtomicBool::new(false),
                now_ns: AtomicU64::new(initial_ns),
                wait_calls: AtomicU64::new(0),
                total_waited_ns: AtomicU64::new(0),
            }),
        }
    }

    /// 读取当前虚拟时钟(纳秒)。
    #[must_use]
    pub fn now_ns(&self) -> u64 {
        self.state.now_ns.load(Ordering::Acquire)
    }

    /// 读取累计 `wait_for` 调用次数。
    #[must_use]
    pub fn wait_calls(&self) -> u64 {
        self.state.wait_calls.load(Ordering::Acquire)
    }

    /// 读取累计推进的虚拟等待时长(纳秒)。
    #[must_use]
    pub fn total_waited_ns(&self) -> u64 {
        self.state.total_waited_ns.load(Ordering::Acquire)
    }
}

impl ReactorWaiter for VirtualWaiter {
    fn wait_for(&self, timeout_ns: Option<u64>) -> WakeReason {
        self.state.wait_calls.fetch_add(1, Ordering::Relaxed);
        if self.state.signaled.swap(false, Ordering::AcqRel) {
            return WakeReason::Signaled;
        }
        if let Some(ns) = timeout_ns {
            saturating_fetch_add(&self.state.now_ns, ns);
            saturating_fetch_add(&self.state.total_waited_ns, ns);
        }
        WakeReason::Timeout
    }

    fn waker(&self) -> Arc<dyn ReactorWaker> {
        Arc::new(VirtualWaker {
            state: Arc::clone(&self.state),
        })
    }
}

fn saturating_fetch_add(target: &AtomicU64, delta: u64) {
    let mut cur = target.load(Ordering::Relaxed);
    while let Err(actual) = target.compare_exchange_weak(
        cur,
        cur.saturating_add(delta),
        Ordering::Relaxed,
        Ordering::Relaxed,
    ) {
        cur = actual;
    }
}

/// `uv_async_send` 风格的无锁合并唤醒信号。
///
/// 仅在 `false -> true` 跃迁时调用底层 [`ReactorWaker::wake`],
/// 使工作线程的高频突发通知折叠为极少数唤醒。
#[derive(Clone)]
pub struct AsyncSignal {
    pending: Arc<AtomicBool>,
    waker: Arc<dyn ReactorWaker>,
}

impl AsyncSignal {
    /// 绑定指定唤醒器构造异步信号。
    #[must_use]
    pub fn new(waker: Arc<dyn ReactorWaker>) -> Self {
        Self {
            pending: Arc::new(AtomicBool::new(false)),
            waker,
        }
    }

    /// 无锁触发信号;仅在首次置位时唤醒等待线程。
    pub fn send(&self) {
        // Release 与 UI 线程 `take()` 的 AcqRel 配对,确保生产者在 send 之前的写入可见。
        if !self.pending.swap(true, Ordering::Release) {
            self.waker.wake();
        }
    }

    /// 原子消费挂起标志;若曾被触发返回 `true`。
    #[must_use]
    pub fn take(&self) -> bool {
        self.pending.swap(false, Ordering::AcqRel)
    }

    /// 查询当前是否处于待消费态(不清除标志)。
    #[must_use]
    pub fn is_pending(&self) -> bool {
        self.pending.load(Ordering::Acquire)
    }
}

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used, clippy::expect_used)]

    use std::thread;

    use super::*;

    struct CountingWaker(Arc<AtomicU64>);

    impl ReactorWaker for CountingWaker {
        fn wake(&self) {
            self.0.fetch_add(1, Ordering::Relaxed);
        }
    }

    #[test]
    fn async_signal_coalesces_hundred_thousand_burst_sends() {
        let wakes = Arc::new(AtomicU64::new(0));
        let signal = AsyncSignal::new(Arc::new(CountingWaker(Arc::clone(&wakes))));

        let handles: Vec<_> = (0..4)
            .map(|_| {
                let sig = signal.clone();
                thread::spawn(move || {
                    for _ in 0..25_000 {
                        sig.send();
                    }
                })
            })
            .collect();
        for h in handles {
            h.join().unwrap();
        }

        // 100,000 并发发送未消费时仅发生一次 false -> true 跃迁。
        assert_eq!(wakes.load(Ordering::Relaxed), 1);
        assert!(signal.take());
        assert!(!signal.take());
    }

    #[test]
    fn condvar_waiter_wakes_immediately_from_other_thread() {
        let waiter = Arc::new(CondvarWaiter::new());
        let waker = waiter.waker();

        let starter = thread::spawn(move || {
            thread::sleep(Duration::from_millis(10));
            waker.wake();
        });

        let start = Instant::now();
        let reason = waiter.wait_for(Some(2_000_000_000));
        let elapsed = start.elapsed();
        starter.join().unwrap();

        assert_eq!(reason, WakeReason::Signaled);
        assert!(
            elapsed < Duration::from_millis(500),
            "expected prompt cross-thread wakeup, took {elapsed:?}"
        );
    }

    #[test]
    fn virtual_waiter_advances_clock_deterministically() {
        let waiter = VirtualWaiter::new(1_000);
        assert_eq!(waiter.wait_for(Some(500)), WakeReason::Timeout);
        assert_eq!(waiter.now_ns(), 1_500);
        assert_eq!(waiter.total_waited_ns(), 500);

        waiter.waker().wake();
        assert_eq!(waiter.wait_for(Some(500)), WakeReason::Signaled);
        assert_eq!(waiter.now_ns(), 1_500);
        assert_eq!(waiter.wait_calls(), 2);
    }
}
