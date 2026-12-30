//! Binary entry point for `Forma-Inspect` (`--gui`, `--self-mcp`, `--attach`, `--export-bundle`, headless demo).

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
const MIN_WINDOW_DIM: u32 = 320;
const MAX_DIM: f32 = 16_384.0;

#[derive(Debug, Default)]
struct CliOptions {
    self_mcp: Option<String>,
    max_polls: Option<usize>,
    attach: Option<String>,
    tool: Option<String>,
    args_json: String,
    export_bundle: Option<PathBuf>,
    verify_journal: Option<PathBuf>,
    width: Option<f32>,
    height: Option<f32>,
    gui: bool,
    headless_demo: bool,
    help: bool,
}

fn parse_cli(args: impl IntoIterator<Item = String>) -> Result<CliOptions, FormaError> {
    let mut opts = CliOptions {
        args_json: String::from("{}"),
        ..CliOptions::default()
    };
    let mut iter = args.into_iter();
    while let Some(arg) = iter.next() {
        match arg.as_str() {
            "-h" | "--help" => opts.help = true,
            "--gui" => opts.gui = true,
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
                opts.width = Some(parse_dim(&raw, "--width")?);
            }
            "--height" => {
                let raw = need_value(&mut iter, "--height")?;
                opts.height = Some(parse_dim(&raw, "--height")?);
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
    if !v.is_finite() || !(MIN_WINDOW_DIM as f32..=MAX_DIM).contains(&v) {
        return Err(FormaError::InvalidOperation {
            reason: format!("{flag} must be finite and in {MIN_WINDOW_DIM}.0..={MAX_DIM}"),
        });
    }
    Ok(v)
}

fn print_usage() {
    println!(
        "forma-inspect — self-inspectable MCP & AI Agent debugger (SPEC-V3-05-R1)\n\
         Usage:\n\
           forma-inspect [--headless-demo] [--width DP] [--height DP]\n\
           forma-inspect --gui [--self-mcp <127.0.0.1:PORT> [--max-polls N]] [--width DP] [--height DP]\n\
           forma-inspect --self-mcp <127.0.0.1:PORT> [--max-polls N]\n\
           forma-inspect --attach <self|http://127.0.0.1:PORT|unix:///path> [--tool NAME] [--args JSON]\n\
           forma-inspect --export-bundle <OUT_PATH>\n\
           forma-inspect --verify-journal <JSONL_PATH>"
    );
}

fn backend_label(kind: forma_kernel::BackendKind) -> &'static str {
    match kind {
        forma_kernel::BackendKind::WgpuGpu => "wgpu_gpu",
        forma_kernel::BackendKind::VelloCpuHeadless => "cpu",
        forma_kernel::BackendKind::Custom => "custom",
    }
}

fn current_rss_mb() -> f32 {
    if !cfg!(any(target_os = "linux", target_os = "android")) {
        return 0.0;
    }
    let Ok(text) = std::fs::read_to_string("/proc/self/smaps_rollup") else {
        return 0.0;
    };
    let Some(kib) = text
        .lines()
        .find(|line| line.starts_with("Rss:"))
        .and_then(|line| line.split_whitespace().nth(1))
        .and_then(|v| v.parse::<f64>().ok())
    else {
        return 0.0;
    };
    (kib / 1024.0) as f32
}

fn sync_engine_telemetry(engine: &FrameEngine, state: &mut InspectAppState) {
    let mem = engine.memory_watermark();
    state.session.frame_ms = engine.telemetry().frame_last_ns() as f32 / 1_000_000.0;
    state.session.rss_mb = current_rss_mb();
    state.session.gpu_bytes = mem.gpu_bytes.unwrap_or(0);
    state.session.backend = backend_label(mem.backend).to_owned();
    state.session.profiler = engine.profiler_snapshot();
    state.session.node_count = engine.ax().len();
    #[cfg(feature = "mcp")]
    {
        let snap =
            forma_ax::render_compact_from(engine.tree(), engine.ax(), None, |n| engine.hit_rect(n));
        state.session.tokens_used = snap.token_estimate();
    }
}

fn run_headless_demo(width: f32, height: f32) -> Result<String, FormaError> {
    let mut state = InspectAppState::demo()?;
    state.viewport_width = width;
    state.viewport_height = height;
    let mut engine = FrameEngine::new(Size { width, height });
    let graph = ReactiveGraph::new();
    let mounted = mount_inspect_app(&mut engine, &state)?;
    let _report = engine.tick(&graph, mounted.root)?;
    sync_engine_telemetry(&engine, &mut state);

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
        "forma-inspect headless OK | mode={:?} | anchors={anchors} | tokens={tokens} | ei_violations={violations} | frame_ms={:.3} | backend={} | gpu_bytes={} | reactive_evals={} | render_batches={} | draw_calls={}",
        state.responsive_mode(),
        state.session.frame_ms,
        state.session.backend,
        state.session.gpu_bytes,
        state.session.profiler.reactive_eval_count,
        state.session.profiler.render_batches,
        state.session.profiler.draw_calls,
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
fn start_self_ax_host(addr_str: &str) -> Result<forma_inspect::self_ax::SelfAxHost, FormaError> {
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
    let host = forma_inspect::self_ax::SelfAxHost::start_loopback(port, &token)?;
    if let Some(bound) = host.tcp_addr() {
        println!("self-mcp listening on http://{bound} (authenticated via FORMA_ATTACH_TOKEN)");
    }
    Ok(host)
}

#[cfg(feature = "mcp")]
fn run_self_mcp(
    addr_str: &str,
    max_polls: Option<usize>,
    width: f32,
    height: f32,
) -> Result<(), FormaError> {
    use std::time::{Duration, Instant};

    let mut host = start_self_ax_host(addr_str)?;

    let mut state = InspectAppState::demo()?;
    state.viewport_width = width;
    state.viewport_height = height;
    let mut engine = FrameEngine::new(Size { width, height });
    let graph = ReactiveGraph::new();
    let mounted = mount_inspect_app(&mut engine, &state)?;
    let _ = engine.tick(&graph, mounted.root)?;
    sync_engine_telemetry(&engine, &mut state);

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

#[cfg(any(
    test,
    target_os = "macos",
    target_os = "windows",
    all(
        target_os = "linux",
        not(target_env = "ohos"),
        feature = "linux-wayland"
    )
))]
mod inspect_gui {
    use forma_inspect::ui::overlay_pane::active_layer_summary;
    use forma_inspect::ui::{InspectAppState, mount_inspect_app};
    use forma_kernel::{FormaError, NodeId, PixelBuffer, ReactiveGraph, Role};
    use forma_layout::Size;
    use forma_render::CpuBackend;
    use forma_runtime::FrameEngine;
    use forma_rust_dsl::Mounted;

    use crate::{MAX_DIM, MIN_WINDOW_DIM, sync_engine_telemetry};

    #[cfg(feature = "mcp")]
    type OverlayTag = (String, [i32; 4], bool);

    #[derive(Default)]
    struct TelemetryLabelIds {
        overlay_frame: Option<NodeId>,
        status_frame: Option<NodeId>,
        status_rss: Option<NodeId>,
        status_nodes: Option<NodeId>,
        status_tokens: Option<NodeId>,
        status_backend_gpu: Option<NodeId>,
        profiler_backend_gpu: Option<NodeId>,
        profiler_reactive: Option<NodeId>,
        profiler_render: Option<NodeId>,
    }

    impl TelemetryLabelIds {
        fn resolve(engine: &FrameEngine) -> Self {
            let mut ids = Self::default();
            engine.leaf_texts().for_each(|node, leaf| {
                let text = leaf.content.as_str();
                if text.starts_with("Frame ") && text.contains(" | ") {
                    ids.overlay_frame = Some(node);
                } else if text.starts_with("Frame ") {
                    ids.status_frame = Some(node);
                } else if text.starts_with("RSS ") {
                    ids.status_rss = Some(node);
                } else if text.starts_with("Nodes ") {
                    ids.status_nodes = Some(node);
                } else if text.starts_with("Tokens ") {
                    ids.status_tokens = Some(node);
                } else if text.contains(" GPU ") && text.ends_with('B') {
                    ids.status_backend_gpu = Some(node);
                } else if text.starts_with("Backend: ") {
                    ids.profiler_backend_gpu = Some(node);
                } else if text.starts_with("Reactive: ") {
                    ids.profiler_reactive = Some(node);
                } else if text.starts_with("Render: ") {
                    ids.profiler_render = Some(node);
                }
            });
            ids
        }
    }

    fn backend_dims(width: u32, height: u32) -> (u16, u16) {
        let bw = u16::try_from(width.max(1)).unwrap_or(u16::MAX);
        let bh = u16::try_from(height.max(1)).unwrap_or(u16::MAX);
        (bw, bh)
    }

    pub(super) fn resolve_dim(explicit: Option<f32>, env_raw: Option<&str>, fallback: u32) -> u32 {
        let max_dim = MAX_DIM as u32;
        if let Some(v) = explicit {
            return (v.round() as u32).clamp(MIN_WINDOW_DIM, max_dim);
        }
        env_raw
            .and_then(|raw| raw.parse::<u32>().ok())
            .map(|v| v.clamp(MIN_WINDOW_DIM, max_dim))
            .unwrap_or(fallback)
    }

    /// Persistent `FrameEngine` + `CpuBackend` session for interactive `Forma-Inspect` GUI frames.
    pub(super) struct InspectGuiSession {
        state: InspectAppState,
        engine: FrameEngine,
        mounted: Mounted,
        graph: ReactiveGraph,
        telemetry_labels: TelemetryLabelIds,
        width: u32,
        height: u32,
    }

    impl InspectGuiSession {
        pub(super) fn mount(width: u32, height: u32) -> Result<Self, FormaError> {
            let max_dim = MAX_DIM as u32;
            let width = width.clamp(1, max_dim);
            let height = height.clamp(1, max_dim);
            let mut state = InspectAppState::demo()?;
            state.viewport_width = width as f32;
            state.viewport_height = height as f32;
            let mut engine = FrameEngine::new(Size {
                width: width as f32,
                height: height as f32,
            });
            let (bw, bh) = backend_dims(width, height);
            engine.set_backend(Box::new(CpuBackend::new(bw, bh)));
            let mounted = mount_inspect_app(&mut engine, &state)?;
            let graph = ReactiveGraph::new();
            let _ = engine.tick(&graph, mounted.root)?;
            let telemetry_labels = TelemetryLabelIds::resolve(&engine);
            let mut session = Self {
                state,
                engine,
                mounted,
                graph,
                telemetry_labels,
                width,
                height,
            };
            session.sync_live_telemetry();
            if session.apply_telemetry_labels() {
                // Rasterize updated live labels without overwriting primary-frame metrics.
                let _ = session.engine.tick(&session.graph, session.mounted.root)?;
            }
            Ok(session)
        }

        fn sync_live_telemetry(&mut self) {
            sync_engine_telemetry(&self.engine, &mut self.state);
        }

        fn apply_telemetry_labels(&mut self) -> bool {
            let s = &self.state.session;
            let updates = [
                (
                    self.telemetry_labels.overlay_frame,
                    format!(
                        "Frame {:.1} ms | {}x{} | layers: {}",
                        s.frame_ms,
                        self.state.viewport_width as u32,
                        self.state.viewport_height as u32,
                        active_layer_summary(self.state.overlays),
                    ),
                ),
                (
                    self.telemetry_labels.status_frame,
                    format!("Frame {:.1}ms", s.frame_ms),
                ),
                (
                    self.telemetry_labels.status_rss,
                    format!("RSS {:.1}MB", s.rss_mb),
                ),
                (
                    self.telemetry_labels.status_nodes,
                    format!("Nodes {}/{}", s.node_count, s.node_budget),
                ),
                (
                    self.telemetry_labels.status_tokens,
                    format!("Tokens {}/{}", s.tokens_used, s.token_budget),
                ),
                (
                    self.telemetry_labels.status_backend_gpu,
                    format!("{} GPU {}B", s.backend, s.gpu_bytes),
                ),
                (
                    self.telemetry_labels.profiler_backend_gpu,
                    format!("Backend: {} | GPU: {} B", s.backend, s.gpu_bytes),
                ),
                (
                    self.telemetry_labels.profiler_reactive,
                    format!(
                        "Reactive: {} evals / {} us",
                        s.profiler.reactive_eval_count, s.profiler.reactive_duration_us
                    ),
                ),
                (
                    self.telemetry_labels.profiler_render,
                    format!(
                        "Render: {} batches / {} draws",
                        s.profiler.render_batches, s.profiler.draw_calls
                    ),
                ),
            ];
            let mut changed = false;
            for (slot, next_text) in updates {
                let Some(node) = slot else {
                    continue;
                };
                let style = self.engine.leaf_text(node).and_then(|leaf| {
                    (leaf.content != next_text).then_some((
                        leaf.font_size,
                        leaf.weight,
                        leaf.line_height_px,
                    ))
                });
                if let Some((font_size, weight, line_height_px)) = style {
                    self.engine.set_leaf_text(
                        node,
                        next_text.clone(),
                        font_size,
                        weight,
                        line_height_px,
                    );
                    let _ = self.engine.register_ax(node, Role::Text, next_text);
                    changed = true;
                }
            }
            changed
        }

        pub(super) fn render_frame(&mut self) -> Result<PixelBuffer, FormaError> {
            let _ = self.engine.tick(&self.graph, self.mounted.root)?;
            self.sync_live_telemetry();
            if self.apply_telemetry_labels() {
                // Rasterize updated live labels without overwriting primary-frame metrics.
                let _ = self.engine.tick(&self.graph, self.mounted.root)?;
            }
            self.engine.readback_rgba(None)
        }

        #[cfg(feature = "mcp")]
        fn collect_overlay_inputs(&self) -> (Vec<[i32; 4]>, Vec<OverlayTag>) {
            let snap =
                forma_ax::render_compact_from(self.engine.tree(), self.engine.ax(), None, |n| {
                    self.engine.hit_rect(n)
                });
            let mut hit_rects = Vec::new();
            let mut tags = Vec::new();
            for entry in snap.nodes {
                if let Some(rect) = self.engine.hit_rect(entry.node)
                    && rect[2] > 0
                    && rect[3] > 0
                {
                    let missing_name = entry.name.trim().is_empty();
                    hit_rects.push(rect);
                    tags.push((format!("@e{}", entry.eid), rect, missing_name));
                }
            }
            (hit_rects, tags)
        }

        #[cfg(feature = "mcp")]
        pub(super) fn render_frame_with_overlay(&mut self) -> Result<PixelBuffer, FormaError> {
            let base = self.render_frame()?;
            let (hit_rects, tags) = self.collect_overlay_inputs();
            Ok(forma_inspect::ui::overlay_pane::render_overlay_buffer(
                &base,
                self.state.overlays,
                &hit_rects,
                &tags,
            ))
        }

        #[cfg(all(test, feature = "mcp"))]
        pub(super) fn session_state(&self) -> &forma_inspect::domain::SessionState {
            &self.state.session
        }

        #[cfg(test)]
        pub(super) fn laid_out_ax_hit_rect_counts(&self) -> (usize, usize) {
            let mut total = 0usize;
            let mut laid_out = 0usize;
            for (node, entry) in self.engine.ax().entries() {
                total += 1;
                if entry.rect.is_some()
                    && self
                        .engine
                        .hit_rect(node)
                        .is_some_and(|[_, _, w, h]| w > 0 && h > 0)
                {
                    laid_out += 1;
                }
            }
            (total, laid_out)
        }
    }

    #[cfg(any(
        target_os = "macos",
        target_os = "windows",
        all(
            target_os = "linux",
            not(target_env = "ohos"),
            feature = "linux-wayland"
        )
    ))]
    pub(super) mod native {
        use std::path::PathBuf;
        use std::sync::Arc;
        use std::time::{Duration, Instant};

        use forma_kernel::{FormaError, PixelBuffer};
        use forma_layout::Size;
        use forma_runtime::native::{NativeEvent, input_event};
        use forma_runtime::{EngineInput, PresentFrame, PresentTarget, ShellEvent, WindowId};

        use super::{InspectGuiSession, backend_dims, resolve_dim};
        use crate::{DEFAULT_HEIGHT, DEFAULT_WIDTH, MAX_DIM};

        const DEFAULT_SMOKE_SECS: u64 = 30;
        const WINDOW_TITLE: &str = "Forma-Inspect";

        impl InspectGuiSession {
            fn resize(&mut self, width: u32, height: u32) -> Result<(), FormaError> {
                if width == 0 || height == 0 || (width == self.width && height == self.height) {
                    return Ok(());
                }
                let max_dim = MAX_DIM as u32;
                let width = width.min(max_dim);
                let height = height.min(max_dim);
                if width == self.width && height == self.height {
                    return Ok(());
                }
                self.width = width;
                self.height = height;
                self.state.viewport_width = width as f32;
                self.state.viewport_height = height as f32;
                let (bw, bh) = backend_dims(width, height);
                self.engine.on_backend_resize(bw, bh);
                self.engine.set_viewport(Size {
                    width: width as f32,
                    height: height as f32,
                })
            }

            fn dispatch_inputs(&mut self, inputs: &[EngineInput]) -> Result<(), FormaError> {
                if inputs.is_empty() {
                    return Ok(());
                }
                let _ = self
                    .engine
                    .tick_with_inputs(&self.graph, self.mounted.root, inputs)?;
                Ok(())
            }
        }

        fn resolve_window_size(width: Option<f32>, height: Option<f32>) -> (u32, u32) {
            let env_w = std::env::var("FORMA_WIDTH").ok();
            let env_h = std::env::var("FORMA_HEIGHT").ok();
            let w = resolve_dim(width, env_w.as_deref(), DEFAULT_WIDTH as u32);
            let h = resolve_dim(height, env_h.as_deref(), DEFAULT_HEIGHT as u32);
            (w, h)
        }

        #[cfg(feature = "mcp")]
        struct SelfMcpLoop {
            host: forma_inspect::self_ax::SelfAxHost,
            max_polls: Option<usize>,
            polls: usize,
        }

        #[cfg(feature = "mcp")]
        impl SelfMcpLoop {
            fn maybe_start(
                addr: Option<&str>,
                max_polls: Option<usize>,
            ) -> Result<Option<Self>, FormaError> {
                let Some(addr_str) = addr else {
                    return Ok(None);
                };
                let host = crate::start_self_ax_host(addr_str)?;
                Ok(Some(Self {
                    host,
                    max_polls,
                    polls: 0,
                }))
            }

            fn poll_once(
                &mut self,
                session: &mut InspectGuiSession,
                started: Instant,
            ) -> Result<bool, FormaError> {
                let _ = self.host.poll_once(
                    &session.graph,
                    &mut session.engine,
                    session.mounted.root,
                    &mut session.state.hitl_ledger,
                )?;
                let elapsed_ns = started.elapsed().as_nanos() as u64;
                let _ = self
                    .host
                    .emit_if_changed(&session.engine, self.polls as u64, elapsed_ns);
                self.polls = self.polls.saturating_add(1);
                Ok(self.max_polls.is_none_or(|limit| self.polls < limit))
            }
        }

        #[cfg(not(feature = "mcp"))]
        struct SelfMcpLoop;

        #[cfg(not(feature = "mcp"))]
        impl SelfMcpLoop {
            fn maybe_start(
                addr: Option<&str>,
                _max_polls: Option<usize>,
            ) -> Result<Option<Self>, FormaError> {
                if addr.is_some() {
                    return Err(FormaError::CapabilityDenied {
                        extension: String::from("forma-inspect"),
                        reason: String::from("self-mcp requires `--features mcp`"),
                    });
                }
                Ok(None)
            }

            fn poll_once(
                &mut self,
                _session: &mut InspectGuiSession,
                _started: Instant,
            ) -> Result<bool, FormaError> {
                Ok(true)
            }
        }

        struct GuiLoopState {
            smoke_limit: Duration,
            snapshot_path: Option<PathBuf>,
            snapshot_saved: bool,
            started: Instant,
            dirty: bool,
            self_mcp: Option<SelfMcpLoop>,
        }

        impl GuiLoopState {
            fn from_env(self_mcp: Option<SelfMcpLoop>) -> Self {
                let smoke_secs = std::env::var("FORMA_SMOKE_SECS")
                    .ok()
                    .and_then(|v| v.parse::<u64>().ok())
                    .unwrap_or(DEFAULT_SMOKE_SECS);
                Self {
                    smoke_limit: Duration::from_secs(smoke_secs),
                    snapshot_path: std::env::var_os("FORMA_SNAPSHOT")
                        .filter(|v| !v.is_empty())
                        .map(PathBuf::from),
                    snapshot_saved: false,
                    started: Instant::now(),
                    dirty: true,
                    self_mcp,
                }
            }

            fn process_shell_events(
                &mut self,
                session: &mut InspectGuiSession,
                events: Vec<ShellEvent>,
            ) -> Result<bool, FormaError> {
                let mut should_close = false;
                for ev in events {
                    match ev {
                        ShellEvent::CloseRequested { .. } => should_close = true,
                        ShellEvent::Resized { width, height, .. } => {
                            session.resize(width, height)?;
                            self.dirty = true;
                        }
                        ShellEvent::RedrawRequested { .. } => self.dirty = true,
                        _ => {}
                    }
                }
                Ok(should_close)
            }

            fn process_native_inputs(
                &mut self,
                session: &mut InspectGuiSession,
                native: &[NativeEvent],
            ) -> Result<(), FormaError> {
                let inputs: Vec<EngineInput> = native.iter().filter_map(input_event).collect();
                if !inputs.is_empty() {
                    session.dispatch_inputs(&inputs)?;
                    self.dirty = true;
                }
                Ok(())
            }

            fn poll_self_mcp(
                &mut self,
                session: &mut InspectGuiSession,
            ) -> Result<bool, FormaError> {
                let Some(mcp) = self.self_mcp.as_mut() else {
                    return Ok(true);
                };
                mcp.poll_once(session, self.started)
            }

            fn maybe_save_snapshot(&mut self, frame: &PixelBuffer) -> Result<(), FormaError> {
                if self.snapshot_saved {
                    return Ok(());
                }
                let Some(path) = self.snapshot_path.as_deref() else {
                    return Ok(());
                };
                if let Some(parent) = path.parent()
                    && !parent.as_os_str().is_empty()
                {
                    std::fs::create_dir_all(parent).map_err(|e| FormaError::InvalidOperation {
                        reason: format!("failed to create snapshot dir: {e}"),
                    })?;
                }
                let png = forma_render::encode_png(frame)?;
                std::fs::write(path, &png).map_err(|e| FormaError::InvalidOperation {
                    reason: format!("failed to write snapshot {}: {e}", path.display()),
                })?;
                self.snapshot_saved = true;
                Ok(())
            }

            fn render_and_present<T: PresentTarget>(
                &mut self,
                surface: &mut T,
                win: WindowId,
                session: &mut InspectGuiSession,
            ) -> Result<(), FormaError> {
                #[cfg(feature = "mcp")]
                let frame = session.render_frame_with_overlay()?;
                #[cfg(not(feature = "mcp"))]
                let frame = session.render_frame()?;
                self.maybe_save_snapshot(&frame)?;
                surface
                    .present_frame(
                        win,
                        PresentFrame::CpuPixels {
                            pixels: Arc::new(frame),
                            damage: Vec::new(),
                        },
                    )
                    .map(|_| ())
            }

            fn is_smoke_expired(&self) -> bool {
                self.started.elapsed() >= self.smoke_limit
            }
        }

        #[cfg(target_os = "macos")]
        pub(crate) fn run_native(
            width: Option<f32>,
            height: Option<f32>,
            self_mcp: Option<&str>,
            max_polls: Option<usize>,
        ) -> Result<(), FormaError> {
            use forma_platform::macos::{MacSurface, MainThreadMarker, POLL_INTERVAL};
            use forma_runtime::{Surface, WindowSpec};

            let (width, height) = resolve_window_size(width, height);
            let mcp_loop = SelfMcpLoop::maybe_start(self_mcp, max_polls)?;
            let mut session = InspectGuiSession::mount(width, height)?;
            let mtm = MainThreadMarker::new().ok_or_else(|| FormaError::InvalidOperation {
                reason: String::from("macOS GUI must run on the main thread"),
            })?;
            let mut surface = MacSurface::new(mtm);
            let win = surface.open(&WindowSpec::new(WINDOW_TITLE, width, height))?;
            let mut loop_state = GuiLoopState::from_env(mcp_loop);

            loop {
                if loop_state.process_shell_events(&mut session, surface.poll())? {
                    break;
                }
                let native = surface.take_native();
                loop_state.process_native_inputs(&mut session, &native)?;
                if !surface.is_open(win) {
                    break;
                }
                if loop_state.dirty {
                    loop_state.render_and_present(&mut surface, win, &mut session)?;
                    loop_state.dirty = false;
                }
                if !loop_state.poll_self_mcp(&mut session)? {
                    break;
                }
                if loop_state.is_smoke_expired() {
                    break;
                }
                std::thread::sleep(POLL_INTERVAL);
            }
            Ok(())
        }

        #[cfg(target_os = "windows")]
        pub(crate) fn run_native(
            width: Option<f32>,
            height: Option<f32>,
            self_mcp: Option<&str>,
            max_polls: Option<usize>,
        ) -> Result<(), FormaError> {
            use forma_platform::win32::{POLL_INTERVAL, Win32Surface};
            use forma_runtime::{Surface, WindowSpec};

            let (width, height) = resolve_window_size(width, height);
            let mcp_loop = SelfMcpLoop::maybe_start(self_mcp, max_polls)?;
            let mut session = InspectGuiSession::mount(width, height)?;
            let mut surface = Win32Surface::new()?;
            let win = surface.open(&WindowSpec::new(WINDOW_TITLE, width, height))?;
            let mut loop_state = GuiLoopState::from_env(mcp_loop);

            loop {
                if loop_state.process_shell_events(&mut session, surface.poll())? {
                    break;
                }
                let native = surface.take_native();
                loop_state.process_native_inputs(&mut session, &native)?;
                if !surface.is_open(win) {
                    break;
                }
                if loop_state.dirty {
                    loop_state.render_and_present(&mut surface, win, &mut session)?;
                    loop_state.dirty = false;
                }
                if !loop_state.poll_self_mcp(&mut session)? {
                    break;
                }
                if loop_state.is_smoke_expired() {
                    break;
                }
                std::thread::sleep(POLL_INTERVAL);
            }
            Ok(())
        }

        #[cfg(all(
            target_os = "linux",
            not(target_env = "ohos"),
            feature = "linux-wayland"
        ))]
        pub(crate) fn run_native(
            width: Option<f32>,
            height: Option<f32>,
            self_mcp: Option<&str>,
            max_polls: Option<usize>,
        ) -> Result<(), FormaError> {
            use forma_platform::linux::WaylandWindowSurface;
            use forma_runtime::{Surface, WindowSpec};

            let (width, height) = resolve_window_size(width, height);
            let mcp_loop = SelfMcpLoop::maybe_start(self_mcp, max_polls)?;
            let mut session = InspectGuiSession::mount(width, height)?;
            let mut surface = WaylandWindowSurface::connect_display()?;
            let win = surface.open(&WindowSpec::new(WINDOW_TITLE, width, height))?;
            let mut loop_state = GuiLoopState::from_env(mcp_loop);
            let poll_interval = Duration::from_millis(8);

            loop {
                if loop_state.process_shell_events(&mut session, surface.poll())? {
                    break;
                }
                let native = surface.take_native_events();
                if !surface.is_compositor_connected() {
                    break;
                }
                loop_state.process_native_inputs(&mut session, &native)?;
                if !surface.is_open(win) {
                    break;
                }
                if loop_state.dirty && surface.is_frame_pacing_ready() {
                    if let Err(err) = loop_state.render_and_present(&mut surface, win, &mut session)
                    {
                        if !surface.is_compositor_connected() {
                            break;
                        }
                        return Err(err);
                    }
                    loop_state.dirty = false;
                }
                if !loop_state.poll_self_mcp(&mut session)? {
                    break;
                }
                if loop_state.is_smoke_expired() {
                    break;
                }
                std::thread::sleep(poll_interval);
            }
            Ok(())
        }
    }

    #[cfg(any(
        target_os = "macos",
        target_os = "windows",
        all(
            target_os = "linux",
            not(target_env = "ohos"),
            feature = "linux-wayland"
        )
    ))]
    pub(super) use native::run_native;
}

#[cfg(any(
    target_os = "macos",
    target_os = "windows",
    all(
        target_os = "linux",
        not(target_env = "ohos"),
        feature = "linux-wayland"
    )
))]
fn run_gui(opts: &CliOptions) -> Result<ExitCode, FormaError> {
    inspect_gui::run_native(
        opts.width,
        opts.height,
        opts.self_mcp.as_deref(),
        opts.max_polls,
    )?;
    Ok(ExitCode::SUCCESS)
}

#[cfg(not(any(
    target_os = "macos",
    target_os = "windows",
    all(
        target_os = "linux",
        not(target_env = "ohos"),
        feature = "linux-wayland"
    )
)))]
fn run_gui(_opts: &CliOptions) -> Result<ExitCode, FormaError> {
    eprintln!(
        "`--gui` requires macOS, Windows, or Linux (non-OHOS) with `--features linux-wayland`"
    );
    Ok(ExitCode::FAILURE)
}

fn dispatch(opts: &CliOptions) -> Result<ExitCode, FormaError> {
    if opts.help {
        print_usage();
        return Ok(ExitCode::SUCCESS);
    }
    // Check `--gui` before `--self-mcp` so combined `--gui --self-mcp <addr>` runs both together.
    if opts.gui {
        return run_gui(opts);
    }
    let width = opts.width.unwrap_or(DEFAULT_WIDTH);
    let height = opts.height.unwrap_or(DEFAULT_HEIGHT);
    if let Some(addr) = opts.self_mcp.as_deref() {
        run_self_mcp(addr, opts.max_polls, width, height)?;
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
    let summary = run_headless_demo(width, height)?;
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
    #![allow(clippy::unwrap_used, clippy::expect_used)]

    use std::collections::HashSet;

    use super::*;

    fn args(items: &[&str]) -> Vec<String> {
        items.iter().map(|s| (*s).to_owned()).collect()
    }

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

    #[test]
    fn parse_cli_supports_gui_and_rejects_oversize_dimensions() {
        let gui = parse_cli(args(&["--gui"])).unwrap();
        assert!(gui.gui);
        assert_eq!(gui.width, None);
        assert_eq!(gui.height, None);

        let combined = parse_cli(args(&[
            "--gui",
            "--self-mcp",
            "127.0.0.1:0",
            "--max-polls",
            "4",
            "--width",
            "1024",
            "--height",
            "768",
        ]))
        .unwrap();
        assert!(combined.gui);
        assert_eq!(combined.self_mcp.as_deref(), Some("127.0.0.1:0"));
        assert_eq!(combined.max_polls, Some(4));
        assert_eq!(combined.width, Some(1024.0));
        assert_eq!(combined.height, Some(768.0));

        assert_eq!(
            parse_cli(args(&["--width", "16384"])).unwrap().width,
            Some(16_384.0)
        );
        assert!(parse_cli(args(&["--width", "16384.1"])).is_err());
        assert!(parse_cli(args(&["--height", "16385"])).is_err());
        assert!(parse_cli(args(&["--width", "319"])).is_err());
        assert!(parse_cli(args(&["--height", "NaN"])).is_err());
        assert!(parse_cli(args(&["--width", "inf"])).is_err());

        assert_eq!(inspect_gui::resolve_dim(None, Some("100"), 1280), 320);
        assert_eq!(inspect_gui::resolve_dim(None, Some("99999"), 1280), 16_384);
        assert_eq!(
            inspect_gui::resolve_dim(Some(1024.0), Some("1440"), 1280),
            1024
        );
        assert_eq!(
            inspect_gui::resolve_dim(None, Some("not-a-num"), 1280),
            1280
        );
    }

    #[test]
    fn inspect_gui_renders_non_uniform_png_frame() {
        let mut session = inspect_gui::InspectGuiSession::mount(1280, 800).unwrap();
        let frame = session.render_frame().unwrap();

        assert_eq!(frame.width, 1280);
        assert_eq!(frame.height, 800);
        assert_eq!(frame.rgba.len(), 1280 * 800 * 4);

        let distinct: HashSet<[u8; 4]> = frame.rgba.as_chunks::<4>().0.iter().copied().collect();
        assert!(
            distinct.len() >= 4,
            "expected at least 4 distinct RGBA colors, got {}",
            distinct.len()
        );

        let png = forma_render::encode_png(&frame).unwrap();
        assert!(
            png.starts_with(b"\x89PNG\r\n\x1a\n"),
            "encoded PNG must start with PNG magic header"
        );
    }

    #[test]
    fn inspect_gui_mount_populates_ax_hit_rects_before_render() {
        let session = inspect_gui::InspectGuiSession::mount(1280, 800).unwrap();
        let (total, laid_out) = session.laid_out_ax_hit_rect_counts();
        assert!(total > 0, "expected registered AX entries after mount");
        assert!(
            laid_out > 0,
            "expected laid-out AX hit rects immediately after mount before render_frame (total={total}, laid_out={laid_out})"
        );
    }

    #[cfg(feature = "mcp")]
    #[test]
    fn inspect_overlay_pane_renders_non_empty_pixels() {
        let mut session = inspect_gui::InspectGuiSession::mount(320, 320).unwrap();
        let raw = session.render_frame().unwrap();
        let overlaid = session.render_frame_with_overlay().unwrap();

        assert_eq!(overlaid.width, 320);
        assert_eq!(overlaid.height, 320);
        assert!(!overlaid.rgba.is_empty());
        assert_ne!(
            overlaid.rgba, raw.rgba,
            "overlay pane must paint visible strokes atop raw framebuffer"
        );
        let sess = session.session_state();
        assert_eq!(sess.gpu_bytes, 0);
        assert_eq!(sess.backend, "cpu");
        assert!(sess.profiler.render_batches > 0);
    }
}
