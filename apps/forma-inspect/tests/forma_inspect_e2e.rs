//! End-to-end verification tests for `Forma-Inspect` (`FI-FD1..6`, `FI-NFD1..6`, `AC1`).

#![allow(clippy::unwrap_used, clippy::expect_used)]

#[cfg(feature = "mcp")]
use std::io::{Read, Write};
#[cfg(feature = "mcp")]
use std::net::TcpStream;
#[cfg(feature = "mcp")]
use std::time::Duration;

use forma_inspect::client::{SseCoalescer, parse_endpoint_uri};
#[cfg(feature = "mcp")]
use forma_inspect::client::{build_http_mcp_request, parse_jsonrpc_response};
use forma_inspect::domain::{
    BoundedLogRing, DiagnosticBundleInput, HitlQueue, HitlResolution, JournalVerifySummary,
    MAX_BUNDLE_TOKENS, MAX_LOG_RING_CAPACITY, PendingHitlItem, ProtocolLogLevel, ProtocolLogRecord,
    TargetEndpoint, UI_STATE_BOUNDARY, build_diagnostic_bundle,
};
#[cfg(feature = "mcp")]
use forma_inspect::domain::{GENESIS_HASH, verify_journal_jsonl};
use forma_inspect::ui::hitl_pane::{build_hitl_card, default_safe_focus_action};
#[cfg(feature = "mcp")]
use forma_inspect::ui::log_pane::DIAG_EI07_HITL_GATED;
use forma_inspect::ui::log_pane::validate_a2ui_jsonl;
use forma_inspect::ui::{InspectAppState, ResponsiveMode, mount_inspect_app};
use forma_kernel::{EventType, FormaError, InputSource, Key, ReactiveGraph};
use forma_layout::Size;
use forma_runtime::{EngineInput, FrameEngine, Point};

#[cfg(feature = "mcp")]
fn send_self_mcp_rpc(
    host: &mut forma_inspect::self_ax::SelfAxHost,
    graph: &ReactiveGraph,
    engine: &mut FrameEngine,
    root: forma_kernel::NodeId,
    hitl: &mut forma_runtime::HitlLedger,
    token: &str,
    body: &str,
) -> String {
    let addr = host.tcp_addr().expect("loopback addr bound");
    let req = build_http_mcp_request(&addr.to_string(), Some(token), body).unwrap();
    let mut client = TcpStream::connect(addr).unwrap();
    client
        .set_read_timeout(Some(Duration::from_millis(1000)))
        .unwrap();
    client.write_all(req.as_bytes()).unwrap();
    let mut served = 0usize;
    for _ in 0..100 {
        served += host.poll_once(graph, engine, root, hitl).unwrap();
        if served >= 1 {
            break;
        }
        std::thread::sleep(Duration::from_millis(2));
    }
    assert_eq!(served, 1, "expected bridge to serve 1 MCP request");
    let mut raw = Vec::new();
    client.read_to_end(&mut raw).unwrap();
    let text = String::from_utf8(raw).unwrap();
    parse_jsonrpc_response(&text).unwrap()
}

#[cfg(feature = "mcp")]
fn send_self_mcp_tool(
    host: &mut forma_inspect::self_ax::SelfAxHost,
    graph: &ReactiveGraph,
    engine: &mut FrameEngine,
    root: forma_kernel::NodeId,
    hitl: &mut forma_runtime::HitlLedger,
    token: &str,
    tool: &str,
) -> String {
    let body = serde_json::json!({
        "jsonrpc": "2.0",
        "id": 2,
        "method": "tools/call",
        "params": {
            "name": tool,
            "arguments": {}
        }
    })
    .to_string();
    send_self_mcp_rpc(host, graph, engine, root, hitl, token, &body)
}

#[cfg(feature = "mcp")]
#[test]
fn self_live_ax_bridge_exposes_all_five_core_panels() {
    let mut state = InspectAppState::demo().unwrap();
    let mut engine = FrameEngine::new(Size {
        width: 1280.0,
        height: 800.0,
    });
    let graph = ReactiveGraph::new();
    let mounted = mount_inspect_app(&mut engine, &state).unwrap();
    let _ = engine.tick(&graph, mounted.root).unwrap();

    let token = "test-self-ax-token";
    let mut host = forma_inspect::self_ax::SelfAxHost::start_loopback(0, token).unwrap();
    let init_body = serde_json::json!({
        "jsonrpc": "2.0",
        "id": 1,
        "method": "initialize",
        "params": {
            "protocolVersion": forma_inspect::client::MCP_PROTOCOL_VERSION,
            "capabilities": {},
            "clientInfo": { "name": "forma-inspect-test", "version": "0.1.0" }
        }
    })
    .to_string();
    let init_reply = send_self_mcp_rpc(
        &mut host,
        &graph,
        &mut engine,
        mounted.root,
        &mut state.hitl_ledger,
        token,
        &init_body,
    );
    assert!(
        init_reply.contains("protocolVersion"),
        "bad init reply: {init_reply}"
    );
    let tree_reply = send_self_mcp_tool(
        &mut host,
        &graph,
        &mut engine,
        mounted.root,
        &mut state.hitl_ledger,
        token,
        forma_ax::TOOL_INSPECT_TREE,
    );
    // Core panels visible in default Expanded overview:
    // 1) TreeView (`Semantic Tree`), 2) Visual Overlay, 3) DataTable (`Protocol Calls`),
    // 4) LogViewer (`Protocol Logs`), 5) HITL (`Approve reset_state` / `HITL Queue`),
    // plus CommandPalette trigger (`Cmd+K`).
    for expected in [
        "Semantic Tree",
        "Visual Overlay",
        "Protocol Calls",
        "Protocol Logs",
        "Approve reset_state",
        "Cmd+K",
    ] {
        assert!(
            tree_reply.contains(expected),
            "missing core panel `{expected}` in self inspect_tree reply:\n{tree_reply}"
        );
    }

    // Also verify CommandPalette dialog is exposed when opened (`palette_open = true`).
    state.palette_open = true;
    let mut palette_engine = FrameEngine::new(Size {
        width: 1280.0,
        height: 800.0,
    });
    let palette_mounted = mount_inspect_app(&mut palette_engine, &state).unwrap();
    let _ = palette_engine.tick(&graph, palette_mounted.root).unwrap();
    let palette_reply = send_self_mcp_tool(
        &mut host,
        &graph,
        &mut palette_engine,
        palette_mounted.root,
        &mut state.hitl_ledger,
        token,
        forma_ax::TOOL_INSPECT_TREE,
    );
    assert!(
        palette_reply.contains("Command Palette"),
        "expected Command Palette dialog in self inspect_tree:\n{palette_reply}"
    );
}

#[test]
fn non_loopback_endpoints_are_rejected() {
    for bad in [
        "http://0.0.0.0:8080",
        "http://192.168.1.20:8080",
        "tcp://example.com:9000",
        "10.0.0.1:7777",
        "https://127.0.0.1:8080",
    ] {
        assert!(
            parse_endpoint_uri(bad, None).is_err(),
            "expected non-loopback endpoint `{bad}` to be rejected"
        );
    }
    assert_eq!(
        parse_endpoint_uri("self", None).unwrap(),
        TargetEndpoint::SelfLoopback
    );
    assert!(parse_endpoint_uri("http://127.0.0.1:8123", None).is_ok());
}

#[test]
fn bounded_log_ring_enforces_ten_thousand_cap_and_entry_clamp() {
    let mut ring = BoundedLogRing::new(99_999);
    assert_eq!(ring.capacity(), MAX_LOG_RING_CAPACITY);
    for seq in 0..10_500_u64 {
        ring.push(ProtocolLogRecord {
            seq,
            timestamp: "12:00:00".into(),
            level: ProtocolLogLevel::Info,
            source: "sse".into(),
            message: "m".repeat(1_024),
            truncated: false,
        });
    }
    assert_eq!(ring.len(), 10_000);
    assert_eq!(ring.dropped_total(), 500);
    let latest = &ring.tail(1)[0];
    assert!(latest.truncated);
    assert_eq!(
        latest.timestamp.len() + latest.source.len() + latest.message.len(),
        512
    );
}

#[test]
fn hitl_ei07_blocks_agent_approval_and_default_enter_submit() {
    let mut state = InspectAppState::demo().unwrap();
    let item = state.hitl_queue.items()[0].clone();

    // Default safe focus MUST point to reject, never approve.
    let safe_focus = default_safe_focus_action(&item);
    assert!(safe_focus.starts_with("hitl:reject:"));
    assert!(!safe_focus.contains("approve"));

    // Kernel HitlLedger blocks Agent synthetic confirmation.
    let card = build_hitl_card(&item);
    assert!(matches!(
        card.confirm(&mut state.hitl_ledger, InputSource::Agent),
        Err(FormaError::HitlApprovalRequired { .. })
    ));

    // Mounted approval shield blocks synthetic Agent click & Enter default submit on Approve button.
    let mut engine = FrameEngine::new(Size {
        width: 1280.0,
        height: 800.0,
    });
    let graph = ReactiveGraph::new();
    let mounted = mount_inspect_app(&mut engine, &state).unwrap();
    let approve_ref = mounted
        .actions
        .iter()
        .find(|a| a.name == card.approve_action)
        .expect("approve button mounted");
    let reject_ref = mounted
        .actions
        .iter()
        .find(|a| a.name == safe_focus)
        .expect("reject button mounted");
    assert_eq!(
        engine.focus(),
        Some(reject_ref.node),
        "EI-07: initial focus must land on Reject, never Approve"
    );
    let _ = engine.tick(&graph, mounted.root).unwrap();
    let rect = engine.hit_rect(approve_ref.node).expect("approve hit rect");
    let center = Point {
        x: rect[0] as f32 + rect[2] as f32 * 0.5,
        y: rect[1] as f32 + rect[3] as f32 * 0.5,
    };
    let agent_click = engine.tick_with_inputs(
        &graph,
        mounted.root,
        &[EngineInput {
            event_type: EventType::Click,
            source: InputSource::Agent,
            at: center,
            delta: 0.0,
            key: None,
            shift: false,
        }],
    );
    assert!(
        agent_click.is_err(),
        "expected EI-07 shield to reject synthetic Agent click, got {agent_click:?}"
    );

    // Focus approve node and press Enter: EI-07 destructive intent blocks default submit.
    let _ = engine.set_focus(Some(approve_ref.node));
    let enter_report = engine
        .tick_with_inputs(
            &graph,
            mounted.root,
            &[EngineInput {
                event_type: EventType::KeyDown,
                source: InputSource::Human,
                at: Point { x: 0.0, y: 0.0 },
                delta: 0.0,
                key: Some(Key::Enter),
                shift: false,
            }],
        )
        .unwrap();
    assert!(
        enter_report.blocked_actions > 0,
        "expected EI-07 to block default Enter on destructive HITL approve, got {enter_report:?}"
    );
}

#[test]
fn hitl_single_use_token_rejects_replay() {
    let mut queue = HitlQueue::new();
    queue
        .enqueue(PendingHitlItem {
            request_id: "req-99".into(),
            numeric_id: 99,
            action: "clear_journal".into(),
            risk_tier: "Destructive".into(),
            summary: "Clear local journal".into(),
            params_digest: "fnv1a:dead".into(),
            boundary: UI_STATE_BOUNDARY.into(),
            resolution: HitlResolution::Pending,
            consumed: false,
        })
        .unwrap();
    assert!(
        queue
            .approve("req-99", "clear_journal", "fnv1a:dead", true)
            .is_ok()
    );
    assert!(
        queue
            .approve("req-99", "clear_journal", "fnv1a:dead", true)
            .is_err()
    );
    assert!(queue.reject("req-99").is_err());
}

#[cfg(feature = "mcp")]
#[test]
fn sha256_chain_verifier_detects_tampering_and_broken_link() {
    let seal = |seq: u64, prev: &str, tool: &str| {
        let mut val = serde_json::json!({
            "actor": "local",
            "session": "test",
            "prev_hash": prev,
            "record": {
                "seq": seq,
                "tick_ns": seq * 100,
                "tool": tool,
                "risk": "readonly",
                "verdict": "allowed",
                "checkpoint": serde_json::Value::Null,
                "params_digest": 7u64,
            }
        });
        let hash = forma_ax::sha256_hex(val.to_string().as_bytes());
        val["hash"] = serde_json::json!(hash);
        (val.to_string(), hash)
    };
    let (l0, h0) = seal(0, GENESIS_HASH, "forma/inspect_tree");
    let (l1, _) = seal(1, &h0, "forma/query_telemetry");
    assert!(verify_journal_jsonl(&format!("{l0}\n{l1}\n")).intact);
    let broken = verify_journal_jsonl(&format!(
        "{l0}\n{}\n",
        l1.replace("query_telemetry", "forged_tool")
    ));
    assert!(!broken.intact);
    assert_eq!(broken.broken_at_line, Some(2));
}

#[test]
fn diagnostic_bundle_enforces_two_thousand_token_ceiling() {
    let bundle = build_diagnostic_bundle(&DiagnosticBundleInput {
        target_label: "self://live-ax".into(),
        compact_diff: "- \"@e5\": { role: button, name: \"Approve\" }\n".repeat(400),
        violations: Vec::new(),
        log_tail: Vec::new(),
        journal: JournalVerifySummary::default(),
        cropped_png_base64: Some("B".repeat(2048)),
    });
    assert!(bundle.truncated);
    assert!(bundle.estimated_tokens < MAX_BUNDLE_TOKENS);
}

#[test]
fn responsive_modes_a2ui_sandbox_and_sse_coalescer_work() {
    let mut state = InspectAppState::demo().unwrap();
    for (w, expected) in [
        (1440.0, ResponsiveMode::Expanded),
        (1024.0, ResponsiveMode::Medium),
        (720.0, ResponsiveMode::Compact),
    ] {
        state.viewport_width = w;
        assert_eq!(state.responsive_mode(), expected);
        let mut engine = FrameEngine::new(Size {
            width: w,
            height: 800.0,
        });
        let mounted = mount_inspect_app(&mut engine, &state).unwrap();
        let graph = ReactiveGraph::new();
        let _ = engine.tick(&graph, mounted.root).unwrap();
    }

    let report = validate_a2ui_jsonl(
        "{\"type\":\"Script\",\"src\":\"evil\"}\n{\"type\":\"Button\",\"label\":\"Delete\",\"destructive\":true}\n",
    );
    assert_eq!(report.accepted_nodes, 0);
    assert!(report.preview_labels.is_empty());
    #[cfg(feature = "mcp")]
    {
        assert!(
            report
                .diagnostics
                .iter()
                .any(|d| d.contains("TrustCatalog"))
        );
        assert!(
            report
                .diagnostics
                .iter()
                .any(|d| d.contains(DIAG_EI07_HITL_GATED))
        );
    }
    #[cfg(not(feature = "mcp"))]
    {
        assert!(
            report
                .diagnostics
                .iter()
                .any(|d| d.contains("requires mcp feature")),
            "expected fail-closed diagnostic without mcp feature, got {:?}",
            report.diagnostics
        );
    }

    let mut sse = SseCoalescer::new();
    assert_eq!(sse.feed_chunk("data: a\n\n", 0).len(), 1);
    assert!(sse.feed_chunk("data: b\n\n", 5_000_000).is_empty());
    assert_eq!(sse.flush_due(34_000_000).unwrap().data, "b");
}

#[cfg(feature = "mcp")]
#[test]
fn ergonomics_audit_breakdown_by_invariant() {
    use std::collections::BTreeMap;

    let state = InspectAppState::demo().unwrap();
    let mut engine = FrameEngine::new(Size {
        width: 1280.0,
        height: 800.0,
    });
    let graph = ReactiveGraph::new();
    let mounted = mount_inspect_app(&mut engine, &state).unwrap();
    let _ = engine.tick(&graph, mounted.root).unwrap();

    let report = forma_ax::audit(&engine);
    let mut by_inv: BTreeMap<&str, usize> = BTreeMap::new();
    let app_owned_text_labels = [
        "Selected: @e2",
        "name: Self-Inspect | style: Accent",
        "[EI-02] @e2 Ensure body text APCA |Lc| >= 75 across HighContrast preset",
    ];
    let app_owned_gap_controls = [
        "Search Tree",
        "Hit Rects",
        "Voronoi",
        "APCA",
        "Focus Order",
        "AX Tags",
    ];
    let mut app_owned_violations = Vec::new();
    for v in &report.violations {
        *by_inv.entry(v.invariant).or_insert(0) += 1;
        let label = engine
            .ax()
            .entries()
            .into_iter()
            .find(|(n, _)| *n == v.node)
            .map(|(_, e)| e.name.clone())
            .unwrap_or_default();
        let is_frame_label =
            label.starts_with("Frame ") && label.ends_with(" | 1280x800 | layers: hit_rects,apca");
        if (v.invariant == "EI-02"
            && (is_frame_label || app_owned_text_labels.contains(&label.as_str())))
            || (v.invariant == "EI-01" && app_owned_gap_controls.contains(&label.as_str()))
        {
            app_owned_violations.push(format!("{} {label}: {}", v.invariant, v.message));
        }
        eprintln!("EI {} node={label} msg={}", v.invariant, v.message);
    }
    eprintln!("EI TOTAL={} BY_INV={by_inv:?}", report.violations.len());
    assert!(
        app_owned_violations.is_empty(),
        "expected 0 app-owned EI-01/EI-02 violations, found: {app_owned_violations:?}"
    );
}

#[cfg(feature = "mcp")]
struct NoopActions;

#[cfg(feature = "mcp")]
impl forma_ax::AgentActionDispatcher for NoopActions {
    fn describe(&self, _action: &str) -> Option<forma_ax::AgentActionSpec> {
        None
    }

    fn invoke(
        &mut self,
        action: &str,
        _payload: &forma_runtime::PayloadValue,
    ) -> Result<forma_runtime::PayloadValue, FormaError> {
        Err(FormaError::CapabilityDenied {
            extension: String::from("test"),
            reason: format!("unexpected action `{action}`"),
        })
    }
}

#[cfg(feature = "mcp")]
#[test]
fn live_ax_server_wire_roundtrip_parses_audit_and_telemetry() {
    use forma_inspect::client::{parse_audit_ergonomics_reply, parse_telemetry_reply};
    use forma_kernel::Role;
    use forma_layout::{Dimension, Style};

    let mut engine = FrameEngine::new(Size {
        width: 320.0,
        height: 240.0,
    });
    let root = engine.create_node();
    engine
        .set_style(
            root,
            Style {
                size: Size {
                    width: Dimension::length(320.0),
                    height: Dimension::length(240.0),
                },
                ..Style::default()
            },
        )
        .unwrap();
    // Create an undersized button (10x10 < 24x24) so EI-01 produces a real violation.
    let small_btn = engine.create_node();
    engine
        .set_style(
            small_btn,
            Style {
                size: Size {
                    width: Dimension::length(10.0),
                    height: Dimension::length(10.0),
                },
                ..Style::default()
            },
        )
        .unwrap();
    engine
        .insert_child(root, small_btn, forma_kernel::InsertPos::Append)
        .unwrap();
    engine.register_ax(small_btn, Role::Button, "Tiny").unwrap();

    let graph = ReactiveGraph::new();
    let _ = engine.tick(&graph, root).unwrap();

    let mut hitl = forma_runtime::HitlLedger::new();
    let mut actions = NoopActions;
    // Note: `forma_ax` exposes `AxServer::handle_line` (no `McpServer`/`handle_jsonrpc_value`).
    let mut server = forma_ax::AxServer::with_initialized_session();
    let mut ctx = forma_ax::AxContext {
        graph: &graph,
        engine: &mut engine,
        root,
        hitl: &mut hitl,
        actions: &mut actions,
    };

    let audit_req = serde_json::json!({
        "jsonrpc": "2.0",
        "id": 1,
        "method": "tools/call",
        "params": { "name": forma_ax::TOOL_AUDIT_ERGONOMICS, "arguments": {} },
    });
    let audit_resp = server
        .handle_line(&mut ctx, &audit_req.to_string())
        .expect("audit response");
    assert_eq!(audit_resp["result"]["isError"], false);
    let issues = parse_audit_ergonomics_reply(&audit_resp["result"].to_string())
        .expect("live audit_ergonomics reply must parse");
    assert!(
        !issues.is_empty(),
        "expected >= 1 real EI violation from live AxServer, got empty"
    );

    let tel_req = serde_json::json!({
        "jsonrpc": "2.0",
        "id": 2,
        "method": "tools/call",
        "params": { "name": forma_ax::TOOL_QUERY_TELEMETRY, "arguments": {} },
    });
    let tel_resp = server
        .handle_line(&mut ctx, &tel_req.to_string())
        .expect("telemetry response");
    assert_eq!(tel_resp["result"]["isError"], false);
    let (frame_ms, rss_mb) = parse_telemetry_reply(&tel_resp["result"].to_string())
        .expect("live query_telemetry reply must parse");
    assert!(
        frame_ms.is_finite() && frame_ms >= 0.0,
        "frame_ms={frame_ms}"
    );
    assert!(rss_mb.is_finite() && rss_mb >= 0.0, "rss_mb={rss_mb}");
}

#[cfg(feature = "mcp")]
#[test]
fn inspect_reports_live_frame_ms_and_cpu_gpu_bytes() {
    use std::sync::Arc;
    use std::sync::atomic::{AtomicU64, Ordering};

    use forma_inspect::client::{parse_profiler_reply, parse_telemetry_reply};
    use forma_kernel::{
        BackendKind, FrameStats, PixelBuffer, RecordedSceneFrame, Rect, RenderBackend,
        RenderCapabilities,
    };
    use forma_render::CpuBackend;

    struct DelayCpuBackend {
        inner: CpuBackend,
        delay_ms: Arc<AtomicU64>,
    }

    impl RenderBackend for DelayCpuBackend {
        fn backend_kind(&self) -> BackendKind {
            BackendKind::VelloCpuHeadless
        }

        fn capabilities(&self) -> RenderCapabilities {
            self.inner.capabilities()
        }

        fn submit_frame(&mut self, frame: &RecordedSceneFrame) -> Result<FrameStats, FormaError> {
            let ms = self.delay_ms.load(Ordering::Relaxed);
            if ms > 0 {
                std::thread::sleep(Duration::from_millis(ms));
            }
            self.inner.submit_frame(frame)
        }

        fn submit_frame_damaged(
            &mut self,
            frame: &RecordedSceneFrame,
            _damage: &[Rect],
        ) -> Result<FrameStats, FormaError> {
            self.submit_frame(frame)
        }

        fn sample_luminance_stats(&self, region: Rect) -> Option<forma_kernel::LuminanceStats> {
            self.inner.sample_luminance_stats(region)
        }

        fn readback_rgba(&mut self, region: Option<Rect>) -> Result<PixelBuffer, FormaError> {
            self.inner.readback_rgba(region)
        }
    }

    assert_eq!(
        InspectAppState::demo().unwrap().session.frame_ms,
        0.0,
        "demo state must not hardcode fake frame_ms=2.1"
    );

    let delay_ms = Arc::new(AtomicU64::new(0));
    let mut engine = FrameEngine::new(Size {
        width: 320.0,
        height: 240.0,
    });
    engine.set_backend(Box::new(DelayCpuBackend {
        inner: CpuBackend::new(320, 240),
        delay_ms: Arc::clone(&delay_ms),
    }));
    let root = engine.create_node();
    engine.set_color(root, [20, 40, 60, 255]);
    engine
        .set_style(
            root,
            forma_layout::Style {
                size: Size {
                    width: forma_layout::Dimension::length(320.0),
                    height: forma_layout::Dimension::length(240.0),
                },
                ..forma_layout::Style::default()
            },
        )
        .unwrap();
    let graph = ReactiveGraph::new();
    let mut hitl = forma_runtime::HitlLedger::new();
    let mut actions = NoopActions;
    let mut server = forma_ax::AxServer::with_initialized_session();

    engine.tick(&graph, root).unwrap();
    let tel_req = serde_json::json!({
        "jsonrpc": "2.0",
        "id": 1,
        "method": "tools/call",
        "params": { "name": forma_ax::TOOL_QUERY_TELEMETRY, "arguments": {} },
    });
    let base_raw = {
        let mut ctx = forma_ax::AxContext {
            graph: &graph,
            engine: &mut engine,
            root,
            hitl: &mut hitl,
            actions: &mut actions,
        };
        server
            .handle_line(&mut ctx, &tel_req.to_string())
            .expect("base telemetry")
    };
    let base_result = base_raw["result"].to_string();
    let (base_ms, _rss) = parse_telemetry_reply(&base_result).unwrap();
    assert!(
        base_ms < 5.0,
        "expected baseline frame_ms < 5.0, got {base_ms}"
    );
    let (_base_prof, base_gpu, base_backend) = parse_profiler_reply(&base_result).unwrap();
    assert_eq!(base_gpu, 0);
    assert_eq!(base_backend, "cpu");

    delay_ms.store(12, Ordering::Relaxed);
    // Mutate painted color so scene_reused == false and backend submit executes.
    engine.set_color(root, [12, 34, 56, 255]);
    engine.tick(&graph, root).unwrap();
    let slow_raw = {
        let mut ctx = forma_ax::AxContext {
            graph: &graph,
            engine: &mut engine,
            root,
            hitl: &mut hitl,
            actions: &mut actions,
        };
        server
            .handle_line(&mut ctx, &tel_req.to_string())
            .expect("slow telemetry")
    };
    let slow_result = slow_raw["result"].to_string();
    let (slow_ms, _rss) = parse_telemetry_reply(&slow_result).unwrap();
    assert!(
        slow_ms >= 10.0,
        "expected delayed frame_ms >= 10.0, got {slow_ms}"
    );
    let (slow_prof, slow_gpu, slow_backend) = parse_profiler_reply(&slow_result).unwrap();
    assert_eq!(slow_gpu, 0);
    assert_eq!(slow_backend, "cpu");
    assert!(slow_prof.draw_calls > 0);
    assert!(slow_prof.render_batches > 0);
}

#[cfg(feature = "mcp")]
#[test]
fn inspect_since_gen_filters_and_handles_future_gen() {
    use forma_kernel::{InsertPos, Role};

    let mut engine = FrameEngine::new(Size {
        width: 320.0,
        height: 240.0,
    });
    let root = engine.create_node();
    let btn_a = engine.create_node();
    let btn_b = engine.create_node();
    engine.insert_child(root, btn_a, InsertPos::Append).unwrap();
    engine.insert_child(root, btn_b, InsertPos::Append).unwrap();
    engine.register_ax(btn_a, Role::Button, "A").unwrap();
    engine.register_ax(btn_b, Role::Button, "B").unwrap();
    let graph = ReactiveGraph::new();
    let mut hitl = forma_runtime::HitlLedger::new();
    let mut actions = NoopActions;
    let mut server = forma_ax::AxServer::with_initialized_session();
    engine.tick(&graph, root).unwrap();

    let mut call_tree = |engine: &mut FrameEngine, id: u64, args: serde_json::Value| {
        let req = serde_json::json!({
            "jsonrpc": "2.0",
            "id": id,
            "method": "tools/call",
            "params": { "name": forma_ax::TOOL_INSPECT_TREE, "arguments": args },
        });
        let mut ctx = forma_ax::AxContext {
            graph: &graph,
            engine,
            root,
            hitl: &mut hitl,
            actions: &mut actions,
        };
        server.handle_line(&mut ctx, &req.to_string()).unwrap()
    };

    // Baseline since_gen=0 returns full snapshot.
    let r0 = call_tree(&mut engine, 1, serde_json::json!({ "since_gen": 0 }));
    assert_eq!(r0["result"]["isError"], false);
    let p0 = forma_inspect::client::unwrap_tool_json(&r0["result"].to_string()).unwrap();
    assert_eq!(p0["current_gen"].as_f64(), Some(1.0));
    assert_eq!(p0["since_gen"].as_f64(), Some(0.0));
    assert_eq!(p0["reset_required"], false);
    let t0 = p0["untrusted_text"].as_str().unwrap();
    assert!(t0.contains("\"A\"") && t0.contains("\"B\""), "{t0}");
    assert!(!t0.starts_with("+ "), "{t0}");

    // Mutate B only; since_gen=1 returns only B-updated (repeated call is idempotent).
    engine
        .register_ax(btn_b, Role::Button, "B-updated")
        .unwrap();
    let r1 = call_tree(&mut engine, 2, serde_json::json!({ "since_gen": 1 }));
    let p1 = forma_inspect::client::unwrap_tool_json(&r1["result"].to_string()).unwrap();
    assert_eq!(p1["current_gen"].as_f64(), Some(2.0));
    assert_eq!(p1["reset_required"], false);
    let t1 = p1["untrusted_text"].as_str().unwrap();
    assert!(t1.contains("+ ") && t1.contains("B-updated"), "{t1}");
    assert!(!t1.contains("\"A\""), "{t1}");
    let expected_tokens = t1.chars().count().div_ceil(4) as f64;
    assert_eq!(p1["token_estimate"].as_f64(), Some(expected_tokens));

    let r1_again = call_tree(&mut engine, 3, serde_json::json!({ "since_gen": 1 }));
    let p1_again =
        forma_inspect::client::unwrap_tool_json(&r1_again["result"].to_string()).unwrap();
    assert_eq!(p1_again["untrusted_text"], p1["untrusted_text"]);

    // since_gen == current_gen -> empty delta, reset_required=false.
    let r2 = call_tree(&mut engine, 4, serde_json::json!({ "since_gen": 2 }));
    let p2 = forma_inspect::client::unwrap_tool_json(&r2["result"].to_string()).unwrap();
    assert_eq!(p2["node_count"].as_f64(), Some(0.0));
    assert_eq!(p2["removed_count"].as_f64(), Some(0.0));
    assert_eq!(p2["untrusted_text"], "");
    assert_eq!(p2["token_estimate"].as_f64(), Some(0.0));
    assert_eq!(p2["reset_required"], false);

    // Future generation -> empty delta, reset_required=true.
    let r99 = call_tree(&mut engine, 5, serde_json::json!({ "since_gen": 99 }));
    let p99 = forma_inspect::client::unwrap_tool_json(&r99["result"].to_string()).unwrap();
    assert_eq!(p99["node_count"].as_f64(), Some(0.0));
    assert_eq!(p99["removed_count"].as_f64(), Some(0.0));
    assert_eq!(p99["untrusted_text"], "");
    assert_eq!(p99["token_estimate"].as_f64(), Some(0.0));
    assert_eq!(p99["reset_required"], true);

    // Invalid since_gen and combining with root must error (JSON-RPC error envelope).
    let r_neg = call_tree(&mut engine, 6, serde_json::json!({ "since_gen": -1 }));
    assert!(
        r_neg["error"].is_object(),
        "expected JSON-RPC error: {r_neg}"
    );
    let r_root = call_tree(
        &mut engine,
        7,
        serde_json::json!({ "since_gen": 1, "root": "@e1" }),
    );
    assert!(
        r_root["error"].is_object(),
        "expected JSON-RPC error: {r_root}"
    );
}
