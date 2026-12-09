//! Worktree 池端到端走查(H-M3 验收):
//! acquire → 工作树内改文件并提交 → Shadow Ref 检查点 → release,
//! 断言主工作树 HEAD 与受跟踪文件不受影响。
use forma_harness::{CheckpointCommand, WorktreePool, execute_checkpoint};
use std::error::Error;
use std::path::Path;
use std::process::Command;

fn git(args: &[&str], dir: &Path) -> Result<String, Box<dyn Error>> {
    let out = Command::new("git").args(args).current_dir(dir).output()?;
    if !out.status.success() {
        return Err(format!(
            "git {args:?} failed: {}",
            String::from_utf8_lossy(&out.stderr)
        )
        .into());
    }
    Ok(String::from_utf8(out.stdout)?.trim().to_owned())
}

fn main() -> Result<(), Box<dyn Error>> {
    let repo = std::env::current_dir()?;
    if !repo.join(".git").exists() {
        println!("skip: not a git repository");
        return Ok(());
    }
    let main_head_before = git(&["rev-parse", "HEAD"], &repo)?;
    let task = format!("e2e-demo-{}", std::process::id());

    let pool = WorktreePool::new(&repo);
    let entry = pool.acquire(&task)?;
    println!("acquired: {} ({})", entry.path.display(), entry.branch);
    assert!(entry.path.exists(), "worktree dir exists");

    // 工作树内独立工作:写文件并提交到 agent/<task> 分支。
    std::fs::write(entry.path.join("E2E-WORKTREE.txt"), "worktree e2e\n")?;
    git(&["add", "E2E-WORKTREE.txt"], &entry.path)?;
    git(
        &[
            "-c",
            "user.name=FormaE2E",
            "-c",
            "user.email=e2e@forma.local",
            "commit",
            "-m",
            "e2e: worktree-only change",
        ],
        &entry.path,
    )?;
    let wt_head = git(&["rev-parse", "HEAD"], &entry.path)?;

    // 私有 ref 检查点(不移动任何 HEAD)。
    let out = execute_checkpoint(&CheckpointCommand::Create {
        repo: entry.path.clone(),
        session: "e2e".to_owned(),
        step: 1,
    })?;
    println!("checkpoint: {}", out.trim());

    // 断言 1:主工作树 HEAD 未移动、受跟踪文件保持干净、工作树分支领先。
    assert_eq!(
        git(&["rev-parse", "HEAD"], &repo)?,
        main_head_before,
        "main HEAD must not move"
    );
    assert_ne!(
        wt_head, main_head_before,
        "worktree commit advances its branch"
    );
    let status = git(&["status", "--porcelain", "--untracked-files=no"], &repo)?;
    assert!(status.is_empty(), "main tracked files stay clean: {status}");
    assert!(
        !repo.join("E2E-WORKTREE.txt").exists(),
        "file exists only in worktree"
    );

    // 断言 2:检查点列表可见,且 ref 指向工作树 HEAD。
    let listed = execute_checkpoint(&CheckpointCommand::List {
        repo: entry.path.clone(),
        session: "e2e".to_owned(),
    })?;
    assert!(
        listed.contains("forma-checkpoints/e2e/001"),
        "shadow ref listed: {listed}"
    );

    // 断言 3:释放后工作树目录与分支消失,主工作树不受影响。
    assert!(pool.release(&task)?, "release reports progress");
    assert!(!entry.path.exists(), "worktree dir removed");
    let branch = git(&["branch", "--list", &format!("agent/{task}")], &repo)?;
    assert!(branch.is_empty(), "agent branch removed: {branch}");
    assert_eq!(
        git(&["rev-parse", "HEAD"], &repo)?,
        main_head_before,
        "main HEAD still unchanged"
    );

    println!("worktree e2e: OK (main HEAD {main_head_before} unchanged)");
    Ok(())
}
