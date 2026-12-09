//! Git Worktree 并发池(ai-native §5.1 L1)。
//!
//! 每个自治任务独占 `.forma/worktrees/<task-id>` 与临时分支 `agent/<task-id>`,
//! 严禁直接读写主工作树或 `main` 分支;并发上限按 §6.4 保守取 4
//! (L2 受控小规模),超限拒绝而不是排队,避免僵尸任务占用槽位。

use std::fs;
use std::path::{Path, PathBuf};
use std::process::Command;

use forma_kernel::FormaError;

use crate::lease::validate_task_id;

/// 工作树根目录(相对仓库根)。
pub const WORKTREE_ROOT: &str = ".forma/worktrees";
/// 并发工作树上限(§6.4 L2 上限 4)。
pub const MAX_CONCURRENT_WORKTREES: usize = 4;
/// 临时分支前缀。
pub const AGENT_BRANCH_PREFIX: &str = "agent/";

/// 池中的一个工作树。
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct WorktreeEntry {
    /// 任务 id。
    pub task_id: String,
    /// 绝对路径。
    pub path: PathBuf,
    /// 分支全名(`agent/<task-id>`)。
    pub branch: String,
}

/// Worktree 池。
#[derive(Clone, Debug)]
pub struct WorktreePool {
    repo: PathBuf,
}

impl WorktreePool {
    /// 以仓库根构造。
    #[must_use]
    pub fn new(repo: impl Into<PathBuf>) -> Self {
        Self { repo: repo.into() }
    }

    /// 仓库根。
    #[must_use]
    pub fn repo(&self) -> &Path {
        &self.repo
    }

    /// 工作树根目录。
    #[must_use]
    pub fn root(&self) -> PathBuf {
        self.repo.join(WORKTREE_ROOT)
    }

    /// 任务对应的工作树路径。
    #[must_use]
    pub fn path_for(&self, task_id: &str) -> PathBuf {
        self.root().join(task_id)
    }

    /// 创建任务工作树(分支 `agent/<task-id>`,基于 `HEAD`)。
    pub fn acquire(&self, task_id: &str) -> Result<WorktreeEntry, FormaError> {
        validate_task_id(task_id)?;
        let path = self.path_for(task_id);
        if path.exists() {
            return Err(FormaError::InvalidOperation {
                reason: format!("worktree already exists: {}", path.display()),
            });
        }
        let existing = self.list()?;
        if existing.len() >= MAX_CONCURRENT_WORKTREES {
            return Err(FormaError::InvalidOperation {
                reason: format!(
                    "worktree pool is full ({MAX_CONCURRENT_WORKTREES}); release a task first"
                ),
            });
        }
        fs::create_dir_all(self.root()).map_err(|error| io_error(&self.root(), error))?;
        let branch = format!("{AGENT_BRANCH_PREFIX}{task_id}");
        let output = git(
            &self.repo,
            &[
                "worktree",
                "add",
                "-b",
                &branch,
                &path.to_string_lossy(),
                "HEAD",
            ],
        )?;
        if !output.status.success() {
            return Err(git_failure("git worktree add", &output.stderr));
        }
        Ok(WorktreeEntry {
            task_id: task_id.to_owned(),
            path,
            branch,
        })
    }

    /// 列出池内工作树(只含 `.forma/worktrees/*`)。
    pub fn list(&self) -> Result<Vec<WorktreeEntry>, FormaError> {
        let output = git(&self.repo, &["worktree", "list", "--porcelain"])?;
        if !output.status.success() {
            return Err(git_failure("git worktree list", &output.stderr));
        }
        let root = fs::canonicalize(self.root()).unwrap_or_else(|_| self.root());
        let mut entries = Vec::new();
        let mut path: Option<PathBuf> = None;
        let mut branch: Option<String> = None;
        for line in String::from_utf8_lossy(&output.stdout).lines() {
            if let Some(rest) = line.strip_prefix("worktree ") {
                path = Some(PathBuf::from(rest));
                branch = None;
            } else if let Some(rest) = line.strip_prefix("branch ") {
                branch = Some(rest.trim_start_matches("refs/heads/").to_owned());
            } else if line.is_empty()
                && let (Some(path), Some(branch)) = (path.take(), branch.take())
            {
                // macOS 的 /var → /private/var 符号链接会让前缀比较失效,先规范化。
                let canonical = fs::canonicalize(&path).unwrap_or_else(|_| path.clone());
                if canonical.starts_with(&root)
                    && let Some(task_id) = branch.strip_prefix(AGENT_BRANCH_PREFIX)
                {
                    entries.push(WorktreeEntry {
                        task_id: task_id.to_owned(),
                        path,
                        branch,
                    });
                }
            }
        }
        entries.sort_by(|a, b| a.task_id.cmp(&b.task_id));
        Ok(entries)
    }

    /// 查找任务工作树。
    pub fn find(&self, task_id: &str) -> Result<Option<WorktreeEntry>, FormaError> {
        validate_task_id(task_id)?;
        Ok(self
            .list()?
            .into_iter()
            .find(|entry| entry.task_id == task_id))
    }

    /// 销毁任务工作树与临时分支(内容未提交即丢弃,调用方先保证已检查点)。
    pub fn release(&self, task_id: &str) -> Result<bool, FormaError> {
        validate_task_id(task_id)?;
        let Some(entry) = self.find(task_id)? else {
            return Ok(false);
        };
        let output = git(
            &self.repo,
            &[
                "worktree",
                "remove",
                "--force",
                &entry.path.to_string_lossy(),
            ],
        )?;
        if !output.status.success() {
            return Err(git_failure("git worktree remove", &output.stderr));
        }
        // 分支删除失败不致命(可能已被人工合入或删除)。
        let _ = git(&self.repo, &["branch", "-D", &entry.branch])?;
        Ok(true)
    }
}

fn git(repo: &Path, args: &[&str]) -> Result<std::process::Output, FormaError> {
    Command::new("git")
        .args(args)
        .current_dir(repo)
        .output()
        .map_err(|error| FormaError::InvalidOperation {
            reason: format!("cannot spawn git in {}: {error}", repo.display()),
        })
}

fn git_failure(command: &str, stderr: &[u8]) -> FormaError {
    FormaError::InvalidOperation {
        reason: format!(
            "{command} failed: {}",
            String::from_utf8_lossy(stderr).trim()
        ),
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

    fn temp_repo() -> PathBuf {
        let unique = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_nanos();
        let root = std::env::temp_dir().join(format!("forma-worktree-{unique}"));
        fs::create_dir_all(&root).unwrap();
        let git = |args: &[&str]| {
            let status = Command::new("git")
                .args(args)
                .current_dir(&root)
                .status()
                .unwrap();
            assert!(status.success(), "git {args:?}");
        };
        git(&["init", "-q"]);
        git(&["config", "user.email", "harness@example.invalid"]);
        git(&["config", "user.name", "Harness"]);
        fs::write(root.join("a.txt"), "one").unwrap();
        git(&["add", "."]);
        git(&["commit", "-q", "-m", "c"]);
        root
    }

    #[test]
    fn acquire_creates_worktree_and_branch() {
        let repo = temp_repo();
        let pool = WorktreePool::new(&repo);
        let entry = pool.acquire("task-a").unwrap();
        assert!(entry.path.is_dir());
        assert_eq!(entry.branch, "agent/task-a");
        assert_eq!(fs::read_to_string(entry.path.join("a.txt")).unwrap(), "one");
    }

    #[test]
    fn list_only_reports_pool_entries() {
        let repo = temp_repo();
        let pool = WorktreePool::new(&repo);
        pool.acquire("task-a").unwrap();
        let entries = pool.list().unwrap();
        assert_eq!(entries.len(), 1);
        assert_eq!(entries[0].task_id, "task-a");
    }

    #[test]
    fn duplicate_acquire_is_rejected() {
        let repo = temp_repo();
        let pool = WorktreePool::new(&repo);
        pool.acquire("task-a").unwrap();
        let error = pool.acquire("task-a").unwrap_err();
        assert!(format!("{error}").contains("already exists"));
    }

    #[test]
    fn release_removes_worktree_and_branch() {
        let repo = temp_repo();
        let pool = WorktreePool::new(&repo);
        let entry = pool.acquire("task-a").unwrap();
        assert!(pool.release("task-a").unwrap());
        assert!(!entry.path.exists());
        let branches = Command::new("git")
            .args(["branch", "--list", "agent/task-a"])
            .current_dir(&repo)
            .output()
            .unwrap();
        assert!(String::from_utf8_lossy(&branches.stdout).trim().is_empty());
    }

    #[test]
    fn pool_rejects_over_limit() {
        let repo = temp_repo();
        let pool = WorktreePool::new(&repo);
        for index in 0..MAX_CONCURRENT_WORKTREES {
            pool.acquire(&format!("task-{index}")).unwrap();
        }
        let error = pool.acquire("task-over").unwrap_err();
        assert!(format!("{error}").contains("full"));
    }

    #[test]
    fn invalid_task_id_is_rejected_before_git() {
        let repo = temp_repo();
        let pool = WorktreePool::new(&repo);
        assert!(pool.acquire("../evil").is_err());
    }
}
