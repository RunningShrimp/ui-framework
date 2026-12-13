//! Git Shadow Ref 检查点(ai-native §5.2 Level A:零污染提交史的代码回滚点)。
//!
//! 检查点写入私有命名空间 `refs/forma-checkpoints/<session>/<step>`,不移动
//! `HEAD`、不产生正式提交;恢复只回滚索引与工作树(`git read-tree --reset -u`)。
//! 本模块是 H-M2 的第一刀:只封装确定性 git 子命令,不做 Worktree 池调度。

use std::path::{Path, PathBuf};
use std::process::Command;

use alloc::format;
use alloc::string::{String, ToString};
use alloc::vec::Vec;
use forma_kernel::FormaError;

/// Shadow Ref 命名空间前缀。
pub const SHADOW_REF_PREFIX: &str = "refs/forma-checkpoints";

/// 一个已登记的 Shadow Ref。
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ShadowRef {
    /// 完整 ref 名(如 `refs/forma-checkpoints/sess-1/003`)。
    pub name: String,
    /// 指向的提交 SHA。
    pub commit: String,
}

/// 仓库句柄(所有 git 调用经同一入口,错误统一为 [`FormaError`])。
#[derive(Clone, Debug)]
pub struct GitRepo {
    root: PathBuf,
}

impl GitRepo {
    /// 在指定工作树根上构造句柄(不校验是否为仓库,首个调用会报错)。
    pub fn new(root: impl Into<PathBuf>) -> Self {
        Self { root: root.into() }
    }

    /// 工作树根。
    pub fn root(&self) -> &Path {
        &self.root
    }

    /// 当前 `HEAD` 的提交 SHA。
    pub fn head(&self) -> Result<String, FormaError> {
        self.git(&["rev-parse", "HEAD"])
            .map(|out| out.trim().to_owned())
    }

    /// 为会话步数创建 Shadow Ref(锚定**当前跟踪态**快照)。
    ///
    /// 工作树有未提交改动时取 `git stash create` 快照提交(只建对象,不动
    /// 工作树/索引/HEAD),净树取 `HEAD`——restore 因此永不吞未提交改动
    /// (E6 复核 E6-F2;stash create 失败或无改动时回退 HEAD,CI 干净树不受影响)。
    pub fn create_shadow_ref(&self, session: &str, step: u32) -> Result<ShadowRef, FormaError> {
        let name = shadow_ref_name(session, step)?;
        let snapshot = self
            .git(&["stash", "create"])
            .ok()
            .map(|out| out.trim().to_owned())
            .filter(|out| !out.is_empty());
        let commit = match snapshot {
            Some(commit) => commit,
            None => self.head()?,
        };
        self.git(&["update-ref", &name, &commit])?;
        Ok(ShadowRef { name, commit })
    }

    /// 列出某会话的全部 Shadow Ref(按 ref 名排序)。
    pub fn list_shadow_refs(&self, session: &str) -> Result<Vec<ShadowRef>, FormaError> {
        if !valid_session(session) {
            return Err(invalid("invalid session id"));
        }
        let pattern = format!("{SHADOW_REF_PREFIX}/{session}/");
        let out = self.git(&[
            "for-each-ref",
            "--format=%(refname) %(objectname)",
            &pattern,
        ])?;
        let mut refs = Vec::new();
        for line in out.lines() {
            let line = line.trim();
            if line.is_empty() {
                continue;
            }
            let mut parts = line.split_whitespace();
            if let (Some(name), Some(commit)) = (parts.next(), parts.next()) {
                refs.push(ShadowRef {
                    name: name.to_owned(),
                    commit: commit.to_owned(),
                });
            }
        }
        refs.sort_by(|a, b| a.name.cmp(&b.name));
        Ok(refs)
    }

    /// 恢复索引与工作树到指定 Shadow Ref(不移动 `HEAD`,不污染提交史;
    /// 锚点为创建时的跟踪态快照,未提交改动不会丢失)。
    pub fn restore_worktree(&self, shadow: &ShadowRef) -> Result<(), FormaError> {
        self.ensure_shadow_ref(&shadow.name)?;
        self.git(&["read-tree", "--reset", "-u", &shadow.commit])?;
        Ok(())
    }

    /// 删除一个 Shadow Ref(探索结束后的清理)。
    pub fn delete_shadow_ref(&self, shadow: &ShadowRef) -> Result<(), FormaError> {
        self.ensure_shadow_ref(&shadow.name)?;
        self.git(&["update-ref", "-d", &shadow.name])?;
        Ok(())
    }

    /// 指定提交与当前工作树的差异摘要(`git diff --stat <commit>`)。
    pub fn diff_stat(&self, commit: &str) -> Result<String, FormaError> {
        if commit.is_empty() || !commit.chars().all(|c| c.is_ascii_hexdigit() || c == '^') {
            return Err(invalid("invalid commit id"));
        }
        self.git(&["diff", "--stat", commit])
    }

    /// 把「初始基线 → 最终全绿检查点」整理为 1 个干净原子提交(§5.2 末段):
    /// 树取 head 检查点,父取 base 的父;不移动 HEAD、不删 shadow refs。
    /// 返回新提交 SHA。base 与 head 相同则拒绝(无从整理)。
    pub fn finalize(
        &self,
        base_session: &str,
        base_step: u32,
        head_session: &str,
        head_step: u32,
        message: &str,
    ) -> Result<String, FormaError> {
        let base = crate::checkpoint::find_shadow_pub(self, base_session, base_step)?;
        let head = crate::checkpoint::find_shadow_pub(self, head_session, head_step)?;
        if base.commit == head.commit {
            return Err(invalid("base and head checkpoints are identical"));
        }
        let tree = self.git(&["rev-parse", &format!("{}^{{tree}}", head.commit)])?;
        let parent = self.git(&["rev-parse", &format!("{}^", base.commit)]).ok();
        let mut args: Vec<&str> = vec!["commit-tree", tree.trim(), "-m", message];
        if let Some(parent) = parent.as_deref() {
            args.push("-p");
            args.push(parent.trim());
        }
        let commit = self.git(&args)?;
        Ok(commit.trim().to_owned())
    }

    /// 清空某会话的全部 Shadow Ref(返回删除数量)。
    pub fn prune_session(&self, session: &str) -> Result<usize, FormaError> {
        let refs = self.list_shadow_refs(session)?;
        for shadow in &refs {
            self.delete_shadow_ref(shadow)?;
        }
        Ok(refs.len())
    }

    fn ensure_shadow_ref(&self, name: &str) -> Result<(), FormaError> {
        if !name.starts_with(&format!("{SHADOW_REF_PREFIX}/")) {
            return Err(invalid("not a forma shadow ref"));
        }
        Ok(())
    }

    pub(crate) fn git(&self, args: &[&str]) -> Result<String, FormaError> {
        let output = Command::new("git")
            .args(args)
            .current_dir(&self.root)
            .output()
            .map_err(|err| invalid(&format!("git spawn failed: {err}")))?;
        if !output.status.success() {
            let stderr = String::from_utf8_lossy(&output.stderr);
            return Err(invalid(&format!(
                "git {:?} failed: {}",
                args,
                stderr.trim()
            )));
        }
        Ok(String::from_utf8_lossy(&output.stdout).into_owned())
    }
}

/// 生成 Shadow Ref 名(会话与步数必须良构)。
pub fn shadow_ref_name(session: &str, step: u32) -> Result<String, FormaError> {
    if !valid_session(session) {
        return Err(invalid("invalid session id"));
    }
    Ok(format!("{SHADOW_REF_PREFIX}/{session}/{step:03}"))
}

fn valid_session(session: &str) -> bool {
    !session.is_empty()
        && session.len() <= 64
        && session
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || c == '-' || c == '_')
}

fn invalid(reason: &str) -> FormaError {
    FormaError::InvalidOperation {
        reason: reason.to_string(),
    }
}

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used, clippy::expect_used)]
    use super::*;
    use std::fs;

    fn temp_repo() -> PathBuf {
        let root = crate::testsupport::unique_temp_dir("forma-shadow");
        let git = |args: &[&str]| {
            let status = Command::new("git")
                .args(args)
                .current_dir(&root)
                .status()
                .unwrap();
            assert!(status.success(), "git {args:?} failed");
        };
        git(&["init", "-q"]);
        git(&["config", "user.email", "harness@example.invalid"]);
        git(&["config", "user.name", "Harness"]);
        root
    }

    fn commit_file(root: &Path, name: &str, content: &str) {
        fs::write(root.join(name), content).unwrap();
        for args in [&["add", "."][..], &["commit", "-q", "-m", "checkpoint"][..]] {
            let status = Command::new("git")
                .args(args)
                .current_dir(root)
                .status()
                .unwrap();
            assert!(status.success());
        }
    }

    #[test]
    fn finalize_produces_single_commit_with_head_tree_and_base_parent() {
        let root = temp_repo();
        commit_file(&root, "a.txt", "base-content");
        commit_file(&root, "seed.txt", "seed");
        let repo = GitRepo::new(&root);
        let base = repo.create_shadow_ref("sess-a", 1).unwrap();
        let base_parent = repo
            .git(&["rev-parse", &format!("{}^", base.commit)])
            .unwrap();
        commit_file(&root, "b.txt", "trial-1");
        let _mid = repo.create_shadow_ref("sess-a", 2).unwrap();
        commit_file(&root, "b.txt", "final-green");
        let head = repo.create_shadow_ref("sess-a", 3).unwrap();

        let clean = repo
            .finalize("sess-a", 1, "sess-a", 3, "feat: finalized range")
            .unwrap();
        let clean_tree = repo
            .git(&["rev-parse", &format!("{clean}^{{tree}}")])
            .unwrap();
        let head_tree = repo
            .git(&["rev-parse", &format!("{}^{{tree}}", head.commit)])
            .unwrap();
        assert_eq!(clean_tree, head_tree, "tree must come from head checkpoint");
        let clean_parent = repo.git(&["rev-parse", &format!("{clean}^")]).unwrap();
        assert_eq!(
            clean_parent.trim(),
            base_parent.trim(),
            "parent must be base's parent"
        );
        let subject = repo.git(&["log", "-1", "--format=%s"]).unwrap();
        // HEAD 未被移动
        assert_eq!(subject.trim(), "checkpoint");
        let _ = base;
    }

    #[test]
    fn finalize_rejects_identical_base_and_head() {
        let root = temp_repo();
        commit_file(&root, "a.txt", "one");
        let repo = GitRepo::new(&root);
        let _ = repo.create_shadow_ref("sess-b", 1).unwrap();
        let err = repo.finalize("sess-b", 1, "sess-b", 1, "m").unwrap_err();
        assert!(
            err.to_string()
                .contains("base and head checkpoints are identical")
        );
    }

    #[test]
    fn finalize_rejects_missing_base_checkpoint() {
        let root = temp_repo();
        commit_file(&root, "a.txt", "one");
        let repo = GitRepo::new(&root);
        let _ = repo.create_shadow_ref("sess-c", 2).unwrap();
        let err = repo.finalize("sess-c", 1, "sess-c", 2, "m").unwrap_err();
        assert!(err.to_string().contains("checkpoint not found"));
    }

    #[test]
    fn shadow_ref_roundtrip_restores_worktree_without_moving_head() {
        let root = temp_repo();
        commit_file(&root, "a.txt", "one");
        let repo = GitRepo::new(&root);
        let first = repo.create_shadow_ref("sess-1", 1).unwrap();
        commit_file(&root, "a.txt", "two");
        let head_before = repo.head().unwrap();
        assert_ne!(first.commit, head_before);

        repo.restore_worktree(&first).unwrap();
        assert_eq!(fs::read_to_string(root.join("a.txt")).unwrap(), "one");
        assert_eq!(repo.head().unwrap(), head_before, "HEAD must not move");

        let refs = repo.list_shadow_refs("sess-1").unwrap();
        assert_eq!(refs.len(), 1);
        assert!(refs[0].name.ends_with("/sess-1/001"));
    }

    #[test]
    fn dirty_tree_checkpoint_preserves_uncommitted_changes() {
        let root = temp_repo();
        commit_file(&root, "a.txt", "one");
        let repo = GitRepo::new(&root);
        let head_before = repo.head().unwrap();
        // 未提交的跟踪态改动:检查点必须锚住这份脏快照,而非 HEAD。
        fs::write(root.join("a.txt"), "dirty-work").unwrap();
        let shadow = repo.create_shadow_ref("sess-dirty", 1).unwrap();
        repo.restore_worktree(&shadow).unwrap();
        assert_eq!(
            fs::read_to_string(root.join("a.txt")).unwrap(),
            "dirty-work",
            "uncommitted changes must survive checkpoint restore"
        );
        assert_eq!(repo.head().unwrap(), head_before, "HEAD must not move");
    }

    #[test]
    fn list_and_prune_scoped_to_session() {
        let root = temp_repo();
        commit_file(&root, "a.txt", "one");
        let repo = GitRepo::new(&root);
        repo.create_shadow_ref("sess-1", 1).unwrap();
        repo.create_shadow_ref("sess-1", 2).unwrap();
        repo.create_shadow_ref("sess-2", 1).unwrap();

        assert_eq!(repo.list_shadow_refs("sess-1").unwrap().len(), 2);
        assert_eq!(repo.list_shadow_refs("sess-2").unwrap().len(), 1);

        assert_eq!(repo.prune_session("sess-1").unwrap(), 2);
        assert_eq!(repo.list_shadow_refs("sess-1").unwrap().len(), 0);
        assert_eq!(repo.list_shadow_refs("sess-2").unwrap().len(), 1);
    }

    #[test]
    fn invalid_session_and_foreign_ref_are_rejected() {
        let root = temp_repo();
        commit_file(&root, "a.txt", "one");
        let repo = GitRepo::new(&root);
        assert!(repo.create_shadow_ref("../evil", 1).is_err());
        let shadow = ShadowRef {
            name: "refs/heads/main".to_owned(),
            commit: repo.head().unwrap(),
        };
        assert!(repo.restore_worktree(&shadow).is_err());
    }
}
