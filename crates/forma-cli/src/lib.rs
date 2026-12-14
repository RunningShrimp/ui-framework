//! `forma` CLI 的子命令:`checkpoint`(ai-native §5.2 Level A 的命令行投影)
//! 与 `bench`(§2.4 性能棘轮门禁)。
//!
//! 只做参数解析、输出编排与退出码映射;git 语义在 [`forma_harness::GitRepo`],
//! 性能判定在 [`bench`],都与 MCP 工具面共用同一 Rust 函数,避免两套行为漂移。
//! 退出码对齐 ai-native §2.4 确定性退出码表(规范禁止子命令自创冲突状态码)。

pub mod agents;
pub mod arch_lint;
pub mod audit;
pub mod audit_matrix;
pub mod bench;
pub mod capture;
pub mod check;
pub mod demo;
pub mod dev;
pub mod docs;
pub mod escalate;
pub mod fix;
pub mod genui;
pub mod injection;
pub mod inspect;
pub mod mcp_serve;
pub mod metrics;
pub mod platform_gate;
pub mod ratchet;
pub mod review;
pub mod snapshot;
pub mod suite;
pub mod test_guard;
pub mod test_runner;
pub mod trailer;
pub mod triage;
pub mod verify;

use std::path::PathBuf;

use forma_harness::{CheckpointCommand, execute_checkpoint};
use forma_kernel::FormaError;

/// 成功。
pub const EXIT_OK: i32 = 0;
/// 运行时或环境错误(构建工具缺失、I/O 故障、超时;用法错误也归此码,规范表无单独用法码)。
pub const EXIT_RUNTIME: i32 = 1;
/// 静态 Lint、切片跨界、棘轮基线退化。
pub const EXIT_ARCH_OR_LINT: i32 = 2;
/// 人体工学不变量失败。
pub const EXIT_ERGONOMIC: i32 = 3;
/// 性能或预算红线。
pub const EXIT_PERF: i32 = 4;
/// 安全或 HITL 阻断。
pub const EXIT_SECURITY: i32 = 5;
/// 需人工裁决。
pub const EXIT_ESCALATION: i32 = 6;

/// CLI 错误(带退出码)。
#[derive(Clone, Debug, PartialEq)]
pub struct CliError {
    /// 进程退出码。
    pub code: i32,
    /// 人类可读原因。
    pub message: String,
}

impl CliError {
    fn usage(message: &str) -> Self {
        Self {
            code: EXIT_RUNTIME,
            message: message.to_owned(),
        }
    }

    /// 运行期或环境错误(数据损坏、I/O 失败;exit 1)。
    pub(crate) fn runtime(message: impl Into<String>) -> Self {
        Self {
            code: EXIT_RUNTIME,
            message: message.into(),
        }
    }
}

impl From<FormaError> for CliError {
    fn from(error: FormaError) -> Self {
        Self {
            code: EXIT_RUNTIME,
            message: error.to_string(),
        }
    }
}

impl From<bench::BenchError> for CliError {
    fn from(error: bench::BenchError) -> Self {
        Self {
            code: EXIT_RUNTIME,
            message: error.to_string(),
        }
    }
}

/// 子命令。
#[derive(Clone, Debug, PartialEq)]
pub enum Command {
    /// 检查点操作(与 MCP 工具共用 [`forma_harness::execute`])。
    Checkpoint(CheckpointCommand),
    /// 性能门禁;第二个分量是 `--baseline` 文件。
    Bench(
        bench::BenchConfig,
        /// 读基线(棘轮对拍)。
        Option<PathBuf>,
        /// 存基线快照(`--save-baseline`)。
        Option<PathBuf>,
    ),
    /// A/B 对照门禁(§6.2;`--baseline` 基线 + `--candidate` 候选,均 bench 信封)。
    BenchCompare {
        /// 基线信封文件。
        baseline: PathBuf,
        /// 候选信封文件。
        candidate: PathBuf,
        /// 输出单行 JSON 信封。
        json: bool,
    },
    /// 多模型双跑对照门(ai-native §6.2;PHASE-8-BENCH-MULTI-MODEL-M1)。
    BenchMulti {
        /// 每模型 (name, full 信封, raw 信封) 三元组。
        models: Vec<(String, std::path::PathBuf, std::path::PathBuf)>,
        /// 输出单行 JSON 信封。
        json: bool,
    },
    /// §5.3 四维熔断判定(PHASE-8-BREAKER-M1/M2)。
    Breaker {
        /// 四维计数(steps/tokens/self_heals/repeat_fingerprints)。
        input: forma_harness::BreakerInput,
        /// 输出单行 JSON 信封。
        json: bool,
    },
    /// 熔断即回滚守卫(PHASE-8-GUARD-TRIP-ROLLBACK-M1)。
    Guard {
        /// 任务租约 id。
        task: String,
        /// 四维计数。
        input: forma_harness::BreakerInput,
        /// 判定时钟(毫秒)。
        now_ms: u64,
        /// 输出单行 JSON 信封。
        json: bool,
    },
    /// §6.1 Commit Trailer 遥测契约生成端(PHASE-8-TRAILER-M1/APPEND-M1)。
    Trailer(trailer::TrailerInput, bool, Option<std::path::PathBuf>),
    /// 紧凑语义快照 / 增量 Diff(ai-native §7.4)。
    Inspect(inspect::InspectConfig),
    /// 无头 MCP stdio 会话(`forma dev --headless --mcp-stdio`,ai-native §7.4)。
    Dev(dev::DevConfig),
    /// EI 人体工学静态审计(`forma audit`,core-engine §6.1)。
    Audit(audit::AuditConfig),
    /// E7 K9:审计台账校验(`forma audit-verify --dir <path>`;链断即 exit 1)。
    AuditVerify(std::path::PathBuf),
    /// E8:确定性像素基线写入/自检(`forma capture --baseline <dir> [--check]`)。
    Capture {
        /// 基线目录。
        dir: std::path::PathBuf,
        /// 自检模式(与基线精确比对)。
        check: bool,
    },
    /// E8:可访问性结构快照投影与基线比对(`forma snapshot-a11y`)。
    SnapshotA11y {
        /// 快照落盘路径。
        out: Option<std::path::PathBuf>,
        /// 期望快照路径(比对模式;漂移 exit 1)。
        expect: Option<std::path::PathBuf>,
    },
    /// 规范速查打印(`forma docs`,core-engine L146)。
    Docs(docs::DocsConfig),
    /// MCP 服务入口(`forma mcp serve`,ai-native §2.4)。
    McpServe(mcp_serve::McpServeConfig),
    /// 架构红线校验(`forma arch-lint`,AGENTS.md 红线 1/2/2b);
    /// `--baseline` 启用棘轮水位线对拍;`--ratchet-tighten` 配合 `--apply`
    /// 自动收紧写回(ai-native §3.4 M1/M2)。
    ArchLint(Option<std::path::PathBuf>, bool, bool),
    /// E6 G1 差异位置校验(`forma arch-lint --gate g1 --path <file>`,
    /// 验收计划 §8.2:报告完整导出差异清单并给出可操作修复建议)。
    ArchGateG1(std::path::PathBuf),
    /// ai-native L262:按废弃规则执行确定性迁移(详设 PHASE-7-CLI-FIX-M1.md)。
    Fix(fix::FixConfig),
    /// ai-native L253:编辑后内环快检(详设 PHASE-7-CLI-CHECK-M1.md)。
    Check(check::CheckConfig),
    /// ai-native L255:行为优先无头测试运行器(详设 PHASE-7-CLI-TEST-M1.md)。
    Test(test_runner::TestConfig),
    /// ai-native L261:六指标聚合与并发门禁核算(详设 PHASE-7-CLI-METRICS-M1.md)。
    Metrics(metrics::MetricsConfig),
    /// FormaBench-50 回归用例集校验/执行(`forma bench-suite --validate|--run`,
    /// ai-native §6.2/§8.3 Phase 4,详设 PHASE-8-FORMABENCH-SUITE-M1.md 与
    /// PHASE-8-FORMA-BENCH-RUN-M2.md)。
    BenchSuite(suite::BenchSuiteConfig),
    /// ai-native §4.5③:GenUI 白名单沙箱文档校验
    /// (`forma genui --check <file>`,详设 PHASE-8-GENUI-CATALOG-M1.md)。
    Genui(genui::GenuiConfig),
    /// AI-native §4.5 对抗性回归套件(Tier 3 门禁;
    /// `forma injection --check`,详设 PHASE-8-INJECTION-SUITE-M1.md)。
    Injection(injection::InjectionConfig),
    /// ai-native §7.2 `AGENTS.md` 字符预算告警门
    /// (`forma agents --check [--strict]`,详设 PHASE-8-AGENTS-CONTRACT-M1.md)。
    Agents(agents::AgentsConfig),
    /// ai-native §5.4 有界人工升级简报
    /// (`forma escalate`,详设 PHASE-8-ESCALATION-BRIEF-M1.md)。
    Escalate(Box<escalate::EscalationConfig>),
    /// ai-native §5.3 Doer/Reviewer 职责分离的确定性裁决面
    /// (`forma review`,详设 PHASE-8-REVIEW-PACK-M1.md)。
    Review(review::ReviewConfig),
    /// E6 G3 平台绑定校验(`forma verify --platform all`,
    /// 验收计划 §8.2:冻结期望表逐端对拍)。
    Verify(verify::VerifyConfig),
}

/// 解析后的完整调用。
#[derive(Clone, Debug, PartialEq)]
pub struct Invocation {
    /// 仓库根(缺省为当前目录)。
    pub repo: PathBuf,
    /// 子命令。
    pub command: Command,
}

/// 解析 `forma` 参数(`args` 不含 argv[0])。
pub fn parse(args: &[String]) -> Result<Invocation, CliError> {
    let mut iter = args.iter();
    let repo = PathBuf::from(".");
    match iter.next().map(String::as_str) {
        Some("checkpoint") => {
            let command = parse_checkpoint(iter)?;
            Ok(Invocation {
                repo,
                command: Command::Checkpoint(command),
            })
        }
        Some("bench") => {
            let (config, baseline, save) = parse_bench(iter)?;
            Ok(Invocation {
                repo,
                command: Command::Bench(config, baseline, save),
            })
        }
        Some("breaker") => {
            let mut input = forma_harness::BreakerInput::default();
            let mut repo = repo;
            let mut json = false;
            let u32_flag = |iter: &mut std::slice::Iter<'_, String>,
                            flag: &str|
             -> Result<u32, CliError> {
                let raw = iter
                    .next()
                    .ok_or_else(|| CliError::usage(&format!("{flag} needs a value")))?;
                raw.parse::<u32>()
                    .map_err(|_| CliError::usage(&format!("{flag} needs a non-negative integer")))
            };
            while let Some(arg) = iter.next() {
                match arg.as_str() {
                    "--repo" => {
                        repo = PathBuf::from(
                            iter.next()
                                .ok_or_else(|| CliError::usage("--repo needs a value"))?,
                        );
                    }
                    "--steps" => input.steps = u32_flag(&mut iter, "--steps")?,
                    "--tokens" => {
                        let raw = iter
                            .next()
                            .ok_or_else(|| CliError::usage("--tokens needs a value"))?;
                        input.tokens = raw.parse::<u64>().map_err(|_| {
                            CliError::usage("--tokens needs a non-negative integer")
                        })?;
                    }
                    "--self-heals" => input.self_heals = u32_flag(&mut iter, "--self-heals")?,
                    "--repeat" => input.repeat_fingerprints = u32_flag(&mut iter, "--repeat")?,
                    "--json" => json = true,
                    other => return Err(CliError::usage(&format!("unknown flag: {other}"))),
                }
            }
            Ok(Invocation {
                repo,
                command: Command::Breaker { input, json },
            })
        }
        Some("guard") => {
            let mut task: Option<String> = None;
            let mut input = forma_harness::BreakerInput::default();
            let mut now_ms = 0u64;
            let mut json = false;
            let mut repo = repo;
            let u64_flag = |iter: &mut std::slice::Iter<'_, String>,
                            flag: &str|
             -> Result<u64, CliError> {
                let raw = iter
                    .next()
                    .ok_or_else(|| CliError::usage(&format!("{flag} needs a value")))?;
                raw.parse::<u64>()
                    .map_err(|_| CliError::usage(&format!("{flag} needs a non-negative integer")))
            };
            let u32_flag = |iter: &mut std::slice::Iter<'_, String>,
                            flag: &str|
             -> Result<u32, CliError> {
                let raw = iter
                    .next()
                    .ok_or_else(|| CliError::usage(&format!("{flag} needs a value")))?;
                raw.parse::<u32>()
                    .map_err(|_| CliError::usage(&format!("{flag} needs a non-negative integer")))
            };
            while let Some(arg) = iter.next() {
                match arg.as_str() {
                    "--repo" => {
                        repo = PathBuf::from(
                            iter.next()
                                .ok_or_else(|| CliError::usage("--repo needs a value"))?,
                        );
                    }
                    "--task" => {
                        task = Some(
                            iter.next()
                                .ok_or_else(|| CliError::usage("--task needs a value"))?
                                .clone(),
                        );
                    }
                    "--now-ms" => now_ms = u64_flag(&mut iter, "--now-ms")?,
                    "--steps" => input.steps = u32_flag(&mut iter, "--steps")?,
                    "--tokens" => input.tokens = u64_flag(&mut iter, "--tokens")?,
                    "--self-heals" => {
                        input.self_heals = u32_flag(&mut iter, "--self-heals")?;
                    }
                    "--repeat" => {
                        input.repeat_fingerprints = u32_flag(&mut iter, "--repeat")?;
                    }
                    "--json" => json = true,
                    other => return Err(CliError::usage(&format!("unknown flag: {other}"))),
                }
            }
            let task = task.ok_or_else(|| CliError::usage("guard needs --task"))?;
            Ok(Invocation {
                repo,
                command: Command::Guard {
                    task,
                    input,
                    now_ms,
                    json,
                },
            })
        }
        Some("bench-compare") => {
            let mut baseline: Option<PathBuf> = None;
            let mut candidate: Option<PathBuf> = None;
            let mut json = false;
            while let Some(arg) = iter.next() {
                match arg.as_str() {
                    "--baseline" => {
                        baseline =
                            Some(PathBuf::from(iter.next().ok_or_else(|| {
                                CliError::usage("--baseline needs a value")
                            })?));
                    }
                    "--candidate" => {
                        candidate =
                            Some(PathBuf::from(iter.next().ok_or_else(|| {
                                CliError::usage("--candidate needs a value")
                            })?));
                    }
                    "--json" => json = true,
                    other => return Err(CliError::usage(&format!("unknown flag: {other}"))),
                }
            }
            let baseline =
                baseline.ok_or_else(|| CliError::usage("bench-compare needs --baseline"))?;
            let candidate =
                candidate.ok_or_else(|| CliError::usage("bench-compare needs --candidate"))?;
            Ok(Invocation {
                repo,
                command: Command::BenchCompare {
                    baseline,
                    candidate,
                    json,
                },
            })
        }
        Some("bench-multi") => {
            let mut models: Vec<(String, std::path::PathBuf, std::path::PathBuf)> = Vec::new();
            let mut json = false;
            // 旗标态机:--model 开新三元组(name),--full/--raw 依序补齐后入列。
            let mut current: Option<String> = None;
            let mut full: Option<PathBuf> = None;
            while let Some(arg) = iter.next() {
                match arg.as_str() {
                    "--model" => {
                        if current.is_some() || full.is_some() {
                            return Err(CliError::usage(
                                "--model triple incomplete before next --model",
                            ));
                        }
                        current = Some(
                            iter.next()
                                .ok_or_else(|| CliError::usage("--model needs a value"))?
                                .to_string(),
                        );
                    }
                    "--full" => {
                        if current.is_none() || full.is_some() {
                            return Err(CliError::usage("--full needs a preceding --model"));
                        }
                        full = Some(PathBuf::from(
                            iter.next()
                                .ok_or_else(|| CliError::usage("--full needs a value"))?,
                        ));
                    }
                    "--raw" => match (current.take(), full.take()) {
                        (Some(name), Some(full_path)) => {
                            models.push((
                                name,
                                full_path,
                                PathBuf::from(
                                    iter.next()
                                        .ok_or_else(|| CliError::usage("--raw needs a value"))?,
                                ),
                            ));
                        }
                        _ => {
                            return Err(CliError::usage(
                                "--raw needs a preceding --model <name> --full <f>",
                            ));
                        }
                    },
                    "--json" => json = true,
                    other => return Err(CliError::usage(&format!("unknown flag: {other}"))),
                }
            }
            if !models.is_empty() && (current.is_some() || full.is_some()) {
                return Err(CliError::usage(
                    "dangling --model/--full triple at end of args",
                ));
            }
            if models.is_empty() {
                return Err(CliError::usage(
                    "bench-multi needs at least one --model <name> --full <f> --raw <f> triple",
                ));
            }
            Ok(Invocation {
                repo,
                command: Command::BenchMulti { models, json },
            })
        }
        Some("bench-suite") => {
            let mut config = suite::BenchSuiteConfig::default();
            while let Some(flag) = iter.by_ref().next() {
                match flag.as_str() {
                    "--validate" => config.validate = true,
                    "--run" => config.run = true,
                    "--no-save" => config.no_save = true,
                    "--suite" => {
                        let value = iter
                            .next()
                            .ok_or_else(|| CliError::usage("--suite needs a value"))?;
                        config.path = Some(PathBuf::from(value));
                    }
                    "--filter" => {
                        let value = iter
                            .next()
                            .ok_or_else(|| CliError::usage("--filter needs a case id"))?;
                        config.filter.id = Some(value.to_string());
                    }
                    "--slice" => {
                        let value = iter
                            .next()
                            .ok_or_else(|| CliError::usage("--slice needs a value"))?;
                        config.filter.slice = Some(value.to_string());
                    }
                    "--tier" => {
                        let value = iter
                            .next()
                            .ok_or_else(|| CliError::usage("--tier needs a value"))?;
                        let tier: u8 = value
                            .parse()
                            .map_err(|_| CliError::usage("--tier must be 1, 2 or 3"))?;
                        config.filter.tier = Some(tier);
                    }
                    other => return Err(CliError::usage(&format!("unknown flag: {other}"))),
                }
            }
            if config.validate && config.run {
                return Err(CliError::usage(
                    "--validate and --run are mutually exclusive",
                ));
            }
            Ok(Invocation {
                repo,
                command: Command::BenchSuite(config),
            })
        }
        Some("audit") => {
            let mut config = audit::AuditConfig::default();
            while let Some(flag) = iter.by_ref().next() {
                match flag.as_str() {
                    "--min-target-px" => {
                        let Some(raw) = iter.by_ref().next() else {
                            return Err(CliError::usage("--min-target-px needs a value"));
                        };
                        config.min_target_px = raw
                            .parse::<f32>()
                            .map_err(|_| CliError::usage("--min-target-px must be a number"))?;
                    }
                    "--matrix" => {
                        let Some(raw) = iter.by_ref().next() else {
                            return Err(CliError::usage("--matrix needs a value"));
                        };
                        config.matrix = Some(raw.clone());
                    }
                    // --json 仅与 --matrix 组合生效(PHASE-8-CLI-AUDIT-MATRIX-JSON-M1)。
                    "--json" => config.matrix_json = true,
                    // E7 K10:审计器自检门(默认形态必须恰好 1 条 EI-01)。
                    "--gate" => config.gate = true,
                    other => return Err(CliError::usage(&format!("unknown flag: {other}"))),
                }
            }
            if config.matrix_json && config.matrix.is_none() {
                return Err(CliError::usage("--json needs --matrix"));
            }
            // K10 自检门只对默认形态有意义;矩阵形态有自己的确定性载荷。
            if config.gate && config.matrix.is_some() {
                return Err(CliError::usage(
                    "--gate and --matrix are mutually exclusive",
                ));
            }
            audit::validate(&config).map_err(|message| CliError::usage(&message))?;
            Ok(Invocation {
                repo,
                command: Command::Audit(config),
            })
        }
        Some("audit-verify") => {
            // E7 K9:审计台账校验入口(读侧命令,不动仓库状态)。
            let mut dir: Option<PathBuf> = None;
            while let Some(flag) = iter.by_ref().next() {
                match flag.as_str() {
                    "--dir" => {
                        let Some(raw) = iter.by_ref().next() else {
                            return Err(CliError::usage("--dir needs a value"));
                        };
                        dir = Some(PathBuf::from(raw.clone()));
                    }
                    other => return Err(CliError::usage(&format!("unknown flag: {other}"))),
                }
            }
            let Some(dir) = dir else {
                return Err(CliError::usage("audit-verify needs --dir <path>"));
            };
            Ok(Invocation {
                repo,
                command: Command::AuditVerify(dir),
            })
        }
        Some("capture") => {
            // E8:像素基线写入/自检(共享确定性演示场景)。
            let mut dir: Option<PathBuf> = None;
            let mut check = false;
            while let Some(flag) = iter.by_ref().next() {
                match flag.as_str() {
                    "--baseline" => {
                        let Some(raw) = iter.by_ref().next() else {
                            return Err(CliError::usage("--baseline needs a value"));
                        };
                        dir = Some(PathBuf::from(raw.clone()));
                    }
                    "--check" => check = true,
                    other => return Err(CliError::usage(&format!("unknown flag: {other}"))),
                }
            }
            let Some(dir) = dir else {
                return Err(CliError::usage(
                    "capture needs --baseline <dir> (add --check to verify)",
                ));
            };
            Ok(Invocation {
                repo,
                command: Command::Capture { dir, check },
            })
        }
        Some("snapshot-a11y") => {
            // E8:可访问性结构快照(--out 写基线 / --expect 比对)。
            let mut out: Option<PathBuf> = None;
            let mut expect: Option<PathBuf> = None;
            while let Some(flag) = iter.by_ref().next() {
                match flag.as_str() {
                    "--out" => {
                        let Some(raw) = iter.by_ref().next() else {
                            return Err(CliError::usage("--out needs a value"));
                        };
                        out = Some(PathBuf::from(raw.clone()));
                    }
                    "--expect" => {
                        let Some(raw) = iter.by_ref().next() else {
                            return Err(CliError::usage("--expect needs a value"));
                        };
                        expect = Some(PathBuf::from(raw.clone()));
                    }
                    other => return Err(CliError::usage(&format!("unknown flag: {other}"))),
                }
            }
            Ok(Invocation {
                repo,
                command: Command::SnapshotA11y { out, expect },
            })
        }
        Some("dev") => {
            let mut config = dev::DevConfig::default();
            let flags: Vec<String> = iter.by_ref().cloned().collect();
            // 注意:flags 已收集,路径参数从 flags 自身按下标取,iter 已耗尽。
            let mut idx = 0;
            while idx < flags.len() {
                let flag = flags[idx].clone();
                idx += 1;
                match flag.as_str() {
                    "--headless" => {}
                    "--mcp-stdio" => {}
                    "--gpu" => config.gpu = true,
                    "--audit-dir" => {
                        // E7 K9:审计台账目录(会话工具调用落盘 JSONL 哈希链)。
                        let Some(raw) = flags.get(idx) else {
                            return Err(CliError::usage("--audit-dir needs a value"));
                        };
                        config.audit_dir = Some(PathBuf::from(raw.clone()));
                        idx += 1;
                    }
                    other => return Err(CliError::usage(&format!("unknown flag: {other}"))),
                }
            }
            Ok(Invocation {
                repo,
                command: Command::Dev(config),
            })
        }
        Some("trailer") => {
            let (input, json, append_to) = parse_trailer(iter)?;
            Ok(Invocation {
                repo,
                command: Command::Trailer(input, json, append_to),
            })
        }
        Some("inspect") => {
            let config = parse_inspect(iter)?;
            Ok(Invocation {
                repo,
                command: Command::Inspect(config),
            })
        }
        Some("docs") => {
            let mut config = docs::DocsConfig {
                topic: None,
                llms_txt: None,
                skills_index: None,
            };
            let flags: Vec<String> = iter.by_ref().cloned().collect();
            // 注意:flags 已收集,路径参数从 flags 自身按下标取,iter 已耗尽。
            let mut idx = 0;
            while idx < flags.len() {
                let flag = flags[idx].clone();
                idx += 1;
                match flag.as_str() {
                    "commands" => config.topic = Some(docs::DocTopic::Commands),
                    "errors" => config.topic = Some(docs::DocTopic::ErrorCodes),
                    "constants" => config.topic = Some(docs::DocTopic::Constants),
                    "--llms-txt" => {
                        config.llms_txt = Some(docs::LlmsTxtConfig {
                            workspace_root: repo.clone(),
                            out: None,
                            site: None,
                            verify_sync: false,
                        });
                    }
                    "--skills-index" => {
                        config.skills_index = Some(docs::SkillsIndexConfig {
                            workspace_root: repo.clone(),
                            check: false,
                            out: None,
                        });
                    }
                    "--check" if config.skills_index.is_some() => {
                        let skills = config
                            .skills_index
                            .as_mut()
                            .ok_or_else(|| CliError::usage("--check requires --skills-index"))?;
                        skills.check = true;
                    }
                    "--out" if config.skills_index.is_some() => {
                        let path = flags
                            .get(idx)
                            .ok_or_else(|| CliError::usage("--out requires a path argument"))?;
                        idx += 1;
                        let skills = config
                            .skills_index
                            .as_mut()
                            .ok_or_else(|| CliError::usage("--out requires --skills-index"))?;
                        skills.out = Some(std::path::PathBuf::from(path));
                    }
                    "--verify-sync" => {
                        let llms = config
                            .llms_txt
                            .as_mut()
                            .ok_or_else(|| CliError::usage("--verify-sync requires --llms-txt"))?;
                        llms.verify_sync = true;
                    }
                    "--out" => {
                        let llms = config
                            .llms_txt
                            .as_mut()
                            .ok_or_else(|| CliError::usage("--out requires --llms-txt"))?;
                        let path = flags
                            .get(idx)
                            .ok_or_else(|| CliError::usage("--out requires a path argument"))?;
                        idx += 1;
                        llms.out = Some(std::path::PathBuf::from(path));
                    }
                    "--llms-site" => {
                        let llms = config
                            .llms_txt
                            .as_mut()
                            .ok_or_else(|| CliError::usage("--llms-site requires --llms-txt"))?;
                        let path = flags.get(idx).ok_or_else(|| {
                            CliError::usage("--llms-site requires a path argument")
                        })?;
                        idx += 1;
                        llms.site = Some(std::path::PathBuf::from(path));
                    }
                    other => return Err(CliError::usage(&format!("unknown docs topic: {other}"))),
                }
            }
            Ok(Invocation {
                repo,
                command: Command::Docs(config),
            })
        }
        Some("genui") => {
            let mut config = genui::GenuiConfig { path: None };
            let flags: Vec<String> = iter.by_ref().cloned().collect();
            // flags 已收集,按下标遍历取路径参数(iter 已耗尽)。
            let mut idx = 0;
            while idx < flags.len() {
                let flag = flags[idx].clone();
                idx += 1;
                match flag.as_str() {
                    "--check" => {
                        let path = flags
                            .get(idx)
                            .ok_or_else(|| CliError::usage("--check requires a path argument"))?;
                        idx += 1;
                        config.path = Some(std::path::PathBuf::from(path));
                    }
                    other => return Err(CliError::usage(&format!("unknown genui flag: {other}"))),
                }
            }
            Ok(Invocation {
                repo,
                command: Command::Genui(config),
            })
        }
        Some("injection") => {
            let mut check = false;
            while let Some(flag) = iter.by_ref().next() {
                match flag.as_str() {
                    "--check" => check = true,
                    other => {
                        return Err(CliError::usage(&format!("unknown injection flag: {other}")));
                    }
                }
            }
            if !check {
                return Err(CliError::usage("injection requires --check"));
            }
            Ok(Invocation {
                repo,
                command: Command::Injection(injection::InjectionConfig),
            })
        }
        Some("agents") => {
            let mut check = false;
            let mut strict = false;
            let mut json = false;
            while let Some(flag) = iter.by_ref().next() {
                match flag.as_str() {
                    "--check" => check = true,
                    "--strict" => strict = true,
                    "--json" => json = true,
                    other => {
                        return Err(CliError::usage(&format!("unknown agents flag: {other}")));
                    }
                }
            }
            if !check {
                return Err(CliError::usage("agents requires --check"));
            }
            Ok(Invocation {
                repo,
                command: Command::Agents(agents::AgentsConfig { strict, json }),
            })
        }
        Some("escalate") => {
            let mut config = escalate::EscalationConfig::default();
            let mut reason_flag: Option<String> = None;
            while let Some(flag) = iter.by_ref().next() {
                match flag.as_str() {
                    "--task-id" => {
                        config.task_id = iter
                            .next()
                            .map_or_else(String::new, std::string::ToString::to_string);
                    }
                    "--reason" => reason_flag = iter.next().map(std::string::ToString::to_string),
                    "--fingerprint" => {
                        config.fingerprint = iter.next().map(std::string::ToString::to_string);
                    }
                    "--checkpoint" => {
                        config.checkpoint = iter.next().map(std::string::ToString::to_string);
                    }
                    "--steps" => config.steps = iter.next().and_then(|v| v.parse().ok()),
                    "--tokens" => config.tokens = iter.next().and_then(|v| v.parse().ok()),
                    "--elapsed" => config.elapsed_secs = iter.next().and_then(|v| v.parse().ok()),
                    "--passed" => {
                        if let Some(v) = iter.next() {
                            config.passed.push(v.to_string());
                        }
                    }
                    "--blocking" => {
                        config.blocking = iter.next().map(std::string::ToString::to_string);
                    }
                    "--hypothesis" => {
                        config.hypothesis = iter.next().map(std::string::ToString::to_string);
                    }
                    "--diff-stat" => {
                        config.diff_stat = iter.next().map(std::string::ToString::to_string);
                    }
                    "--evidence" => {
                        config.evidence = iter.next().map(std::string::ToString::to_string);
                    }
                    "--option" => {
                        if let Some(v) = iter.next() {
                            config.options.push(v.to_string());
                        }
                    }
                    "--json" => config.json = true,
                    "--artifact-dir" => {
                        config.artifact_dir = iter.next().map(std::path::PathBuf::from);
                    }
                    other => {
                        return Err(CliError::usage(&format!("unknown escalate flag: {other}")));
                    }
                }
            }
            config.reason = reason_flag
                .as_deref()
                .and_then(escalate::EscalationReason::from_flag);
            // 旗标给了但值非法 ⇒ 参数错(exit 1),不是升级语义。
            if reason_flag.is_some() && config.reason.is_none() {
                return Err(CliError::usage(
                    "unknown escalate --reason value (see PHASE-8-ESCALATION-BRIEF-M1)",
                ));
            }
            Ok(Invocation {
                repo,
                command: Command::Escalate(Box::new(config)),
            })
        }
        Some("review") => {
            let mut config = review::ReviewConfig::default();
            let mut verdict_flag: Option<String> = None;
            // 注意:旗标收集进 VecDeque(避免 iterator 耗尽 bug,见 Round 228)。
            let mut flags: std::collections::VecDeque<String> = iter.by_ref().cloned().collect();
            while let Some(flag) = flags.pop_front() {
                match flag.as_str() {
                    "--task-id" => {
                        config.task_id = flags
                            .pop_front()
                            .map_or_else(String::new, |v| v.to_string());
                    }
                    "--round" => config.round = flags.pop_front().and_then(|v| v.parse().ok()),
                    "--verdict" => verdict_flag = flags.pop_front(),
                    "--reviewer" => config.reviewer = flags.pop_front(),
                    "--spec" => {
                        config.evidence.spec = flags.pop_front().map(std::path::PathBuf::from);
                    }
                    "--diff" => {
                        config.evidence.diff = flags.pop_front().map(std::path::PathBuf::from);
                    }
                    "--arch-lint" => {
                        config.evidence.arch_lint = flags.pop_front().map(std::path::PathBuf::from);
                    }
                    "--audit" => {
                        config.evidence.audit = flags.pop_front().map(std::path::PathBuf::from);
                    }
                    "--changed-tests" => {
                        if let Some(v) = flags.pop_front() {
                            config.changed_tests = v
                                .split(',')
                                .map(str::trim)
                                .filter(|s| !s.is_empty())
                                .map(std::string::ToString::to_string)
                                .collect();
                        }
                    }
                    "--finding" => {
                        match flags.pop_front().as_deref().and_then(review::parse_finding) {
                            Some(finding) => config.findings.push(finding),
                            None => {
                                return Err(CliError::usage(
                                    "--finding expects \"<path>:<line> <gap>\"",
                                ));
                            }
                        }
                    }
                    "--json" => config.json = true,
                    "--artifact-dir" => {
                        config.artifact_dir = flags.pop_front().map(std::path::PathBuf::from);
                    }
                    other => {
                        return Err(CliError::usage(&format!("unknown review flag: {other}")));
                    }
                }
            }
            config.verdict = verdict_flag.as_deref().and_then(review::Verdict::from_flag);
            if verdict_flag.is_some() && config.verdict.is_none() {
                return Err(CliError::usage(
                    "unknown review --verdict value (see PHASE-8-REVIEW-PACK-M1)",
                ));
            }
            Ok(Invocation {
                repo,
                command: Command::Review(config),
            })
        }
        Some("arch-lint") => {
            let mut baseline: Option<std::path::PathBuf> = None;
            let mut tighten = false;
            let mut apply = false;
            // E6 G1 入口:--gate 仅 g1,语义等价 arch-lint 本体但要求 --path;
            // --mode 只接受 audit(组合禁用),无旗标保持原行为。
            let mut gate: Option<String> = None;
            let mut mode: Option<String> = None;
            let mut path: Option<std::path::PathBuf> = None;
            while let Some(flag) = iter.by_ref().next() {
                match flag.as_str() {
                    "--baseline" => {
                        let Some(raw) = iter.by_ref().next() else {
                            return Err(CliError::usage("--baseline needs a value"));
                        };
                        baseline = Some(std::path::PathBuf::from(raw));
                    }
                    "--ratchet-tighten" => tighten = true,
                    "--apply" => apply = true,
                    "--gate" => {
                        let Some(raw) = iter.by_ref().next() else {
                            return Err(CliError::usage("--gate needs a value"));
                        };
                        gate = Some(raw.clone());
                    }
                    "--mode" => {
                        let Some(raw) = iter.by_ref().next() else {
                            return Err(CliError::usage("--mode needs a value"));
                        };
                        mode = Some(raw.clone());
                    }
                    "--path" => {
                        let Some(raw) = iter.by_ref().next() else {
                            return Err(CliError::usage("--path needs a value"));
                        };
                        path = Some(std::path::PathBuf::from(raw));
                    }
                    other => return Err(CliError::usage(&format!("unknown flag: {other}"))),
                }
            }
            if gate.is_some() && mode.is_some() {
                return Err(CliError::usage("--gate and --mode are mutually exclusive"));
            }
            if let Some(gate_name) = gate.as_deref() {
                if gate_name != "g1" {
                    return Err(CliError::usage("unknown --gate value (only g1, E6)"));
                }
                let Some(path) = path else {
                    return Err(CliError::usage("--gate g1 requires --path"));
                };
                return Ok(Invocation {
                    repo,
                    command: Command::ArchGateG1(path),
                });
            }
            if let Some(mode_name) = mode.as_deref()
                && mode_name != "audit"
            {
                return Err(CliError::usage("unknown --mode value (only audit)"));
            }
            if tighten && !apply {
                // §3.4 机制 2:收紧只经 --apply 落盘,预演旗标暂不提供。
                return Err(CliError::usage("--ratchet-tighten requires --apply"));
            }
            if apply && baseline.is_none() {
                return Err(CliError::usage("--apply requires --baseline"));
            }
            Ok(Invocation {
                repo,
                command: Command::ArchLint(baseline, tighten, apply),
            })
        }
        Some("verify") => {
            // E6 G3:平台绑定校验;--platform 必需,--json 切换输出形态。
            let mut config = verify::VerifyConfig::default();
            while let Some(flag) = iter.by_ref().next() {
                match flag.as_str() {
                    "--platform" => {
                        let Some(raw) = iter.by_ref().next() else {
                            return Err(CliError::usage("--platform needs a value"));
                        };
                        config.platform = raw.clone();
                    }
                    "--json" => config.json = true,
                    other => return Err(CliError::usage(&format!("unknown verify flag: {other}"))),
                }
            }
            if config.platform.is_empty() {
                return Err(CliError::usage(
                    "verify requires --platform (e.g. --platform all)",
                ));
            }
            Ok(Invocation {
                repo,
                command: Command::Verify(config),
            })
        }
        Some("mcp") => {
            let Some(sub) = iter.by_ref().next() else {
                return Err(CliError::usage("mcp needs a subcommand (serve)"));
            };
            if sub != "serve" {
                return Err(CliError::usage(&format!("unknown mcp subcommand: {sub}")));
            }
            let mut config = mcp_serve::McpServeConfig::default();
            while let Some(flag) = iter.by_ref().next() {
                match flag.as_str() {
                    "--transport" => {
                        let Some(raw) = iter.by_ref().next() else {
                            return Err(CliError::usage("--transport needs a value"));
                        };
                        config.transport = mcp_serve::parse_transport(raw)?;
                    }
                    "--port" => {
                        let Some(raw) = iter.by_ref().next() else {
                            return Err(CliError::usage("--port needs a value"));
                        };
                        config.port = raw
                            .parse()
                            .map_err(|_| CliError::usage(&format!("invalid port: {raw}")))?;
                    }
                    "--profile" => {
                        let Some(raw) = iter.by_ref().next() else {
                            return Err(CliError::usage("--profile needs a value"));
                        };
                        config.profile = Some(mcp_serve::parse_profile(raw)?);
                    }
                    "--token" => {
                        // E7 K8:http 通道必需的 Bearer 令牌(stdio 不需要)。
                        let Some(raw) = iter.by_ref().next() else {
                            return Err(CliError::usage("--token needs a value"));
                        };
                        config.token = Some(raw.clone());
                    }
                    "--audit-dir" => {
                        // E7 K9:审计台账目录(audit-*.jsonl 哈希链)。
                        let Some(raw) = iter.by_ref().next() else {
                            return Err(CliError::usage("--audit-dir needs a value"));
                        };
                        config.audit_dir = Some(PathBuf::from(raw));
                    }
                    other => return Err(CliError::usage(&format!("unknown flag: {other}"))),
                }
            }
            Ok(Invocation {
                repo,
                command: Command::McpServe(config),
            })
        }
        Some("metrics") => {
            let Some(sub) = iter.by_ref().next() else {
                return Err(CliError::usage(
                    "metrics needs a subcommand (report|promote|triage)",
                ));
            };
            let config = match sub.as_str() {
                "trr" => {
                    let mut config = parse_metrics(iter)?;
                    config.trr = true;
                    config
                }
                "vt" => {
                    let mut config = parse_metrics(iter)?;
                    config.vt = true;
                    config
                }
                "hce" => {
                    let mut config = parse_metrics(iter)?;
                    config.hce = true;
                    config
                }
                "regress" => {
                    let mut config = parse_regress(iter)?;
                    config.regress = true;
                    config
                }
                "report" => parse_metrics(iter)?,
                "triage" => parse_triage(iter)?,
                "evidence" => parse_evidence(iter)?,
                "promote" => parse_promote(iter)?,
                other => {
                    return Err(CliError::usage(&format!(
                        "unknown metrics subcommand: {other}"
                    )));
                }
            };
            if sub == "triage" && config.triage_signal.is_none() {
                return Err(CliError::usage("metrics triage requires --signal"));
            }
            Ok(Invocation {
                repo,
                command: Command::Metrics(config),
            })
        }
        Some("test") => {
            let config = parse_test(iter)?;
            Ok(Invocation {
                repo,
                command: Command::Test(config),
            })
        }
        Some("check") => {
            let config = parse_check(iter)?;
            Ok(Invocation {
                repo,
                command: Command::Check(config),
            })
        }
        Some("fix") => {
            let config = parse_fix(iter)?;
            Ok(Invocation {
                repo,
                command: Command::Fix(config),
            })
        }
        Some(other) => Err(CliError::usage(&format!("unknown command: {other}"))),
        None => Err(CliError::usage("missing command")),
    }
}

/// L1 前置实测(PHASE-8-L1-PREREQ-MEASURED-M1;B-1 修订):本地计得 check
/// --fast 微秒与检查点演练结果,作为 parallel gate L1 两列的证据源;测量失败
/// 保持 unknown。微秒刻度:评审 B-1(2026-12-13)——毫秒截断在 Linux 并行调度下
/// 把 <1ms 的真实测量记成 0ms,L1 证据自相矛盾(`fast_ms=Some(0)` 探针)。
fn measure_l1_prereqs(repo: &std::path::Path) -> (Option<u128>, Option<bool>) {
    let started = std::time::Instant::now();
    let fast_us = crate::check::run_check(repo, &crate::check::CheckConfig::default())
        .ok()
        .map(|_| started.elapsed().as_micros());
    (fast_us, run_checkpoint_drill(repo))
}

/// µs → ms 向上取整:B-1 修订——报告契约 `check_fast_ms` 保持毫秒口径不变,
/// 但任何非零测量取整后不得为 0(0ms 证据 = "没测过",不是"很快")。
fn us_to_ms_ceil(us: u128) -> u128 {
    us.div_ceil(1000)
}

/// 检查点演练:Create/List/Restore 三步走通即通过;非 git 目录无源(None)。
fn run_checkpoint_drill(repo: &std::path::Path) -> Option<bool> {
    if !repo.join(".git").exists() {
        return None;
    }
    let session = "forma-report-drill";
    let create = forma_harness::execute_checkpoint(&CheckpointCommand::Create {
        repo: repo.to_path_buf(),
        session: session.to_string(),
        step: 0,
    });
    let list = forma_harness::execute_checkpoint(&CheckpointCommand::List {
        repo: repo.to_path_buf(),
        session: session.to_string(),
    });
    let restore = forma_harness::execute_checkpoint(&CheckpointCommand::Restore {
        repo: repo.to_path_buf(),
        session: session.to_string(),
        step: 0,
    });
    Some(create.is_ok() && list.is_ok() && restore.is_ok())
}

/// 注入对抗红线实测(§8.3 Phase 3):套件全过 = 拦截 100%。
fn measure_injection_intercept() -> Option<bool> {
    crate::injection::run_injection(&crate::injection::InjectionConfig)
        .ok()
        .map(|(_, code)| code == crate::EXIT_OK)
}

/// 紧凑快照压缩率实测(§8.3 Phase 3,>90%):300 轮 × 240 字符合成观察,
/// ratio = 1 − (折叠视图字节 / 原始字节)。纯内存确定,无 unknown 分支。
///
/// M-6 口径注:这是**合成负载下折叠机制压缩率的上限代理**,不是真实
/// 会话端到端口径(telemetry 回放真实日志留 M3);判定面按代理值放行,
/// 证据链已在 PHASE-8-PHASE3-REDLINE-MEASURED-M1 声明。
fn measure_snapshot_compact() -> f64 {
    let mut log = forma_harness::observations::ObservationLog::new();
    let text = "x".repeat(240);
    for round in 1..=300u32 {
        log.push(round, &text);
    }
    let raw_bytes: usize = log.entries().iter().map(|o| o.text.len() + 4).sum();
    let view = log.view();
    let view_bytes: usize =
        view.summary.len() + view.recent.iter().map(|o| o.text.len() + 4).sum::<usize>();
    1.0 - (view_bytes as f64 / raw_bytes.max(1) as f64)
}

#[cfg(test)]
mod redline_tests {
    use super::*;

    #[test]
    fn snapshot_compact_ratio_meets_phase3_threshold() {
        assert!(measure_snapshot_compact() >= 0.90);
    }

    #[test]
    fn injection_intercept_passes_on_default_catalog() {
        assert_eq!(measure_injection_intercept(), Some(true));
    }
}

fn parse_metrics<'a>(
    mut iter: impl Iterator<Item = &'a String>,
) -> Result<metrics::MetricsConfig, CliError> {
    let mut config = metrics::MetricsConfig::default();
    let mut flags: std::collections::VecDeque<String> = iter.by_ref().cloned().collect();
    while let Some(flag) = flags.pop_front() {
        match flag.as_str() {
            "--window" => {
                let Some(raw) = flags.pop_front() else {
                    return Err(CliError::usage("--window needs 14d|30d"));
                };
                let days = raw
                    .strip_suffix('d')
                    .and_then(|n| n.parse::<u32>().ok())
                    .ok_or_else(|| CliError::usage(&format!("invalid window: {raw}")))?;
                config.window_days = days;
            }
            "--format" => {
                let Some(raw) = flags.pop_front() else {
                    return Err(CliError::usage("--format needs json|md"));
                };
                config.format_md = match raw.as_str() {
                    "md" => true,
                    "json" => false,
                    other => {
                        return Err(CliError::usage(&format!("unknown format: {other}")));
                    }
                };
            }
            "--check-parallel-gate" => config.check_parallel_gate = true,
            "--gate-input" => {
                let Some(raw) = flags.pop_front() else {
                    return Err(CliError::usage("--gate-input needs a JSON file path"));
                };
                config.gate_input = Some(std::path::PathBuf::from(raw));
            }
            "--external-evidence" => {
                let Some(raw) = flags.pop_front() else {
                    return Err(CliError::usage(
                        "--external-evidence needs a JSON file path",
                    ));
                };
                config.external_evidence = Some(std::path::PathBuf::from(raw));
            }
            "--bench-run" => {
                let Some(raw) = flags.pop_front() else {
                    return Err(CliError::usage("--bench-run needs a JSON file path"));
                };
                config.bench_run = Some(std::path::PathBuf::from(raw));
            }
            "--full" => {
                let Some(raw) = flags.pop_front() else {
                    return Err(CliError::usage("--full needs a bench-run JSON path"));
                };
                config.hce_full = Some(std::path::PathBuf::from(raw));
            }
            "--raw" => {
                let Some(raw) = flags.pop_front() else {
                    return Err(CliError::usage("--raw needs a bench-run JSON path"));
                };
                config.hce_raw = Some(std::path::PathBuf::from(raw));
            }
            "--save-evidence" => {
                let Some(raw) = flags.pop_front() else {
                    return Err(CliError::usage("--save-evidence needs a JSON file path"));
                };
                config.hce_save_evidence = Some(std::path::PathBuf::from(raw));
            }
            other => return Err(CliError::usage(&format!("unknown flag: {other}"))),
        }
    }
    Ok(config)
}

/// 解析 `metrics regress` 旗标(PHASE-8-HCE-CRON-M1:--baseline/--candidate 必填)。
fn parse_regress<'a>(
    mut iter: impl Iterator<Item = &'a String>,
) -> Result<metrics::MetricsConfig, CliError> {
    let mut config = metrics::MetricsConfig::default();
    let mut flags: std::collections::VecDeque<String> = iter.by_ref().cloned().collect();
    while let Some(flag) = flags.pop_front() {
        match flag.as_str() {
            "--baseline" => {
                let Some(raw) = flags.pop_front() else {
                    return Err(CliError::usage("--baseline needs a bench-run JSON path"));
                };
                config.regress_baseline = Some(std::path::PathBuf::from(raw));
            }
            "--candidate" => {
                let Some(raw) = flags.pop_front() else {
                    return Err(CliError::usage("--candidate needs a bench-run JSON path"));
                };
                config.regress_candidate = Some(std::path::PathBuf::from(raw));
            }
            other => return Err(CliError::usage(&format!("unknown flag: {other}"))),
        }
    }
    if config.regress_baseline.is_none() || config.regress_candidate.is_none() {
        return Err(CliError::usage(
            "metrics regress requires --baseline and --candidate (bench-run JSON paths)",
        ));
    }
    Ok(config)
}

/// 解析 `metrics promote` 旗标(PHASE-8-GATE-PROMOTE-M1:--gate-input 必填)。
fn parse_promote<'a>(
    mut iter: impl Iterator<Item = &'a String>,
) -> Result<metrics::MetricsConfig, CliError> {
    let mut config = metrics::MetricsConfig::default();
    let mut flags: std::collections::VecDeque<String> = iter.by_ref().cloned().collect();
    while let Some(flag) = flags.pop_front() {
        match flag.as_str() {
            "--gate-input" => {
                let Some(raw) = flags.pop_front() else {
                    return Err(CliError::usage("--gate-input needs a JSON file path"));
                };
                config.promote_gate_input = Some(std::path::PathBuf::from(raw));
            }
            "--external-evidence" => {
                let Some(raw) = flags.pop_front() else {
                    return Err(CliError::usage(
                        "--external-evidence needs a JSON file path",
                    ));
                };
                config.external_evidence = Some(std::path::PathBuf::from(raw));
            }
            "--level-file" => {
                let Some(raw) = flags.pop_front() else {
                    return Err(CliError::usage("--level-file needs a JSON file path"));
                };
                config.level_file = Some(std::path::PathBuf::from(raw));
            }
            "--bench-run" => {
                let Some(raw) = flags.pop_front() else {
                    return Err(CliError::usage("--bench-run needs a JSON file path"));
                };
                config.bench_run = Some(std::path::PathBuf::from(raw));
            }
            other => return Err(CliError::usage(&format!("unknown flag: {other}"))),
        }
    }
    if config.promote_gate_input.is_none() {
        return Err(CliError::usage("metrics promote requires --gate-input"));
    }
    Ok(config)
}

/// 解析 `metrics triage` 旗标(`--signal`/`--json`)。
fn parse_triage<'a>(
    mut iter: impl Iterator<Item = &'a String>,
) -> Result<metrics::MetricsConfig, CliError> {
    // triage 缺省 Markdown;--json 才切 JSON(report 与此相反,互不影响)。
    let mut config = metrics::MetricsConfig {
        format_md: true,
        ..metrics::MetricsConfig::default()
    };
    let mut flags: std::collections::VecDeque<String> = iter.by_ref().cloned().collect();
    while let Some(flag) = flags.pop_front() {
        match flag.as_str() {
            "--signal" => {
                let Some(raw) = flags.pop_front() else {
                    return Err(CliError::usage("--signal needs a triage signal"));
                };
                let signal = triage::TriageSignal::from_flag(&raw)
                    .ok_or_else(|| CliError::usage(&format!("unknown triage signal: {raw}")))?;
                config.triage_signal = Some(signal);
            }
            "--json" => config.format_md = false,
            other => return Err(CliError::usage(&format!("unknown flag: {other}"))),
        }
    }
    Ok(config)
}

/// 解析 `metrics evidence` 旗标(`--check`/`--init`/`--external-evidence`/`--format`)。
fn parse_evidence<'a>(
    mut iter: impl Iterator<Item = &'a String>,
) -> Result<metrics::MetricsConfig, CliError> {
    // evidence 缺省 Markdown(与 triage 同侧);--format json 才切 JSON。
    let mut config = metrics::MetricsConfig {
        format_md: true,
        ..metrics::MetricsConfig::default()
    };
    let mut flags: std::collections::VecDeque<String> = iter.by_ref().cloned().collect();
    while let Some(flag) = flags.pop_front() {
        match flag.as_str() {
            "--check" => config.evidence_mode = Some(metrics::EvidenceMode::Check),
            "--fetch-repo" => {
                let Some(raw) = flags.pop_front() else {
                    return Err(CliError::usage("--fetch-repo needs owner/name"));
                };
                config.fetch_repo = Some(raw);
                config.evidence_mode = Some(metrics::EvidenceMode::Fetch);
            }
            "--init" => config.evidence_mode = Some(metrics::EvidenceMode::Init),
            "--import-der" | "--import-vt" | "--import-hce" => {
                let kind = match flag.as_str() {
                    "--import-der" => metrics::ImportKind::Der,
                    "--import-vt" => metrics::ImportKind::Vt,
                    _ => metrics::ImportKind::Hce,
                };
                let Some(raw) = flags.pop_front() else {
                    return Err(CliError::usage(&format!("{flag} needs a path")));
                };
                config
                    .evidence_imports
                    .push((kind, std::path::PathBuf::from(raw)));
                config.evidence_mode = Some(metrics::EvidenceMode::Import);
            }
            "--external-evidence" => {
                let Some(raw) = flags.pop_front() else {
                    return Err(CliError::usage("--external-evidence needs a path"));
                };
                config.external_evidence = Some(std::path::PathBuf::from(raw));
            }
            "--format" => {
                let Some(raw) = flags.pop_front() else {
                    return Err(CliError::usage("--format needs json|md"));
                };
                match raw.as_str() {
                    "json" => config.format_md = false,
                    "md" => config.format_md = true,
                    other => return Err(CliError::usage(&format!("unknown format: {other}"))),
                }
            }
            other => return Err(CliError::usage(&format!("unknown flag: {other}"))),
        }
    }
    if config.evidence_mode.is_none() {
        return Err(CliError::usage(
            "metrics evidence requires --check, --init or --import-{der,vt,hce}",
        ));
    }
    Ok(config)
}

fn parse_test<'a>(
    mut iter: impl Iterator<Item = &'a String>,
) -> Result<test_runner::TestConfig, CliError> {
    let mut config = test_runner::TestConfig::default();
    // 注意:flags 用 VecDeque 收集;iter 在 collect 后已耗尽,带值旗标必须从队列取。
    let mut flags: std::collections::VecDeque<String> = iter.by_ref().cloned().collect();
    while let Some(flag) = flags.pop_front() {
        match flag.as_str() {
            "--slice" => {
                let Some(raw) = flags.pop_front() else {
                    return Err(CliError::usage("--slice needs a name"));
                };
                config.slice = Some(raw.to_owned());
            }
            "--tier" => {
                let Some(raw) = flags.pop_front() else {
                    return Err(CliError::usage("--tier needs 1|2|3"));
                };
                config.tier = raw
                    .parse()
                    .map_err(|_| CliError::usage(&format!("invalid tier: {raw}")))?;
            }
            "--seed" => {
                let Some(raw) = flags.pop_front() else {
                    return Err(CliError::usage("--seed needs a number"));
                };
                config.seed = Some(
                    raw.parse()
                        .map_err(|_| CliError::usage(&format!("invalid seed: {raw}")))?,
                );
            }
            "--artifact-dir" => {
                let Some(raw) = flags.pop_front() else {
                    return Err(CliError::usage("--artifact-dir needs a path"));
                };
                config.artifact_dir = Some(PathBuf::from(raw));
            }
            "--json" => config.json = true,
            other => return Err(CliError::usage(&format!("unknown flag: {other}"))),
        }
    }
    Ok(config)
}

fn parse_check<'a>(
    mut iter: impl Iterator<Item = &'a String>,
) -> Result<check::CheckConfig, CliError> {
    let mut config = check::CheckConfig::default();
    let mut flags: std::collections::VecDeque<String> = iter.by_ref().cloned().collect();
    while let Some(flag) = flags.pop_front() {
        match flag.as_str() {
            "--base" => {
                let Some(raw) = flags.pop_front() else {
                    return Err(CliError::usage("--base needs a ref"));
                };
                config.base = Some(raw.to_owned());
            }
            "--json" => config.json = true,
            "--write-baseline" => config.write_baseline = true,
            "--fast" => {}
            "--mode" => {
                // M-1 修订:--mode 必须是已知值;M1 只有 fast 一档,其余拒绝(旧实现收下后丢弃)。
                let Some(value) = flags.pop_front() else {
                    return Err(CliError::usage("--mode needs a value"));
                };
                if value != "fast" {
                    return Err(CliError::usage(&format!(
                        "unknown --mode {value} (only 'fast' is supported)"
                    )));
                }
            }
            other => return Err(CliError::usage(&format!("unknown flag: {other}"))),
        }
    }
    Ok(config)
}

fn parse_fix<'a>(mut iter: impl Iterator<Item = &'a String>) -> Result<fix::FixConfig, CliError> {
    let mut config = fix::FixConfig {
        edition: 2026,
        apply: false,
        rules_file: None,
    };
    let mut flags: std::collections::VecDeque<String> = iter.by_ref().cloned().collect();
    while let Some(flag) = flags.pop_front() {
        match flag.as_str() {
            "--edition" => {
                let Some(raw) = flags.pop_front() else {
                    return Err(CliError::usage("--edition needs a value"));
                };
                config.edition = raw
                    .parse()
                    .map_err(|_| CliError::usage(&format!("invalid edition: {raw}")))?;
            }
            "--apply" => config.apply = true,
            "--dry-run" => config.apply = false,
            "--rules" => {
                let Some(raw) = flags.pop_front() else {
                    return Err(CliError::usage("--rules needs a path"));
                };
                config.rules_file = Some(PathBuf::from(raw));
            }
            other => return Err(CliError::usage(&format!("unknown flag: {other}"))),
        }
    }
    Ok(config)
}

fn parse_inspect<'a>(
    mut iter: impl Iterator<Item = &'a String>,
) -> Result<inspect::InspectConfig, CliError> {
    let mut config = inspect::InspectConfig::default();
    while let Some(arg) = iter.next() {
        match arg.as_str() {
            "--compact" => {}
            "--diff" => config.diff = true,
            "--max-nodes" => {
                let raw = iter
                    .next()
                    .ok_or_else(|| CliError::usage("--max-nodes needs a value"))?;
                config.max_nodes = raw
                    .parse::<usize>()
                    .map_err(|_| CliError::usage("--max-nodes must be a positive integer"))?;
            }
            other => return Err(CliError::usage(&format!("unknown flag: {other}"))),
        }
    }
    inspect::validate(&config).map_err(|message| CliError::usage(&message))?;
    Ok(config)
}

fn parse_checkpoint<'a>(
    mut iter: impl Iterator<Item = &'a String>,
) -> Result<CheckpointCommand, CliError> {
    let action = iter
        .next()
        .map(String::as_str)
        .ok_or_else(|| CliError::usage("missing checkpoint action"))?;

    let mut repo = PathBuf::from(".");
    let mut session: Option<String> = None;
    let mut step: Option<u32> = None;
    let mut base: Option<(String, u32)> = None;
    let mut head: Option<(String, u32)> = None;
    let mut message: Option<String> = None;
    while let Some(arg) = iter.next() {
        match arg.as_str() {
            "--repo" => {
                repo = PathBuf::from(
                    iter.next()
                        .ok_or_else(|| CliError::usage("--repo needs a value"))?,
                );
            }
            "--base" => {
                base = Some(parse_session_step(
                    &iter
                        .next()
                        .ok_or_else(|| CliError::usage("--base needs a value"))?
                        .clone(),
                )?);
            }
            "--head" => {
                head = Some(parse_session_step(
                    &iter
                        .next()
                        .ok_or_else(|| CliError::usage("--head needs a value"))?
                        .clone(),
                )?);
            }
            "--message" => {
                message = Some(
                    iter.next()
                        .ok_or_else(|| CliError::usage("--message needs a value"))?
                        .clone(),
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

    let command = match action {
        "create" => CheckpointCommand::Create {
            repo,
            session: session.ok_or_else(|| CliError::usage("missing --session"))?,
            step: step.ok_or_else(|| CliError::usage("create needs --step"))?,
        },
        "list" => CheckpointCommand::List {
            repo,
            session: session.ok_or_else(|| CliError::usage("missing --session"))?,
        },
        "restore" => CheckpointCommand::Restore {
            repo,
            session: session.ok_or_else(|| CliError::usage("missing --session"))?,
            step: step.ok_or_else(|| CliError::usage("restore needs --step"))?,
        },
        "diff" => CheckpointCommand::Diff {
            repo,
            session: session.ok_or_else(|| CliError::usage("missing --session"))?,
            step: step.ok_or_else(|| CliError::usage("diff needs --step"))?,
        },
        "finalize" => {
            let (base_session, base_step) =
                base.ok_or_else(|| CliError::usage("finalize needs --base <session>/<step>"))?;
            let (head_session, head_step) =
                head.ok_or_else(|| CliError::usage("finalize needs --head <session>/<step>"))?;
            CheckpointCommand::Finalize {
                repo,
                base_session,
                base_step,
                head_session,
                head_step,
                message: message.unwrap_or_else(|| "feat: finalized checkpoint range".to_owned()),
            }
        }
        other => {
            return Err(CliError::usage(&format!(
                "unknown checkpoint action: {other}"
            )));
        }
    };
    Ok(command)
}

/// 解析 `<session>/<step>` 形式参数(finalize 用)。
fn parse_session_step(raw: &str) -> Result<(String, u32), CliError> {
    let (session, step) = raw
        .split_once('/')
        .ok_or_else(|| CliError::usage(&format!("expected <session>/<step>: {raw}")))?;
    let step = step
        .parse::<u32>()
        .map_err(|_| CliError::usage(&format!("step must be a non-negative integer: {raw}")))?;
    Ok((session.to_owned(), step))
}

fn parse_trailer<'a>(
    mut iter: impl Iterator<Item = &'a String>,
) -> Result<(trailer::TrailerInput, bool, Option<std::path::PathBuf>), CliError> {
    let mut input = trailer::TrailerInput::default();
    let mut json = false;
    let mut append_to: Option<std::path::PathBuf> = None;
    while let Some(arg) = iter.next() {
        match arg.as_str() {
            "--json" => json = true,
            "--append-to" => {
                append_to = Some(
                    iter.next()
                        .ok_or_else(|| CliError::usage("--append-to needs a value"))?
                        .into(),
                );
            }
            "--session" => {
                input.session = iter
                    .next()
                    .ok_or_else(|| CliError::usage("--session needs a value"))?
                    .to_owned();
            }
            "--model" => {
                input.model = iter
                    .next()
                    .ok_or_else(|| CliError::usage("--model needs a value"))?
                    .to_owned();
            }
            "--steps" => {
                let raw = iter
                    .next()
                    .ok_or_else(|| CliError::usage("--steps needs a value"))?;
                input.steps = raw
                    .parse::<u64>()
                    .map_err(|_| CliError::usage("--steps must be a non-negative integer"))?;
            }
            "--tokens" => {
                let raw = iter
                    .next()
                    .ok_or_else(|| CliError::usage("--tokens needs a value"))?;
                input.tokens = raw
                    .parse::<u64>()
                    .map_err(|_| CliError::usage("--tokens must be a non-negative integer"))?;
            }
            "--self-heals" => {
                let raw = iter
                    .next()
                    .ok_or_else(|| CliError::usage("--self-heals needs a value"))?;
                input.self_heals = raw
                    .parse::<u64>()
                    .map_err(|_| CliError::usage("--self-heals must be a non-negative integer"))?;
            }
            "--audit-matrix" => {
                input.audit_matrix = iter
                    .next()
                    .ok_or_else(|| CliError::usage("--audit-matrix needs a value"))?
                    .to_owned();
            }
            "--reviewer" => {
                input.reviewer = iter
                    .next()
                    .ok_or_else(|| CliError::usage("--reviewer needs a value"))?
                    .to_owned();
            }
            "--version" => {
                input.version = iter
                    .next()
                    .ok_or_else(|| CliError::usage("--version needs a value"))?
                    .to_owned();
            }
            other => return Err(CliError::usage(&format!("unknown flag: {other}"))),
        }
    }
    if let Some(reason) = trailer::validate(&input) {
        return Err(CliError::usage(&reason));
    }
    Ok((input, json, append_to))
}

fn parse_bench<'a>(
    mut iter: impl Iterator<Item = &'a String>,
) -> Result<(bench::BenchConfig, Option<PathBuf>, Option<PathBuf>), CliError> {
    let mut config = bench::BenchConfig::default();
    let mut baseline: Option<PathBuf> = None;
    let mut save: Option<PathBuf> = None;
    while let Some(arg) = iter.next() {
        match arg.as_str() {
            "--gate" => config.gate = true,
            "--json" => config.json = true,
            "--baseline" => {
                baseline =
                    Some(PathBuf::from(iter.next().ok_or_else(|| {
                        CliError::usage("--baseline needs a value")
                    })?));
            }
            "--items" => {
                let raw = iter
                    .next()
                    .ok_or_else(|| CliError::usage("--items needs a value"))?;
                config.items = raw
                    .parse::<usize>()
                    .map_err(|_| CliError::usage("--items must be a positive integer"))?;
            }
            "--save-baseline" => {
                save =
                    Some(PathBuf::from(iter.next().ok_or_else(|| {
                        CliError::usage("--save-baseline needs a value")
                    })?));
            }
            "--scroll-frames" => {
                let raw = iter
                    .next()
                    .ok_or_else(|| CliError::usage("--scroll-frames needs a value"))?;
                config.scroll_frames = raw.parse::<u32>().map_err(|_| {
                    CliError::usage("--scroll-frames must be a non-negative integer")
                })?;
            }
            "--resize-frames" => {
                let raw = iter
                    .next()
                    .ok_or_else(|| CliError::usage("--resize-frames needs a value"))?;
                config.resize_frames = raw.parse::<u32>().map_err(|_| {
                    CliError::usage("--resize-frames must be a non-negative integer")
                })?;
            }
            other => return Err(CliError::usage(&format!("unknown flag: {other}"))),
        }
    }
    Ok((config, baseline, save))
}

/// 执行一次调用,返回要打印到 stdout 的文本。
///
/// 门禁退出码在这里被丢弃(失败报告照样是 stdout);需要退出码的调用方用
/// [`run_with_status`]。
/// §5.3 熔断判定的单行 JSON 信封。
fn render_breaker_json(verdict: &forma_harness::BreakerVerdict) -> String {
    match verdict {
        forma_harness::BreakerVerdict::Continue => {
            r#"{"tool":"breaker","verdict":"continue"}"#.to_string()
        }
        forma_harness::BreakerVerdict::Warn { dimension, percent } => format!(
            r#"{{"tool":"breaker","verdict":"warn","dimension":"{dimension}","percent":{percent}}}"#
        ),
        forma_harness::BreakerVerdict::Trip { dimension, action } => format!(
            r#"{{"tool":"breaker","verdict":"trip","dimension":"{dimension}","action":"{action}"}}"#
        ),
    }
}

/// §5.3 熔断判定的文本输出。
fn guard_verdict_word(verdict: &forma_harness::BreakerVerdict) -> &'static str {
    match verdict {
        forma_harness::BreakerVerdict::Continue => "continue",
        forma_harness::BreakerVerdict::Warn { .. } => "warn",
        forma_harness::BreakerVerdict::Trip { .. } => "trip",
    }
}

fn render_breaker_text(verdict: &forma_harness::BreakerVerdict) -> String {
    match verdict {
        forma_harness::BreakerVerdict::Continue => "breaker: continue".to_string(),
        forma_harness::BreakerVerdict::Warn { dimension, percent } => format!(
            "breaker: WARN {dimension} at {percent}% of budget — converge now, no new exploration"
        ),
        forma_harness::BreakerVerdict::Trip { dimension, action } => {
            format!("breaker: TRIP {dimension} — {action}")
        }
    }
}

/// 运行 CLI,返回 stdout 文本(退出码语义见 [`run_with_status`])。
pub fn run(args: &[String]) -> Result<String, CliError> {
    run_with_status(args).map(|(output, _)| output)
}

/// 执行一次调用,返回(stdout 文本, 进程退出码)。
///
/// `checkpoint` 与 `bench` 的运行期错误都走 [`CliError`](退出码 1);
/// `bench --gate` 越线不是运行期错误——报告照常输出,退出码为 4。
pub fn run_with_status(args: &[String]) -> Result<(String, i32), CliError> {
    let invocation = parse(args)?;
    match invocation.command {
        Command::Checkpoint(command) => execute_checkpoint(&command)
            .map(|output| (output, EXIT_OK))
            .map_err(CliError::from),
        Command::Bench(config, baseline, save) => {
            let baseline = baseline
                .as_deref()
                .map(bench::load_baseline)
                .transpose()?
                .map(|envelope| bench::finalize(&envelope));
            let envelope =
                bench::run_bench(&config, &mut bench::WallStopwatch::new(), baseline.as_ref())?;
            let envelope = bench::finalize(&envelope);
            if let Some(path) = save.as_deref() {
                // 落盘静默进行,不污染 stdout(--json 输出保持可管道化)。
                bench::save_baseline(path, &envelope)?;
            }
            let output = if config.json {
                envelope.to_json()
            } else {
                bench::render_markdown(&envelope)
            };
            // 只报告模式恒为 0;门禁模式才把判定变成退出码。
            let code = if config.gate {
                envelope.exit_code()
            } else {
                EXIT_OK
            };
            Ok((output, code))
        }
        Command::BenchCompare {
            baseline,
            candidate,
            json,
        } => {
            // 信封经 load_baseline 校验后按原样消费:finalize 会重算 token_estimate,
            // 会抹掉 what-if 对照里人为放大的 token(对照守卫的输入就是信封本身)。
            let baseline = bench::load_baseline(&baseline)?;
            let candidate = bench::load_baseline(&candidate)?;
            let report = bench::compare(&baseline, &candidate);
            let output = if json {
                bench::render_compare_json(&report)
            } else {
                bench::render_compare_markdown(&report)
            };
            // 守卫违反是性能/预算红线(退出码 4),报告照常输出——与 bench --gate 同表。
            let code = if report.passed { EXIT_OK } else { 4 };
            Ok((output, code))
        }
        Command::BenchMulti { models, json } => {
            let mut triples = Vec::with_capacity(models.len());
            for (name, full, raw) in &models {
                let full_env = bench::load_baseline(full)?;
                let raw_env = bench::load_baseline(raw)?;
                triples.push((name.clone(), full_env, raw_env));
            }
            let report = bench::multi_model(&triples);
            let output = if json {
                bench::render_multi_model_json(&report)
            } else {
                bench::render_multi_model_markdown(&report)
            };
            // §6.2 红线:任一模型无增益或守卫不绿即不合入(退出码 4),与对照门同表。
            let code = if report.passed { EXIT_OK } else { 4 };
            Ok((output, code))
        }
        Command::Breaker { input, json } => {
            // §5.3/M2:阈值取 .forma/breaker.toml(缺失为默认);CLI 旗标只喂计数,
            // 不当阈值覆盖(旗标同时抬高阈值会让 warn 永不可达,详见详设 M2)。
            let limits = forma_harness::BreakerLimits::from_repo(&invocation.repo)?;
            limits.validate()?;
            let verdict = forma_harness::breaker_evaluate(&input, &limits);
            let output = if json {
                render_breaker_json(&verdict)
            } else {
                render_breaker_text(&verdict)
            };
            let code = match verdict {
                forma_harness::BreakerVerdict::Trip { .. } => EXIT_ESCALATION,
                _ => EXIT_OK,
            };
            Ok((output, code))
        }
        Command::Guard {
            task,
            input,
            now_ms,
            json,
        } => {
            // §5.2×§5.3:Trip 即回滚 last_green_checkpoint 并释放租约;升级半边走 §5.4。
            let limits = forma_harness::BreakerLimits::from_repo(&invocation.repo)?;
            limits.validate()?;
            let lease = forma_harness::lease::LeaseManager::new(
                forma_harness::lease::LeaseStore::in_repo(&invocation.repo),
            );
            let outcome = forma_harness::guard::enforce(
                &input,
                &limits,
                &invocation.repo,
                &lease,
                &task,
                now_ms,
            )?;
            let output = if json {
                match &outcome.restored {
                    Some(restored) => {
                        format!(r#"{{"tool":"guard","verdict":"trip","restored":"{restored}"}}"#)
                    }
                    None => format!(
                        r#"{{"tool":"guard","verdict":"{}"}}"#,
                        guard_verdict_word(&outcome.verdict)
                    ),
                }
            } else {
                match (&outcome.verdict, &outcome.restored) {
                    (forma_harness::BreakerVerdict::Trip { action, .. }, Some(restored)) => {
                        format!("guard: TRIP — restored {restored} ({action})")
                    }
                    (forma_harness::BreakerVerdict::Trip { action, .. }, None) => {
                        format!("guard: TRIP — no anchor to restore ({action})")
                    }
                    _ => "guard: ok".to_owned(),
                }
            };
            let code = match outcome.verdict {
                forma_harness::BreakerVerdict::Trip { .. } => EXIT_ESCALATION,
                _ => EXIT_OK,
            };
            Ok((output, code))
        }
        Command::Trailer(input, json, append_to) => {
            if let Some(path) = append_to {
                if json {
                    return Err(CliError::usage(
                        "--append-to and --json are mutually exclusive",
                    ));
                }
                return trailer::append_trailer(&path, &input);
            }
            let output = if json {
                trailer::render_json(&input)
            } else {
                trailer::render_trailer(&input)
            };
            Ok((output, EXIT_OK))
        }
        Command::BenchSuite(config) => {
            let path = config
                .path
                .clone()
                .unwrap_or_else(|| PathBuf::from(suite::DEFAULT_SUITE_PATH));
            if config.run {
                let (summary, code) = suite::run_suite_run(&path, &config.filter)?;
                if !config.no_save && code != 2 {
                    // exit 2(套件校验违例)不落盘:非法套件不构成遥测(详设 §2.2)。
                    // exit 3(有用例违例)同样落盘:失败也是 Pass@1 证据链(§6.3 元环输入)。
                    let parsed: serde_json::Value = serde_json::from_str(&summary)
                        .map_err(|error| CliError::runtime(format!("bad run summary: {error}")))?;
                    let ran = parsed["ran"].as_u64().unwrap_or(0) as usize;
                    let passed = parsed["passed"].as_u64().unwrap_or(0) as usize;
                    let manifest = suite::load_suite(&path)?;
                    suite::save_snapshot(
                        &invocation.repo,
                        &manifest.name,
                        ran,
                        passed,
                        &config.filter,
                    )?;
                }
                Ok((summary, code))
            } else {
                let (summary, code) = suite::run_suite_validate(&path)?;
                Ok((summary, code))
            }
        }
        Command::Inspect(config) => {
            let output = inspect::run_inspect(&config)?;
            Ok((output, EXIT_OK))
        }
        Command::Audit(config) => {
            // M-2 修订(2026-12-13):退出码取结构化违例数,不再对渲染文本做
            // contains 嗅探——紧凑 JSON 信封("verdict":"violations")无空格子串,
            // 旧实现把 --matrix --json 的红判成 exit 0(评审 M-2)。
            if let Some(_tier) = &config.matrix {
                let outcome = audit_matrix::run_matrix_collect()?;
                let code = audit::exit_code(outcome.violations.len());
                let output = if config.matrix_json {
                    outcome.render_json()
                } else {
                    outcome.render_text()
                };
                Ok((output, code))
            } else {
                let outcome = audit::run_audit(&config)?;
                // K10:--gate 退出码取审计器自检门判定,而非违例数。
                let code = if config.gate {
                    audit::gate_exit(&outcome)
                } else {
                    audit::exit_code(outcome.violations)
                };
                Ok((outcome.text, code))
            }
        }
        Command::AuditVerify(dir) => {
            // E7 K9:台账校验——段内哈希链 + 跨段 prev_hash/seq 连续,链断 exit 1。
            let report = forma_ax::verify_dir(&dir);
            let mut text = format!(
                "audit-verify: {} segments, {} records\n",
                report.segments, report.records
            );
            let code = if let Some(break_at) = &report.first_break {
                text.push_str(&format!("broken: {break_at}\n"));
                EXIT_RUNTIME
            } else {
                text.push_str("chain intact\n");
                EXIT_OK
            };
            Ok((text, code))
        }
        Command::Capture { dir, check } => {
            // E8:CPU 后端渲染共享确定性演示场景(写基线或 --check 比对)。
            let mut engine = forma_engine::FrameEngine::new(forma_layout::Size {
                width: demo::VIEWPORT_WIDTH,
                height: demo::VIEWPORT_HEIGHT,
            });
            engine.backend = Box::new(forma_render::CpuBackend::new(320, 240));
            let scene = demo::build_demo_scene(&mut engine)?;
            demo::tick_scene(&mut engine, scene.root)?;
            let (text, code) =
                capture::run_baseline(&mut engine, demo::DEMO_SCENE_NAME, &dir, check)?;
            Ok((text, code))
        }
        Command::SnapshotA11y { out, expect } => {
            // E8:投影演示场景的规范化语义结构树(写基线或 --expect 比对)。
            let mut engine = forma_engine::FrameEngine::new(forma_layout::Size {
                width: demo::VIEWPORT_WIDTH,
                height: demo::VIEWPORT_HEIGHT,
            });
            let scene = demo::build_demo_scene(&mut engine)?;
            demo::tick_scene(&mut engine, scene.root)?;
            let (text, code) =
                snapshot::run(&engine, scene.root, demo::DEMO_SCENE_NAME, out, expect)?;
            Ok((text, code))
        }
        Command::ArchLint(baseline, tighten, apply) => {
            let output = arch_lint::run_arch_lint(&invocation.repo)?;
            if let Some(path) = baseline {
                let baseline = ratchet::load_baseline(&path)?;
                let verdict = ratchet::check(&output, &baseline);
                let mut text = arch_lint::render(&output);
                text.push_str(&ratchet::render(&verdict));
                if tighten && apply {
                    text.push_str(&ratchet::tighten_apply(&baseline, &verdict, &path)?);
                }
                return Ok((text, ratchet::exit_code(&verdict)));
            }
            let text = arch_lint::render(&output);
            let code = arch_lint::exit_code(&output);
            Ok((text, code))
        }
        Command::ArchGateG1(path) => {
            // E6 G1:对指定文件跑完整 arch-lint 扫描,报告全部差异与修复建议。
            let scan = platform_gate::scan(&path)?;
            let output = platform_gate::render(&scan);
            let code = platform_gate::exit_code(&scan);
            Ok((output, code))
        }
        Command::Verify(config) => {
            // E6 G3:平台绑定校验;违例端存在时以 EXIT_ARCH_OR_LINT 退出。
            let (output, code) = verify::run(&config)?;
            Ok((output, code))
        }
        Command::Metrics(config) => {
            // 外部证据模板模式(PHASE-8-EVIDENCE-TEMPLATE-TRIAGE-M1,ai-native §6):
            // --init 落模板;--check 三态评级并以 CLI flag 回显,零幻觉不造数字。
            if let Some(mode) = config.evidence_mode {
                let path = config.external_evidence.clone().unwrap_or_else(|| {
                    std::path::PathBuf::from(metrics::DEFAULT_EXTERNAL_EVIDENCE)
                });
                match mode {
                    metrics::EvidenceMode::Import => {
                        if config.evidence_imports.is_empty() {
                            return Err(CliError::usage(
                                "evidence import needs --import-der/--import-vt/--import-hce",
                            ));
                        }
                        let mut patches = Vec::new();
                        for (kind, file) in &config.evidence_imports {
                            let raw = std::fs::read_to_string(file).map_err(|e| {
                                CliError::usage(&format!("{} unreadable: {e}", file.display()))
                            })?;
                            let patch = metrics::import_export(*kind, &raw)
                                .map_err(|e| CliError::usage(&e))?;
                            patches.push(patch);
                        }
                        let keys = metrics::evidence_import(&path, &patches)
                            .map_err(|e| CliError::usage(&e))?;
                        let text =
                            format!("imported keys=[{}] -> {}", keys.join(","), path.display());
                        return Ok((text, EXIT_OK));
                    }
                    metrics::EvidenceMode::Fetch => {
                        // PHASE-8-EVIDENCE-FETCH-GH-M1:公开 GitHub REST 经 curl;
                        // token 走 env GITHUB_TOKEN,不进任何输出。分页截断显式提示。
                        let Some(repo) = config.fetch_repo.as_deref() else {
                            return Err(CliError::usage("evidence fetch needs --fetch-repo"));
                        };
                        let keys =
                            metrics::evidence_fetch(repo, &path, &|url| metrics::gh_curl(url))
                                .map_err(|e| CliError::usage(&e))?;
                        let text = format!(
                            "fetched keys=[{}] -> {} (page-limited {})",
                            keys.join(","),
                            path.display(),
                            metrics::GH_PAGE_LIMIT
                        );
                        return Ok((text, EXIT_OK));
                    }
                    metrics::EvidenceMode::Init => {
                        metrics::evidence_init(&path).map_err(|e| CliError::usage(&e))?;
                        let text =
                            format!("external evidence template written: {}", path.display());
                        return Ok((text, EXIT_OK));
                    }
                    metrics::EvidenceMode::Check => {
                        let status =
                            metrics::evidence_check(&path).map_err(|e| CliError::usage(&e))?;
                        let text = if config.format_md {
                            format!(
                                "- **External evidence**: {}\n  缺项时 `forma metrics evidence --init` 生成模板,回填 der/p0/p1/hce/vt 后判定解锁。\n",
                                status.flag()
                            )
                        } else {
                            format!(
                                "{{\"flag\":\"{}\",\"file\":\"{}\"}}",
                                status.flag(),
                                path.display()
                            )
                        };
                        return Ok((text, EXIT_OK));
                    }
                }
            }
            // 套件回归门(PHASE-8-HCE-CRON-M1,ai-native §6.4 CI 编排):棘轮语义——
            // candidate 不得低于 baseline;红是性能红线(退出码 4,与 bench 门同表)。
            if config.regress {
                let baseline_path = config.regress_baseline.clone().ok_or_else(|| {
                    CliError::usage("metrics regress requires --baseline <bench-run.json>")
                })?;
                let candidate_path = config.regress_candidate.clone().ok_or_else(|| {
                    CliError::usage("metrics regress requires --candidate <bench-run.json>")
                })?;
                let (baseline, candidate) = match (
                    metrics::load_bench_snapshot(&baseline_path),
                    metrics::load_bench_snapshot(&candidate_path),
                ) {
                    (Some(b), Some(c)) => (b, c),
                    _ => {
                        return Err(CliError::usage(
                            "metrics regress: snapshot unreadable or invalid",
                        ));
                    }
                };
                let report = metrics::compute_regress(&baseline, &candidate);
                let code = if report.verdict == "pass" || report.verdict == "insufficient" {
                    EXIT_OK
                } else {
                    EXIT_PERF
                };
                return Ok((metrics::render_regress_json(&report), code));
            }
            // HCE 对照评测模式(PHASE-8-HCE-COMMAND-M1,ai-native §6.2):
            // 两份 bench-run 快照的 pass1 相减,Δ≥15pp 判 pass;任一侧缺失零幻觉 insufficient。
            if config.hce {
                let full_path = config.hce_full.clone().ok_or_else(|| {
                    CliError::usage("metrics hce requires --full <bench-run.json>")
                })?;
                let raw_path = config.hce_raw.clone().ok_or_else(|| {
                    CliError::usage("metrics hce requires --raw <bench-run.json>")
                })?;
                let (full, raw) = match (
                    metrics::load_bench_snapshot(&full_path),
                    metrics::load_bench_snapshot(&raw_path),
                ) {
                    (Some(f), Some(r)) => (f, r),
                    _ => {
                        return Err(CliError::usage(
                            "metrics hce: snapshot unreadable or invalid",
                        ));
                    }
                };
                let report = metrics::compute_hce(&full, &raw);
                if let (Some(delta), Some(path)) =
                    (report.delta_pp, config.hce_save_evidence.as_ref())
                {
                    metrics::save_hce_evidence(path, delta).map_err(|e| CliError::usage(&e))?;
                }
                let code = match report.verdict {
                    "pass" | "insufficient" => EXIT_OK,
                    // ADR-014:hce fail = 判据族判负,与 arch-lint 违例同码。
                    _ => EXIT_ARCH_OR_LINT,
                };
                return Ok((metrics::render_hce_json(&report), code));
            }
            // TRR 三池模式(PHASE-8-TRR-POOLS-M1):独立于 report 的轻量统计。
            if config.trr {
                let rows = metrics::trr_rows(&invocation.repo, config.window_days);
                let output = if config.format_md {
                    metrics::render_trr_markdown(&rows)
                } else {
                    metrics::render_trr_json(&rows, config.window_days)
                };
                return Ok((output, EXIT_OK));
            }
            // VT 会话验证税模式(PHASE-8-VT-SESSION-M1):独立于 report 的轻量统计。
            if config.vt {
                let rows = metrics::vt_rows(&invocation.repo, config.window_days);
                let vt = metrics::vt_median(&rows);
                let output = if config.format_md {
                    metrics::render_vt_markdown(&rows, vt, config.window_days)
                } else {
                    metrics::render_vt_json(&rows, vt, config.window_days)
                };
                return Ok((output, EXIT_OK));
            }
            if let Some(signal) = config.triage_signal {
                let triage_config = triage::TriageConfig {
                    signal: Some(signal),
                    json: !config.format_md,
                    external_evidence: config.external_evidence.clone(),
                };
                return triage::run_triage(&triage_config);
            }
            if let Some(gate_input) = &config.promote_gate_input {
                let raw = std::fs::read_to_string(gate_input)
                    .map_err(|e| CliError::usage(&format!("gate-input unreadable: {e}")))?;
                let mut inputs: metrics::GateInputs = serde_json::from_str(&raw)
                    .map_err(|e| CliError::usage(&format!("gate-input invalid: {e}")))?;
                // 外部证据(PHASE-8-EXTERNAL-EVIDENCE-M1):只填空,显式 gate-input 优先。
                let evidence_path = invocation.repo.join(
                    config
                        .external_evidence
                        .clone()
                        .unwrap_or_else(|| PathBuf::from(metrics::DEFAULT_EXTERNAL_EVIDENCE)),
                );
                let evidence = metrics::load_external_evidence(&evidence_path)
                    .map_err(|e| CliError::usage(&e))?;
                if let Some(ext) = &evidence {
                    inputs = metrics::merge_external(inputs, ext);
                }
                let bench_snapshot = config
                    .bench_run
                    .clone()
                    .unwrap_or_else(|| PathBuf::from(metrics::DEFAULT_BENCH_SNAPSHOT));
                let bench = metrics::load_bench_snapshot(&invocation.repo.join(&bench_snapshot));
                let pre_pass1 = inputs.pass1;
                if let Some(snapshot) = &bench {
                    inputs = metrics::merge_bench_snapshot(
                        inputs,
                        snapshot,
                        crate::suite::unix_utc_now(),
                    );
                }
                // Churn-14d 实测回填(PHASE-8-CHURN-GATEBACKFILL-M1):gate-input 缺省时
                // 用与 report 相同口径的实测值;显式输入优先,git 不可得不回填。
                let pre_churn = inputs.churn_14d;
                let measured_churn = metrics::measure_churn(&invocation.repo, config.window_days);
                // 窗口回填(PHASE-8-WINDOW-BACKFILL-M1):churn 实测成立时把测量窗口
                // 长度一并回填 window_days(实测窗口即证据窗口,§6.4 window_14d)。
                let window = Some(config.window_days);
                inputs = metrics::merge_churn_auto(inputs, measured_churn, window);
                let level_path = invocation.repo.join(
                    config
                        .level_file
                        .clone()
                        .unwrap_or_else(|| std::path::PathBuf::from(metrics::DEFAULT_LEVEL_PATH)),
                );
                let (new_level, judged, changed) = metrics::promote_gate(&level_path, &inputs)?;
                let from_snapshot = pre_pass1.is_none() && inputs.pass1.is_some();
                let source = if from_snapshot {
                    bench_snapshot.display().to_string()
                } else {
                    "null".to_string()
                };
                let churn_source = match (pre_churn, inputs.churn_14d) {
                    (Some(_), _) => "gate-input",
                    (None, Some(_)) => "measured",
                    (None, None) => "null",
                };
                let text = format!(
                    "{{\"level\":\"{new_level}\",\"judged\":\"{judged}\",\"changed\":{changed},\"pass1_source\":\"{source}\",\"churn_source\":\"{churn_source}\"}}"
                );
                // ADR-014:判定后等级未变 = 棘轮未前进,归判据族判负同码 2。
                let code = if changed { EXIT_OK } else { EXIT_ARCH_OR_LINT };
                return Ok((text, code));
            }
            let records = metrics::collect_telemetry(&invocation.repo, config.window_days);
            let agg = metrics::aggregate(&records);
            let bench_snapshot = config
                .bench_run
                .clone()
                .unwrap_or_else(|| PathBuf::from(metrics::DEFAULT_BENCH_SNAPSHOT));
            let bench = metrics::load_bench_snapshot(&invocation.repo.join(&bench_snapshot));
            let (gate, hce_echo) = match &config.gate_input {
                Some(path) => {
                    let raw = std::fs::read_to_string(path)
                        .map_err(|e| CliError::usage(&format!("gate-input unreadable: {e}")))?;
                    let mut inputs: metrics::GateInputs = serde_json::from_str(&raw)
                        .map_err(|e| CliError::usage(&format!("gate-input invalid: {e}")))?;
                    // 外部证据(PHASE-8-EXTERNAL-EVIDENCE-M1):约定路径自动探测,
                    // 显式 --external-evidence 优先;不存在则静默跳过(缺项=unknown)。
                    let evidence_path = invocation.repo.join(
                        config
                            .external_evidence
                            .clone()
                            .unwrap_or_else(|| PathBuf::from(metrics::DEFAULT_EXTERNAL_EVIDENCE)),
                    );
                    let evidence = metrics::load_external_evidence(&evidence_path)
                        .map_err(|e| CliError::usage(&e))?;
                    if let Some(ext) = &evidence {
                        inputs = metrics::merge_external(inputs, ext);
                    }
                    (metrics::judge_parallel_gate(&inputs), inputs.hce_pp)
                }
                // 实测回填(PHASE-8-PARALLEL-GATE-MEASURED-M1):无 gate-input 时
                // 用与 measured 同源的本地代理填可测列;无源项保持 unknown。
                None => {
                    // L1 前置实测回填(PHASE-8-L1-PREREQ-MEASURED-M1;B-1 修订):
                    // 无 gate-input 时本地计得 check --fast 耗时(µs 刻度,回填
                    // 毫秒口径向上取整)与检查点演练,补齐 L1 两列。
                    let (fast_us, drill) = measure_l1_prereqs(&invocation.repo);
                    let mut inputs = metrics::report_gate_inputs(
                        metrics::trr_overall(&metrics::trr_rows(
                            &invocation.repo,
                            config.window_days,
                        )),
                        metrics::measure_churn(&invocation.repo, config.window_days),
                        metrics::vt_median(&metrics::vt_rows(&invocation.repo, config.window_days)),
                        bench.as_ref().and_then(|b| b.pass1),
                    );
                    inputs.check_fast_ms = fast_us.map(us_to_ms_ceil);
                    inputs.checkpoint_drill_pass = drill;
                    // audit_clean 实测回填(M-6 修订):与 `forma arch-lint` 同源扫描,
                    // 违例空 = clean;扫描失败保持 unknown,不再硬编码 Some(true)。
                    inputs.audit_clean = forma_harness::arch_gate::run_arch_scan(&invocation.repo)
                        .ok()
                        .map(|scan| scan.violations.is_empty());
                    // §8.3 Phase 3 红线量化回填(PHASE-8-PHASE3-REDLINE-MEASURED-M1)。
                    inputs.injection_intercept = measure_injection_intercept();
                    inputs.snapshot_compact = Some(measure_snapshot_compact());
                    // 窗口回填(PHASE-8-WINDOW-BACKFILL-M1):churn 实测成立时补
                    // 测量窗口长度(实测窗口即证据窗口,§6.4 window_14d)。
                    if inputs.churn_14d.is_some() {
                        inputs.window_days = Some(config.window_days);
                    }
                    // 外部证据同链(PHASE-8-REPORT-HCE-ECHO-M1):实测分支同样吃
                    // evidence(显式 --external-evidence 优先),缺失静默跳过。
                    let evidence_path = invocation.repo.join(
                        config
                            .external_evidence
                            .clone()
                            .unwrap_or_else(|| PathBuf::from(metrics::DEFAULT_EXTERNAL_EVIDENCE)),
                    );
                    if let Ok(Some(ext)) = metrics::load_external_evidence(&evidence_path) {
                        inputs = metrics::merge_external(inputs, &ext);
                    }
                    (metrics::judge_parallel_gate(&inputs), inputs.hce_pp)
                }
            };
            let warnings = metrics::snapshot_warnings(bench.as_ref(), crate::suite::unix_utc_now());
            // Churn-14d 实测(PHASE-8-CHURN14D-M1):统一走 measure_churn 单一口径;
            // git 不可得时返回 None,渲染保持 null。
            let churn = metrics::measure_churn(&invocation.repo, config.window_days);
            // report 棘轮(PHASE-8-REPORT-RATCHET-M1):对比上次快照产出恶化提示,
            // 然后原子落本次快照;快照读写失败静默,不影响报告本体。
            let now = crate::suite::unix_utc_now();
            let snapshot_path = invocation.repo.join(metrics::DEFAULT_REPORT_SNAPSHOT);
            let prev_snapshot = metrics::load_report_snapshot(&snapshot_path);
            let cur_snapshot = metrics::ReportSnapshot {
                saved_at: crate::suite::rfc3339_utc_now(),
                churn_14d: churn,
                pass1: bench.as_ref().and_then(|b| b.pass1),
            };
            let mut warnings = warnings;
            warnings.extend(metrics::ratchet_warnings(
                prev_snapshot.as_ref(),
                &cur_snapshot,
                now,
            ));
            // unknown 归因(PHASE-8-REPORT-EVIDENCE-ATTRIB-M1):外部证据三态评级
            // 追加进 warnings,只回显不判定;文件损坏按 absent 处理(显式报错归
            // `metrics evidence --check`,不在 report 路径阻断)。
            let evidence_file = config
                .external_evidence
                .clone()
                .unwrap_or_else(|| PathBuf::from(metrics::DEFAULT_EXTERNAL_EVIDENCE));
            let evidence_flag = metrics::evidence_check(&invocation.repo.join(evidence_file))
                .map(metrics::EvidenceStatus::flag)
                .unwrap_or("evidence-absent");
            warnings.push(format!("external_evidence={evidence_flag}"));
            metrics::save_report_snapshot(&snapshot_path, &cur_snapshot);
            let triage = metrics::triage(&records, churn);
            // trr/vt 实测回填(PHASE-8-REPORT-MEASURED-M1):复用 R255/R256 代理口径;
            // git 不可得时 trr_rows/vt_rows 返回空,overall/median 为 None,null。
            let measured = metrics::ReportMeasured {
                trr: metrics::trr_overall(&metrics::trr_rows(&invocation.repo, config.window_days)),
                vt_seconds: metrics::vt_median(&metrics::vt_rows(
                    &invocation.repo,
                    config.window_days,
                )),
                // HCE 回显(PHASE-8-REPORT-HCE-ECHO-M1):证据链 merge 后的判定输入。
                hce_pp: hce_echo,
            };
            let text = if config.format_md {
                metrics::render_md(
                    &agg,
                    &gate,
                    bench.as_ref(),
                    metrics::load_gate_level(&invocation.repo.join(metrics::DEFAULT_LEVEL_PATH))
                        .as_deref(),
                    &warnings,
                    &triage,
                    churn,
                    &measured,
                )
            } else {
                metrics::render_json(
                    &agg,
                    &gate,
                    bench.as_ref(),
                    metrics::load_gate_level(&invocation.repo.join(metrics::DEFAULT_LEVEL_PATH))
                        .as_deref(),
                    &warnings,
                    &triage,
                    churn,
                    &measured,
                )
            };
            Ok((text, EXIT_OK))
        }
        Command::Test(config) => {
            let outcome = test_runner::run_test(&config)?;
            let code = test_runner::exit_code(&outcome);
            let text = test_runner::render(&config, &outcome);
            Ok((text, code))
        }
        Command::Check(config) => {
            let report = check::run_check(&invocation.repo, &config)?;
            let text = if config.json {
                check::render_json(&report)
            } else {
                check::render(&report)
            };
            Ok((text, report.exit_code()))
        }
        Command::Fix(config) => {
            let rules = config.load_rules()?;
            let report = fix::run_fix(&invocation.repo, config.edition, &rules, config.apply);
            let text = fix::render(&report, config.edition, config.apply);
            Ok((text, EXIT_OK))
        }
        Command::McpServe(config) => {
            let code = match config.transport {
                mcp_serve::McpTransportKind::Stdio => {
                    mcp_serve::run(&config, std::io::stdin().lock(), std::io::stdout().lock())?
                }
                mcp_serve::McpTransportKind::Http => mcp_serve::run_http(&config)?,
            };
            Ok((String::new(), code))
        }
        Command::Docs(config) => {
            let outcome = docs::run_docs(&config)?;
            Ok((outcome.text, outcome.exit))
        }
        Command::Genui(config) => {
            let (text, code) = genui::run_genui(&config)?;
            Ok((text, code))
        }
        Command::Injection(config) => {
            let (text, code) = injection::run_injection(&config)?;
            Ok((text, code))
        }
        Command::Agents(config) => {
            let (text, code) = agents::run_agents(&config)?;
            Ok((text, code))
        }
        Command::Escalate(config) => {
            let (text, code) = escalate::run_escalate(&config)?;
            Ok((text, code))
        }
        Command::Review(config) => {
            let (text, code) = review::run_review(&config)?;
            Ok((text, code))
        }
        Command::Dev(config) => {
            // 响应经 transport 直写 stdout;进程输出为空,EOF 后干净退出。
            // E7 K9:`--audit-dir` 注入审计台账;K7:全 profile 统一走治理门。
            let options = dev::DevSessionOptions {
                audit: config.audit_dir.clone().map(dev::SessionAudit::Dir),
                ..dev::DevSessionOptions::default()
            };
            let code = dev::run_dev_with(
                std::io::stdin().lock(),
                std::io::stdout().lock(),
                options,
                config.gpu,
            )?;
            Ok((String::new(), code))
        }
    }
}

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used, clippy::expect_used)]
    use super::*;
    use std::fs;
    use std::path::Path;
    use std::process::Command as GitCommand;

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
            let status = GitCommand::new("git")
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
            let status = GitCommand::new("git")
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

    fn words(values: &[&str]) -> Vec<String> {
        values.iter().map(|value| (*value).to_owned()).collect()
    }

    #[test]
    fn missing_session_is_runtime_error() {
        let error = parse(&args(Path::new("."), &["list"])).unwrap_err();
        assert_eq!(error.code, EXIT_RUNTIME);
        assert!(error.message.contains("--session"));
    }

    #[test]
    fn unknown_flag_is_runtime_error() {
        let error = parse(&args(
            Path::new("."),
            &["create", "--session", "s", "--step", "1", "--wat"],
        ))
        .unwrap_err();
        assert_eq!(error.code, EXIT_RUNTIME);
        assert!(error.message.contains("--wat"));
    }

    #[test]
    fn exit_codes_follow_the_spec_enum() {
        // 规范退出码表:用法/运行时错误归 1;2、3、5、6 另有含义,不得被占用。
        assert_eq!(EXIT_RUNTIME, 1);
        assert_eq!(EXIT_ARCH_OR_LINT, 2);
        assert_eq!(EXIT_ERGONOMIC, 3);
        assert_eq!(EXIT_PERF, 4);
        assert_eq!(EXIT_SECURITY, 5);
        assert_eq!(EXIT_ESCALATION, 6);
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
    fn checkpoint_finalize_produces_single_clean_commit() {
        let root = temp_repo();
        commit_file(&root, "one");
        run(&args(&root, &["create", "--session", "s9", "--step", "1"])).unwrap();
        commit_file(&root, "two");
        run(&args(&root, &["create", "--session", "s9", "--step", "2"])).unwrap();
        let out = run(&args(
            &root,
            &[
                "finalize",
                "--base",
                "s9/1",
                "--head",
                "s9/2",
                "--message",
                "feat: clean range",
            ],
        ))
        .unwrap();
        assert!(out.contains("finalized "));
    }

    #[test]
    fn checkpoint_finalize_rejects_identical_range() {
        let root = temp_repo();
        commit_file(&root, "one");
        run(&args(&root, &["create", "--session", "s9", "--step", "1"])).unwrap();
        let error = run(&args(
            &root,
            &["finalize", "--base", "s9/1", "--head", "s9/1"],
        ))
        .unwrap_err();
        assert!(error.message.contains("identical"));
    }

    #[test]
    fn l1_prereqs_measure_on_git_repo() {
        let root = temp_repo();
        commit_file(&root, "one");
        let (fast_us, drill) = measure_l1_prereqs(&root);
        assert!(fast_us.unwrap_or(0) > 0);
        assert_eq!(drill, Some(true));
    }

    #[test]
    fn us_to_ms_ceil_keeps_sub_millisecond_evidence_nonzero() {
        // B-1:毫秒截断曾把 <1ms 真实测量记成 0ms;取整口径必须保住非零证据。
        assert_eq!(us_to_ms_ceil(300), 1);
        assert_eq!(us_to_ms_ceil(999), 1);
        assert_eq!(us_to_ms_ceil(1000), 1);
        assert_eq!(us_to_ms_ceil(1001), 2);
        assert_eq!(us_to_ms_ceil(0), 0);
    }

    #[test]
    fn l1_prereqs_drill_is_none_without_git() {
        let root = unique_temp_dir("no-git");
        let (_, drill) = measure_l1_prereqs(&root);
        assert_eq!(drill, None);
    }

    #[test]
    fn restore_unknown_step_fails_with_exit_code() {
        let root = temp_repo();
        commit_file(&root, "one");
        let error = run(&args(&root, &["restore", "--session", "s1", "--step", "9"])).unwrap_err();
        assert_eq!(error.code, EXIT_RUNTIME);
        assert!(error.message.contains("checkpoint not found"));
    }

    #[test]
    fn audit_matrix_json_verdict_drives_exit_status() {
        // M-2 修订(2026-12-13):--json 信封 verdict=violations 与 text 同码
        // (ai-native §2.4 exit 3);旧实现按文本 contains 判红,紧凑 JSON 漏判 exit 0。
        let args = vec![
            "audit".to_string(),
            "--matrix".to_string(),
            "fast".to_string(),
            "--json".to_string(),
        ];
        let (output, status) = run_with_status(&args).expect("audit matrix json");
        assert!(
            output.contains("\"verdict\":\"violations\""),
            "json envelope: {output}"
        );
        assert_eq!(status, EXIT_ERGONOMIC);
    }
    #[test]
    fn dev_gpu_flag_is_parsed() {
        // parse 的首元是命令名(dev),不含程序名。
        let args = [
            "dev".to_string(),
            "--headless".to_string(),
            "--mcp-stdio".to_string(),
            "--gpu".to_string(),
        ];
        let invocation = parse(&args).expect("parse --gpu");
        match invocation.command {
            Command::Dev(config) => assert!(config.gpu, "--gpu must set gpu=true"),
            other => panic!("expected Dev, got {other:?}"),
        }
    }

    #[test]
    fn audit_gate_flag_is_parsed() {
        // E7 K10:--gate 开启审计器自检门。
        let args = ["audit".to_string(), "--gate".to_string()];
        let invocation = parse(&args).expect("parse audit --gate");
        match invocation.command {
            Command::Audit(config) => assert!(config.gate, "--gate must set gate=true"),
            other => panic!("expected Audit, got {other:?}"),
        }
    }

    #[test]
    fn audit_gate_conflicts_with_matrix() {
        let args = [
            "audit".to_string(),
            "--gate".to_string(),
            "--matrix".to_string(),
            "EI-01".to_string(),
        ];
        let error = parse(&args).unwrap_err();
        assert!(error.message.contains("mutually exclusive"));
    }

    #[test]
    fn audit_verify_takes_dir() {
        let args = [
            "audit-verify".to_string(),
            "--dir".to_string(),
            ".forma/audit".to_string(),
        ];
        let invocation = parse(&args).expect("parse audit-verify");
        match invocation.command {
            Command::AuditVerify(dir) => {
                assert!(dir.ends_with(".forma/audit"), "dir={dir:?}")
            }
            other => panic!("expected AuditVerify, got {other:?}"),
        }
    }

    #[test]
    fn audit_verify_requires_dir() {
        let args = ["audit-verify".to_string()];
        let error = parse(&args).unwrap_err();
        assert!(error.message.contains("--dir"));
    }

    #[test]
    fn dev_without_gpu_flag_defaults_to_cpu() {
        let args = [
            "dev".to_string(),
            "--headless".to_string(),
            "--mcp-stdio".to_string(),
        ];
        let invocation = parse(&args).expect("parse dev");
        match invocation.command {
            Command::Dev(config) => assert!(!config.gpu, "default must stay CPU"),
            other => panic!("expected Dev, got {other:?}"),
        }
    }

    // 回归:parse_test 曾在 collect() 耗尽 iter 后仍 iter.next() 取带值旗标,
    // 导致 --slice/--tier/--seed/--artifact-dir 恒报 needs-a-X。锁定修复行为。
    #[test]
    fn parse_test_takes_valued_flags_after_flag_collection() {
        let Invocation {
            command: Command::Test(config),
            ..
        } = parse(&words(&[
            "test", "--slice", "kernel", "--tier", "2", "--seed", "7", "--json",
        ]))
        .expect("parse test")
        else {
            panic!("expected Test");
        };
        assert_eq!(config.slice.as_deref(), Some("kernel"));
        assert_eq!(config.tier, 2);
        assert_eq!(config.seed, Some(7));
        assert!(config.json);
    }

    #[test]
    fn parse_check_takes_base_ref_after_flag_collection() {
        let Invocation {
            command: Command::Check(config),
            ..
        } = parse(&words(&["check", "--base", "main", "--fast"])).expect("parse check")
        else {
            panic!("expected Check");
        };
        assert_eq!(config.base.as_deref(), Some("main"));
    }

    #[test]
    fn parse_check_rejects_unknown_mode_value() {
        let Err(err) = parse(&words(&["check", "--fast", "--mode", "diff"])) else {
            panic!("unknown --mode rejected");
        };
        assert!(err.message.contains("only 'fast'"), "{}", err.message);
        let Invocation {
            command: Command::Check(config),
            ..
        } = parse(&words(&["check", "--mode", "fast"])).expect("fast accepted")
        else {
            panic!("expected Check");
        };
        assert!(!config.write_baseline);
    }

    #[test]
    fn parse_check_write_baseline_flag_sets_consent() {
        let Invocation {
            command: Command::Check(config),
            ..
        } = parse(&words(&["check", "--write-baseline"])).expect("parse check")
        else {
            panic!("expected Check");
        };
        assert!(config.write_baseline);
    }

    #[test]
    fn parse_fix_takes_edition_and_rules_after_flag_collection() {
        let Invocation {
            command: Command::Fix(config),
            ..
        } = parse(&words(&[
            "fix",
            "--edition",
            "2026",
            "--rules",
            "rules.yaml",
            "--dry-run",
        ]))
        .expect("parse fix")
        else {
            panic!("expected Fix");
        };
        assert_eq!(config.edition, 2026);
        assert!(config.rules_file.is_some());
        assert!(!config.apply);
    }

    #[test]
    fn parse_bench_defaults_and_flags() {
        let Invocation {
            command: Command::Bench(config, baseline, _save),
            ..
        } = parse(&words(&["bench"])).unwrap()
        else {
            panic!("expected bench");
        };
        assert!(!config.gate);
        assert_eq!(config.items, bench::BENCH_ITEMS);
        assert!(baseline.is_none());

        let Invocation {
            command: Command::Bench(config, baseline, _save),
            ..
        } = parse(&words(&[
            "bench",
            "--gate",
            "--json",
            "--baseline",
            "base.json",
            "--items",
            "80",
            "--scroll-frames",
            "4",
            "--resize-frames",
            "2",
        ]))
        .unwrap()
        else {
            panic!("expected bench");
        };
        assert!(config.gate && config.json);
        assert_eq!(config.items, 80);
        assert_eq!(config.scroll_frames, 4);
        assert_eq!(config.resize_frames, 2);
        assert_eq!(baseline, Some(PathBuf::from("base.json")));
    }

    #[test]
    fn parse_bench_save_baseline_flag() {
        let Invocation {
            command: Command::Bench(_, _, save),
            ..
        } = parse(&words(&["bench", "--save-baseline", "snap.json"])).unwrap()
        else {
            panic!("expected bench");
        };
        assert_eq!(save, Some(PathBuf::from("snap.json")));

        let error = parse(&words(&["bench", "--save-baseline"])).unwrap_err();
        assert_eq!(error.code, EXIT_RUNTIME);
        assert!(error.message.contains("--save-baseline"));
    }

    #[test]
    fn parse_rejects_unknown_bench_flag() {
        let error = parse(&words(&["bench", "--wat"])).unwrap_err();
        assert_eq!(error.code, EXIT_RUNTIME);
        assert!(error.message.contains("--wat"));
    }

    #[test]
    fn run_bench_emits_consistent_status_and_exit_code() {
        let (output, code) = run_with_status(&words(&[
            "bench",
            "--gate",
            "--json",
            "--items",
            "60",
            "--scroll-frames",
            "4",
            "--resize-frames",
            "2",
        ]))
        .unwrap();
        let envelope: bench::Envelope = serde_json::from_str(&output).unwrap();
        assert_eq!(envelope.mode(), "gate");
        assert_eq!(envelope.tool(), bench::TOOL_NAME);
        assert_eq!(code, envelope.exit_code());
        let failed = envelope.status() == "fail";
        assert_eq!(code, if failed { EXIT_PERF } else { EXIT_OK });
        assert!(envelope.token_estimate() > 0);
    }

    #[test]
    fn bench_report_mode_always_exits_zero() {
        let (output, code) = run_with_status(&words(&[
            "bench",
            "--items",
            "60",
            "--scroll-frames",
            "2",
            "--resize-frames",
            "1",
        ]))
        .unwrap();
        assert_eq!(code, EXIT_OK);
        assert!(output.contains("## forma bench"));
    }

    #[test]
    fn breaker_json_envelope_shapes_trip() {
        let (output, code) =
            run_with_status(&words(&["breaker", "--steps", "30", "--json"])).unwrap();
        assert!(output.contains(r#""verdict":"trip""#));
        assert!(output.contains(r#""dimension":"steps""#));
        assert_eq!(code, EXIT_ESCALATION);
    }

    #[test]
    fn breaker_trips_map_to_exit_six() {
        let (_, code) = run_with_status(&words(&["breaker", "--repeat", "2"])).unwrap();
        assert_eq!(code, EXIT_ESCALATION);
        let (_, code) = run_with_status(&words(&["breaker", "--tokens", "120000"])).unwrap();
        assert_eq!(code, EXIT_ESCALATION);
        let (_, code) = run_with_status(&words(&["breaker", "--self-heals", "3"])).unwrap();
        assert_eq!(code, EXIT_ESCALATION);
    }

    #[test]
    fn breaker_warn_exits_zero() {
        let (output, code) =
            run_with_status(&words(&["breaker", "--tokens", "100000", "--json"])).unwrap();
        assert!(output.contains(r#""verdict":"warn""#));
        assert_eq!(code, EXIT_OK);
        let (_, code) = run_with_status(&words(&["breaker"])).unwrap();
        assert_eq!(code, EXIT_OK);
    }

    #[test]
    fn breaker_rejects_non_numeric_steps() {
        let error = parse(&words(&["breaker", "--steps", "many"])).unwrap_err();
        assert_eq!(error.code, EXIT_RUNTIME);
        assert!(error.message.contains("--steps"));
    }

    #[test]
    fn bench_multi_parse_collects_repeatable_triples() {
        let args: Vec<String> = [
            "bench-multi",
            "--model",
            "a",
            "--full",
            "a-full.json",
            "--raw",
            "a-raw.json",
            "--model",
            "b",
            "--full",
            "b-full.json",
            "--raw",
            "b-raw.json",
            "--json",
        ]
        .iter()
        .map(|s| s.to_string())
        .collect();
        let invocation = parse(&args).unwrap();
        match invocation.command {
            Command::BenchMulti { models, json } => {
                assert_eq!(models.len(), 2);
                assert_eq!(models[0].0, "a");
                assert_eq!(models[1].2, PathBuf::from("b-raw.json"));
                assert!(json);
            }
            other => panic!("unexpected command: {other:?}"),
        }
    }

    #[test]
    fn bench_multi_parse_rejects_missing_triple_parts() {
        let args: Vec<String> = ["bench-multi", "--model", "a", "--full", "f.json"]
            .iter()
            .map(|s| s.to_string())
            .collect();
        assert!(parse(&args).is_err());
        let empty: Vec<String> = ["bench-multi"].iter().map(|s| s.to_string()).collect();
        assert!(parse(&empty).is_err());
    }

    #[test]
    fn bench_multi_exec_exit_four_on_failed_gate() {
        let dir = std::env::temp_dir().join("forma-bench-multi-test");
        std::fs::create_dir_all(&dir).unwrap();
        // 通过守卫的信封(与 passing_metrics 同基准),full/raw 只差 token;
        // raw == full → hce=0 → 门禁不过,退出码 4。
        let raw = dir.join("raw.json");
        let full = dir.join("full.json");
        // 完整可反序列化信封(与 bench 校准测试同构):raw 与 full 仅差 token → Δ_HCE=0。
        let envelope = |tokens: u32| {
            format!(
                r#"{{"schema_version":"1.1","tool":"forma/bench","mode":"gate","status":"pass","exit_code":0,"truncated":false,"token_estimate":{tokens},"diagnostics":[],"ratchet":{{"baseline_violations":0,"current_violations":0,"new_violations":0,"resolved_violations":0,"can_tighten":true}},"workload":{{"name":"virtual-list","items":40,"rows":11,"scroll_frames":3,"resize_frames":2,"scroll_px":48.0,"viewport":"800x600","backend":"vello_cpu_headless","repetitions":3}},"metrics":{{"ttff_ms":1.0,"frame_p99_ms":2.0,"frame_p95_ms":1.5,"resize_p99_ms":1.0,"l1_hit_rate":null,"scroll_l1_hit_rate":null,"rss_bytes":null,"structural_bytes":1,"artifact_bytes":null,"duration_ms":5.0}},"profile":{{}}}}"#
            )
        };
        std::fs::write(&raw, envelope(100)).unwrap();
        std::fs::write(&full, envelope(100)).unwrap();
        let args: Vec<String> = [
            "bench-multi",
            "--model",
            "a",
            "--full",
            full.to_str().unwrap(),
            "--raw",
            raw.to_str().unwrap(),
            "--model",
            "b",
            "--full",
            full.to_str().unwrap(),
            "--raw",
            raw.to_str().unwrap(),
        ]
        .iter()
        .map(|s| s.to_string())
        .collect();
        let (output, code) = run_with_status(&args).unwrap();
        assert_eq!(code, 4);
        assert!(output.contains("m-a") || output.contains("a:"));
    }
}
