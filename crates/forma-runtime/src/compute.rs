//! UI / 计算分离运行时(`ComputePool` + `ComputeBridge`)。
//!
//! 契约:工作线程仅执行纯计算并投递 [`ComputeEvent`],经 [`AsyncSignal`] 唤醒 UI 线程;
//! [`ComputeBridge::drain_budgeted`] **必须在 UI 线程调用**(P0/P1 阶段,P3 布局前),
//! 严禁从工作线程直接变更 `FrameEngine` 或响应式 `Signal`。

use std::collections::VecDeque;
#[cfg(not(all(target_arch = "wasm32", not(target_feature = "atomics"))))]
use std::sync::Condvar;
#[cfg(not(all(target_arch = "wasm32", not(target_feature = "atomics"))))]
use std::sync::atomic::AtomicU64;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};
#[cfg(not(all(target_arch = "wasm32", not(target_feature = "atomics"))))]
use std::thread;
use std::thread::JoinHandle;
#[cfg(test)]
use std::time::Instant;

use crate::engine::monotonic_now_ns;
use crate::platform::capability_denied;

use forma_kernel::FormaError;

use crate::reactor::AsyncSignal;

/// 计算任务优先级(数值越大越优先调度)。
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum TaskPriority {
    /// 低优先级后台任务。
    Background = 0,
    /// 普通任务。
    Normal = 1,
    /// 交互关键路径任务(最高优先级)。
    Interactive = 2,
}

/// 计算任务唯一标识。
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct JobId(pub u64);

/// 协作式取消令牌(`Clone`,无锁原子标志)。
#[derive(Clone, Debug, Default)]
pub struct CancellationToken {
    cancelled: Arc<AtomicBool>,
}

impl CancellationToken {
    /// 创建未取消的令牌。
    #[must_use]
    pub fn new() -> Self {
        Self::default()
    }
    /// 请求取消关联任务。
    pub fn cancel(&self) {
        self.cancelled.store(true, Ordering::Release);
    }
    /// 查询是否已被请求取消。
    #[must_use]
    pub fn is_cancelled(&self) -> bool {
        self.cancelled.load(Ordering::Acquire)
    }
}

/// 计算任务执行状态(供 [`JobHandle`] 查询与阻塞等待)。
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum JobStatus {
    /// 排队中或正在执行。
    Pending,
    /// 正常完成。
    Completed,
    /// 在排队期或执行中取消。
    Cancelled,
    /// 工作线程捕获到任务 panic 或失败。
    Failed(FormaError),
}

#[derive(Debug)]
struct JobOutcome {
    status: Mutex<JobStatus>,
    #[cfg(not(all(target_arch = "wasm32", not(target_feature = "atomics"))))]
    cond: Condvar,
}

impl JobOutcome {
    fn new() -> Self {
        Self {
            status: Mutex::new(JobStatus::Pending),
            #[cfg(not(all(target_arch = "wasm32", not(target_feature = "atomics"))))]
            cond: Condvar::new(),
        }
    }

    fn status(&self) -> JobStatus {
        lock_unpoison(&self.status).clone()
    }

    fn finish(&self, status: JobStatus) {
        let mut guard = lock_unpoison(&self.status);
        *guard = status;
        drop(guard);
        #[cfg(not(all(target_arch = "wasm32", not(target_feature = "atomics"))))]
        self.cond.notify_all();
    }

    fn wait(&self) -> JobStatus {
        #[cfg(all(target_arch = "wasm32", not(target_feature = "atomics")))]
        {
            self.status()
        }
        #[cfg(not(all(target_arch = "wasm32", not(target_feature = "atomics"))))]
        {
            let mut guard = lock_unpoison(&self.status);
            while matches!(*guard, JobStatus::Pending) {
                guard = self
                    .cond
                    .wait(guard)
                    .unwrap_or_else(PoisonError::into_inner);
            }
            guard.clone()
        }
    }
}

/// Execution-wait capability reported by [`JobHandle::wait_mode`] (`SPEC-V6-02-R5`, `P1-2`).
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum WaitMode {
    /// True blocking wait supported (OS threads/condvar or `wasm32 + atomics`; `as_str() == "atomics-ring"`).
    AtomicsBlocking,
    /// Non-blocking poll only (`wasm32` without `+atomics`, or single-threaded worker transport;
    /// `as_str() == "async-poll"`). [`JobHandle::wait`] returns the current [`JobStatus`] immediately.
    AsyncPollOnly,
}

impl WaitMode {
    /// Stable diagnostic label (`"atomics-ring"` or `"async-poll"`).
    #[must_use]
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::AtomicsBlocking => "atomics-ring",
            Self::AsyncPollOnly => "async-poll",
        }
    }

    /// Classify wait semantics for `(is_wasm32, has_atomics)`.
    #[must_use]
    pub const fn for_target(is_wasm32: bool, has_atomics: bool) -> Self {
        if is_wasm32 && !has_atomics {
            Self::AsyncPollOnly
        } else {
            Self::AtomicsBlocking
        }
    }

    /// Compile-time wait mode for the current target.
    #[must_use]
    pub const fn current_target() -> Self {
        Self::for_target(
            cfg!(target_arch = "wasm32"),
            cfg!(target_feature = "atomics"),
        )
    }
}

/// 已提交任务的句柄(含代际号与取消令牌)。
#[derive(Clone, Debug)]
pub struct JobHandle {
    /// 任务唯一标识。
    pub id: JobId,
    /// 任务所属代际号。
    pub epoch: u64,
    /// 协作式取消令牌。
    pub token: CancellationToken,
    wait_mode: WaitMode,
    outcome: Arc<JobOutcome>,
}

impl JobHandle {
    /// 请求取消该任务。
    pub fn cancel(&self) {
        self.token.cancel();
    }
    /// 查询当前句柄的等待契约([`WaitMode::AtomicsBlocking`] 或 [`WaitMode::AsyncPollOnly`])。
    #[must_use]
    pub const fn wait_mode(&self) -> WaitMode {
        self.wait_mode
    }
    /// 查询当前任务状态(非阻塞,返回拥有副本)。
    #[must_use]
    pub fn status(&self) -> JobStatus {
        self.outcome.status()
    }
    /// 若任务失败(例如工作线程捕获到 panic),返回对应 [`FormaError`]。
    #[must_use]
    pub fn error(&self) -> Option<FormaError> {
        match self.status() {
            JobStatus::Failed(err) => Some(err),
            JobStatus::Pending | JobStatus::Completed | JobStatus::Cancelled => None,
        }
    }
    /// 阻塞等待任务到达终态并唤醒等待者;[`WaitMode::AsyncPollOnly`] 下显式退化为瞬时状态查询。
    #[must_use]
    pub fn wait(&self) -> JobStatus {
        if matches!(self.wait_mode, WaitMode::AsyncPollOnly) {
            self.outcome.status()
        } else {
            self.outcome.wait()
        }
    }
}

/// 从计算线程发回 UI 线程的事件信封。
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum ComputeEvent<T> {
    /// 进度报告。
    Progress {
        /// 任务 ID。
        id: JobId,
        /// 任务代际。
        epoch: u64,
        /// 进度百分比(0..=100)。
        percent: u8,
        /// 可读进度说明。
        message: String,
    },
    /// 任务正常完成。
    Completed {
        /// 任务 ID。
        id: JobId,
        /// 任务代际。
        epoch: u64,
        /// 计算结果。
        value: T,
    },
    /// 任务已取消(排队期跳过或执行中退出)。
    Cancelled {
        /// 任务 ID。
        id: JobId,
        /// 任务代际。
        epoch: u64,
    },
    /// 任务执行失败(例如工作线程捕获到 panic)。
    Failed {
        /// 任务 ID。
        id: JobId,
        /// 任务代际。
        epoch: u64,
        /// 结构化失败原因。
        error: FormaError,
    },
}

impl<T> ComputeEvent<T> {
    /// 返回事件所属任务 ID。
    #[must_use]
    pub const fn id(&self) -> JobId {
        match self {
            Self::Progress { id, .. }
            | Self::Completed { id, .. }
            | Self::Cancelled { id, .. }
            | Self::Failed { id, .. } => *id,
        }
    }
    /// 返回事件所属代际号。
    #[must_use]
    pub const fn epoch(&self) -> u64 {
        match self {
            Self::Progress { epoch, .. }
            | Self::Completed { epoch, .. }
            | Self::Cancelled { epoch, .. }
            | Self::Failed { epoch, .. } => *epoch,
        }
    }
}

/// [`ComputeBridge::drain_budgeted`] 单帧提交报告。
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct CommitReport {
    /// 本帧已提交的新鲜事件数。
    pub committed: usize,
    /// 因代际过期被丢弃的旧事件数。
    pub dropped_stale: usize,
    /// 因预算耗尽顺延到下一帧的事件数。
    pub deferred: usize,
    /// 本次排空耗时(纳秒)。
    pub elapsed_ns: u64,
}

const COMPUTE_POOL_EXTENSION: &str = "compute-pool";
const WORKER_SPAWN_UNAVAILABLE: &str = "worker-spawn-unavailable";
const WORKER_API_UNAVAILABLE: &str = "worker-api-unavailable";
const MISSING_COOP_COEP: &str = "missing-coop-coep: crossOriginIsolated=false";
const MISSING_SHARED_ARRAY_BUFFER: &str = "missing-shared-array-buffer";

/// Host/browser concurrency capabilities probed before creating a compute pool (`SPEC-V5-06-R1`).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct WebComputeCapabilities {
    /// Whether `globalThis.Worker` is available.
    pub worker_supported: bool,
    /// Whether `globalThis.SharedArrayBuffer` is defined.
    pub shared_array_buffer: bool,
    /// Whether `globalThis.crossOriginIsolated === true` (COOP + COEP active).
    pub cross_origin_isolated: bool,
}

/// High-level concurrency mode available on the current platform (`SPEC-V5-06-R1`).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ComputeCapabilityStatus {
    /// OS threads (or `wasm32 + atomics`) are available for closure-based [`ComputePool`].
    NativeThreads,
    /// Dedicated Web Workers with `COOP`/`COEP` + `SharedArrayBuffer` are ready.
    SharedMemoryWorkers,
    /// Dedicated Web Workers work via message passing only (no `COOP`/`COEP` or `SharedArrayBuffer`).
    MessageWorkersOnly,
    /// No background worker execution is available.
    Unavailable {
        /// Stable diagnostic reason string.
        reason: &'static str,
    },
}

impl WebComputeCapabilities {
    /// Classify probed Web compute capabilities into a concrete runtime mode.
    #[must_use]
    pub const fn classify(self) -> ComputeCapabilityStatus {
        if !self.worker_supported {
            ComputeCapabilityStatus::Unavailable {
                reason: WORKER_API_UNAVAILABLE,
            }
        } else if self.cross_origin_isolated && self.shared_array_buffer {
            ComputeCapabilityStatus::SharedMemoryWorkers
        } else {
            ComputeCapabilityStatus::MessageWorkersOnly
        }
    }

    /// Explain why shared-memory workers cannot start, or `None` when ready.
    #[must_use]
    pub const fn shared_memory_unavailable_reason(self) -> Option<&'static str> {
        if !self.worker_supported {
            Some(WORKER_API_UNAVAILABLE)
        } else if !self.cross_origin_isolated {
            Some(MISSING_COOP_COEP)
        } else if !self.shared_array_buffer {
            Some(MISSING_SHARED_ARRAY_BUFFER)
        } else {
            None
        }
    }
}

/// Fail immediately if `caps` cannot back shared-memory Web Workers (never hangs promises).
///
/// # Errors
/// Returns [`FormaError::CapabilityDenied`] with extension `"compute-pool"` and an explicit reason.
pub fn check_shared_memory_ready(caps: WebComputeCapabilities) -> Result<(), FormaError> {
    match caps.shared_memory_unavailable_reason() {
        Some(reason) => Err(capability_denied(COMPUTE_POOL_EXTENSION, reason)),
        None => Ok(()),
    }
}

/// Pure-data request dispatched over a [`WorkerTransport`] (`SPEC-V5-06-R1`).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct WorkerTaskRequest {
    /// Unique job identifier.
    pub id: JobId,
    /// Caller-supplied generation epoch for stale-result filtering.
    pub epoch: u64,
    /// Monotonic worker-slot generation guarding cancel-vs-late-reply races.
    pub generation: u64,
    /// Scheduling priority.
    pub priority: TaskPriority,
    /// Operation name understood by the worker script (`"echo"`, `"sum_u32"`, etc.).
    pub op: String,
    /// Binary payload bytes.
    pub payload: Vec<u8>,
}

/// Pure-data response polled back from a [`WorkerTransport`] (`SPEC-V5-06-R1`).
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum WorkerTaskResponse {
    /// Intermediate progress update.
    Progress {
        /// Job identifier.
        id: JobId,
        /// Caller epoch.
        epoch: u64,
        /// Worker-slot generation echoed from [`WorkerTaskRequest::generation`].
        generation: u64,
        /// Progress percentage (`0..=100`).
        percent: u8,
        /// Human-readable status text.
        message: String,
    },
    /// Job completed successfully.
    Completed {
        /// Job identifier.
        id: JobId,
        /// Caller epoch.
        epoch: u64,
        /// Worker-slot generation echoed from [`WorkerTaskRequest::generation`].
        generation: u64,
        /// Result bytes.
        payload: Vec<u8>,
    },
    /// Job cancelled.
    Cancelled {
        /// Job identifier.
        id: JobId,
        /// Caller epoch.
        epoch: u64,
        /// Worker-slot generation echoed from [`WorkerTaskRequest::generation`].
        generation: u64,
    },
    /// Job failed (JS exception, `messageerror`, or timeout).
    Failed {
        /// Job identifier.
        id: JobId,
        /// Caller epoch.
        epoch: u64,
        /// Worker-slot generation echoed from [`WorkerTaskRequest::generation`].
        generation: u64,
        /// Structured failure reason.
        error: FormaError,
    },
}

impl WorkerTaskResponse {
    /// Job identifier carried by this response.
    #[must_use]
    pub const fn id(&self) -> JobId {
        match self {
            Self::Progress { id, .. }
            | Self::Completed { id, .. }
            | Self::Cancelled { id, .. }
            | Self::Failed { id, .. } => *id,
        }
    }

    /// Epoch carried by this response.
    #[must_use]
    pub const fn epoch(&self) -> u64 {
        match self {
            Self::Progress { epoch, .. }
            | Self::Completed { epoch, .. }
            | Self::Cancelled { epoch, .. }
            | Self::Failed { epoch, .. } => *epoch,
        }
    }

    /// Worker-slot generation carried by this response.
    #[must_use]
    pub const fn generation(&self) -> u64 {
        match self {
            Self::Progress { generation, .. }
            | Self::Completed { generation, .. }
            | Self::Cancelled { generation, .. }
            | Self::Failed { generation, .. } => *generation,
        }
    }
}

/// Platform-neutral message-passing Worker backend (`ADR-018` clean; browser impl lives in `forma-platform`).
pub trait WorkerTransport {
    /// Return probed concurrency capabilities.
    fn capabilities(&self) -> WebComputeCapabilities;
    /// Maximum number of concurrent worker slots supported by this transport.
    fn worker_count(&self) -> usize;
    /// Dispatch a task request to `worker_idx`.
    ///
    /// # Errors
    /// Returns [`FormaError`] if the worker cannot be spawned or `postMessage` fails.
    fn dispatch(&mut self, worker_idx: usize, req: WorkerTaskRequest) -> Result<(), FormaError>;
    /// Cancel (and on browsers terminate) `worker_idx` running job `id`.
    fn cancel(&mut self, worker_idx: usize, id: JobId);
    /// Drain completed, progress, cancelled, or error responses since the previous poll.
    fn poll_responses(&mut self) -> Vec<WorkerTaskResponse>;
    /// Terminate all workers and release backing resources.
    fn shutdown(&mut self);
}

struct QueuedWorkerJob {
    id: JobId,
    epoch: u64,
    priority: TaskPriority,
    op: String,
    payload: Vec<u8>,
    timeout_ns: Option<u64>,
    token: CancellationToken,
    outcome: Arc<JobOutcome>,
}

struct ActiveWorkerSlot {
    id: JobId,
    epoch: u64,
    generation: u64,
    deadline_ns: Option<u64>,
    token: CancellationToken,
    outcome: Arc<JobOutcome>,
}

/// Single-threaded priority scheduler over a [`WorkerTransport`] (`SPEC-V5-06-R1`).
///
/// Works on non-atomic `wasm32` without requiring `Send` on browser `Worker` objects,
/// while staying 100% testable on macOS/Linux via mock transports.
pub struct WorkerComputePool<T: WorkerTransport> {
    transport: T,
    queue_capacity: usize,
    next_id: u64,
    worker_generations: Vec<u64>,
    slots: Vec<Option<ActiveWorkerSlot>>,
    interactive: VecDeque<QueuedWorkerJob>,
    normal: VecDeque<QueuedWorkerJob>,
    background: VecDeque<QueuedWorkerJob>,
}

impl<T: WorkerTransport> WorkerComputePool<T> {
    /// Create a message-passing worker pool.
    ///
    /// # Errors
    /// Returns [`FormaError::CapabilityDenied`] immediately if `worker_count == 0`,
    /// `transport.worker_count() == 0`, or `!transport.capabilities().worker_supported`.
    pub fn new(
        transport: T,
        worker_count: usize,
        queue_capacity: usize,
    ) -> Result<Self, FormaError> {
        let caps = transport.capabilities();
        if !caps.worker_supported {
            return Err(capability_denied(
                COMPUTE_POOL_EXTENSION,
                WORKER_API_UNAVAILABLE,
            ));
        }
        let slot_count = worker_count.min(transport.worker_count()).min(16);
        if slot_count == 0 {
            return Err(capability_denied(
                COMPUTE_POOL_EXTENSION,
                WORKER_SPAWN_UNAVAILABLE,
            ));
        }
        Ok(Self {
            transport,
            queue_capacity: queue_capacity.max(1),
            next_id: 1,
            worker_generations: vec![1; slot_count],
            slots: (0..slot_count).map(|_| None).collect(),
            interactive: VecDeque::new(),
            normal: VecDeque::new(),
            background: VecDeque::new(),
        })
    }

    /// Create a worker pool requiring `COOP`/`COEP` + `SharedArrayBuffer`.
    ///
    /// # Errors
    /// Fails immediately with [`FormaError::CapabilityDenied`] if shared-memory prerequisites
    /// are missing (never stalls waiting for unavailable globals).
    pub fn new_shared_memory(
        transport: T,
        worker_count: usize,
        queue_capacity: usize,
    ) -> Result<Self, FormaError> {
        check_shared_memory_ready(transport.capabilities())?;
        Self::new(transport, worker_count, queue_capacity)
    }

    /// Current concurrency classification for this pool's transport.
    #[must_use]
    pub fn capability_status(&self) -> ComputeCapabilityStatus {
        self.transport.capabilities().classify()
    }

    /// Probed Web compute capabilities reported by the transport.
    #[must_use]
    pub fn capabilities(&self) -> WebComputeCapabilities {
        self.transport.capabilities()
    }

    /// Number of queued (not yet dispatched) jobs.
    #[must_use]
    pub fn queued_count(&self) -> usize {
        self.interactive.len() + self.normal.len() + self.background.len()
    }

    /// Number of active in-flight worker slots.
    #[must_use]
    pub fn active_count(&self) -> usize {
        self.slots.iter().filter(|s| s.is_some()).count()
    }

    /// Enqueue a pure-data task and dispatch immediately if a worker slot is free.
    ///
    /// # Errors
    /// Returns [`FormaError::InvalidOperation`] if the queue is full.
    pub fn try_submit(
        &mut self,
        priority: TaskPriority,
        epoch: u64,
        op: String,
        payload: Vec<u8>,
        timeout_ns: Option<u64>,
    ) -> Result<JobHandle, FormaError> {
        if self.queued_count() >= self.queue_capacity {
            return Err(FormaError::InvalidOperation {
                reason: format!("compute queue full (capacity={})", self.queue_capacity),
            });
        }
        let id = JobId(self.next_id);
        self.next_id = self.next_id.wrapping_add(1).max(1);
        let token = CancellationToken::new();
        let outcome = Arc::new(JobOutcome::new());
        let job = QueuedWorkerJob {
            id,
            epoch,
            priority,
            op,
            payload,
            timeout_ns,
            token: token.clone(),
            outcome: Arc::clone(&outcome),
        };
        match priority {
            TaskPriority::Interactive => self.interactive.push_back(job),
            TaskPriority::Normal => self.normal.push_back(job),
            TaskPriority::Background => self.background.push_back(job),
        }
        self.dispatch_ready();
        Ok(JobHandle {
            id,
            epoch,
            token,
            wait_mode: WaitMode::AsyncPollOnly,
            outcome,
        })
    }

    /// Cancel a queued or in-flight job, bumping worker generation so late replies are ignored.
    pub fn cancel(&mut self, id: JobId) {
        for queue in [
            &mut self.interactive,
            &mut self.normal,
            &mut self.background,
        ] {
            if let Some(pos) = queue.iter().position(|j| j.id == id)
                && let Some(job) = queue.remove(pos)
            {
                job.token.cancel();
                job.outcome.finish(JobStatus::Cancelled);
                return;
            }
        }
        for idx in 0..self.slots.len() {
            let matched = self.slots[idx].as_ref().is_some_and(|s| s.id == id);
            if matched && let Some(slot) = self.slots[idx].take() {
                slot.token.cancel();
                slot.outcome.finish(JobStatus::Cancelled);
                self.bump_generation(idx);
                self.transport.cancel(idx, id);
                return;
            }
        }
    }

    /// Drain transport responses, enforce cooperative cancels and deadlines, and fill idle slots.
    pub fn poll(&mut self) -> Vec<WorkerTaskResponse> {
        let mut accepted = Vec::new();
        let responses = self.transport.poll_responses();
        for resp in responses {
            let resp_id = resp.id();
            let resp_epoch = resp.epoch();
            let resp_gen = resp.generation();
            let Some(slot_idx) = self.slots.iter().position(|opt| {
                opt.as_ref().is_some_and(|s| {
                    s.id == resp_id && s.epoch == resp_epoch && s.generation == resp_gen
                })
            }) else {
                // Late/stale reply from a cancelled, timed-out, or superseded worker generation.
                continue;
            };
            match &resp {
                WorkerTaskResponse::Progress { .. } => {
                    accepted.push(resp);
                }
                WorkerTaskResponse::Completed { .. } => {
                    if let Some(slot) = self.slots[slot_idx].take() {
                        let status = if slot.token.is_cancelled() {
                            JobStatus::Cancelled
                        } else {
                            JobStatus::Completed
                        };
                        slot.outcome.finish(status);
                        self.bump_generation(slot_idx);
                    }
                    accepted.push(resp);
                }
                WorkerTaskResponse::Cancelled { .. } => {
                    if let Some(slot) = self.slots[slot_idx].take() {
                        slot.outcome.finish(JobStatus::Cancelled);
                        self.bump_generation(slot_idx);
                    }
                    accepted.push(resp);
                }
                WorkerTaskResponse::Failed { error, .. } => {
                    if let Some(slot) = self.slots[slot_idx].take() {
                        slot.outcome.finish(JobStatus::Failed(error.clone()));
                        self.bump_generation(slot_idx);
                    }
                    accepted.push(resp);
                }
            }
        }

        let now = monotonic_now_ns();
        for idx in 0..self.slots.len() {
            let cancelled = self.slots[idx]
                .as_ref()
                .is_some_and(|s| s.token.is_cancelled());
            if cancelled && let Some(slot) = self.slots[idx].take() {
                slot.outcome.finish(JobStatus::Cancelled);
                self.bump_generation(idx);
                self.transport.cancel(idx, slot.id);
                accepted.push(WorkerTaskResponse::Cancelled {
                    id: slot.id,
                    epoch: slot.epoch,
                    generation: slot.generation,
                });
                continue;
            }
            let timed_out = self.slots[idx]
                .as_ref()
                .and_then(|s| s.deadline_ns)
                .is_some_and(|deadline| now >= deadline);
            if timed_out && let Some(slot) = self.slots[idx].take() {
                let err = FormaError::InvalidOperation {
                    reason: format!("worker job {:?} timed out", slot.id),
                };
                slot.outcome.finish(JobStatus::Failed(err.clone()));
                self.bump_generation(idx);
                self.transport.cancel(idx, slot.id);
                accepted.push(WorkerTaskResponse::Failed {
                    id: slot.id,
                    epoch: slot.epoch,
                    generation: slot.generation,
                    error: err,
                });
            }
        }

        self.dispatch_ready();
        accepted
    }

    fn bump_generation(&mut self, idx: usize) {
        if let Some(gen_slot) = self.worker_generations.get_mut(idx) {
            *gen_slot = gen_slot.wrapping_add(1).max(1);
        }
    }

    fn pop_highest(&mut self) -> Option<QueuedWorkerJob> {
        self.interactive
            .pop_front()
            .or_else(|| self.normal.pop_front())
            .or_else(|| self.background.pop_front())
    }

    fn dispatch_ready(&mut self) {
        let now = monotonic_now_ns();
        for idx in 0..self.slots.len() {
            if self.slots[idx].is_some() {
                continue;
            }
            let Some(job) = self.pop_highest() else {
                break;
            };
            if job.token.is_cancelled() {
                job.outcome.finish(JobStatus::Cancelled);
                continue;
            }
            let generation = self.worker_generations.get(idx).copied().unwrap_or(1);
            let req = WorkerTaskRequest {
                id: job.id,
                epoch: job.epoch,
                generation,
                priority: job.priority,
                op: job.op,
                payload: job.payload,
            };
            match self.transport.dispatch(idx, req) {
                Ok(()) => {
                    let deadline_ns = job.timeout_ns.map(|d| now.saturating_add(d));
                    self.slots[idx] = Some(ActiveWorkerSlot {
                        id: job.id,
                        epoch: job.epoch,
                        generation,
                        deadline_ns,
                        token: job.token,
                        outcome: job.outcome,
                    });
                }
                Err(err) => {
                    self.bump_generation(idx);
                    job.outcome.finish(JobStatus::Failed(err));
                }
            }
        }
    }

    #[cfg(test)]
    fn force_deadline_for_test(&mut self, id: JobId, deadline_ns: u64) {
        for slot in self.slots.iter_mut().flatten() {
            if slot.id == id {
                slot.deadline_ns = Some(deadline_ns);
            }
        }
    }
}

impl<T: WorkerTransport> Drop for WorkerComputePool<T> {
    fn drop(&mut self) {
        self.transport.shutdown();
    }
}

#[cfg(not(all(target_arch = "wasm32", not(target_feature = "atomics"))))]
type CancelHook = Box<dyn FnOnce() + Send + 'static>;
#[cfg(not(all(target_arch = "wasm32", not(target_feature = "atomics"))))]
type PanicHook = Box<dyn FnOnce(FormaError) + Send + 'static>;
#[cfg(not(all(target_arch = "wasm32", not(target_feature = "atomics"))))]
type JobTask = Box<dyn FnOnce(&CancellationToken) + Send + 'static>;

#[cfg(not(all(target_arch = "wasm32", not(target_feature = "atomics"))))]
struct QueuedJob {
    token: CancellationToken,
    run: JobTask,
    on_cancel: Option<CancelHook>,
    on_panic: Option<PanicHook>,
    outcome: Arc<JobOutcome>,
}

#[cfg(not(all(target_arch = "wasm32", not(target_feature = "atomics"))))]
fn panic_payload_message(payload: &(dyn std::any::Any + Send)) -> String {
    if let Some(s) = payload.downcast_ref::<&'static str>() {
        (*s).to_string()
    } else if let Some(s) = payload.downcast_ref::<String>() {
        s.clone()
    } else {
        String::from("non-string panic payload")
    }
}

#[derive(Default)]
struct PoolQueues {
    #[cfg(not(all(target_arch = "wasm32", not(target_feature = "atomics"))))]
    interactive: VecDeque<QueuedJob>,
    #[cfg(not(all(target_arch = "wasm32", not(target_feature = "atomics"))))]
    normal: VecDeque<QueuedJob>,
    #[cfg(not(all(target_arch = "wasm32", not(target_feature = "atomics"))))]
    background: VecDeque<QueuedJob>,
    #[cfg(not(all(target_arch = "wasm32", not(target_feature = "atomics"))))]
    shutdown: bool,
}

impl PoolQueues {
    fn len(&self) -> usize {
        #[cfg(all(target_arch = "wasm32", not(target_feature = "atomics")))]
        {
            0
        }
        #[cfg(not(all(target_arch = "wasm32", not(target_feature = "atomics"))))]
        {
            self.interactive.len() + self.normal.len() + self.background.len()
        }
    }
    #[cfg(not(all(target_arch = "wasm32", not(target_feature = "atomics"))))]
    fn pop_highest(&mut self) -> Option<QueuedJob> {
        self.interactive
            .pop_front()
            .or_else(|| self.normal.pop_front())
            .or_else(|| self.background.pop_front())
    }
}

struct PoolShared {
    queues: Mutex<PoolQueues>,
    #[cfg(not(all(target_arch = "wasm32", not(target_feature = "atomics"))))]
    cond: Condvar,
}

fn lock_unpoison<T>(mutex: &Mutex<T>) -> MutexGuard<'_, T> {
    mutex.lock().unwrap_or_else(PoisonError::into_inner)
}

/// 有界三级优先级计算线程池。
///
/// 队列满时通过 [`FormaError::InvalidOperation`] 施加背压;`Drop` 时优雅 `join` 全部线程。
pub struct ComputePool {
    shared: Arc<PoolShared>,
    queue_capacity: usize,
    #[cfg(not(all(target_arch = "wasm32", not(target_feature = "atomics"))))]
    next_id: AtomicU64,
    workers: Vec<JoinHandle<()>>,
}

impl ComputePool {
    /// 创建计算线程池(`worker_count` 必须为 `1..=16`,超出 `16` 时钳制至 `16`;
    /// `queue_capacity` 至少为 `1`)。
    ///
    /// # Errors
    /// 当 `worker_count == 0`、目标为无 `atomics` 的 `wasm32`,或工作线程创建失败时
    /// 返回 [`FormaError::CapabilityDenied`]。
    pub fn new(worker_count: usize, queue_capacity: usize) -> Result<Self, FormaError> {
        #[cfg(all(target_arch = "wasm32", not(target_feature = "atomics")))]
        {
            let _ = (worker_count, queue_capacity);
            Err(capability_denied(
                COMPUTE_POOL_EXTENSION,
                "worker-spawn-unavailable: wasm-threads-unavailable",
            ))
        }
        #[cfg(not(all(target_arch = "wasm32", not(target_feature = "atomics"))))]
        Self::build_with_spawner(worker_count, queue_capacity, |idx, shared| {
            thread::Builder::new()
                .name(format!("forma-compute-{idx}"))
                .spawn(move || worker_loop(shared))
        })
    }

    #[cfg(not(all(target_arch = "wasm32", not(target_feature = "atomics"))))]
    fn build_with_spawner(
        worker_count: usize,
        queue_capacity: usize,
        mut spawn: impl FnMut(usize, Arc<PoolShared>) -> std::io::Result<JoinHandle<()>>,
    ) -> Result<Self, FormaError> {
        if worker_count == 0 {
            return Err(capability_denied(
                COMPUTE_POOL_EXTENSION,
                WORKER_SPAWN_UNAVAILABLE,
            ));
        }
        let count = worker_count.min(16);
        let shared = Arc::new(PoolShared {
            queues: Mutex::new(PoolQueues::default()),
            cond: Condvar::new(),
        });
        // Dropping `pool` on any spawn failure sets `shutdown = true`, wakes, and joins all started workers.
        let mut pool = Self {
            shared,
            queue_capacity: queue_capacity.max(1),
            next_id: AtomicU64::new(1),
            workers: Vec::with_capacity(count),
        };
        for idx in 0..count {
            match spawn(idx, Arc::clone(&pool.shared)) {
                Ok(handle) => pool.workers.push(handle),
                Err(err) => {
                    return Err(capability_denied(
                        COMPUTE_POOL_EXTENSION,
                        format!("{WORKER_SPAWN_UNAVAILABLE}: {err}"),
                    ));
                }
            }
        }
        Ok(pool)
    }

    /// 实际启动的工作线程数。
    #[must_use]
    pub fn worker_count(&self) -> usize {
        self.workers.len()
    }

    /// 当前线程池对应的平台并发能力类别。
    #[must_use]
    pub const fn capability_status(&self) -> ComputeCapabilityStatus {
        #[cfg(all(target_arch = "wasm32", not(target_feature = "atomics")))]
        {
            ComputeCapabilityStatus::Unavailable {
                reason: "wasm-threads-unavailable",
            }
        }
        #[cfg(not(all(target_arch = "wasm32", not(target_feature = "atomics"))))]
        {
            ComputeCapabilityStatus::NativeThreads
        }
    }

    /// 队列容量上限。
    #[must_use]
    pub const fn queue_capacity(&self) -> usize {
        self.queue_capacity
    }

    /// 当前待执行任务总数。
    #[must_use]
    pub fn pending_count(&self) -> usize {
        lock_unpoison(&self.shared.queues).len()
    }

    /// 尝试提交计算任务;工作线程不可用时返回 [`FormaError::CapabilityDenied`],
    /// 队列已满或正在关闭时返回 [`FormaError::InvalidOperation`]。
    ///
    /// # Errors
    /// 当工作线程池为空或目标平台不支持工作线程时返回 [`FormaError::CapabilityDenied`];
    /// 当队列达到容量上限或正在关闭时返回 [`FormaError::InvalidOperation`]。
    pub fn try_submit(
        &self,
        priority: TaskPriority,
        epoch: u64,
        task: impl FnOnce(&CancellationToken) + Send + 'static,
    ) -> Result<JobHandle, FormaError> {
        self.try_submit_internal(priority, epoch, move |_, tok| task(tok), None, None)
    }

    fn try_submit_internal(
        &self,
        priority: TaskPriority,
        epoch: u64,
        task: impl FnOnce(JobId, &CancellationToken) + Send + 'static,
        on_cancel: Option<Box<dyn FnOnce(JobId) + Send + 'static>>,
        on_panic: Option<Box<dyn FnOnce(JobId, FormaError) + Send + 'static>>,
    ) -> Result<JobHandle, FormaError> {
        if self.workers.is_empty() {
            return Err(capability_denied(
                COMPUTE_POOL_EXTENSION,
                WORKER_SPAWN_UNAVAILABLE,
            ));
        }
        #[cfg(all(target_arch = "wasm32", not(target_feature = "atomics")))]
        {
            let _ = (priority, epoch, task, on_cancel, on_panic);
            Err(capability_denied(
                COMPUTE_POOL_EXTENSION,
                "worker-spawn-unavailable: wasm-threads-unavailable",
            ))
        }
        #[cfg(not(all(target_arch = "wasm32", not(target_feature = "atomics"))))]
        {
            let id = JobId(self.next_id.fetch_add(1, Ordering::Relaxed));
            let token = CancellationToken::new();
            let outcome = Arc::new(JobOutcome::new());
            let job = QueuedJob {
                token: token.clone(),
                run: Box::new(move |tok| task(id, tok)),
                on_cancel: on_cancel.map(|f| -> CancelHook { Box::new(move || f(id)) }),
                on_panic: on_panic.map(|f| -> PanicHook { Box::new(move |err| f(id, err)) }),
                outcome: Arc::clone(&outcome),
            };
            let mut queues = lock_unpoison(&self.shared.queues);
            if queues.shutdown {
                return Err(FormaError::InvalidOperation {
                    reason: "compute pool is shutting down".into(),
                });
            }
            if queues.len() >= self.queue_capacity {
                return Err(FormaError::InvalidOperation {
                    reason: format!("compute queue full (capacity={})", self.queue_capacity),
                });
            }
            match priority {
                TaskPriority::Interactive => queues.interactive.push_back(job),
                TaskPriority::Normal => queues.normal.push_back(job),
                TaskPriority::Background => queues.background.push_back(job),
            }
            drop(queues);
            self.shared.cond.notify_one();
            Ok(JobHandle {
                id,
                epoch,
                token,
                wait_mode: WaitMode::current_target(),
                outcome,
            })
        }
    }
}

impl Drop for ComputePool {
    fn drop(&mut self) {
        #[cfg(not(all(target_arch = "wasm32", not(target_feature = "atomics"))))]
        {
            lock_unpoison(&self.shared.queues).shutdown = true;
            self.shared.cond.notify_all();
            for handle in self.workers.drain(..) {
                let _ = handle.join();
            }
        }
    }
}

#[cfg(not(all(target_arch = "wasm32", not(target_feature = "atomics"))))]
fn worker_loop(shared: Arc<PoolShared>) {
    loop {
        let job = {
            let mut queues = lock_unpoison(&shared.queues);
            while queues.len() == 0 && !queues.shutdown {
                queues = shared
                    .cond
                    .wait(queues)
                    .unwrap_or_else(PoisonError::into_inner);
            }
            if queues.shutdown && queues.len() == 0 {
                return;
            }
            queues.pop_highest()
        };
        let Some(job) = job else { continue };
        let QueuedJob {
            token,
            run,
            on_cancel,
            on_panic,
            outcome,
        } = job;
        if token.is_cancelled() {
            if let Some(cancel) = on_cancel {
                cancel();
            }
            outcome.finish(JobStatus::Cancelled);
            continue;
        }
        // 隔离任务 panic,先通知事件桥/AsyncSignal 再唤醒句柄等待者,确保 worker 存活并继续服务后续任务。
        match std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| run(&token))) {
            Ok(()) => {
                let terminal = if token.is_cancelled() {
                    JobStatus::Cancelled
                } else {
                    JobStatus::Completed
                };
                outcome.finish(terminal);
            }
            Err(payload) => {
                let summary = panic_payload_message(&*payload);
                let err = FormaError::InvalidOperation {
                    reason: format!("compute worker panicked: {summary}"),
                };
                if let Some(notify_panic) = on_panic {
                    notify_panic(err.clone());
                }
                outcome.finish(JobStatus::Failed(err));
            }
        }
    }
}

/// UI 线程与 [`ComputePool`] 之间的代际结果桥。
///
/// 工作线程仅向通道投递 [`ComputeEvent<T>`] 并触发可选 [`AsyncSignal`];
/// 所有状态提交集中于 UI 线程的 [`Self::drain_budgeted`]。
pub struct ComputeBridge<T: Send + 'static> {
    events: Arc<Mutex<VecDeque<ComputeEvent<T>>>>,
    signal: Option<AsyncSignal>,
    current_epoch: u64,
    last_applied_job_id: Option<JobId>,
    active: Vec<JobHandle>,
}

impl<T: Send + 'static> ComputeBridge<T> {
    /// 构造结果桥;传入 `Some(signal)` 可在结果到达时即时唤醒反应器。
    #[must_use]
    pub fn new(signal: Option<AsyncSignal>) -> Self {
        Self {
            events: Arc::new(Mutex::new(VecDeque::new())),
            signal,
            current_epoch: 0,
            last_applied_job_id: None,
            active: Vec::new(),
        }
    }

    /// 返回当前代际号。
    #[must_use]
    pub const fn current_epoch(&self) -> u64 {
        self.current_epoch
    }

    /// 推进代际号并取消全部旧代际在途任务。
    pub fn advance_epoch(&mut self) -> u64 {
        self.current_epoch = self.current_epoch.wrapping_add(1);
        self.last_applied_job_id = None;
        for handle in self.active.drain(..) {
            handle.cancel();
        }
        self.current_epoch
    }

    /// 当前待排空事件数。
    #[must_use]
    pub fn pending_events(&self) -> usize {
        lock_unpoison(&self.events).len()
    }

    fn submit_with_epoch(
        &mut self,
        pool: &ComputePool,
        epoch: u64,
        priority: TaskPriority,
        task: impl FnOnce(&CancellationToken, &dyn Fn(u8, String)) -> T + Send + 'static,
    ) -> Result<JobHandle, FormaError> {
        let (ev_run, sig_run) = (Arc::clone(&self.events), self.signal.clone());
        let (ev_can, sig_can) = (Arc::clone(&self.events), self.signal.clone());
        let (ev_pan, sig_pan) = (Arc::clone(&self.events), self.signal.clone());
        let on_cancel = Box::new(move |id| {
            push_and_notify(
                &ev_can,
                sig_can.as_ref(),
                ComputeEvent::Cancelled { id, epoch },
            );
        });
        let on_panic = Box::new(move |id, error| {
            push_and_notify(
                &ev_pan,
                sig_pan.as_ref(),
                ComputeEvent::Failed { id, epoch, error },
            );
        });
        pool.try_submit_internal(
            priority,
            epoch,
            move |id, token| {
                let progress = |percent: u8, message: String| {
                    let p = percent.min(100);
                    let ev = ComputeEvent::Progress {
                        id,
                        epoch,
                        percent: p,
                        message,
                    };
                    push_and_notify(&ev_run, sig_run.as_ref(), ev);
                };
                let value = task(token, &progress);
                let ev = if token.is_cancelled() {
                    ComputeEvent::Cancelled { id, epoch }
                } else {
                    ComputeEvent::Completed { id, epoch, value }
                };
                push_and_notify(&ev_run, sig_run.as_ref(), ev);
            },
            Some(on_cancel),
            Some(on_panic),
        )
    }

    /// 在指定线程池上提交绑定当前代际的计算任务,支持进度回调并自动唤醒 UI 线程。
    ///
    /// # Errors
    /// 线程池队列满或已关闭时返回 [`FormaError::InvalidOperation`]。
    pub fn submit_on(
        &mut self,
        pool: &ComputePool,
        priority: TaskPriority,
        task: impl FnOnce(&CancellationToken, &dyn Fn(u8, String)) -> T + Send + 'static,
    ) -> Result<JobHandle, FormaError> {
        let handle = self.submit_with_epoch(pool, self.current_epoch, priority, task)?;
        self.active.push(handle.clone());
        Ok(handle)
    }

    /// 仅在成功投递新代际任务后才推进 `current_epoch` 并取消旧在途任务。
    ///
    /// # Errors
    /// 线程池队列满或已关闭时返回 [`FormaError::InvalidOperation`],且不改变当前代际或取消旧任务。
    pub fn try_advance_and_submit_on(
        &mut self,
        pool: &ComputePool,
        priority: TaskPriority,
        task: impl FnOnce(&CancellationToken, &dyn Fn(u8, String)) -> T + Send + 'static,
    ) -> Result<JobHandle, FormaError> {
        let next_epoch = self.current_epoch.wrapping_add(1);
        let handle = self.submit_with_epoch(pool, next_epoch, priority, task)?;
        self.current_epoch = next_epoch;
        self.last_applied_job_id = None;
        for old in self.active.drain(..) {
            old.cancel();
        }
        self.active.push(handle.clone());
        Ok(handle)
    }

    /// 按帧时间预算提交计算结果(可失败版本)。
    ///
    /// 若 `commit` 返回 `Err((event, err))`,当前事件及后续尚未处理的事件会按 FIFO 顺序
    /// 放回队首并立即返回 `Err(err)`,确保绝不静默丢弃事件。
    pub fn try_drain_budgeted<E>(
        &mut self,
        budget_ns: u64,
        mut commit: impl FnMut(ComputeEvent<T>) -> Result<(), (ComputeEvent<T>, E)>,
    ) -> Result<CommitReport, E> {
        let start_ns = monotonic_now_ns();
        let mut report = CommitReport::default();
        let mut finished_ids: Vec<JobId> = Vec::new();
        let mut pending = std::mem::take(&mut *lock_unpoison(&self.events));

        while let Some(ev) = pending.pop_front() {
            let finished_id = match &ev {
                ComputeEvent::Completed { id, .. }
                | ComputeEvent::Cancelled { id, .. }
                | ComputeEvent::Failed { id, .. } => Some(*id),
                ComputeEvent::Progress { .. } => None,
            };
            let completed_id = match &ev {
                ComputeEvent::Completed { id, .. } => Some(*id),
                ComputeEvent::Progress { .. }
                | ComputeEvent::Cancelled { .. }
                | ComputeEvent::Failed { .. } => None,
            };
            let stale_epoch = ev.epoch() != self.current_epoch;
            let stale_same_epoch = self
                .last_applied_job_id
                .is_some_and(|last_id| ev.id() < last_id);
            if stale_epoch || stale_same_epoch {
                if let Some(id) = finished_id
                    && !finished_ids.contains(&id)
                {
                    finished_ids.push(id);
                }
                report.dropped_stale += 1;
                continue;
            }
            let over = monotonic_now_ns().saturating_sub(start_ns) >= budget_ns;
            if over && (budget_ns == 0 || report.committed > 0) {
                pending.push_front(ev);
                break;
            }
            if let Err((returned_ev, err)) = commit(ev) {
                pending.push_front(returned_ev);
                let mut guard = lock_unpoison(&self.events);
                for rem in pending.into_iter().rev() {
                    guard.push_front(rem);
                }
                self.active
                    .retain(|h| !h.token.is_cancelled() && !finished_ids.contains(&h.id));
                return Err(err);
            }
            if let Some(id) = completed_id {
                self.last_applied_job_id = Some(
                    self.last_applied_job_id
                        .map_or(id, |prev| if id > prev { id } else { prev }),
                );
            }
            if let Some(id) = finished_id
                && !finished_ids.contains(&id)
            {
                finished_ids.push(id);
            }
            report.committed += 1;
        }
        if !pending.is_empty() {
            report.deferred = pending.len();
            let mut guard = lock_unpoison(&self.events);
            for ev in pending.into_iter().rev() {
                guard.push_front(ev);
            }
        }
        self.active
            .retain(|h| !h.token.is_cancelled() && !finished_ids.contains(&h.id));
        report.elapsed_ns = monotonic_now_ns().saturating_sub(start_ns);
        Ok(report)
    }

    /// 按帧时间预算提交计算结果。
    ///
    /// **仅限 UI 线程调用**(推荐在 P0/P1 阶段、P3 布局前执行;禁止从工作线程变更
    /// `FrameEngine` 或响应式 `Signal`)。自动丢弃 `epoch < current_epoch` 的陈旧结果;
    /// 若 `budget_ns > 0`,至少提交 1 条新鲜事件以保证前向进度。
    pub fn drain_budgeted(
        &mut self,
        budget_ns: u64,
        mut commit: impl FnMut(ComputeEvent<T>),
    ) -> CommitReport {
        match self.try_drain_budgeted::<core::convert::Infallible>(budget_ns, |ev| {
            commit(ev);
            Ok(())
        }) {
            Ok(report) => report,
            Err(never) => match never {},
        }
    }
}

fn push_and_notify<T>(
    events: &Mutex<VecDeque<ComputeEvent<T>>>,
    signal: Option<&AsyncSignal>,
    event: ComputeEvent<T>,
) {
    lock_unpoison(events).push_back(event);
    if let Some(sig) = signal {
        sig.send();
    }
}

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used, clippy::expect_used)]

    use std::time::Duration;

    use super::*;
    use crate::reactor::{CondvarWaiter, Reactor, ReactorConfig};

    struct TestGate {
        started: Arc<(Mutex<bool>, Condvar)>,
        release: Arc<(Mutex<bool>, Condvar)>,
    }

    struct ReleaseOnDrop(Arc<(Mutex<bool>, Condvar)>);

    impl ReleaseOnDrop {
        fn release(&self) {
            let (lock, cv) = &*self.0;
            *lock_unpoison(lock) = true;
            cv.notify_all();
        }
    }

    impl Drop for ReleaseOnDrop {
        fn drop(&mut self) {
            self.release();
        }
    }

    impl TestGate {
        fn new() -> (Self, ReleaseOnDrop) {
            let started = Arc::new((Mutex::new(false), Condvar::new()));
            let release = Arc::new((Mutex::new(false), Condvar::new()));
            let guard = ReleaseOnDrop(Arc::clone(&release));
            (Self { started, release }, guard)
        }

        fn block_worker(&self) {
            let (slock, scv) = &*self.started;
            *lock_unpoison(slock) = true;
            scv.notify_all();

            let (rlock, rcv) = &*self.release;
            let mut released = lock_unpoison(rlock);
            while !*released {
                released = rcv.wait(released).unwrap_or_else(|e| e.into_inner());
            }
        }

        fn wait_started(&self) {
            let (slock, scv) = &*self.started;
            let mut started = lock_unpoison(slock);
            while !*started {
                let (guard, timeout) = scv
                    .wait_timeout(started, Duration::from_secs(2))
                    .unwrap_or_else(|e| e.into_inner());
                started = guard;
                assert!(!timeout.timed_out(), "worker did not start blocking task");
            }
        }
    }

    #[test]
    fn dispatches_interactive_before_background_on_single_worker() {
        let pool = ComputePool::new(1, 8).unwrap();
        // Declared after `pool` so unwinding releases the worker before `pool` joins.
        let (gate, release) = TestGate::new();
        let gate = Arc::new(gate);
        let order = Arc::new(Mutex::new(Vec::new()));
        let g = Arc::clone(&gate);
        pool.try_submit(TaskPriority::Normal, 0, move |_| {
            g.block_worker();
        })
        .unwrap();
        gate.wait_started();
        let (o1, o2) = (Arc::clone(&order), Arc::clone(&order));
        pool.try_submit(TaskPriority::Background, 0, move |_| {
            o1.lock().unwrap().push("bg")
        })
        .unwrap();
        pool.try_submit(TaskPriority::Interactive, 0, move |_| {
            o2.lock().unwrap().push("interactive")
        })
        .unwrap();
        release.release();
        drop(pool);
        assert_eq!(*order.lock().unwrap(), vec!["interactive", "bg"]);
    }

    #[test]
    fn enforces_bounded_queue_backpressure() {
        let pool = ComputePool::new(1, 2).unwrap();
        // Declared after `pool` so unwinding releases the worker before `pool` joins.
        let (gate, release) = TestGate::new();
        let gate = Arc::new(gate);
        let g = Arc::clone(&gate);
        pool.try_submit(TaskPriority::Normal, 0, move |_| {
            g.block_worker();
        })
        .unwrap();
        gate.wait_started();
        for _ in 0..2 {
            pool.try_submit(TaskPriority::Normal, 0, |_| {}).unwrap();
        }
        assert!(matches!(
            pool.try_submit(TaskPriority::Normal, 0, |_| {})
                .unwrap_err(),
            FormaError::InvalidOperation { .. }
        ));
        release.release();
        drop(pool);
    }

    #[test]
    fn advance_epoch_cancels_old_jobs_and_discards_stale_results() {
        let pool = ComputePool::new(2, 8).unwrap();
        let mut bridge = ComputeBridge::<u32>::new(None);
        let old = bridge
            .submit_on(&pool, TaskPriority::Normal, |tok, _| {
                while !tok.is_cancelled() {
                    thread::sleep(Duration::from_millis(1));
                }
                111
            })
            .unwrap();
        assert_eq!(bridge.advance_epoch(), 1);
        assert!(old.token.is_cancelled());
        bridge
            .submit_on(&pool, TaskPriority::Interactive, |_, progress| {
                progress(50, "half".into());
                222
            })
            .unwrap();
        drop(pool);
        let mut committed = Vec::new();
        let report = bridge.drain_budgeted(10_000_000, |ev| committed.push(ev));
        assert!(report.dropped_stale >= 1);
        assert_eq!(committed.len(), 2);
        assert!(matches!(
            committed[0],
            ComputeEvent::Progress {
                epoch: 1,
                percent: 50,
                ..
            }
        ));
        assert!(matches!(
            committed[1],
            ComputeEvent::Completed {
                epoch: 1,
                value: 222,
                ..
            }
        ));
    }

    #[test]
    fn drain_budgeted_defers_remaining_items_and_preserves_order() {
        let mut bridge = ComputeBridge::<u32>::new(None);
        let mut guard = bridge.events.lock().unwrap();
        for v in 1..=3 {
            guard.push_back(ComputeEvent::Completed {
                id: JobId(v as u64),
                epoch: 0,
                value: v,
            });
        }
        drop(guard);
        let mut seen = Vec::new();
        let first = bridge.drain_budgeted(1_000_000, |ev| {
            thread::sleep(Duration::from_millis(3));
            if let ComputeEvent::Completed { value, .. } = ev {
                seen.push(value);
            }
        });
        assert_eq!((first.committed, first.deferred), (1, 2));
        assert_eq!(seen, vec![1]);
        let second = bridge.drain_budgeted(50_000_000, |ev| {
            if let ComputeEvent::Completed { value, .. } = ev {
                seen.push(value);
            }
        });
        assert_eq!((second.committed, second.deferred), (2, 0));
        assert_eq!(seen, vec![1, 2, 3]);
    }

    #[test]
    fn end_to_end_pool_bridge_wakes_condvar_reactor_immediately() {
        let mut reactor = Reactor::new(CondvarWaiter::new(), ReactorConfig::default());
        let wake_hits = Arc::new(AtomicU64::new(0));
        let hits = Arc::clone(&wake_hits);
        let signal = reactor.create_async_signal(move || {
            hits.fetch_add(1, Ordering::Relaxed);
        });
        let pool = ComputePool::new(1, 4).unwrap();
        let mut bridge = ComputeBridge::<&'static str>::new(Some(signal));
        bridge
            .submit_on(&pool, TaskPriority::Interactive, |_, _| {
                thread::sleep(Duration::from_millis(15));
                "ready"
            })
            .unwrap();
        let start = Instant::now();
        let timer_id = reactor.timers_mut().schedule_once(2_000_000_000, 1);
        let _ = reactor.run_once(0, 0, None);
        assert!(start.elapsed() < Duration::from_millis(500));
        let _ = reactor.timers_mut().cancel(timer_id);
        let _ = reactor.run_once(0, 0, Some(0));
        assert!(wake_hits.load(Ordering::Relaxed) >= 1);
        let mut results = Vec::new();
        assert_eq!(
            bridge
                .drain_budgeted(10_000_000, |ev| results.push(ev))
                .committed,
            1
        );
        assert!(matches!(
            results[0],
            ComputeEvent::Completed { value: "ready", .. }
        ));
    }

    #[test]
    fn drain_budgeted_removes_completed_handles_without_advance_epoch() {
        let pool = ComputePool::new(1, 4).unwrap();
        let mut bridge = ComputeBridge::<u32>::new(None);
        let h1 = bridge
            .submit_on(&pool, TaskPriority::Interactive, |_, progress| {
                progress(50, "working".into());
                1
            })
            .unwrap();
        let h2 = bridge
            .submit_on(&pool, TaskPriority::Normal, |_, _| 2)
            .unwrap();
        assert_eq!(bridge.active.len(), 2);
        drop(pool);

        // Drain only the first Progress event; neither handle should be removed yet.
        let mut first = Vec::new();
        let r1 = bridge.drain_budgeted(1_000_000, |ev| {
            thread::sleep(Duration::from_millis(2));
            first.push(ev);
        });
        assert_eq!(r1.committed, 1);
        assert!(matches!(first[0], ComputeEvent::Progress { .. }));
        assert_eq!(bridge.active.len(), 2);

        // Commit all remaining events without calling advance_epoch().
        let mut committed = Vec::new();
        let r2 = bridge.drain_budgeted(10_000_000, |ev| committed.push(ev));
        assert_eq!(r2.committed, 2);
        assert_eq!(r2.deferred, 0);
        assert!(!h1.token.is_cancelled() && !h2.token.is_cancelled());
        assert_eq!(bridge.active.len(), 0);
    }

    #[test]
    fn worker_pool_survives_panicking_job() {
        let pool = ComputePool::new(1, 4).unwrap();
        let mut bridge = ComputeBridge::<u32>::new(None);
        let _ = bridge
            .submit_on(&pool, TaskPriority::Interactive, |_, _| {
                panic!("boom from worker task");
            })
            .unwrap();
        let _ = bridge
            .submit_on(&pool, TaskPriority::Normal, |_, _| 42)
            .unwrap();
        drop(pool);

        let mut values = Vec::new();
        let mut failures = Vec::new();
        let report = bridge.drain_budgeted(10_000_000, |ev| match ev {
            ComputeEvent::Completed { value, .. } => values.push(value),
            ComputeEvent::Failed { error, .. } => failures.push(error),
            _ => {}
        });
        assert_eq!(report.committed, 2);
        assert_eq!(values, vec![42]);
        assert!(matches!(
            failures.as_slice(),
            [FormaError::InvalidOperation { reason }] if reason.contains("boom from worker task")
        ));
        assert!(bridge.active.is_empty());
    }

    #[test]
    fn same_epoch_older_job_cannot_overwrite_newer_completed_job() {
        let mut bridge = ComputeBridge::<u32>::new(None);
        {
            let mut guard = bridge.events.lock().unwrap();
            guard.push_back(ComputeEvent::Completed {
                id: JobId(2),
                epoch: 0,
                value: 20,
            });
            guard.push_back(ComputeEvent::Completed {
                id: JobId(1),
                epoch: 0,
                value: 10,
            });
        }
        let mut values = Vec::new();
        let report = bridge.drain_budgeted(10_000_000, |ev| {
            if let ComputeEvent::Completed { value, .. } = ev {
                values.push(value);
            }
        });
        assert_eq!((report.committed, report.dropped_stale), (1, 1));
        assert_eq!(values, vec![20]);
    }

    #[test]
    fn mismatched_future_epoch_event_is_dropped_as_stale() {
        let mut bridge = ComputeBridge::<u32>::new(None);
        bridge
            .events
            .lock()
            .unwrap()
            .push_back(ComputeEvent::Completed {
                id: JobId(1),
                epoch: 99,
                value: 999,
            });
        let mut values = Vec::new();
        let report = bridge.drain_budgeted(10_000_000, |ev| {
            if let ComputeEvent::Completed { value, .. } = ev {
                values.push(value);
            }
        });
        assert_eq!((report.committed, report.dropped_stale), (0, 1));
        assert!(values.is_empty());
    }

    #[test]
    fn compute_pool_zero_workers_returns_capability_denied() {
        let err = match ComputePool::new(0, 8) {
            Ok(_) => panic!("expected zero-worker ComputePool::new to fail"),
            Err(err) => err,
        };
        assert!(matches!(
            err,
            FormaError::CapabilityDenied {
                ref extension,
                ref reason
            } if extension == "compute-pool" && reason.contains("worker-spawn-unavailable")
        ));
    }

    #[cfg(not(all(target_arch = "wasm32", not(target_feature = "atomics"))))]
    #[test]
    fn compute_pool_spawn_failure_returns_capability_denied_and_joins_started_workers() {
        let started = Arc::new(AtomicBool::new(false));
        let joined = Arc::new(AtomicBool::new(false));
        let err = match ComputePool::build_with_spawner(3, 8, |idx, shared| {
            if idx == 0 {
                let s = Arc::clone(&started);
                let j = Arc::clone(&joined);
                return thread::Builder::new()
                    .name("forma-compute-test-0".into())
                    .spawn(move || {
                        s.store(true, Ordering::Release);
                        let mut queues = lock_unpoison(&shared.queues);
                        while !queues.shutdown {
                            queues = shared
                                .cond
                                .wait(queues)
                                .unwrap_or_else(PoisonError::into_inner);
                        }
                        j.store(true, Ordering::Release);
                    });
            }
            Err(std::io::Error::new(std::io::ErrorKind::WouldBlock, "boom"))
        }) {
            Ok(_) => panic!("expected partial spawn failure to fail"),
            Err(err) => err,
        };
        assert!(matches!(
            err,
            FormaError::CapabilityDenied {
                ref extension,
                ref reason
            } if extension == "compute-pool" && reason.contains("worker-spawn-unavailable")
        ));
        assert!(started.load(Ordering::Acquire) || joined.load(Ordering::Acquire));
        assert!(joined.load(Ordering::Acquire));
    }

    #[test]
    fn compute_pool_try_submit_rejects_empty_workers() {
        let pool = ComputePool {
            shared: Arc::new(PoolShared {
                queues: Mutex::new(PoolQueues::default()),
                #[cfg(not(all(target_arch = "wasm32", not(target_feature = "atomics"))))]
                cond: Condvar::new(),
            }),
            queue_capacity: 8,
            #[cfg(not(all(target_arch = "wasm32", not(target_feature = "atomics"))))]
            next_id: AtomicU64::new(1),
            workers: Vec::new(),
        };
        let err = pool
            .try_submit(TaskPriority::Normal, 0, |_| {})
            .unwrap_err();
        assert!(matches!(
            err,
            FormaError::CapabilityDenied {
                ref extension,
                ref reason
            } if extension == "compute-pool" && reason.contains("worker-spawn-unavailable")
        ));
    }

    #[test]
    fn compute_pool_propagates_worker_panic_and_keeps_serving() {
        // 1) Direct ComputePool: String panic payload & subsequent healthy job.
        let pool = ComputePool::new(1, 4).unwrap();
        let panicked = pool
            .try_submit(TaskPriority::Interactive, 0, |_| {
                panic!("worker-boom-{}", 7);
            })
            .unwrap();
        let ok = pool.try_submit(TaskPriority::Normal, 0, |_| {}).unwrap();
        match panicked.wait() {
            JobStatus::Failed(FormaError::InvalidOperation { reason }) => {
                assert!(
                    reason.contains("worker-boom-7"),
                    "expected panic summary to contain worker-boom-7, got {reason}"
                );
            }
            other => panic!("expected JobStatus::Failed(InvalidOperation), got {other:?}"),
        }
        assert!(matches!(
            panicked.error(),
            Some(FormaError::InvalidOperation { reason }) if reason.contains("worker-boom-7")
        ));
        assert_eq!(ok.wait(), JobStatus::Completed);
        assert_eq!(ok.error(), None);

        // 2) Direct ComputePool: non-string panic payload.
        let non_str = pool
            .try_submit(TaskPriority::Interactive, 0, |_| {
                std::panic::panic_any(123u32);
            })
            .unwrap();
        match non_str.wait() {
            JobStatus::Failed(FormaError::InvalidOperation { reason }) => {
                assert!(
                    reason.contains("non-string panic payload"),
                    "expected non-string panic summary, got {reason}"
                );
            }
            other => panic!("expected JobStatus::Failed(InvalidOperation), got {other:?}"),
        }
        drop(pool);

        // 3) ComputeBridge + AsyncSignal + Reactor: panic wakes reactor, emits Progress -> Failed -> Completed, clears active.
        let mut reactor = Reactor::new(CondvarWaiter::new(), ReactorConfig::default());
        let wake_hits = Arc::new(AtomicU64::new(0));
        let hits = Arc::clone(&wake_hits);
        let signal = reactor.create_async_signal(move || {
            hits.fetch_add(1, Ordering::Relaxed);
        });
        let pool = ComputePool::new(1, 4).unwrap();
        let mut bridge = ComputeBridge::<u32>::new(Some(signal));
        let bridge_pan = bridge
            .submit_on(&pool, TaskPriority::Interactive, |_, progress| {
                progress(50, "half".into());
                panic!("bridge-boom");
            })
            .unwrap();
        let ok_handle = bridge
            .submit_on(&pool, TaskPriority::Normal, |_, _| 99)
            .unwrap();
        let start = Instant::now();
        let timer_id = reactor.timers_mut().schedule_once(2_000_000_000, 1);
        let _ = reactor.run_once(0, 0, None);
        assert!(start.elapsed() < Duration::from_millis(500));
        let _ = reactor.timers_mut().cancel(timer_id);
        let _ = reactor.run_once(0, 0, Some(0));
        let _ = bridge_pan.wait();
        let _ = ok_handle.wait();
        assert!(wake_hits.load(Ordering::Relaxed) >= 1);

        let mut events = Vec::new();
        let report = bridge.drain_budgeted(10_000_000, |ev| events.push(ev));
        assert_eq!(report.committed, 3);
        assert!(bridge.active.is_empty());
        assert!(matches!(
            events[0],
            ComputeEvent::Progress {
                percent: 50,
                ref message,
                ..
            } if message == "half"
        ));
        assert!(matches!(
            events[1],
            ComputeEvent::Failed {
                error: FormaError::InvalidOperation { ref reason },
                ..
            } if reason.contains("bridge-boom")
        ));
        assert!(matches!(
            events[2],
            ComputeEvent::Completed { value: 99, .. }
        ));
    }

    struct MockWorkerTransport {
        caps: WebComputeCapabilities,
        worker_count: usize,
        dispatched: Vec<(usize, WorkerTaskRequest)>,
        cancelled: Vec<(usize, JobId)>,
        inbox: VecDeque<WorkerTaskResponse>,
        shutdown_called: bool,
    }

    impl MockWorkerTransport {
        fn new(caps: WebComputeCapabilities, worker_count: usize) -> Self {
            Self {
                caps,
                worker_count,
                dispatched: Vec::new(),
                cancelled: Vec::new(),
                inbox: VecDeque::new(),
                shutdown_called: false,
            }
        }
    }

    impl WorkerTransport for MockWorkerTransport {
        fn capabilities(&self) -> WebComputeCapabilities {
            self.caps
        }
        fn worker_count(&self) -> usize {
            self.worker_count
        }
        fn dispatch(
            &mut self,
            worker_idx: usize,
            req: WorkerTaskRequest,
        ) -> Result<(), FormaError> {
            self.dispatched.push((worker_idx, req));
            Ok(())
        }
        fn cancel(&mut self, worker_idx: usize, id: JobId) {
            self.cancelled.push((worker_idx, id));
        }
        fn poll_responses(&mut self) -> Vec<WorkerTaskResponse> {
            self.inbox.drain(..).collect()
        }
        fn shutdown(&mut self) {
            self.shutdown_called = true;
        }
    }

    #[test]
    fn web_compute_capabilities_rejects_missing_coop_without_hanging() {
        for worker in [false, true] {
            for sab in [false, true] {
                for coi in [false, true] {
                    let caps = WebComputeCapabilities {
                        worker_supported: worker,
                        shared_array_buffer: sab,
                        cross_origin_isolated: coi,
                    };
                    let status = caps.classify();
                    let ready = check_shared_memory_ready(caps);
                    if !worker {
                        assert!(matches!(
                            status,
                            ComputeCapabilityStatus::Unavailable {
                                reason: "worker-api-unavailable"
                            }
                        ));
                        assert!(matches!(
                            ready,
                            Err(FormaError::CapabilityDenied { ref extension, ref reason })
                                if extension == "compute-pool" && reason == "worker-api-unavailable"
                        ));
                    } else if coi && sab {
                        assert_eq!(status, ComputeCapabilityStatus::SharedMemoryWorkers);
                        assert!(ready.is_ok());
                    } else {
                        assert_eq!(status, ComputeCapabilityStatus::MessageWorkersOnly);
                        let expected_reason = if !coi {
                            "missing-coop-coep: crossOriginIsolated=false"
                        } else {
                            "missing-shared-array-buffer"
                        };
                        assert_eq!(
                            caps.shared_memory_unavailable_reason(),
                            Some(expected_reason)
                        );
                        assert!(matches!(
                            ready,
                            Err(FormaError::CapabilityDenied { ref extension, ref reason })
                                if extension == "compute-pool" && reason == expected_reason
                        ));
                        let transport = MockWorkerTransport::new(caps, 2);
                        let err = match WorkerComputePool::new_shared_memory(transport, 2, 4) {
                            Ok(_) => panic!("expected new_shared_memory to fail immediately"),
                            Err(e) => e,
                        };
                        assert!(matches!(
                            err,
                            FormaError::CapabilityDenied { ref extension, ref reason }
                                if extension == "compute-pool" && reason == expected_reason
                        ));
                    }
                }
            }
        }
    }

    #[test]
    fn worker_compute_pool_dispatches_priority_propagates_panic_cancel_and_timeout() {
        let caps = WebComputeCapabilities {
            worker_supported: true,
            shared_array_buffer: false,
            cross_origin_isolated: false,
        };
        let mut pool = WorkerComputePool::new(MockWorkerTransport::new(caps, 1), 1, 8).unwrap();

        // First job fills slot 0.
        let h1 = pool
            .try_submit(TaskPriority::Normal, 1, "echo".into(), vec![1], None)
            .unwrap();
        let bg = pool
            .try_submit(TaskPriority::Background, 1, "echo".into(), vec![2], None)
            .unwrap();
        let hi = pool
            .try_submit(TaskPriority::Interactive, 1, "echo".into(), vec![3], None)
            .unwrap();
        let queued_cancel = pool
            .try_submit(TaskPriority::Normal, 1, "echo".into(), vec![4], None)
            .unwrap();
        pool.cancel(queued_cancel.id);
        assert_eq!(queued_cancel.status(), JobStatus::Cancelled);

        // First job panics (worker error) -> pool frees slot and dispatches Interactive before Background.
        let gen1 = pool.transport.dispatched[0].1.generation;
        pool.transport.inbox.push_back(WorkerTaskResponse::Failed {
            id: h1.id,
            epoch: 1,
            generation: gen1,
            error: FormaError::InvalidOperation {
                reason: "worker panic_test".into(),
            },
        });
        let events = pool.poll();
        assert_eq!(events.len(), 1);
        assert!(matches!(h1.status(), JobStatus::Failed(_)));
        assert_eq!(pool.transport.dispatched.len(), 2);
        assert_eq!(pool.transport.dispatched[1].1.id, hi.id);

        // Cancel in-flight `hi` -> worker slot bumps generation, late reply ignored even after slot reuse.
        let hi_gen = pool.transport.dispatched[1].1.generation;
        pool.cancel(hi.id);
        assert_eq!(hi.status(), JobStatus::Cancelled);
        assert_eq!(pool.transport.cancelled, vec![(0, hi.id)]);
        // Dispatch next queued job (`bg`) into the same slot 0.
        let _ = pool.poll();
        assert_eq!(pool.transport.dispatched.len(), 3);
        assert_eq!(pool.transport.dispatched[2].1.id, bg.id);
        let bg_gen = pool.transport.dispatched[2].1.generation;
        assert_ne!(bg_gen, hi_gen);

        // Stale completion for cancelled `hi` (old generation) must be dropped.
        pool.transport
            .inbox
            .push_back(WorkerTaskResponse::Completed {
                id: hi.id,
                epoch: 1,
                generation: hi_gen,
                payload: vec![99],
            });
        assert!(pool.poll().is_empty());
        assert_eq!(hi.status(), JobStatus::Cancelled);
        assert_eq!(bg.status(), JobStatus::Pending);

        // Timeout check: advance clock past deadline -> job transitions to Failed and cancels worker.
        let timed = pool
            .try_submit(
                TaskPriority::Interactive,
                2,
                "hang_test".into(),
                vec![],
                Some(5_000_000),
            )
            .unwrap();
        pool.transport
            .inbox
            .push_back(WorkerTaskResponse::Completed {
                id: bg.id,
                epoch: 1,
                generation: bg_gen,
                payload: vec![2],
            });
        let _ = pool.poll();
        assert_eq!(bg.status(), JobStatus::Completed);
        assert_eq!(timed.status(), JobStatus::Pending);

        let before = monotonic_now_ns();
        pool.force_deadline_for_test(timed.id, before.saturating_sub(1));
        let timed_events = pool.poll();
        assert!(matches!(
            timed_events.as_slice(),
            [WorkerTaskResponse::Failed { id, .. }] if *id == timed.id
        ));
        assert!(matches!(
            timed.status(),
            JobStatus::Failed(FormaError::InvalidOperation { ref reason })
                if reason.contains("timed out")
        ));
    }

    #[test]
    fn compute_wait_mode_reports_async_poll_without_atomics() {
        assert_eq!(WaitMode::for_target(true, false), WaitMode::AsyncPollOnly);
        assert_eq!(WaitMode::for_target(true, false).as_str(), "async-poll");
        assert_eq!(WaitMode::for_target(true, true), WaitMode::AtomicsBlocking);
        assert_eq!(WaitMode::for_target(true, true).as_str(), "atomics-ring");
        assert_eq!(
            WaitMode::for_target(false, false),
            WaitMode::AtomicsBlocking
        );
        assert_eq!(WaitMode::for_target(false, true), WaitMode::AtomicsBlocking);

        let caps = WebComputeCapabilities {
            worker_supported: true,
            shared_array_buffer: false,
            cross_origin_isolated: false,
        };
        let mut pool = WorkerComputePool::new(MockWorkerTransport::new(caps, 1), 1, 4).unwrap();
        let worker_handle = pool
            .try_submit(TaskPriority::Interactive, 1, "echo".into(), vec![1], None)
            .unwrap();
        assert_eq!(worker_handle.wait_mode(), WaitMode::AsyncPollOnly);
        assert_eq!(worker_handle.wait(), JobStatus::Pending);

        let native_pool = ComputePool::new(1, 4).unwrap();
        let (done_tx, done_rx) = std::sync::mpsc::channel();
        let native_handle = native_pool
            .try_submit(TaskPriority::Normal, 1, move |_tok| {
                let _ = done_rx.recv();
            })
            .unwrap();
        assert_eq!(native_handle.wait_mode(), WaitMode::current_target());
        let _ = done_tx.send(());
        assert_eq!(native_handle.wait(), JobStatus::Completed);
    }
}
