//! `forma-cli`: lean table-driven developer & agent CLI (`ADR-024`, `SPEC-V2-05` 12 + retained `attach` = 13 commands).
//!
//! Table-driven dispatch with deterministic exit codes `0..6`.

pub mod arch_lint;
pub mod attach;
pub mod audit;
pub mod bench;
pub mod capture;
pub mod codegen_ir;
pub mod dev;
pub mod inspect;
pub mod mcp_serve;
pub mod recipe;
pub mod scaffold;
pub mod size_report;
pub mod test_cmd;

use std::path::PathBuf;

use attach::AttachTarget;
use mcp_serve::McpTransportKind;

/// Exit code `0`: success.
pub const EXIT_OK: i32 = 0;
/// Exit code `1`: business / audit / bench / arch-lint gate failure.
pub const EXIT_GATE: i32 = 1;
/// Exit code `2`: invalid arguments or unknown command.
pub const EXIT_USAGE: i32 = 2;
/// Exit code `3`: I/O or missing environment/baseline artifact.
pub const EXIT_IO: i32 = 3;
/// Exit code `4`: permission or HITL denial.
pub const EXIT_AUTH: i32 = 4;
/// Exit code `5`: circuit breaker or timeout.
pub const EXIT_BREAKER: i32 = 5;
/// Exit code `6`: security or boundary escalation.
pub const EXIT_SECURITY: i32 = 6;

/// Structured CLI error mapped directly to exit codes `0..6`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CliError {
    /// Deterministic exit code (`0..6`).
    pub code: i32,
    /// Human-readable message written to stderr.
    pub message: String,
}

impl CliError {
    /// Construct a CLI error with explicit exit code.
    #[must_use]
    pub fn new(code: i32, message: impl Into<String>) -> Self {
        Self {
            code,
            message: message.into(),
        }
    }

    /// Usage/argument error (`EXIT_USAGE = 2`).
    #[must_use]
    pub fn usage(message: impl Into<String>) -> Self {
        Self::new(EXIT_USAGE, message)
    }
}

type CommandHandler = fn(&[String]) -> Result<(String, i32), CliError>;

struct CommandSpec {
    name: &'static str,
    summary: &'static str,
    handler: CommandHandler,
}

const COMMANDS: &[CommandSpec] = &[
    CommandSpec {
        name: "mcp",
        summary: "mcp serve    Start stdio or loopback HTTP + SSE JSON-RPC MCP server",
        handler: cmd_mcp,
    },
    CommandSpec {
        name: "attach",
        summary: "attach       Attach to a running app LiveAxBridge over loopback HTTP MCP",
        handler: cmd_attach,
    },
    CommandSpec {
        name: "inspect",
        summary: "inspect      Emit @eN compact semantic snapshot (--attach, --story, --diff, --watch, --json)",
        handler: cmd_inspect,
    },
    CommandSpec {
        name: "audit",
        summary: "audit        Run EI-01..08 & APCA contrast audit (--attach, --story, --dlp, --json)",
        handler: cmd_audit,
    },
    CommandSpec {
        name: "capture",
        summary: "capture      Render vello_cpu offscreen frame & overlays (--overlay, --check)",
        handler: cmd_capture,
    },
    CommandSpec {
        name: "bench",
        summary: "bench        Benchmark public CollectionView across >=3 runs (--json)",
        handler: cmd_bench,
    },
    CommandSpec {
        name: "arch-lint",
        summary: "arch-lint    Validate cargo metadata deps, cycles, and unsafe rules (--json)",
        handler: cmd_arch_lint,
    },
    CommandSpec {
        name: "size-report",
        summary: "size-report  Report binary & embedded font sizes vs budgets (--path, --repo, --json)",
        handler: cmd_size_report,
    },
    CommandSpec {
        name: "new",
        summary: "new          Scaffold a starter FormaUI app (--template, --with-ts, --dir)",
        handler: cmd_new,
    },
    CommandSpec {
        name: "dev",
        summary: "dev          Watch sources, hot-reload Forma-TS, or launch workbench (--attach-port, --workbench)",
        handler: cmd_dev,
    },
    CommandSpec {
        name: "add",
        summary: "add          Eject a Tier-3 recipe.json v1 slice (--slice, --registry, --dry-run, --json)",
        handler: cmd_add,
    },
    CommandSpec {
        name: "test",
        summary: "test         Run headless semantic + EI-01..08 audit (--matrix-dlp, --scale, --attach, --json)",
        handler: cmd_test,
    },
    CommandSpec {
        name: "codegen-ir",
        summary: "codegen-ir   Generate & drift-check Forma-TS FUIC v2 artifacts (--check, --repo)",
        handler: cmd_codegen_ir,
    },
];

/// Render `--help` listing the supported commands and exit codes.
#[must_use]
pub fn help_text() -> String {
    let mut out = String::from("Usage: forma <command> [options]\n\nCommands:\n");
    for spec in COMMANDS {
        out.push_str(&format!("  {}\n", spec.summary));
    }
    out.push_str("\nOptions:\n  -h, --help     Show help\n  -V, --version  Show version\n");
    out
}

/// Dispatch CLI arguments and return `(stdout_text, exit_code)`.
pub fn run_with_status(args: &[String]) -> Result<(String, i32), CliError> {
    let Some(cmd) = args.first().map(String::as_str) else {
        return Ok((help_text(), EXIT_USAGE));
    };
    match cmd {
        "-h" | "--help" => return Ok((help_text(), EXIT_OK)),
        "-V" | "--version" => {
            return Ok((format!("forma {}\n", env!("CARGO_PKG_VERSION")), EXIT_OK));
        }
        _ => {}
    }
    let Some(spec) = COMMANDS.iter().find(|c| c.name == cmd) else {
        return Err(CliError::usage(format!(
            "unknown command `{cmd}` (run `forma --help`)"
        )));
    };
    (spec.handler)(&args[1..])
}

fn next_val<'a>(args: &'a [String], i: &mut usize, flag: &str) -> Result<&'a str, CliError> {
    *i += 1;
    args.get(*i)
        .map(String::as_str)
        .ok_or_else(|| CliError::usage(format!("{flag} requires a value")))
}

fn parse_usize(raw: &str, flag: &str) -> Result<usize, CliError> {
    raw.parse::<usize>()
        .map_err(|_| CliError::usage(format!("{flag} expects a positive integer, got `{raw}`")))
}

fn parse_u64(raw: &str, flag: &str) -> Result<u64, CliError> {
    raw.parse::<u64>().map_err(|_| {
        CliError::usage(format!(
            "{flag} expects a non-negative integer, got `{raw}`"
        ))
    })
}

fn resolve_optional_target(target_args: &[String]) -> Result<Option<AttachTarget>, CliError> {
    if target_args.is_empty() {
        return Ok(None);
    }
    attach::parse_target_args(target_args).map(Some)
}

fn push_target_flag(
    target_args: &mut Vec<String>,
    args: &[String],
    i: &mut usize,
    flag: &str,
) -> Result<(), CliError> {
    let val = next_val(args, i, flag)?;
    target_args.push(flag.to_owned());
    target_args.push(val.to_owned());
    Ok(())
}

fn cmd_attach(args: &[String]) -> Result<(String, i32), CliError> {
    let cfg = attach::parse_args(args)?;
    attach::run(&cfg)
}

/// Parse arguments for `forma mcp serve` (after the `serve` subcommand keyword).
pub(crate) fn parse_mcp_serve_args(args: &[String]) -> Result<mcp_serve::McpServeConfig, CliError> {
    let mut cfg = mcp_serve::McpServeConfig::default();
    let mut target_args = Vec::new();
    let mut attach_token_env: Option<String> = None;
    let mut i = 0;
    while i < args.len() {
        match args[i].as_str() {
            "--transport" => {
                cfg.transport = mcp_serve::parse_transport(next_val(args, &mut i, "--transport")?)?;
            }
            "--profile" => {
                cfg.profile = Some(mcp_serve::parse_profile(next_val(
                    args,
                    &mut i,
                    "--profile",
                )?)?);
            }
            "--http" => {
                cfg.transport = McpTransportKind::Http;
                cfg.http_addr = next_val(args, &mut i, "--http")?.to_owned();
            }
            "--token-env" => {
                cfg.token_env = Some(next_val(args, &mut i, "--token-env")?.to_owned())
            }
            "--attach-token-env" => {
                attach_token_env = Some(next_val(args, &mut i, "--attach-token-env")?.to_owned())
            }
            "--audit-dir" => {
                cfg.audit_dir = Some(PathBuf::from(next_val(args, &mut i, "--audit-dir")?))
            }
            flag @ ("--attach" | "--bin" | "--story" | "--arg") => {
                push_target_flag(&mut target_args, args, &mut i, flag)?;
            }
            "--gpu" => cfg.gpu = true,
            other => return Err(CliError::usage(format!("unknown mcp serve flag `{other}`"))),
        }
        i += 1;
    }
    if let Some(env_var) = attach_token_env {
        target_args.push("--token-env".to_owned());
        target_args.push(env_var);
    } else if cfg.transport == McpTransportKind::Stdio
        && let Some(env_var) = &cfg.token_env
        && !target_args.is_empty()
    {
        target_args.push("--token-env".to_owned());
        target_args.push(env_var.clone());
    }
    if let Some(target) = resolve_optional_target(&target_args)? {
        cfg.target = target;
    }
    Ok(cfg)
}

fn cmd_mcp(args: &[String]) -> Result<(String, i32), CliError> {
    if args.first().map(String::as_str) != Some("serve") {
        return Err(CliError::usage("usage: forma mcp serve [options]"));
    }
    let cfg = parse_mcp_serve_args(&args[1..])?;
    let code = match cfg.transport {
        McpTransportKind::Stdio => {
            let stdin = std::io::stdin();
            let stdout = std::io::stdout();
            mcp_serve::run_stdio(&cfg, stdin.lock(), stdout.lock())?
        }
        McpTransportKind::Http => mcp_serve::run_http(&cfg)?,
    };
    Ok((String::new(), code))
}

fn cmd_inspect(args: &[String]) -> Result<(String, i32), CliError> {
    let mut cfg = inspect::InspectConfig::default();
    let mut target_args = Vec::new();
    let mut i = 0;
    while i < args.len() {
        match args[i].as_str() {
            flag @ ("--attach" | "--bin" | "--story" | "--token-env" | "--arg") => {
                push_target_flag(&mut target_args, args, &mut i, flag)?;
            }
            "--max-nodes" => {
                cfg.max_nodes = parse_usize(next_val(args, &mut i, "--max-nodes")?, "--max-nodes")?
            }
            "--since-gen" => {
                cfg.since_gen = parse_u64(next_val(args, &mut i, "--since-gen")?, "--since-gen")?
            }
            "--diff" => cfg.diff = true,
            "--watch" => cfg.watch = true,
            "--json" => cfg.json = true,
            other => return Err(CliError::usage(format!("unknown inspect flag `{other}`"))),
        }
        i += 1;
    }
    if let Some(target) = resolve_optional_target(&target_args)? {
        cfg.target = target;
    }
    inspect::validate(&cfg).map_err(CliError::usage)?;
    let out = inspect::run_inspect(&cfg)?;
    Ok((format!("{out}\n"), EXIT_OK))
}

fn cmd_audit(args: &[String]) -> Result<(String, i32), CliError> {
    let mut cfg = audit::AuditConfig::default();
    let mut target_args = Vec::new();
    let mut i = 0;
    while i < args.len() {
        match args[i].as_str() {
            flag @ ("--attach" | "--bin" | "--story" | "--token-env" | "--arg") => {
                push_target_flag(&mut target_args, args, &mut i, flag)?;
            }
            "--items" => cfg.items = parse_usize(next_val(args, &mut i, "--items")?, "--items")?,
            "--min-target-px" => {
                let raw = next_val(args, &mut i, "--min-target-px")?;
                cfg.min_target_px = raw
                    .parse::<f32>()
                    .map_err(|_| CliError::usage(format!("invalid --min-target-px `{raw}`")))?;
            }
            "--dlp" => cfg.dlp = Some(next_val(args, &mut i, "--dlp")?.to_owned()),
            "--json" => cfg.json = true,
            other => return Err(CliError::usage(format!("unknown audit flag `{other}`"))),
        }
        i += 1;
    }
    if let Some(target) = resolve_optional_target(&target_args)? {
        cfg.target = target;
    }
    audit::validate(&cfg).map_err(CliError::usage)?;
    let outcome = audit::run_audit(&cfg)?;
    let code = if outcome.violations == 0 {
        EXIT_OK
    } else {
        EXIT_GATE
    };
    Ok((outcome.text, code))
}

fn cmd_capture(args: &[String]) -> Result<(String, i32), CliError> {
    let mut cfg = capture::CaptureConfig::default();
    let mut target_args = Vec::new();
    let mut baseline: Option<PathBuf> = None;
    let mut i = 0;
    while i < args.len() {
        match args[i].as_str() {
            flag @ ("--attach" | "--bin" | "--story" | "--token-env" | "--arg") => {
                push_target_flag(&mut target_args, args, &mut i, flag)?;
            }
            "--baseline" => baseline = Some(PathBuf::from(next_val(args, &mut i, "--baseline")?)),
            "--overlay" => {
                let raw = next_val(args, &mut i, "--overlay")?;
                cfg.overlays = capture::parse_overlay_csv(raw)?;
            }
            "--check" => cfg.check = true,
            other => return Err(CliError::usage(format!("unknown capture flag `{other}`"))),
        }
        i += 1;
    }
    if let Some(target) = resolve_optional_target(&target_args)? {
        cfg.target = target;
    }
    cfg.baseline_dir =
        baseline.ok_or_else(|| CliError::usage("capture requires --baseline <dir>"))?;
    capture::run_capture(&cfg)
}

fn cmd_bench(args: &[String]) -> Result<(String, i32), CliError> {
    let mut cfg = bench::BenchConfig::default();
    let mut i = 0;
    while i < args.len() {
        match args[i].as_str() {
            "--runs" => cfg.runs = parse_usize(next_val(args, &mut i, "--runs")?, "--runs")?,
            "--items" => cfg.items = parse_usize(next_val(args, &mut i, "--items")?, "--items")?,
            "--frames" => {
                cfg.frames = parse_usize(next_val(args, &mut i, "--frames")?, "--frames")?
            }
            "--gpu" => cfg.gpu = true,
            "--json" => cfg.json = true,
            other => return Err(CliError::usage(format!("unknown bench flag `{other}`"))),
        }
        i += 1;
    }
    bench::validate(&cfg).map_err(CliError::usage)?;
    let report = bench::run_bench(&cfg).map_err(|e| CliError::new(EXIT_GATE, e.to_string()))?;
    let text = if cfg.json {
        format!(
            "{}\n",
            bench::render_json(&report).map_err(|e| CliError::new(EXIT_GATE, e.to_string()))?
        )
    } else {
        bench::render_text(&report)
    };
    Ok((text, EXIT_OK))
}

fn cmd_arch_lint(args: &[String]) -> Result<(String, i32), CliError> {
    let mut json = false;
    let mut root = PathBuf::from(".");
    let mut i = 0;
    while i < args.len() {
        match args[i].as_str() {
            "--json" => json = true,
            "--repo" => root = PathBuf::from(next_val(args, &mut i, "--repo")?),
            other => return Err(CliError::usage(format!("unknown arch-lint flag `{other}`"))),
        }
        i += 1;
    }
    let report =
        arch_lint::run_arch_lint(&root).map_err(|e| CliError::new(EXIT_IO, e.to_string()))?;
    let code = if report.violations.is_empty() {
        EXIT_OK
    } else {
        EXIT_GATE
    };
    let text = if json {
        format!(
            "{}\n",
            arch_lint::render_json(&report).map_err(|e| CliError::new(EXIT_IO, e.to_string()))?
        )
    } else {
        arch_lint::render_text(&report)
    };
    Ok((text, code))
}

fn cmd_new(args: &[String]) -> Result<(String, i32), CliError> {
    let cfg = scaffold::parse_args(args)?;
    let out = scaffold::run_scaffold(&cfg)?;
    Ok((out, EXIT_OK))
}

fn cmd_dev(args: &[String]) -> Result<(String, i32), CliError> {
    dev::run_from_args(args)
}

fn cmd_add(args: &[String]) -> Result<(String, i32), CliError> {
    let opts = recipe::parse_args(args)?;
    recipe::run_add(&opts)
}

fn cmd_test(args: &[String]) -> Result<(String, i32), CliError> {
    let mut cfg = test_cmd::TestConfig::default();
    let mut target_args = Vec::new();
    let mut i = 0;
    while i < args.len() {
        match args[i].as_str() {
            flag @ ("--attach" | "--bin" | "--story" | "--token-env" | "--arg") => {
                push_target_flag(&mut target_args, args, &mut i, flag)?;
            }
            "--matrix-dlp" => cfg.matrix_dlp = true,
            "--include-web" => cfg.include_web = true,
            "--include-hmi" => cfg.include_hmi = true,
            "--include-hc" => cfg.include_hc = true,
            "--scale" => {
                cfg.scales = test_cmd::parse_scales_csv(next_val(args, &mut i, "--scale")?)?;
            }
            "--min-target-px" => {
                let raw = next_val(args, &mut i, "--min-target-px")?;
                cfg.min_target_px = raw
                    .parse::<f32>()
                    .map_err(|_| CliError::usage(format!("invalid --min-target-px `{raw}`")))?;
            }
            "--max-diagnostic-chars" => {
                cfg.max_diagnostic_chars = parse_usize(
                    next_val(args, &mut i, "--max-diagnostic-chars")?,
                    "--max-diagnostic-chars",
                )?;
            }
            "--json" => cfg.json = true,
            other => return Err(CliError::usage(format!("unknown test flag `{other}`"))),
        }
        i += 1;
    }
    if let Some(target) = resolve_optional_target(&target_args)? {
        cfg.target = Some(target);
    }
    test_cmd::validate(&cfg).map_err(CliError::usage)?;
    let outcome = test_cmd::run_test(&cfg).map_err(|e| CliError::new(EXIT_IO, e.to_string()))?;
    let code = if outcome.passed { EXIT_OK } else { EXIT_GATE };
    Ok((format!("{}\n", outcome.text), code))
}

fn cmd_codegen_ir(args: &[String]) -> Result<(String, i32), CliError> {
    let mut check = false;
    let mut repo_root = PathBuf::from(".");
    let mut i = 0;
    while i < args.len() {
        match args[i].as_str() {
            "--check" => check = true,
            "--repo" => repo_root = PathBuf::from(next_val(args, &mut i, "--repo")?),
            other => {
                return Err(CliError::usage(format!(
                    "unknown codegen-ir flag `{other}`"
                )));
            }
        }
        i += 1;
    }
    codegen_ir::run_codegen_ir(&repo_root, check)
}

fn cmd_size_report(args: &[String]) -> Result<(String, i32), CliError> {
    let mut cfg = size_report::SizeReportConfig {
        path: None,
        repo_root: PathBuf::from("."),
        json: false,
    };
    let mut i = 0;
    while i < args.len() {
        match args[i].as_str() {
            "--path" => cfg.path = Some(PathBuf::from(next_val(args, &mut i, "--path")?)),
            "--repo" => cfg.repo_root = PathBuf::from(next_val(args, &mut i, "--repo")?),
            "--json" => cfg.json = true,
            other => {
                return Err(CliError::usage(format!(
                    "unknown size-report flag `{other}`"
                )));
            }
        }
        i += 1;
    }
    let report =
        size_report::run_size_report(&cfg).map_err(|e| CliError::new(EXIT_IO, e.to_string()))?;
    let text = if cfg.json {
        format!(
            "{}\n",
            size_report::render_json(&report).map_err(|e| CliError::new(EXIT_IO, e.to_string()))?
        )
    } else {
        size_report::render_text(&report)
    };
    Ok((text, EXIT_OK))
}

#[cfg(test)]
#[allow(clippy::unwrap_used, clippy::expect_used)]
mod tests {
    use super::*;

    #[test]
    fn help_lists_all_commands_and_unknown_exits_two() {
        assert_eq!(COMMANDS.len(), 13);
        let (help, code) = run_with_status(&["--help".into()]).unwrap();
        assert_eq!(code, EXIT_OK);
        for cmd in [
            "mcp serve",
            "attach",
            "inspect",
            "audit",
            "capture",
            "bench",
            "arch-lint",
            "size-report",
            "new",
            "dev",
            "add",
            "test",
            "codegen-ir",
        ] {
            assert!(help.contains(cmd), "help missing `{cmd}`:\n{help}");
        }
        let err = run_with_status(&["unknown-cmd".into()]).unwrap_err();
        assert_eq!(err.code, EXIT_USAGE);
        assert!(err.message.contains("unknown command"), "{}", err.message);

        // Retired --mode diff must be rejected.
        let diff_err =
            run_with_status(&["arch-lint".into(), "--mode".into(), "diff".into()]).unwrap_err();
        assert_eq!(diff_err.code, EXIT_USAGE);
    }

    #[test]
    fn exit_codes_match_spec_contract() {
        assert_eq!(
            (
                EXIT_OK,
                EXIT_GATE,
                EXIT_USAGE,
                EXIT_IO,
                EXIT_AUTH,
                EXIT_BREAKER,
                EXIT_SECURITY
            ),
            (0, 1, 2, 3, 4, 5, 6)
        );
    }

    #[test]
    fn mcp_serve_forwards_token_env_and_attach_token_env() {
        let stdio_cfg = parse_mcp_serve_args(&[
            "--transport".into(),
            "stdio".into(),
            "--attach".into(),
            "tcp://127.0.0.1:9345".into(),
            "--token-env".into(),
            "MY_STDIO_ATTACH_TOKEN".into(),
        ])
        .unwrap();
        assert_eq!(
            stdio_cfg.target,
            AttachTarget::LoopbackTcp {
                addr: "127.0.0.1:9345".into(),
                token_env: "MY_STDIO_ATTACH_TOKEN".into(),
            }
        );

        let http_cfg = parse_mcp_serve_args(&[
            "--http".into(),
            "127.0.0.1:9444".into(),
            "--token-env".into(),
            "HTTP_SERVER_TOKEN".into(),
            "--attach".into(),
            "tcp://127.0.0.1:9345".into(),
            "--attach-token-env".into(),
            "UPSTREAM_APP_TOKEN".into(),
        ])
        .unwrap();
        assert_eq!(http_cfg.token_env.as_deref(), Some("HTTP_SERVER_TOKEN"));
        assert_eq!(
            http_cfg.target,
            AttachTarget::LoopbackTcp {
                addr: "127.0.0.1:9345".into(),
                token_env: "UPSTREAM_APP_TOKEN".into(),
            }
        );
    }
}
