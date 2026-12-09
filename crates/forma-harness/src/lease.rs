//! 任务租约与 Level C 状态持久化(ai-native §5.2)。
//!
//! 「防僵尸锁死」是 Harness 的确定性义务:每个自治任务持有限时租约
//! (默认 15 分钟),每轮有效进展续期 5 分钟;进程崩溃后租约到期自动释放,
//! 任务状态从 Level C 快照恢复到 `last_green_checkpoint`。
//!
//! 持久化载体是 `.forma/harness-state.json`(原子写),而非规范提到的 SQLite:
//! 理由见 `docs/design/PHASE-3-HARNESS-H3-LEASE-WORKTREE.md` —— Harness 必须
//! 在 14 个可移植 crate 槽位的交叉检查里保持纯 Rust 零 C 依赖,SQLite 的 C 构建
//! 会破坏 windows-gnu/android 目标;JSON 快照由 `serde_json` 提供,语义等价
//! (原子替换 + 崩溃一致),SQLite 后端留作后续特性而非默认。

use std::collections::BTreeMap;
use std::fs;
use std::path::{Path, PathBuf};

use forma_kernel::FormaError;
use serde::{Deserialize, Serialize};

/// 默认租约时长(毫秒):15 分钟。
pub const DEFAULT_LEASE_TTL_MS: u64 = 15 * 60 * 1000;
/// 每轮有效进展的续期时长(毫秒):5 分钟。
pub const RENEW_EXTENSION_MS: u64 = 5 * 60 * 1000;
/// 同时跟踪的任务上限(护栏,防止状态文件无界增长)。
pub const MAX_TRACKED_TASKS: usize = 64;

/// 单个任务的状态机快照(Level C 行)。
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Lease {
    /// 任务 id。
    pub task_id: String,
    /// 租约到期时刻(unix 毫秒)。
    pub lease_expires_at_ms: u64,
    /// 已执行步数。
    pub step_count: u32,
    /// 已消耗 token。
    pub token_spent: u64,
    /// 最近一次全绿检查点(Shadow Ref 名)。
    pub last_green_checkpoint: Option<String>,
    /// 连续失败指纹(去重后)。
    pub failure_fingerprints: Vec<String>,
    /// 折叠后的历史摘要(由 ObservationLog 写入)。
    pub collapsed_history: Vec<String>,
}

impl Lease {
    /// 是否在 `now_ms` 时刻仍然有效。
    #[must_use]
    pub const fn is_active(&self, now_ms: u64) -> bool {
        self.lease_expires_at_ms > now_ms
    }
}

/// 状态文件内容。
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct LeaseBook {
    /// 任务 id → 快照。
    pub tasks: BTreeMap<String, Lease>,
}

/// JSON 状态存储(原子写:临时文件 + rename)。
#[derive(Clone, Debug)]
pub struct LeaseStore {
    path: PathBuf,
}

impl LeaseStore {
    /// 以状态文件路径构造。
    #[must_use]
    pub fn new(path: impl Into<PathBuf>) -> Self {
        Self { path: path.into() }
    }

    /// 默认位置:`<repo>/.forma/harness-state.json`。
    #[must_use]
    pub fn in_repo(repo: impl AsRef<Path>) -> Self {
        Self::new(repo.as_ref().join(".forma").join("harness-state.json"))
    }

    /// 状态文件路径。
    #[must_use]
    pub fn path(&self) -> &Path {
        &self.path
    }

    /// 读取快照;文件不存在视为空账本。
    pub fn load(&self) -> Result<LeaseBook, FormaError> {
        let raw = match fs::read_to_string(&self.path) {
            Ok(raw) => raw,
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => {
                return Ok(LeaseBook::default());
            }
            Err(error) => return Err(io_error(&self.path, error)),
        };
        serde_json::from_str(&raw).map_err(|error| FormaError::InvalidOperation {
            reason: format!("harness-state.json is corrupted: {error}"),
        })
    }

    /// 原子保存快照(先写临时文件,再 rename 覆盖)。
    pub fn save(&self, book: &LeaseBook) -> Result<(), FormaError> {
        if let Some(parent) = self.path.parent() {
            fs::create_dir_all(parent).map_err(|error| io_error(parent, error))?;
        }
        let json =
            serde_json::to_string_pretty(book).map_err(|error| FormaError::InvalidOperation {
                reason: format!("cannot serialize harness state: {error}"),
            })?;
        let tmp = self.path.with_extension("json.tmp");
        fs::write(&tmp, json).map_err(|error| io_error(&tmp, error))?;
        fs::rename(&tmp, &self.path).map_err(|error| io_error(&self.path, error))
    }
}

/// 租约管理器:取得/续期/释放/回收过期任务。
#[derive(Clone, Debug)]
pub struct LeaseManager {
    store: LeaseStore,
    ttl_ms: u64,
}

impl LeaseManager {
    /// 使用默认 15 分钟租约。
    #[must_use]
    pub fn new(store: LeaseStore) -> Self {
        Self {
            store,
            ttl_ms: DEFAULT_LEASE_TTL_MS,
        }
    }

    /// 自定义租约时长(测试用;规范不允许无限租约)。
    #[must_use]
    pub fn with_ttl(mut self, ttl_ms: u64) -> Self {
        self.ttl_ms = ttl_ms.max(1);
        self
    }

    /// 取得租约;任务已有未过期租约时拒绝(单任务单持有者)。
    pub fn acquire(&self, task_id: &str, now_ms: u64) -> Result<Lease, FormaError> {
        validate_task_id(task_id)?;
        let mut book = self.store.load()?;
        if let Some(existing) = book.tasks.get(task_id)
            && existing.is_active(now_ms)
        {
            return Err(FormaError::InvalidOperation {
                reason: format!(
                    "lease for {task_id} is held until {}",
                    existing.lease_expires_at_ms
                ),
            });
        }
        if book.tasks.len() >= MAX_TRACKED_TASKS && !book.tasks.contains_key(task_id) {
            return Err(FormaError::InvalidOperation {
                reason: format!("harness state tracks more than {MAX_TRACKED_TASKS} tasks"),
            });
        }
        let lease = Lease {
            task_id: task_id.to_owned(),
            lease_expires_at_ms: now_ms.saturating_add(self.ttl_ms),
            step_count: 0,
            token_spent: 0,
            last_green_checkpoint: None,
            failure_fingerprints: Vec::new(),
            collapsed_history: Vec::new(),
        };
        book.tasks.insert(task_id.to_owned(), lease.clone());
        self.store.save(&book)?;
        Ok(lease)
    }

    /// 续期(每轮有效进展 +5 分钟)并更新计数。
    pub fn renew(
        &self,
        task_id: &str,
        now_ms: u64,
        step_count: u32,
        token_spent: u64,
    ) -> Result<Lease, FormaError> {
        validate_task_id(task_id)?;
        let mut book = self.store.load()?;
        let lease = book
            .tasks
            .get_mut(task_id)
            .ok_or_else(|| FormaError::InvalidOperation {
                reason: format!("no lease for {task_id}; acquire first"),
            })?;
        if !lease.is_active(now_ms) {
            return Err(FormaError::InvalidOperation {
                reason: format!(
                    "lease for {task_id} expired at {}",
                    lease.lease_expires_at_ms
                ),
            });
        }
        lease.lease_expires_at_ms = lease
            .lease_expires_at_ms
            .max(now_ms)
            .saturating_add(RENEW_EXTENSION_MS);
        lease.step_count = step_count;
        lease.token_spent = token_spent;
        let updated = lease.clone();
        self.store.save(&book)?;
        Ok(updated)
    }

    /// 记录最近全绿检查点(供崩溃恢复)。
    pub fn mark_green(&self, task_id: &str, shadow: impl Into<String>) -> Result<(), FormaError> {
        let mut book = self.store.load()?;
        let lease = book
            .tasks
            .get_mut(task_id)
            .ok_or_else(|| FormaError::InvalidOperation {
                reason: format!("no lease for {task_id}"),
            })?;
        lease.last_green_checkpoint = Some(shadow.into());
        self.store.save(&book)
    }

    /// 主动释放;返回是否确实存在。
    pub fn release(&self, task_id: &str) -> Result<bool, FormaError> {
        validate_task_id(task_id)?;
        let mut book = self.store.load()?;
        let removed = book.tasks.remove(task_id).is_some();
        if removed {
            self.store.save(&book)?;
        }
        Ok(removed)
    }

    /// 回收所有已过期租约,返回被回收的任务 id。
    pub fn reap(&self, now_ms: u64) -> Result<Vec<String>, FormaError> {
        let mut book = self.store.load()?;
        let expired: Vec<String> = book
            .tasks
            .iter()
            .filter(|(_, lease)| !lease.is_active(now_ms))
            .map(|(id, _)| id.clone())
            .collect();
        if expired.is_empty() {
            return Ok(expired);
        }
        for id in &expired {
            book.tasks.remove(id);
        }
        self.store.save(&book)?;
        Ok(expired)
    }

    /// 查询单个任务。
    pub fn lookup(&self, task_id: &str) -> Result<Option<Lease>, FormaError> {
        validate_task_id(task_id)?;
        Ok(self.store.load()?.tasks.get(task_id).cloned())
    }

    /// 列出全部任务(按 id 排序)。
    pub fn list(&self) -> Result<Vec<Lease>, FormaError> {
        Ok(self.store.load()?.tasks.into_values().collect())
    }
}

/// 任务 id 规则:小写字母/数字/`-`,1..=64;防止路径穿越与 ref 注入。
pub fn validate_task_id(task_id: &str) -> Result<(), FormaError> {
    let valid = !task_id.is_empty()
        && task_id.len() <= 64
        && task_id
            .bytes()
            .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'-');
    if valid {
        Ok(())
    } else {
        Err(FormaError::InvalidOperation {
            reason: format!("invalid task id: {task_id:?} (expect [a-z0-9-], 1..=64)"),
        })
    }
}

fn io_error(path: &Path, error: std::io::Error) -> FormaError {
    FormaError::InvalidOperation {
        reason: format!("{}: {error}", path.display()),
    }
}

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used, clippy::expect_used)]
    use super::*;

    fn store() -> LeaseStore {
        // 仅用时间戳会在并行测试里撞名(同一纳秒两次取样),导致 rename 竞态 ENOENT;
        // 进程内序号 + 时间戳 + pid 保证唯一。
        static COUNTER: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);
        let unique = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_nanos();
        let seq = COUNTER.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
        LeaseStore::new(std::env::temp_dir().join(format!(
            "forma-lease-{}-{seq}-{unique}.json",
            std::process::id()
        )))
    }

    #[test]
    fn acquire_then_second_acquire_is_rejected_while_active() {
        let manager = LeaseManager::new(store());
        manager.acquire("task-a", 1_000).unwrap();
        let error = manager.acquire("task-a", 1_001).unwrap_err();
        assert!(format!("{error}").contains("held until"));
    }

    #[test]
    fn expired_lease_can_be_reacquired() {
        let manager = LeaseManager::new(store()).with_ttl(10);
        manager.acquire("task-a", 0).unwrap();
        manager.acquire("task-a", 11).unwrap();
    }

    #[test]
    fn renew_extends_by_five_minutes_from_now() {
        let manager = LeaseManager::new(store());
        manager.acquire("task-a", 0).unwrap();
        let renewed = manager.renew("task-a", 100_000, 7, 4_096).unwrap();
        assert_eq!(renewed.step_count, 7);
        assert_eq!(renewed.token_spent, 4_096);
        assert_eq!(
            renewed.lease_expires_at_ms,
            DEFAULT_LEASE_TTL_MS + RENEW_EXTENSION_MS
        );
    }

    #[test]
    fn renew_after_expiry_is_rejected() {
        let manager = LeaseManager::new(store()).with_ttl(10);
        manager.acquire("task-a", 0).unwrap();
        let error = manager.renew("task-a", 20, 1, 0).unwrap_err();
        assert!(format!("{error}").contains("expired"));
    }

    #[test]
    fn reap_removes_only_expired_leases() {
        let manager = LeaseManager::new(store()).with_ttl(10);
        manager.acquire("old-task", 0).unwrap();
        manager.acquire("new-task", 15).unwrap();
        let removed = manager.reap(20).unwrap();
        assert_eq!(removed, vec!["old-task".to_string()]);
        assert!(manager.lookup("old-task").unwrap().is_none());
        assert!(manager.lookup("new-task").unwrap().is_some());
    }

    #[test]
    fn state_file_roundtrips_and_rejects_bad_task_ids() {
        let store = store();
        let manager = LeaseManager::new(store.clone());
        manager.acquire("task-a", 0).unwrap();
        manager
            .mark_green("task-a", "refs/forma-checkpoints/task-a/001")
            .unwrap();
        let reloaded = LeaseStore::new(store.path()).load().unwrap();
        let lease = reloaded.tasks.get("task-a").unwrap();
        assert_eq!(
            lease.last_green_checkpoint.as_deref(),
            Some("refs/forma-checkpoints/task-a/001")
        );
        assert!(validate_task_id("../evil").is_err());
        assert!(validate_task_id("UPPER").is_err());
    }
}
