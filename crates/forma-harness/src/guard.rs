//! 熔断即回滚闭环(ai-native §5.2×§5.3)。
//!
//! [`crate::breaker`] 只输出判定;本模块把 Trip 的「rollback to
//! last_green_checkpoint」半边接通:解析 Level C 租约的 `last_green_checkpoint`
//! → 恢复对应 Level A Shadow Ref 工作树 → 释放租约。升级半边由 §5.4 的
//! escalation 流程承担。详设:docs/design/PHASE-8-GUARD-TRIP-ROLLBACK-M1.md。

use std::path::Path;

use crate::breaker::{BreakerInput, BreakerLimits, BreakerVerdict, evaluate};
use crate::git::{GitRepo, SHADOW_REF_PREFIX, ShadowRef};
use crate::lease::LeaseManager;
use forma_kernel::FormaError;

/// 一次守卫判定结果:判定 + 是否发生了回滚(回滚的 shadow ref 名)。
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct GuardOutcome {
    /// 熔断判定(Continue/Warn/Trip)。
    pub verdict: BreakerVerdict,
    /// Trip 时实际恢复的 shadow ref 名;无锚可回或非 Trip 为 None。
    pub restored: Option<String>,
}

/// 判定并在 Trip 时执行回滚。Continue/Warn 会为租约续期(喂入当前计数)。
///
/// # Errors
/// 租约状态损坏、last_green_checkpoint 非法或 git 操作失败时返回
/// [`FormaError::InvalidOperation`]。
pub fn enforce(
    input: &BreakerInput,
    limits: &BreakerLimits,
    repo: &Path,
    lease: &LeaseManager,
    task_id: &str,
    now_ms: u64,
) -> Result<GuardOutcome, FormaError> {
    let verdict = evaluate(input, limits);
    if !matches!(verdict, BreakerVerdict::Trip { .. }) {
        lease.renew(task_id, now_ms, input.steps, input.tokens)?;
        return Ok(GuardOutcome {
            verdict,
            restored: None,
        });
    }
    let held = lease.lookup(task_id)?;
    let mut restored = None;
    if let Some(ref_name) = held.and_then(|lease_entry| lease_entry.last_green_checkpoint) {
        restored = Some(restore_shadow(repo, &ref_name)?);
    }
    lease.release(task_id)?;
    Ok(GuardOutcome { verdict, restored })
}

/// 校验 ref 名并恢复其指向的提交到工作树。
fn restore_shadow(repo: &Path, ref_name: &str) -> Result<String, FormaError> {
    if !ref_name.starts_with(SHADOW_REF_PREFIX) {
        return Err(FormaError::InvalidOperation {
            reason: format!("not a forma shadow ref: {ref_name}"),
        });
    }
    let git = GitRepo::new(repo);
    let commit = git.git(&["rev-parse", "--verify", ref_name])?;
    let shadow = ShadowRef {
        name: ref_name.to_owned(),
        commit: commit.trim().to_owned(),
    };
    git.restore_worktree(&shadow)?;
    Ok(ref_name.to_owned())
}

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used, clippy::expect_used)]
    use super::*;
    use crate::lease::LeaseStore;
    use std::fs;

    fn temp_repo(tag: &str) -> std::path::PathBuf {
        let root = crate::testsupport::unique_temp_dir(&format!("forma-guard-{tag}"));
        let run = |args: &[&str]| {
            let status = std::process::Command::new("git")
                .args(args)
                .current_dir(&root)
                .status()
                .unwrap();
            assert!(status.success(), "git {args:?} failed");
        };
        run(&["init", "-q"]);
        run(&["config", "user.email", "harness@example.invalid"]);
        run(&["config", "user.name", "Harness"]);
        fs::write(root.join("a.txt"), "green").unwrap();
        run(&["add", "."]);
        run(&["commit", "-q", "-m", "green"]);
        root
    }

    fn tripping_input() -> BreakerInput {
        BreakerInput {
            steps: 999,
            ..BreakerInput::default()
        }
    }

    #[test]
    fn trip_restores_last_green_worktree_and_releases_lease() {
        let root = temp_repo("restore");
        let git = GitRepo::new(&root);
        let shadow = git.create_shadow_ref("sess-1", 1).unwrap();
        fs::write(root.join("a.txt"), "broken-exploration").unwrap();

        let lease = LeaseManager::new(LeaseStore::in_repo(&root));
        lease.acquire("t1", 1_000).unwrap();
        lease.mark_green("t1", shadow.name.clone()).unwrap();

        let limits = BreakerLimits::default();
        let outcome = enforce(&tripping_input(), &limits, &root, &lease, "t1", 2_000).unwrap();
        assert!(matches!(outcome.verdict, BreakerVerdict::Trip { .. }));
        assert_eq!(outcome.restored.as_deref(), Some(shadow.name.as_str()));
        assert_eq!(fs::read_to_string(root.join("a.txt")).unwrap(), "green");
        assert!(
            !lease.lookup("t1").unwrap().is_some(),
            "lease must be released"
        );
    }

    #[test]
    fn trip_without_lease_degrades_to_release_only() {
        let root = temp_repo("no-anchor");
        let lease = LeaseManager::new(LeaseStore::in_repo(&root));
        lease.acquire("t2", 1_000).unwrap();
        let outcome = enforce(
            &tripping_input(),
            &BreakerLimits::default(),
            &root,
            &lease,
            "t2",
            2_000,
        )
        .unwrap();
        assert!(matches!(outcome.verdict, BreakerVerdict::Trip { .. }));
        assert_eq!(outcome.restored, None);
        assert!(lease.lookup("t2").unwrap().is_none());
    }

    #[test]
    fn continue_renews_lease_and_keeps_it() {
        let root = temp_repo("continue");
        let lease = LeaseManager::new(LeaseStore::in_repo(&root));
        lease.acquire("t3", 1_000).unwrap();
        let input = BreakerInput::default();
        let outcome = enforce(
            &input,
            &BreakerLimits::default(),
            &root,
            &lease,
            "t3",
            2_000,
        )
        .unwrap();
        assert!(matches!(outcome.verdict, BreakerVerdict::Continue));
        assert_eq!(outcome.restored, None);
        assert!(lease.lookup("t3").unwrap().is_some());
    }

    #[test]
    fn illegal_last_green_ref_is_rejected() {
        let root = temp_repo("illegal-ref");
        let lease = LeaseManager::new(LeaseStore::in_repo(&root));
        lease.acquire("t4", 1_000).unwrap();
        lease.mark_green("t4", "refs/evil/escape").unwrap();
        let err = enforce(
            &tripping_input(),
            &BreakerLimits::default(),
            &root,
            &lease,
            "t4",
            2_000,
        )
        .unwrap_err();
        assert!(err.to_string().contains("not a forma shadow ref"));
    }
}
