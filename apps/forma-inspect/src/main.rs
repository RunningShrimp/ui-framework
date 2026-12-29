//! Binary entry point for `Forma-Inspect` (`--self-mcp`, `--attach`, `--export-bundle`, headless demo).

#![forbid(unsafe_code)]

use std::path::PathBuf;
use std::process::ExitCode;

use forma_inspect::client::{InspectClient, LoopbackMcpClient, parse_endpoint_uri};
use forma_inspect::domain::{
    DiagnosticBundleInput, build_diagnostic_bundle, guard_clipboard_size, verify_journal_jsonl,
    wrap_untrusted_state,
};
use forma_inspect::ui::{InspectAppState, mount_inspect_app};
use forma_kernel::{FormaError, ReactiveGraph};
use forma_layout::Size;
use forma_runtime::FrameEngine;

const DEFAULT_WIDTH: f32 = 1280.0;
const DEFAULT_HEIGHT: f32 = 800.0;

#[derive(Debug, Default)]
struct CliOptions {
    self_mcp: Option<String>,
    max_polls: Option<usize>,
    attach: Option<String>,
    tool: Option<String>,
    args_json: String,
    export_bundle: Option<PathBuf>,
    verify_journal: Option<PathBuf>,
    width: f32,
    height: f32,
    headless_demo: bool,
    help: bool,
}

fn parse_cli(args: impl IntoIterator<Item = String>) -> Result<CliOptions, FormaError> {
    let mut opts = CliOptions {
        args_json: String::from("{}"),
        width: DEFAULT_WIDTH,
        height: DEFAULT_HEIGHT,
        ..CliOptions::default()
    };
    let mut iter = args.into_iter();
    while let Some(arg) = iter.next() {
        match arg.as_str() {
            "-h" | "--help" => opts.help = true,
            "--headless-demo" => opts.headless_demo = true,
            "--self-mcp" => {
                let addr = iter.next().unwrap_or_else(|| String::from("127.0.0.1:0"));
                opts.self_mcp = Some(addr);
            }
            "--max-polls" => {
                let raw = need_value(&mut iter, "--max-polls")?;
                opts.max_polls =
                    Some(
                        raw.parse::<usize>()
                            .map_err(|err| FormaError::InvalidOperation {
                                reason: format!("invalid --max-polls `{raw}`: {err}"),
                            })?,
                    );
            }
            "--attach" => opts.attach = Some(need_value(&mut iter, "--attach")?),
            "--tool" => opts.tool = Some(need_value(&mut iter, "--tool")?),
            "--args" => opts.args_json = need_value(&mut iter, "--args")?,
            "--export-bundle" => {
                opts.export_bundle = Some(PathBuf::from(need_value(&mut iter, "--export-bundle")?));
            }
            "--verify-journal" => {
                opts.verify_journal =
                    Some(PathBuf::from(need_value(&mut iter, "--verify-journal")?));
            }
            "--width" => {
                let raw = need_value(&mut iter, "--width")?;
                opts.width = parse_dim(&raw, "--width")?;
            }
            "--height" => {
                let raw = need_value(&mut iter, "--height")?;
                opts.height = parse_dim(&raw, "--height")?;
            }
            other => {
                return Err(FormaError::InvalidOperation {
                    reason: format!("unknown flag `{other}` (use --help)"),
                });
            }
        }
    }
    Ok(opts)
}

fn need_value(iter: &mut impl Iterator<Item = String>, flag: &str) -> Result<String, FormaError> {
    iter.next().ok_or_else(|| FormaError::InvalidOperation {
        reason: format!("missing value for `{flag}`"),
    })
}

fn parse_dim(raw: &str, flag: &str) -> Result<f32, FormaError> {
    let v = raw
        .parse::<f32>()
        .map_err(|err| FormaError::InvalidOperation {
            reason: format!("invalid {flag} `{raw}`: {err}"),
        })?;
    if !v.is_finite() || v < 320.0 {
        return Err(FormaError::InvalidOperation {
            reason: format!("{flag} must be finite and >= 320.0"),
        });
    }
    Ok(v)
}

fn print_usage() {
    println!(
        "forma-inspect — self-inspectable MCP & AI Agent debugger (SPEC-V3-05-R1)\n\
         Usage:\n\
           forma-inspect [--headless-demo] [--width DP] [--height DP]\n\
           forma-inspect --self-mcp <127.0.0.1:PORT> [--max-polls N]\n\
           forma-inspect --attach <self|http://127.0.0.1:PORT|unix:///path> [--tool NAME] [--args JSON]\n\
           forma-inspect --export-bundle <OUT_PATH>\n\
           forma-inspect --verify-journal <JSONL_PATH>"
    );
}

fn run_headless_demo(width: f32, height: f32) -> Result<String, FormaError> {
    let mut state = InspectAppState::demo()?;
    state.viewport_width = width;
    state.viewport_height = height;
    let mut engine = FrameEngine::new(Size { width, height });
    let graph = ReactiveGraph::new();
    let mounted = mount_inspect_app(&mut engine, &state)?;
    let _report = engine.tick(&graph, mounted.root)?;

    #[cfg(feature = "mcp")]
    let (anchors, tokens, violations) = {
        let snap =
            forma_ax::render_compact_from(engine.tree(), engine.ax(), None, |n| engine.hit_rect(n));
        let report = forma_ax::audit(&engine);
        (
            snap.selected,
            snap.token_estimate(),
            report.violations.len(),
        )
    };
    #[cfg(not(feature = "mcp"))]
    let (anchors, tokens, violations) = (mounted.semantics.len() as u32, 0u32, 0usize);

    Ok(format!(
        "forma-inspect headless OK | mode={:?} | anchors={anchors} | tokens={tokens} | ei_violations={violations}",
        state.responsive_mode()
    ))
}

fn run_export_bundle(out_path: &PathBuf) -> Result<String, FormaError> {
    let state = InspectAppState::demo()?;
    let mut diff = String::new();
    for root in &state.tree_roots {
        diff.push_str(&format!(
            "{} {}: {}\n",
            root.diff.badge(),
            root.eid,
            root.name
        ));
        for child in &root.children {
            diff.push_str(&format!(
                "  {} {}: {}\n",
                child.diff.badge(),
                child.eid,
                child.name
            ));
        }
    }
    let bundle = build_diagnostic_bundle(&DiagnosticBundleInput {
        target_label: state.session.active_target.display_label(),
        compact_diff: diff,
        violations: state.ergonomic_issues.clone(),
        log_tail: state.log_ring.tail(12),
        journal: state.journal_summary.clone(),
        cropped_png_base64: None,
    });
    guard_clipboard_size(&bundle.json)?;
    if let Some(parent) = out_path.parent()
        && !parent.as_os_str().is_empty()
    {
        std::fs::create_dir_all(parent).map_err(|err| FormaError::InvalidOperation {
            reason: format!("create output dir failed: {err}"),
        })?;
    }
    let is_md = out_path
        .extension()
        .and_then(|e| e.to_str())
        .is_some_and(|e| e.eq_ignore_ascii_case("md"));
    let content = if is_md {
        &bundle.markdown
    } else {
        &bundle.json
    };
    std::fs::write(out_path, content).map_err(|err| FormaError::InvalidOperation {
        reason: format!("write bundle {} failed: {err}", out_path.display()),
    })?;
    Ok(format!(
        "exported {} ({} tokens, truncated={})",
        out_path.display(),
        bundle.estimated_tokens,
        bundle.truncated
    ))
}

fn run_verify_journal(path: &PathBuf) -> Result<(String, bool), FormaError> {
    let text = std::fs::read_to_string(path).map_err(|err| FormaError::InvalidOperation {
        reason: format!("read journal {} failed: {err}", path.display()),
    })?;
    let summary = verify_journal_jsonl(&text);
    let msg = if summary.intact {
        format!(
            "journal OK | checked={} | head={}",
            summary.checked_records, summary.head_hash_hex
        )
    } else {
        format!(
            "journal BROKEN at line {} | reason={}",
            summary.broken_at_line.unwrap_or(0),
            summary.reason.as_deref().unwrap_or("unknown")
        )
    };
    Ok((msg, summary.intact))
}

fn run_attach(uri: &str, tool: Option<&str>, args_json: &str) -> Result<String, FormaError> {
    let endpoint = parse_endpoint_uri(uri, None)?;
    let mut client = LoopbackMcpClient::new();
    client.connect(&endpoint)?;
    let raw = if let Some(name) = tool {
        client.call_tool(name, args_json)?
    } else {
        client.inspect_tree()?
    };
    client.disconnect();
    Ok(wrap_untrusted_state(&raw))
}

/// Resolve required non-empty Bearer token for `--self-mcp` (fails closed when missing/blank).
#[cfg(any(feature = "mcp", test))]
fn resolve_self_mcp_token(raw: Option<&str>) -> Result<String, FormaError> {
    let Some(tok) = raw else {
        return Err(FormaError::CapabilityDenied {
            extension: String::from("forma-inspect"),
            reason: String::from(
                "FORMA_ATTACH_TOKEN must be set to a non-empty value for --self-mcp",
            ),
        });
    };
    let trimmed = tok.trim();
    if trimmed.is_empty() {
        return Err(FormaError::CapabilityDenied {
            extension: String::from("forma-inspect"),
            reason: String::from("FORMA_ATTACH_TOKEN cannot be empty or whitespace for --self-mcp"),
        });
    }
    if trimmed.bytes().any(|b| b == b'\r' || b == b'\n') {
        return Err(FormaError::CapabilityDenied {
            extension: String::from("forma-inspect"),
            reason: String::from("FORMA_ATTACH_TOKEN must not contain CR/LF characters"),
        });
    }
    Ok(trimmed.to_owned())
}

#[cfg(feature = "mcp")]
fn run_self_mcp(
    addr_str: &str,
    max_polls: Option<usize>,
    width: f32,
    height: f32,
) -> Result<(), FormaError> {
    use std::time::{Duration, Instant};

    forma_inspect::domain::validate_loopback_addr(addr_str)?;
    let (_, port_str) = addr_str
        .rsplit_once(':')
        .ok_or_else(|| FormaError::InvalidOperation {
            reason: format!("missing port in `{addr_str}`"),
        })?;
    let port: u16 = port_str
        .parse()
        .map_err(|err| FormaError::InvalidOperation {
            reason: format!("invalid port `{port_str}` in `{addr_str}`: {err}"),
        })?;
    let env_token = std::env::var("FORMA_ATTACH_TOKEN").ok();
    let token = resolve_self_mcp_token(env_token.as_deref())?;

    let mut state = InspectAppState::demo()?;
    state.viewport_width = width;
    state.viewport_height = height;
    let mut engine = FrameEngine::new(Size { width, height });
    let graph = ReactiveGraph::new();
    let mounted = mount_inspect_app(&mut engine, &state)?;
    let _ = engine.tick(&graph, mounted.root)?;

    let mut host = forma_inspect::self_ax::SelfAxHost::start_loopback(port, &token)?;
    if let Some(bound) = host.tcp_addr() {
        println!("self-mcp listening on http://{bound} (authenticated via FORMA_ATTACH_TOKEN)");
    }
    let started = Instant::now();
    let mut polls = 0usize;
    loop {
        let _ = host.poll_once(&graph, &mut engine, mounted.root, &mut state.hitl_ledger)?;
        let elapsed_ns = started.elapsed().as_nanos() as u64;
        let _ = host.emit_if_changed(&engine, polls as u64, elapsed_ns);
        polls = polls.saturating_add(1);
        if max_polls.is_some_and(|limit| polls >= limit) {
            break;
        }
        std::thread::sleep(Duration::from_millis(16));
    }
    Ok(())
}

#[cfg(not(feature = "mcp"))]
fn run_self_mcp(
    _addr_str: &str,
    _max_polls: Option<usize>,
    _width: f32,
    _height: f32,
) -> Result<(), FormaError> {
    Err(FormaError::CapabilityDenied {
        extension: String::from("forma-inspect"),
        reason: String::from("self-mcp requires `--features mcp`"),
    })
}

fn dispatch(opts: &CliOptions) -> Result<ExitCode, FormaError> {
    if opts.help {
        print_usage();
        return Ok(ExitCode::SUCCESS);
    }
    if let Some(addr) = opts.self_mcp.as_deref() {
        run_self_mcp(addr, opts.max_polls, opts.width, opts.height)?;
        return Ok(ExitCode::SUCCESS);
    }
    if let Some(uri) = opts.attach.as_deref() {
        let out = run_attach(uri, opts.tool.as_deref(), &opts.args_json)?;
        println!("{out}");
        return Ok(ExitCode::SUCCESS);
    }
    if let Some(path) = opts.export_bundle.as_ref() {
        let out = run_export_bundle(path)?;
        println!("{out}");
        return Ok(ExitCode::SUCCESS);
    }
    if let Some(path) = opts.verify_journal.as_ref() {
        let (msg, intact) = run_verify_journal(path)?;
        println!("{msg}");
        return Ok(if intact {
            ExitCode::SUCCESS
        } else {
            ExitCode::FAILURE
        });
    }
    let summary = run_headless_demo(opts.width, opts.height)?;
    println!("{summary}");
    Ok(ExitCode::SUCCESS)
}

fn main() -> ExitCode {
    match parse_cli(std::env::args().skip(1)).and_then(|opts| dispatch(&opts)) {
        Ok(code) => code,
        Err(err) => {
            eprintln!("forma-inspect error: {err:?}");
            ExitCode::FAILURE
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn self_mcp_token_fails_closed_when_unset_blank_or_crlf() {
        assert!(resolve_self_mcp_token(None).is_err());
        assert!(resolve_self_mcp_token(Some("")).is_err());
        assert!(resolve_self_mcp_token(Some("   \t ")).is_err());
        assert!(resolve_self_mcp_token(Some("tok\r\ninjected")).is_err());
        assert_eq!(
            resolve_self_mcp_token(Some("  secret-token-123  "))
                .ok()
                .as_deref(),
            Some("secret-token-123")
        );
    }
}
