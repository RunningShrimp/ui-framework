//! `forma-cli`: lean `clap`-driven developer & agent CLI (`ADR-024`, `SPEC-V2-05` 12 + `attach` + `bake-font` + `export-ohos-intents` = 15 commands).
//!
//! Structured subcommand dispatch with deterministic exit codes `0..6`.

pub mod arch_lint;
pub mod attach;
pub mod audit;
pub mod bake_font;
pub mod bench;
pub mod capture;
pub mod codegen_ir;
pub mod dev;
pub mod inspect;
pub mod mcp_serve;
pub mod ohos_intents;
pub mod recipe;
pub mod scaffold;
pub mod size_report;
pub mod test_cmd;

use std::path::PathBuf;

use attach::{AttachArgs, TargetArgs, resolve_optional_target};
use clap::error::ErrorKind;
use clap::{Args, CommandFactory, Parser, Subcommand};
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

#[derive(Parser, Debug)]
#[command(
    name = "forma",
    version,
    about = "FormaUI developer & agent CLI",
    disable_help_subcommand = true
)]
struct Cli {
    #[command(subcommand)]
    command: Commands,
}

#[derive(Subcommand, Debug)]
enum Commands {
    /// mcp serve: Start stdio or loopback HTTP + SSE JSON-RPC MCP server
    Mcp(McpCommand),
    /// Attach to a running app LiveAxBridge over loopback HTTP MCP
    Attach(AttachArgs),
    /// Emit @eN compact semantic snapshot (--attach, --story, --diff, --watch, --json)
    Inspect(InspectArgs),
    /// Run EI-01..08 & APCA contrast audit (--attach, --story, --dlp, --json)
    Audit(AuditArgs),
    /// Render vello_cpu offscreen frame & overlays (--overlay, --check)
    Capture(CaptureArgs),
    /// Benchmark public CollectionView across >=3 runs (--json)
    Bench(BenchArgs),
    /// Validate cargo metadata deps, cycles, and unsafe rules (--json)
    #[command(name = "arch-lint")]
    ArchLint(RepoJsonArgs),
    /// Report binary & embedded font sizes vs budgets (--path, --repo, --json)
    #[command(name = "size-report")]
    SizeReport(SizeReportArgs),
    /// Scaffold a starter FormaUI app (--template, --with-ts, --dir)
    New(scaffold::NewArgs),
    /// Watch sources, hot-reload Forma-TS, or launch workbench (--attach-port, --workbench)
    Dev(dev::DevArgs),
    /// Eject a Tier-3 recipe.json v1 slice (--slice, --registry, --dry-run, --json)
    Add(recipe::AddArgs),
    /// Run headless semantic + EI-01..08 audit (--matrix-dlp, --scale, --attach, --json)
    Test(TestArgs),
    /// Generate & drift-check Forma-TS FUIC v2 artifacts and widget catalog (--check, --check-widget-catalog, --repo)
    #[command(name = "codegen-ir")]
    CodegenIr(CodegenIrArgs),
    /// Bake a TTF/OTF subset into a standalone no_std BakedBitmapFont Rust file
    #[command(name = "bake-font")]
    BakeFont(bake_font::BakeFontArgs),
    /// Export HarmonyOS HMAF insight_intent.json from a JSON command manifest
    #[command(name = "export-ohos-intents")]
    ExportOhosIntents(ohos_intents::ExportOhosIntentsArgs),
}

#[derive(Args, Debug)]
struct McpCommand {
    #[command(subcommand)]
    sub: McpSubcommand,
}

#[derive(Subcommand, Debug)]
enum McpSubcommand {
    /// Start stdio or loopback HTTP + SSE JSON-RPC MCP server
    Serve(McpServeArgs),
}

#[derive(Args, Debug)]
struct McpServeArgs {
    #[arg(long = "transport", value_name = "MODE")]
    transport: Option<String>,
    #[arg(long = "profile", value_name = "PROFILE")]
    profile: Option<String>,
    #[arg(long = "http", value_name = "ADDR")]
    http: Option<String>,
    #[arg(long = "token-env", value_name = "VAR")]
    token_env: Option<String>,
    #[arg(long = "attach-token-env", value_name = "VAR")]
    attach_token_env: Option<String>,
    #[arg(long = "audit-dir", value_name = "DIR")]
    audit_dir: Option<PathBuf>,
    #[arg(long = "attach", value_name = "URI")]
    attach: Option<String>,
    #[arg(long = "bin", value_name = "PATH")]
    bin: Option<PathBuf>,
    #[arg(long = "story", value_name = "ID")]
    story: Option<String>,
    #[arg(long = "arg", value_name = "VAL")]
    arg: Vec<String>,
    #[arg(long = "gpu")]
    gpu: bool,
}

#[derive(Args, Debug)]
struct InspectArgs {
    #[command(flatten)]
    target: TargetArgs,
    #[arg(long = "max-nodes", default_value_t = 80)]
    max_nodes: usize,
    #[arg(long = "since-gen", default_value_t = 0)]
    since_gen: u64,
    #[arg(long = "diff")]
    diff: bool,
    #[arg(long = "watch")]
    watch: bool,
    #[arg(long = "json")]
    json: bool,
}

#[derive(Args, Debug)]
struct AuditArgs {
    #[command(flatten)]
    target: TargetArgs,
    #[arg(long = "items", default_value_t = 4)]
    items: usize,
    #[arg(long = "min-target-px", default_value_t = 24.0)]
    min_target_px: f32,
    #[arg(long = "dlp")]
    dlp: Option<String>,
    #[arg(long = "json")]
    json: bool,
}

#[derive(Args, Debug)]
struct CaptureArgs {
    #[command(flatten)]
    target: TargetArgs,
    /// Legacy single-backend baseline directory (mutually exclusive with `--backends`).
    #[arg(long = "baseline", value_name = "DIR")]
    baseline: Option<PathBuf>,
    /// Comma-separated backend matrix: cpu,gpu,web,sim.
    #[arg(long = "backends", value_name = "CSV")]
    backends: Option<String>,
    /// Golden root directory for `--backends` mode (defaults to `tests/goldens`).
    #[arg(
        long = "goldens-dir",
        value_name = "DIR",
        default_value = "tests/goldens"
    )]
    goldens_dir: PathBuf,
    /// Optional comma-separated scene filter for `--backends` mode.
    #[arg(long = "scenes", value_name = "CSV")]
    scenes: Option<String>,
    /// Write/update golden baselines under `--goldens-dir` instead of verifying.
    #[arg(long = "update")]
    update: bool,
    /// Optional prebuilt wasm-bindgen pkg directory for `web` backend (env fallback: `FORMA_WEB_PKG_DIR`).
    #[arg(long = "web-pkg", value_name = "DIR")]
    web_pkg: Option<PathBuf>,
    /// Target platform ID for `--backends` multi-OS goldens (e.g. `macos-aarch64`, `linux-wayland`).
    #[arg(long = "platform", value_name = "ID")]
    platform: Option<String>,
    #[arg(long = "overlay", value_name = "CSV")]
    overlay: Option<String>,
    #[arg(long = "check")]
    check: bool,
}

#[derive(Args, Debug)]
struct BenchArgs {
    #[arg(long = "runs", default_value_t = bench::MIN_RUNS)]
    runs: usize,
    #[arg(long = "items", default_value_t = 1000)]
    items: usize,
    #[arg(long = "frames", default_value_t = 24)]
    frames: usize,
    #[arg(long = "gpu")]
    gpu: bool,
    #[arg(long = "json")]
    json: bool,
    #[arg(long = "check")]
    check: bool,
    #[arg(long = "max-p95-ms")]
    max_p95_ms: Option<f64>,
    #[arg(long = "max-ttff-ms")]
    max_ttff_ms: Option<f64>,
    #[arg(long = "max-peak-rss-bytes")]
    max_peak_rss_bytes: Option<u64>,
    #[arg(long = "variable-height")]
    variable_height: bool,
}

#[derive(Args, Debug)]
struct RepoJsonArgs {
    #[arg(long = "json")]
    json: bool,
    #[arg(long = "repo", default_value = ".")]
    repo: PathBuf,
}

#[derive(Args, Debug)]
struct SizeReportArgs {
    #[arg(long = "path", value_name = "FILE")]
    path: Option<PathBuf>,
    #[arg(long = "repo", default_value = ".")]
    repo: PathBuf,
    #[arg(long = "json")]
    json: bool,
}

#[derive(Args, Debug)]
struct TestArgs {
    #[command(flatten)]
    target: TargetArgs,
    #[arg(long = "matrix-dlp")]
    matrix_dlp: bool,
    #[arg(long = "include-web")]
    include_web: bool,
    #[arg(long = "include-hmi")]
    include_hmi: bool,
    #[arg(long = "include-hc")]
    include_hc: bool,
    #[arg(long = "scale", value_name = "CSV")]
    scale: Option<String>,
    #[arg(long = "min-target-px", default_value_t = 24.0)]
    min_target_px: f32,
    #[arg(long = "max-diagnostic-chars", default_value_t = test_cmd::DEFAULT_MAX_DIAGNOSTIC_CHARS)]
    max_diagnostic_chars: usize,
    #[arg(long = "json")]
    json: bool,
}

#[derive(Args, Debug)]
struct CodegenIrArgs {
    #[arg(long = "check")]
    check: bool,
    #[arg(long = "check-widget-catalog")]
    check_widget_catalog: bool,
    #[arg(long = "repo", default_value = ".")]
    repo: PathBuf,
}

/// Render `--help` listing the supported commands and options.
#[must_use]
pub fn help_text() -> String {
    Cli::command().render_help().to_string()
}

/// Dispatch CLI arguments and return `(stdout_text, exit_code)`.
pub fn run_with_status(args: &[String]) -> Result<(String, i32), CliError> {
    if args.is_empty() {
        return Ok((help_text(), EXIT_USAGE));
    }
    let iter = std::iter::once("forma").chain(args.iter().map(String::as_str));
    let cli = match Cli::try_parse_from(iter) {
        Ok(cli) => cli,
        Err(err) => {
            return match err.kind() {
                ErrorKind::DisplayHelp | ErrorKind::DisplayVersion => {
                    Ok((err.to_string(), EXIT_OK))
                }
                ErrorKind::InvalidSubcommand => {
                    Err(CliError::usage(format!("unknown command: {err}")))
                }
                _ => Err(CliError::usage(err.to_string().trim_end().to_owned())),
            };
        }
    };
    dispatch(cli.command)
}

fn dispatch(command: Commands) -> Result<(String, i32), CliError> {
    match command {
        Commands::Mcp(McpCommand {
            sub: McpSubcommand::Serve(args),
        }) => {
            let cfg = build_mcp_serve_config(args)?;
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
        Commands::Attach(args) => attach::run(&attach::config_from_args(args)?),
        Commands::Inspect(args) => {
            let mut cfg = inspect::InspectConfig {
                diff: args.diff,
                since_gen: args.since_gen,
                watch: args.watch,
                json: args.json,
                max_nodes: args.max_nodes,
                ..inspect::InspectConfig::default()
            };
            if let Some(target) = resolve_optional_target(&args.target)? {
                cfg.target = target;
            }
            inspect::validate(&cfg).map_err(CliError::usage)?;
            let out = inspect::run_inspect(&cfg)?;
            Ok((format!("{out}\n"), EXIT_OK))
        }
        Commands::Audit(args) => {
            let mut cfg = audit::AuditConfig {
                items: args.items,
                min_target_px: args.min_target_px,
                dlp: args.dlp,
                json: args.json,
                ..audit::AuditConfig::default()
            };
            if let Some(target) = resolve_optional_target(&args.target)? {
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
        Commands::Capture(args) => match (args.baseline, args.backends) {
            (Some(_), Some(_)) => Err(CliError::usage(
                "--baseline and --backends are mutually exclusive",
            )),
            (None, None) => Err(CliError::usage("expected either --baseline or --backends")),
            (Some(baseline_dir), None) => {
                if args.update {
                    return Err(CliError::usage(
                        "--update is only supported with --backends",
                    ));
                }
                if args.scenes.is_some() || args.web_pkg.is_some() || args.platform.is_some() {
                    return Err(CliError::usage(
                        "--scenes, --web-pkg, and --platform are only supported with --backends",
                    ));
                }
                let overlays = match args.overlay.as_deref() {
                    Some(raw) => capture::parse_overlay_csv(raw)?,
                    None => Vec::new(),
                };
                let mut cfg = capture::CaptureConfig {
                    baseline_dir,
                    check: args.check,
                    overlays,
                    ..capture::CaptureConfig::default()
                };
                if let Some(target) = resolve_optional_target(&args.target)? {
                    cfg.target = target;
                }
                capture::run_capture(&cfg)
            }
            (None, Some(backends_raw)) => {
                if args.update && args.check {
                    return Err(CliError::usage(
                        "--update and --check are mutually exclusive",
                    ));
                }
                if !args.update && !args.check {
                    return Err(CliError::usage(
                        "--backends requires either --check or --update",
                    ));
                }
                if args.overlay.is_some() {
                    return Err(CliError::usage(
                        "--overlay is not supported with --backends",
                    ));
                }
                if resolve_optional_target(&args.target)?.is_some() {
                    return Err(CliError::usage(
                        "--target/--story is not supported with --backends",
                    ));
                }
                let backends = capture::parse_backends_csv(&backends_raw)?;
                let scenes = match args.scenes.as_deref() {
                    Some(raw) => capture::parse_scenes_csv(raw)?,
                    None => Vec::new(),
                };
                let platform = match args.platform.as_deref() {
                    Some(raw) => Some(capture::validate_platform_id(raw)?),
                    None => None,
                };
                let cfg = capture::BackendCaptureConfig {
                    backends,
                    scenes,
                    goldens_dir: args.goldens_dir,
                    update: args.update,
                    web_pkg: args.web_pkg,
                    platform,
                };
                capture::run_capture_backends(&cfg)
            }
        },
        Commands::Bench(args) => {
            let cfg = bench::BenchConfig {
                runs: args.runs,
                items: args.items,
                frames: args.frames,
                gpu: args.gpu,
                json: args.json,
                check: args.check,
                max_p95_ms: args.max_p95_ms,
                max_ttff_ms: args.max_ttff_ms,
                max_peak_rss_bytes: args.max_peak_rss_bytes,
                variable_height: args.variable_height,
            };
            bench::validate(&cfg).map_err(CliError::usage)?;
            let report =
                bench::run_bench(&cfg).map_err(|e| CliError::new(EXIT_GATE, e.to_string()))?;
            let text = if cfg.json {
                format!(
                    "{}\n",
                    bench::render_json(&report)
                        .map_err(|e| CliError::new(EXIT_GATE, e.to_string()))?
                )
            } else {
                bench::render_text(&report)
            };
            if cfg.check
                && report.peak_rss_bytes.is_none()
                && !cfg!(any(target_os = "linux", target_os = "macos", windows))
            {
                eprintln!(
                    "forma: note: peak_rss_bytes unavailable on platform ({})",
                    std::env::consts::OS
                );
            }
            if let Err(msg) = bench::check_thresholds(&cfg, &report) {
                eprintln!("forma: {msg}");
                return Ok((text, EXIT_GATE));
            }
            Ok((text, EXIT_OK))
        }
        Commands::ArchLint(args) => {
            let report = arch_lint::run_arch_lint(&args.repo)
                .map_err(|e| CliError::new(EXIT_IO, e.to_string()))?;
            let code = if report.violations.is_empty() {
                EXIT_OK
            } else {
                EXIT_GATE
            };
            let text = if args.json {
                format!(
                    "{}\n",
                    arch_lint::render_json(&report)
                        .map_err(|e| CliError::new(EXIT_IO, e.to_string()))?
                )
            } else {
                arch_lint::render_text(&report)
            };
            Ok((text, code))
        }
        Commands::SizeReport(args) => {
            let cfg = size_report::SizeReportConfig {
                path: args.path,
                repo_root: args.repo,
                json: args.json,
            };
            let report = size_report::run_size_report(&cfg)
                .map_err(|e| CliError::new(EXIT_IO, e.to_string()))?;
            let text = if cfg.json {
                format!(
                    "{}\n",
                    size_report::render_json(&report)
                        .map_err(|e| CliError::new(EXIT_IO, e.to_string()))?
                )
            } else {
                size_report::render_text(&report)
            };
            Ok((text, EXIT_OK))
        }
        Commands::New(args) => {
            let cfg = scaffold::config_from_args(args)?;
            let out = scaffold::run_scaffold(&cfg)?;
            Ok((out, EXIT_OK))
        }
        Commands::Dev(args) => {
            let cfg = dev::config_from_args(args)?;
            let banner = dev::format_startup_banner(&cfg);
            eprint!("{banner}");
            let (_, code) = dev::run_dev(&cfg)?;
            Ok((banner, code.max(EXIT_OK)))
        }
        Commands::Add(args) => {
            let opts = recipe::options_from_args(args)?;
            recipe::run_add(&opts)
        }
        Commands::Test(args) => {
            let scales = match args.scale.as_deref() {
                Some(raw) => test_cmd::parse_scales_csv(raw)?,
                None => test_cmd::TestConfig::default().scales,
            };
            let mut cfg = test_cmd::TestConfig {
                matrix_dlp: args.matrix_dlp,
                include_web: args.include_web,
                include_hmi: args.include_hmi,
                include_hc: args.include_hc,
                scales,
                min_target_px: args.min_target_px,
                json: args.json,
                max_diagnostic_chars: args.max_diagnostic_chars,
                target: None,
            };
            if let Some(target) = resolve_optional_target(&args.target)? {
                cfg.target = Some(target);
            }
            test_cmd::validate(&cfg).map_err(CliError::usage)?;
            let outcome =
                test_cmd::run_test(&cfg).map_err(|e| CliError::new(EXIT_IO, e.to_string()))?;
            let code = if outcome.passed { EXIT_OK } else { EXIT_GATE };
            Ok((format!("{}\n", outcome.text), code))
        }
        Commands::CodegenIr(args) => match (args.check, args.check_widget_catalog) {
            (false, true) => codegen_ir::run_check_widget_catalog(&args.repo),
            (true, true) => {
                let (ir_out, ir_code) = codegen_ir::run_codegen_ir(&args.repo, true)?;
                let (cat_out, cat_code) = codegen_ir::run_check_widget_catalog(&args.repo)?;
                Ok((format!("{ir_out}{cat_out}"), ir_code.max(cat_code)))
            }
            (check, false) => codegen_ir::run_codegen_ir(&args.repo, check),
        },
        Commands::BakeFont(args) => bake_font::run_bake_font(&args),
        Commands::ExportOhosIntents(args) => ohos_intents::run_export_ohos_intents(&args),
    }
}

fn build_mcp_serve_config(args: McpServeArgs) -> Result<mcp_serve::McpServeConfig, CliError> {
    let mut cfg = mcp_serve::McpServeConfig {
        audit_dir: args.audit_dir,
        token_env: args.token_env.clone(),
        gpu: args.gpu,
        ..mcp_serve::McpServeConfig::default()
    };
    if let Some(raw_transport) = args.transport.as_deref() {
        cfg.transport = mcp_serve::parse_transport(raw_transport)?;
    }
    if let Some(raw_profile) = args.profile.as_deref() {
        cfg.profile = Some(mcp_serve::parse_profile(raw_profile)?);
    }
    if let Some(http_addr) = args.http {
        cfg.transport = McpTransportKind::Http;
        cfg.http_addr = http_addr;
    }
    let has_target = args.attach.is_some() || args.bin.is_some() || args.story.is_some();
    let forwarded_token_env = if args.attach_token_env.is_some() {
        args.attach_token_env
    } else if cfg.transport == McpTransportKind::Stdio && has_target {
        args.token_env
    } else {
        None
    };
    let target_args = TargetArgs {
        attach: args.attach,
        bin: args.bin,
        story: args.story,
        token_env: forwarded_token_env,
        arg: args.arg,
    };
    if let Some(target) = resolve_optional_target(&target_args)? {
        cfg.target = target;
    }
    Ok(cfg)
}

/// Parse arguments for `forma mcp serve` (after the `serve` subcommand keyword).
#[cfg(test)]
pub(crate) fn parse_mcp_serve_args(args: &[String]) -> Result<mcp_serve::McpServeConfig, CliError> {
    #[derive(Parser)]
    #[command(no_binary_name = true)]
    struct Wrapper {
        #[command(flatten)]
        args: McpServeArgs,
    }

    let parsed = Wrapper::try_parse_from(args)
        .map_err(|err| CliError::usage(err.to_string().trim_end().to_owned()))?;
    build_mcp_serve_config(parsed.args)
}

#[cfg(test)]
#[allow(clippy::unwrap_used, clippy::expect_used)]
mod tests {
    use attach::AttachTarget;

    use super::*;

    #[test]
    fn help_lists_all_commands_and_unknown_exits_two() {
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
            "export-ohos-intents",
        ] {
            assert!(help.contains(cmd), "help missing `{cmd}`:\n{help}");
        }
        let (ver, ver_code) = run_with_status(&["--version".into()]).unwrap();
        assert_eq!(ver_code, EXIT_OK);
        assert!(ver.contains("forma"), "{ver}");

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

    #[test]
    fn codegen_ir_supports_check_widget_catalog_flag_and_combined_mode() {
        let help = help_text();
        assert!(help.contains("codegen-ir"), "{help}");

        let (ir_help, ir_help_code) =
            run_with_status(&["codegen-ir".into(), "--help".into()]).unwrap();
        assert_eq!(ir_help_code, EXIT_OK);
        assert!(ir_help.contains("--check-widget-catalog"), "{ir_help}");

        // Combined mode propagates EXIT_GATE (max) on an empty temp repo without writing files.
        let dir =
            std::env::temp_dir().join(format!("forma-cli-catalog-flag-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let err = run_with_status(&[
            "codegen-ir".into(),
            "--check".into(),
            "--check-widget-catalog".into(),
            "--repo".into(),
            dir.to_string_lossy().into_owned(),
        ])
        .unwrap_err();
        assert_eq!(err.code, EXIT_IO, "{}", err.message);
        let _ = std::fs::remove_dir_all(&dir);

        // Combined mode succeeds with EXIT_OK (max(0, 0)) on the aligned workspace root.
        let repo_root = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../..");
        let (ok_out, ok_code) = run_with_status(&[
            "codegen-ir".into(),
            "--check".into(),
            "--check-widget-catalog".into(),
            "--repo".into(),
            repo_root.to_string_lossy().into_owned(),
        ])
        .unwrap();
        assert_eq!(ok_code, EXIT_OK, "{ok_out}");
        assert!(ok_out.contains("codegen-ir --check OK"), "{ok_out}");
        assert!(
            ok_out.contains("codegen-ir --check-widget-catalog OK"),
            "{ok_out}"
        );
    }
}
