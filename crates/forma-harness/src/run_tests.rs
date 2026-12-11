//! `forma/run_tests` —— 指定切片 Tier 1 无头测试执行 + Failure Artifact Bundle(M1 子集)。
//!
//! 规范锚点:ai-native §2.3 族 4(run_tests 行)、§4.5(诊断包,三件 defer M2)、
//! §2.5(诊断信封形状)、§2.4(测试失败 = Exit 3,CLI 面语义);详设
//! `docs/design/PHASE-8-HARNESS-RUN-TESTS-M1.md`。切片映射与 CLI `forma test`
//! 同构(slice 即 crate 短名),核心在此,CLI 换绑留 M2。

use std::path::{Path, PathBuf};
use std::process::Command;

use alloc::format;
use alloc::string::{String, ToString};
use alloc::vec::Vec;
use forma_kernel::extension::{
    AgentToolCall, AgentToolProvider, AgentToolResult, AgentToolSpec, HitlApprovalProof, RiskTier,
    require_hitl_approval,
};
use forma_kernel::{FormaError, PayloadValue};

/// 输出字符硬顶(≤ 2,000 tok 量级护栏,同 arch_gate)。
const MAX_OUTPUT_CHARS: usize = 2_000;
/// summary.json 中 context_snippet 的字符上限(整包 < 2,000 tok 的主要吃量点)。
const MAX_SNIPPET_CHARS: usize = 1_500;

/// `forma/run_tests` MCP 工具名。
pub const TOOL_RUN_TESTS: &str = "forma/run_tests";

/// 诊断包三件 defer M2 的显式声明(不伪造空件,详设 §1)。
const DEFERRED_ARTIFACTS: [&str; 3] = [
    "event_trace.jsonl",
    "snapshot_compact.yaml",
    "visual_diff.png",
];

/// cargo 运行的原始产物(退出码 + 合并输出)。
pub struct TestRunRaw {
    /// cargo 退出码(spawn 失败折算 1)。
    pub exit: i32,
    /// stdout + stderr 合并文本。
    pub text: String,
}

/// 执行 cargo 的注入点(测试用假 runner;生产默认 [`process_runner`])。
pub trait TestRunner {
    /// 执行 `cargo <args>`,并在 `env` 给出时注入环境变量。
    ///
    /// # Errors
    /// spawn 失败返回非零退出码与错误文本(不 panic)。
    fn run(&self, args: &[String], env: Option<(&str, String)>) -> TestRunRaw;
}

/// 默认 runner:真实 `std::process::Command`。
pub struct ProcessRunner;

impl TestRunner for ProcessRunner {
    fn run(&self, args: &[String], env: Option<(&str, String)>) -> TestRunRaw {
        let mut cmd = Command::new("cargo");
        cmd.args(args);
        if let Some((key, value)) = env {
            cmd.env(key, value);
        }
        match cmd.output() {
            Ok(out) => TestRunRaw {
                exit: out.status.code().unwrap_or(1),
                text: format!(
                    "{}{}",
                    String::from_utf8_lossy(&out.stdout),
                    String::from_utf8_lossy(&out.stderr),
                ),
            },
            Err(error) => TestRunRaw {
                exit: 1,
                text: format!("failed to spawn cargo {args:?}: {error}"),
            },
        }
    }
}

/// `forma/run_tests` 命令(ai-native §2.3 族 4)。
#[derive(Clone, Debug)]
pub struct RunTestsCommand {
    /// 仓库根(绝对路径)。
    pub repo: String,
    /// 切片名(必填;映射 `crates/forma-<slice>`)。
    pub slice: String,
    /// 层级:1(缺省)= lib 单测;2 = +集成;3 不开放。
    pub tier: u8,
    /// 确定性随机种子(注入 FORMA_TEST_SEED,通道固化)。
    pub seed: Option<u64>,
}

fn command_from_call(call: &AgentToolCall) -> Result<RunTestsCommand, FormaError> {
    let PayloadValue::Map(map) = &call.payload else {
        return Err(invalid("run_tests expects an object payload"));
    };
    let repo = match map.get("repo") {
        Some(PayloadValue::Str(value)) if !value.trim().is_empty() => value.trim().to_owned(),
        _ => return Err(invalid("repo must be a non-empty absolute path")),
    };
    let slice = match map.get("slice") {
        Some(PayloadValue::Str(value)) if !value.trim().is_empty() => value.trim().to_owned(),
        _ => return Err(invalid("slice must be a non-empty crate short name")),
    };
    let tier = match map.get("tier") {
        None => 1_u8,
        Some(PayloadValue::Num(value)) if (1.0..=2.0).contains(value) && value.fract() == 0.0 => {
            *value as u8
        }
        Some(other) => {
            return Err(invalid(&format!(
                "tier must be 1 or 2 (3 is not exposed via MCP), got {other:?}"
            )));
        }
    };
    let seed = match map.get("seed") {
        None => None,
        Some(PayloadValue::Num(value)) if *value >= 0.0 && value.fract() == 0.0 => {
            Some(*value as u64)
        }
        Some(other) => {
            return Err(invalid(&format!(
                "seed must be a non-negative integer, got {other:?}"
            )));
        }
    };
    Ok(RunTestsCommand {
        repo,
        slice,
        tier,
        seed,
    })
}

/// cargo 命令参数序(slice → crate 短名,tier 展开同 CLI test_command)。
#[must_use]
pub fn test_command_args(slice: &str, tier: u8) -> Vec<String> {
    let mut args = vec![String::from("test"), String::from("--package")];
    args.push(format!("forma-{slice}"));
    if tier == 2 {
        args.push(String::from("--tests"));
    }
    args
}

fn invalid(message: &str) -> FormaError {
    FormaError::InvalidOperation {
        reason: message.to_owned(),
    }
}

/// 按 2,000 字符硬顶整行截断(同 arch_gate render_capped)。
fn cap_chars(text: String) -> String {
    if text.chars().count() <= MAX_OUTPUT_CHARS {
        return text;
    }
    let cut: String = text.chars().take(MAX_OUTPUT_CHARS).collect();
    let boundary = cut.rfind('\n').unwrap_or(cut.len());
    format!(
        "{}…(truncated at {} chars)\n",
        &cut[..boundary],
        MAX_OUTPUT_CHARS
    )
}

/// 取 log 尾部 ≤ N 字符(诊断包 context_snippet 的主要吃量点)。
fn tail_chars(text: &str, max: usize) -> String {
    if text.chars().count() <= max {
        return text.to_owned();
    }
    text.chars().skip(text.chars().count() - max).collect()
}

/// 测试运行结果(核心产物;成功不写 artifact,失败写诊断包)。
#[derive(Debug)]
pub struct TestRunOutput {
    /// cargo 退出码。
    pub exit: i32,
    /// 人类可读统计段(含 artifact 清单;调用方再做 2,000 字符硬顶)。
    pub summary: String,
    /// 失败时落盘的诊断包目录(相对 repo)。
    pub artifact_dir: Option<PathBuf>,
}

/// 执行切片测试(核心;CLI 换绑与 MCP 共用)。
///
/// # Errors
/// repo 不存在、slice crate 不存在或 tier 非法时报 invalid(usage 语义)。
pub fn run_slice_tests(
    command: &RunTestsCommand,
    run_id: &str,
    runner: &dyn TestRunner,
) -> Result<TestRunOutput, FormaError> {
    let root = Path::new(command.repo.as_str());
    if !root.is_dir() {
        return Err(invalid("repo must be an existing directory"));
    }
    if command.tier != 1 && command.tier != 2 {
        return Err(invalid("tier must be 1 or 2"));
    }
    let manifest = root
        .join("crates")
        .join(format!("forma-{}", command.slice))
        .join("Cargo.toml");
    if !manifest.is_file() {
        return Err(invalid(&format!(
            "unknown slice \"{}\": crates/forma-{}/Cargo.toml not found",
            command.slice, command.slice
        )));
    }
    let args = test_command_args(&command.slice, command.tier);
    let env = command
        .seed
        .map(|seed| ("FORMA_TEST_SEED", seed.to_string()));
    let raw = runner.run(&args, env.as_ref().map(|(k, v)| (*k, v.clone())));
    let passed = raw.exit == 0;
    let mut summary = format!(
        "run-tests: slice {} tier {} -> {}\n",
        command.slice,
        command.tier,
        if passed { "pass" } else { "fail" },
    );
    let mut artifact_dir = None;
    if !passed {
        let dir = root.join(".forma").join("artifacts").join(run_id);
        write_bundle(&dir, command, &raw, run_id)?;
        summary.push_str(&format!(
            "artifacts: {}/summary.json, {}/raw.log\n",
            dir.display(),
            dir.display()
        ));
        artifact_dir = Some(dir);
    }
    // 成功只留尾部统计段,防刷屏;失败转发全量(与 CLI test_runner 同口径)。
    let tail = if passed {
        raw.text
            .lines()
            .rev()
            .take(6)
            .collect::<Vec<_>>()
            .into_iter()
            .rev()
            .collect::<Vec<_>>()
            .join("\n")
    } else {
        raw.text
    };
    summary.push_str(&tail);
    summary.push('\n');
    Ok(TestRunOutput {
        exit: raw.exit,
        summary,
        artifact_dir,
    })
}

/// 落盘 Failure Artifact Bundle:summary.json 为 §2.5 FormaDiagnosticEnvelope
/// 形制(详设 `docs/design/PHASE-8-ARTIFACT-ENVELOPE-M1.md`;event_trace/
/// snapshot/visual_diff 需帧循环 trace 面,defer M2,名字留在 deferred)。
fn write_bundle(
    dir: &Path,
    command: &RunTestsCommand,
    raw: &TestRunRaw,
    run_id: &str,
) -> Result<(), FormaError> {
    std::fs::create_dir_all(dir).map_err(|error| {
        invalid(&format!(
            "cannot create artifact dir {}: {error}",
            dir.display()
        ))
    })?;
    let slice = command.slice.as_str();
    let tier = command.tier;
    let snippet = tail_chars(&raw.text, MAX_SNIPPET_CHARS);
    let truncated = snippet.chars().count() == MAX_SNIPPET_CHARS;
    let seed_note = match command.seed {
        Some(seed) => format!("--seed {seed}(通道已注入 FORMA_TEST_SEED={seed})"),
        None => String::from("未指定 --seed;复现时先固定 FORMA_TEST_SEED=<n> 再重跑"),
    };
    let summary = serde_json::json!({
        "schema_version": "1.0",
        "tool": "forma/run_tests",
        "mode": format!("headless-tier{tier}"),
        "status": "fail",
        "exit_code": raw.exit,
        "truncated": truncated,
        "slice": slice,
        "tier": tier,
        "run_id": run_id,
        "diagnostics": [{
            "code": "FORMA_TEST_FAILURE",
            "fingerprint": serde_json::Value::Null,
            "severity": "error",
            "category": "behavior_test",
            "invariant": serde_json::Value::Null,
            "slice": slice,
            "location": serde_json::Value::Null,
            "node_id": serde_json::Value::Null,
            "reason": format!("Tier {tier} 无头行为测试失败(cargo exit {})", raw.exit),
            "context_snippet": snippet,
            "suggested_patch": format!(
                "FORMA_TEST_SEED 复现:{seed_note}。命令:cargo test -p forma-{slice} \
                 && forma test --slice {slice} --tier {tier};修复后重跑至 exit 0。"
            ),
            "doc_ref": "docs/architecture/ai-native-harness-and-governance.md#45-失败自愈诊断包",
            "fixable": true,
        }],
        "deferred": DEFERRED_ARTIFACTS,
    });
    // §2.1 token_estimate:信封全文字符数 / 4 的粗估。
    let compact = serde_json::to_string(&summary)
        .map_err(|error| invalid(&format!("cannot serialize summary.json: {error}")))?;
    let mut envelope = summary;
    envelope["token_estimate"] = serde_json::Value::from((compact.chars().count() / 4) as u64);
    let text = serde_json::to_string_pretty(&envelope)
        .map_err(|error| invalid(&format!("cannot serialize summary.json: {error}")))?;
    std::fs::write(dir.join("summary.json"), text)
        .map_err(|error| invalid(&format!("cannot write summary.json: {error}")))?;
    std::fs::write(dir.join("raw.log"), &raw.text)
        .map_err(|error| invalid(&format!("cannot write raw.log: {error}")))?;
    Ok(())
}

/// run-id 缺省生成:`<slice>-t<tier>-<unix 秒 16 进制>`。
#[must_use]
pub fn default_run_id(slice: &str, tier: u8) -> String {
    let secs = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_secs())
        .unwrap_or(0);
    format!("{slice}-t{tier}-{secs:x}")
}

/// 执行 `forma/run_tests`。
///
/// # Errors
/// repo/slice 校验失败或 artifact 落盘失败时报 invalid。
pub fn execute(command: &RunTestsCommand) -> Result<String, FormaError> {
    let run_id = default_run_id(&command.slice, command.tier);
    let output = run_slice_tests(command, &run_id, &ProcessRunner)?;
    Ok(cap_chars(output.summary))
}

/// `forma/run_tests` 工具提供者(ReadOnly)。
#[derive(Clone, Copy, Debug)]
pub struct RunTestsProvider;

impl AgentToolProvider for RunTestsProvider {
    fn list_tools(&self) -> Vec<AgentToolSpec> {
        vec![AgentToolSpec {
            name: TOOL_RUN_TESTS.to_string(),
            description: String::from(
                "运行指定切片 Tier 1/2 无头行为测试;失败时自动产出 Failure Artifact Bundle(summary.json + raw.log)",
            ),
            input_schema: String::from(
                "{\"type\":\"object\",\"properties\":{\
                 \"repo\":{\"type\":\"string\",\"description\":\"仓库根绝对路径\"},\
                 \"slice\":{\"type\":\"string\",\"description\":\"切片名(crate 短名,如 kernel)\"},\
                 \"tier\":{\"type\":\"number\",\"enum\":[1,2],\"description\":\"1=lib 单测(缺省),2=+集成\"},\
                 \"seed\":{\"type\":\"number\",\"description\":\"确定性随机种子(可选)\"}},\
                 \"required\":[\"repo\",\"slice\"]}",
            ),
            risk_tier: RiskTier::ReadOnly,
        }]
    }

    fn execute_tool(
        &self,
        call: &AgentToolCall,
        approval: Option<HitlApprovalProof>,
    ) -> Result<AgentToolResult, FormaError> {
        let command = command_from_call(call)?;
        require_hitl_approval(RiskTier::ReadOnly, &call.tool, approval.as_ref())?;
        let text = execute(&command)?;
        Ok(AgentToolResult {
            output: PayloadValue::Str(text),
        })
    }
}

#[cfg(test)]
#[allow(clippy::unwrap_used, clippy::expect_used)]
mod tests {
    use super::*;

    /// 记录型假 runner:捕获参数与环境,按预设退出码/文本应答。
    struct FakeRunner {
        exit: i32,
        text: String,
        seen_args: std::sync::Mutex<Vec<String>>,
        seen_env: std::sync::Mutex<Option<(String, String)>>,
    }

    impl FakeRunner {
        fn failing() -> Self {
            Self {
                exit: 101,
                text: "test result: FAILED. 1 passed; 2 failed; 0 ignored\n".into(),
                seen_args: std::sync::Mutex::new(Vec::new()),
                seen_env: std::sync::Mutex::new(None),
            }
        }

        fn passing() -> Self {
            Self {
                exit: 0,
                text: "test result: ok. 3 passed; 0 failed; 0 ignored\n".into(),
                seen_args: std::sync::Mutex::new(Vec::new()),
                seen_env: std::sync::Mutex::new(None),
            }
        }
    }

    impl TestRunner for FakeRunner {
        fn run(&self, args: &[String], env: Option<(&str, String)>) -> TestRunRaw {
            self.seen_args.lock().unwrap().extend(args.iter().cloned());
            if let Some((key, value)) = env {
                *self.seen_env.lock().unwrap() = Some((key.to_owned(), value));
            }
            TestRunRaw {
                exit: self.exit,
                text: self.text.clone(),
            }
        }
    }

    fn fixture_repo(tag: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!("forma-run-tests-{tag}"));
        std::fs::create_dir_all(dir.join("crates").join("forma-kernel")).unwrap();
        std::fs::write(
            dir.join("crates").join("forma-kernel").join("Cargo.toml"),
            "[package]\nname = \"forma-kernel\"\n",
        )
        .unwrap();
        dir
    }

    fn command(repo: &Path, slice: &str, tier: u8, seed: Option<u64>) -> RunTestsCommand {
        RunTestsCommand {
            repo: repo.display().to_string(),
            slice: slice.to_owned(),
            tier,
            seed,
        }
    }

    #[test]
    fn unknown_slice_is_invalid() {
        let repo = fixture_repo("unknown");
        let runner = FakeRunner::passing();
        let error =
            run_slice_tests(&command(&repo, "nonexistent", 1, None), "run-1", &runner).unwrap_err();
        assert!(error.to_string().contains("unknown slice"));
        assert!(runner.seen_args.lock().unwrap().is_empty());
    }

    #[test]
    fn runner_builds_expected_command_and_seed_env() {
        let repo = fixture_repo("args");
        let runner = FakeRunner::passing();
        let output =
            run_slice_tests(&command(&repo, "kernel", 1, Some(7)), "run-2", &runner).unwrap();
        assert_eq!(output.exit, 0);
        assert_eq!(
            runner.seen_args.lock().unwrap().as_slice(),
            ["test", "--package", "forma-kernel"]
        );
        assert_eq!(
            runner
                .seen_env
                .lock()
                .unwrap()
                .as_ref()
                .map(|(k, v)| (k.as_str(), v.as_str())),
            Some(("FORMA_TEST_SEED", "7"))
        );
        // tier 2 追加 --tests。
        let runner2 = FakeRunner::passing();
        run_slice_tests(&command(&repo, "kernel", 2, None), "run-3", &runner2).unwrap();
        assert!(
            runner2
                .seen_args
                .lock()
                .unwrap()
                .contains(&String::from("--tests"))
        );
    }

    #[test]
    fn tier3_is_invalid() {
        let repo = fixture_repo("tier3");
        let runner = FakeRunner::passing();
        let error =
            run_slice_tests(&command(&repo, "kernel", 3, None), "run-4", &runner).unwrap_err();
        assert!(error.to_string().contains("tier must be 1 or 2"));
    }

    #[test]
    fn failing_run_writes_artifact_bundle() {
        let repo = fixture_repo("fail");
        let runner = FakeRunner::failing();
        let output = run_slice_tests(&command(&repo, "kernel", 1, None), "run-5", &runner).unwrap();
        assert_eq!(output.exit, 101);
        let dir = output.artifact_dir.expect("artifact dir on failure");
        let summary =
            std::fs::read_to_string(dir.join("summary.json")).expect("summary.json exists");
        // §2.5 FormaDiagnosticEnvelope 形制(详设 PHASE-8-ARTIFACT-ENVELOPE-M1)。
        let envelope: serde_json::Value = serde_json::from_str(&summary).expect("valid json");
        assert_eq!(envelope["status"], "fail");
        assert_eq!(envelope["mode"], "headless-tier1");
        assert_eq!(envelope["truncated"], false);
        assert!(envelope["token_estimate"].is_null() || envelope["token_estimate"].is_number());
        let diagnostic = &envelope["diagnostics"][0];
        assert_eq!(diagnostic["code"], "FORMA_TEST_FAILURE");
        assert_eq!(diagnostic["slice"], "kernel");
        assert!(diagnostic["fingerprint"].is_null());
        assert!(diagnostic["location"].is_null());
        assert!(diagnostic["node_id"].is_null());
        assert_eq!(diagnostic["fixable"], true);
        assert!(
            diagnostic["doc_ref"]
                .as_str()
                .unwrap()
                .contains("ai-native-harness")
        );
        let deferred = envelope["deferred"].as_array().expect("deferred array");
        assert!(deferred.iter().any(|name| name == "event_trace.jsonl"));
        assert!(std::fs::read_to_string(dir.join("raw.log")).is_ok());
        assert!(output.summary.contains("artifacts:"));
    }

    #[test]
    fn passing_run_writes_no_artifacts() {
        let repo = fixture_repo("pass");
        let runner = FakeRunner::passing();
        let output = run_slice_tests(&command(&repo, "kernel", 1, None), "run-6", &runner).unwrap();
        assert!(output.artifact_dir.is_none());
        assert!(!output.summary.contains("artifacts:"));
        assert!(!repo.join(".forma").exists());
    }

    #[test]
    fn output_is_capped_at_2000_chars() {
        let long = "x".repeat(5_000);
        let capped = cap_chars(format!("{long}\n"));
        assert!(capped.chars().count() <= MAX_OUTPUT_CHARS + 64);
        assert!(capped.contains("truncated at 2000 chars"));
    }

    #[test]
    fn provider_lists_and_executes_readonly() {
        let provider = RunTestsProvider;
        let tools = provider.list_tools();
        assert_eq!(tools.len(), 1);
        assert_eq!(tools[0].name, TOOL_RUN_TESTS);
        assert_eq!(tools[0].risk_tier, RiskTier::ReadOnly);
        // ReadOnly 无 proof 也可通过(HITL 只拦写类);走真实 cargo。
        let call = AgentToolCall {
            tool: TOOL_RUN_TESTS.to_string(),
            payload: PayloadValue::Map(
                [
                    (
                        String::from("repo"),
                        PayloadValue::Str(fixture_repo("provider").display().to_string()),
                    ),
                    (
                        String::from("slice"),
                        PayloadValue::Str(String::from("kernel")),
                    ),
                ]
                .into_iter()
                .collect(),
            ),
        };
        let result = provider
            .execute_tool(&call, None)
            .expect("readonly executes");
        let PayloadValue::Str(text) = result.output else {
            panic!("expected string output");
        };
        assert!(text.contains("run-tests: slice kernel tier 1 -> pass"));
    }
}
