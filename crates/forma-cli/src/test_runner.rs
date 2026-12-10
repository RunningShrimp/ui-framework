//! `forma test --slice` —— 行为优先无头测试运行器(ai-native L255)。
//!
//! M1 范围裁决(详设 PHASE-7-CLI-TEST-M1.md §1):统一封装只接 `cargo test`
//! (nextest 未进依赖登记,引入需登记);Vitest 面留 M2(TS 前端测试无基建)。
//! slice 即 crate 短名(--slice kernel → cargo test -p forma-kernel);
//! tier 1=lib 单测、2=+集成、3=全 workspace;失败 Exit 3(L802 红色基线语义,
//! 与 §2.4 表 3 同档,留痕见详设冲突裁决)。

use std::path::PathBuf;
use std::process::Command;

/// `forma test` 配置。
#[derive(Clone, Debug, PartialEq)]
pub struct TestConfig {
    /// 切片名(`--slice`,映射 crates/forma-<name>;`--tier 3` 可缺省 = 全量)。
    pub slice: Option<String>,
    /// 层级(`--tier 1|2|3`,缺省 1)。
    pub tier: u8,
    /// 确定性随机种子(`--seed`,注入 FORMA_TEST_SEED)。
    pub seed: Option<u64>,
    /// 失败日志目录(`--artifact-dir`)。
    pub artifact_dir: Option<PathBuf>,
    /// 结构化输出(`--json`)。
    pub json: bool,
}

impl Default for TestConfig {
    fn default() -> Self {
        Self {
            slice: None,
            tier: 1,
            seed: None,
            artifact_dir: None,
            json: false,
        }
    }
}

/// cargo 命令参数序(slice→crate 映射 + tier 展开)。
///
/// `None` slice 仅在 tier 3 合法(全 workspace)。
pub fn test_command(config: &TestConfig) -> Result<Vec<String>, crate::CliError> {
    let mut args = vec!["test".to_owned()];
    match (&config.slice, config.tier) {
        (Some(slice), tier) if (1..=3).contains(&tier) => {
            args.push("--package".into());
            args.push(format!("forma-{slice}"));
            if tier == 2 {
                args.push("--tests".into());
            }
        }
        (None, 3) => {}
        (None, _) => {
            return Err(crate::CliError::usage("--tier 1|2 requires --slice"));
        }
        (Some(slice), _) => {
            return Err(crate::CliError::usage(&format!("invalid tier for {slice}")));
        }
    }
    Ok(args)
}

/// 执行结果(供渲染与退出码)。
pub struct TestOutcome {
    /// 退出码(cargo 透传)。
    pub exit: i32,
    /// 输出尾部(失败时全量)。
    pub tail: String,
}

/// 跑 cargo 并按需落盘失败日志;usage 错误向上传播(退出码不折算 3)。
pub fn run_test(config: &TestConfig) -> Result<TestOutcome, crate::CliError> {
    let args = test_command(config)?;
    let mut cmd = Command::new("cargo");
    cmd.args(&args);
    if let Some(seed) = config.seed {
        cmd.env("FORMA_TEST_SEED", seed.to_string());
    }
    let Ok(out) = cmd.output() else {
        return Err(crate::CliError {
            code: crate::EXIT_RUNTIME,
            message: format!("failed to spawn cargo {args:?}"),
        });
    };
    let text = format!(
        "{}{}",
        String::from_utf8_lossy(&out.stdout),
        String::from_utf8_lossy(&out.stderr),
    );
    let exit = out.status.code().unwrap_or(1);
    let failure = exit != 0;
    if failure && let Some(dir) = &config.artifact_dir {
        let _ = std::fs::create_dir_all(dir);
        let name = config.slice.as_deref().unwrap_or("workspace");
        let _ = std::fs::write(dir.join(format!("forma-test-{name}.log")), &text);
    }
    // 失败透传全量;成功只留尾部统计段,防刷屏。
    let tail = if failure {
        text
    } else {
        text.lines()
            .rev()
            .take(6)
            .collect::<Vec<_>>()
            .into_iter()
            .rev()
            .collect::<Vec<_>>()
            .join("\n")
    };
    Ok(TestOutcome { exit, tail })
}

/// 退出码对齐:L802 红色基线 = Exit 3(详设 §1 冲突裁决留痕)。
pub fn exit_code(outcome: &TestOutcome) -> i32 {
    if outcome.exit == 0 { crate::EXIT_OK } else { 3 }
}

/// 人类可读渲染。
pub fn render(config: &TestConfig, outcome: &TestOutcome) -> String {
    if config.json {
        return format!(
            "{{\"slice\":{},\"tier\":{},\"exit\":{}}}",
            config
                .slice
                .as_deref()
                .map(|s| format!("\"{s}\""))
                .unwrap_or_else(|| "null".into()),
            config.tier,
            exit_code(outcome),
        );
    }
    format!("{}\nexit: {}\n", outcome.tail, exit_code(outcome))
}

#[cfg(test)]
#[allow(clippy::unwrap_used, clippy::expect_used)]
mod tests {
    use super::*;

    #[test]
    fn unknown_slice_is_usage_error() {
        // slice 不存在不在此判定(存在性由 cargo 报),但 tier 1 无 slice 必须拒绝。
        let err = test_command(&TestConfig::default()).unwrap_err();
        assert_eq!(err.code, crate::EXIT_RUNTIME);
        assert!(err.message.contains("--slice"));
    }

    #[test]
    fn tier3_allows_missing_slice() {
        let config = TestConfig {
            tier: 3,
            ..TestConfig::default()
        };
        assert_eq!(test_command(&config).unwrap(), vec!["test"]);
    }

    #[test]
    fn runner_builds_expected_command() {
        let config = TestConfig {
            slice: Some("kernel".into()),
            tier: 1,
            ..TestConfig::default()
        };
        assert_eq!(
            test_command(&config).unwrap(),
            vec!["test", "--package", "forma-kernel"]
        );
        let tier2 = TestConfig {
            slice: Some("text".into()),
            tier: 2,
            ..TestConfig::default()
        };
        assert_eq!(
            test_command(&tier2).unwrap(),
            vec!["test", "--package", "forma-text", "--tests"]
        );
    }

    #[test]
    fn failing_run_maps_to_exit_three() {
        let outcome = TestOutcome {
            exit: 101,
            tail: "test result: FAILED".into(),
        };
        assert_eq!(exit_code(&outcome), 3);
        let passing = TestOutcome {
            exit: 0,
            tail: "test result: ok".into(),
        };
        assert_eq!(exit_code(&passing), 0);
    }
}
