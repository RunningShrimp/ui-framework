//! `forma` CLI 的 checkpoint 子命令(ai-native §5.2 Level A 的命令行投影)。
//!
//! 只做参数解析与输出编排;真正的 git 语义在 [`forma_harness::GitRepo`],
//! 与 MCP 工具共用同一 Rust 函数,避免两套行为漂移。

use std::path::PathBuf;

use forma_harness::{CheckpointCommand, execute_checkpoint};
use forma_kernel::FormaError;

/// 成功退出码。
pub const EXIT_OK: i32 = 0;
/// 用法错误退出码。
pub const EXIT_USAGE: i32 = 2;
/// 运行时失败退出码(git/内核错误)。
pub const EXIT_FAILURE: i32 = 3;

/// CLI 错误(带退出码)。
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct CliError {
    /// 进程退出码。
    pub code: i32,
    /// 人类可读原因。
    pub message: String,
}

impl CliError {
    fn usage(message: &str) -> Self {
        Self {
            code: EXIT_USAGE,
            message: message.to_owned(),
        }
    }
}

impl From<FormaError> for CliError {
    fn from(error: FormaError) -> Self {
        Self {
            code: EXIT_FAILURE,
            message: error.to_string(),
        }
    }
}

/// 解析后的完整调用。
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Invocation {
    /// 仓库根(缺省为当前目录)。
    pub repo: PathBuf,
    /// 子命令(与 MCP 工具共用 [`forma_harness::execute`])。
    pub command: CheckpointCommand,
}

/// 解析 `forma` 参数(`args` 不含 argv[0])。
pub fn parse(args: &[String]) -> Result<Invocation, CliError> {
    let mut iter = args.iter();
    match iter.next().map(String::as_str) {
        Some("checkpoint") => {}
        Some(other) => return Err(CliError::usage(&format!("unknown command: {other}"))),
        None => return Err(CliError::usage("missing command")),
    }
    let action = iter
        .next()
        .map(String::as_str)
        .ok_or_else(|| CliError::usage("missing checkpoint action"))?;

    let mut repo = PathBuf::from(".");
    let mut session: Option<String> = None;
    let mut step: Option<u32> = None;
    while let Some(arg) = iter.next() {
        match arg.as_str() {
            "--repo" => {
                repo = PathBuf::from(
                    iter.next()
                        .ok_or_else(|| CliError::usage("--repo needs a value"))?,
                );
            }
            "--session" => {
                session = Some(
                    iter.next()
                        .ok_or_else(|| CliError::usage("--session needs a value"))?
                        .clone(),
                );
            }
            "--step" => {
                let raw = iter
                    .next()
                    .ok_or_else(|| CliError::usage("--step needs a value"))?;
                step = Some(
                    raw.parse::<u32>()
                        .map_err(|_| CliError::usage("--step must be a non-negative integer"))?,
                );
            }
            other => return Err(CliError::usage(&format!("unknown flag: {other}"))),
        }
    }

    let session = session.ok_or_else(|| CliError::usage("missing --session"))?;
    let repo_root = repo.clone();
    let command = match action {
        "create" => CheckpointCommand::Create {
            repo: repo_root,
            session,
            step: step.ok_or_else(|| CliError::usage("create needs --step"))?,
        },
        "list" => CheckpointCommand::List {
            repo: repo_root,
            session,
        },
        "restore" => CheckpointCommand::Restore {
            repo: repo_root,
            session,
            step: step.ok_or_else(|| CliError::usage("restore needs --step"))?,
        },
        "diff" => CheckpointCommand::Diff {
            repo: repo_root,
            session,
            step: step.ok_or_else(|| CliError::usage("diff needs --step"))?,
        },
        other => {
            return Err(CliError::usage(&format!(
                "unknown checkpoint action: {other}"
            )));
        }
    };
    Ok(Invocation { repo, command })
}

/// 执行一次调用,返回要打印到 stdout 的文本。
///
/// 与 MCP 工具面共用 [`forma_harness::execute`]:CLI 只做参数解析与退出码映射。
pub fn run(args: &[String]) -> Result<String, CliError> {
    let invocation = parse(args)?;
    execute_checkpoint(&invocation.command).map_err(CliError::from)
}

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used, clippy::expect_used)]
    use super::*;
    use std::fs;
    use std::path::Path;
    use std::process::Command;

    /// 独占创建临时目录(时间戳 + 进程号 + 进程内序号,已存在则换名重试)。
    ///
    /// 只用纳秒时间戳命名时,并行测试在同一微秒起步会共用同一仓库,
    /// 两次 `git init` 竞争后随机失败;与 `forma-harness` 的 `testsupport` 同理。
    fn unique_temp_dir(prefix: &str) -> PathBuf {
        static SEQ: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);
        loop {
            let nanos = std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_nanos();
            let seq = SEQ.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
            let root =
                std::env::temp_dir().join(format!("{prefix}-{}-{nanos}-{seq}", std::process::id()));
            match fs::create_dir(&root) {
                Ok(()) => return root,
                Err(err) if err.kind() == std::io::ErrorKind::AlreadyExists => continue,
                Err(err) => panic!("create {}: {err}", root.display()),
            }
        }
    }

    fn temp_repo() -> PathBuf {
        let root = unique_temp_dir("forma-cli");
        let git = |args: &[&str]| {
            let status = Command::new("git")
                .args(args)
                .current_dir(&root)
                .status()
                .unwrap();
            assert!(status.success(), "git {args:?}");
        };
        git(&["init", "-q"]);
        git(&["config", "user.email", "cli@example.invalid"]);
        git(&["config", "user.name", "Cli"]);
        root
    }

    fn commit_file(root: &Path, content: &str) {
        fs::write(root.join("a.txt"), content).unwrap();
        for args in [&["add", "."][..], &["commit", "-q", "-m", "c"][..]] {
            let status = Command::new("git")
                .args(args)
                .current_dir(root)
                .status()
                .unwrap();
            assert!(status.success());
        }
    }

    fn args(root: &Path, rest: &[&str]) -> Vec<String> {
        // 形如: checkpoint <action> --repo <path> [flags...]
        let mut out = vec![
            "checkpoint".to_owned(),
            rest[0].to_owned(),
            "--repo".to_owned(),
            root.display().to_string(),
        ];
        out.extend(rest[1..].iter().map(|value| (*value).to_owned()));
        out
    }

    #[test]
    fn missing_session_is_usage_error() {
        let error = parse(&args(Path::new("."), &["list"])).unwrap_err();
        assert_eq!(error.code, EXIT_USAGE);
        assert!(error.message.contains("--session"));
    }

    #[test]
    fn unknown_flag_is_usage_error() {
        let error = parse(&args(
            Path::new("."),
            &["create", "--session", "s", "--step", "1", "--wat"],
        ))
        .unwrap_err();
        assert_eq!(error.code, EXIT_USAGE);
        assert!(error.message.contains("--wat"));
    }

    #[test]
    fn checkpoint_lifecycle_roundtrip() {
        let root = temp_repo();
        commit_file(&root, "one");

        let created = run(&args(&root, &["create", "--session", "s1", "--step", "1"])).unwrap();
        assert!(created.contains("/s1/001"));

        let listed = run(&args(&root, &["list", "--session", "s1"])).unwrap();
        assert_eq!(listed.lines().count(), 1);
        assert!(listed.contains("s1/001"));

        commit_file(&root, "two");
        let diff = run(&args(&root, &["diff", "--session", "s1", "--step", "1"])).unwrap();
        assert!(diff.contains("a.txt"));

        let restored = run(&args(&root, &["restore", "--session", "s1", "--step", "1"])).unwrap();
        assert!(restored.contains("restored"));
        assert_eq!(fs::read_to_string(root.join("a.txt")).unwrap(), "one");
    }

    #[test]
    fn restore_unknown_step_fails_with_exit_code() {
        let root = temp_repo();
        commit_file(&root, "one");
        let error = run(&args(&root, &["restore", "--session", "s1", "--step", "9"])).unwrap_err();
        assert_eq!(error.code, EXIT_FAILURE);
        assert!(error.message.contains("checkpoint not found"));
    }
}
