//! End-to-end HITL governance, A2UI sandbox, 30 Hz SSE coalescing, and audit journal tests
//! (`SPEC-V4-06-R4`, `AC7`, `PC-02`).

#![allow(clippy::unwrap_used, clippy::expect_used)]

use std::fs;
use std::io::{Read, Write};
use std::net::TcpStream;
use std::path::PathBuf;
use std::sync::atomic::{AtomicU64, Ordering};
use std::thread;
use std::time::{Duration, Instant};

use forma_ax::{
    A2uiCompiler, AgentActionDispatcher, AgentActionSpec, AuditJournal, AuditVerdict, AxContext,
    GovernanceGate, LiveAxBridge, LiveAxConfig, SSE_MIN_INTERVAL_NS, SessionProfile, verify_dir,
};
use forma_kernel::{FormaError, InputSource, InsertPos, ReactiveGraph, RiskTier, Role};
use forma_runtime::{FrameEngine, HitlLedger, PayloadValue, Size};
use serde_json::json;

struct NoopActions;

impl AgentActionDispatcher for NoopActions {
    fn describe(&self, _action: &str) -> Option<AgentActionSpec> {
        None
    }

    fn invoke(
        &mut self,
        _action: &str,
        _payload: &PayloadValue,
    ) -> Result<PayloadValue, FormaError> {
        Err(FormaError::InvalidOperation {
            reason: "no actions".into(),
        })
    }
}

struct TempDirGuard(PathBuf);

impl TempDirGuard {
    fn new(label: &str) -> Self {
        static NEXT_ID: AtomicU64 = AtomicU64::new(0);
        let id = NEXT_ID.fetch_add(1, Ordering::Relaxed);
        let dir = std::env::temp_dir().join(format!(
            "forma-governance-e2e-{label}-{}-{id}",
            std::process::id()
        ));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).unwrap();
        Self(dir)
    }
}

impl Drop for TempDirGuard {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

#[test]
fn hitl_single_use_ticket_redeems_once_and_rejects_agent_confirm_and_replay() {
    let mut gate = GovernanceGate::new(0);
    gate.register_tool("delete_item", RiskTier::Destructive);
    let params = json!({"id": "row-42"});
    let mut deleted_count = 0u32;

    // Pre-approval call must fail closed without mutating state.
    let err = gate
        .execute("delete_item", &params, None, 10, |_| {
            deleted_count += 1;
            Ok(json!({"deleted": true}))
        })
        .unwrap_err();
    assert_eq!(
        err,
        FormaError::HitlApprovalRequired {
            tool: "delete_item".into(),
        }
    );
    assert_eq!(deleted_count, 0);

    // Issue ticket; synthetic Agent confirmation must be rejected while keeping request pending.
    let req = gate.ledger_mut().request_approval("delete_item").unwrap();
    let agent_err = gate
        .ledger_mut()
        .confirm(req, InputSource::Agent)
        .unwrap_err();
    assert_eq!(
        agent_err,
        FormaError::HitlApprovalRequired {
            tool: "delete_item".into(),
        }
    );

    // Human confirmation succeeds; first execute redeems ticket and mutates state.
    let proof = gate.ledger_mut().confirm(req, InputSource::Human).unwrap();
    let outcome = gate
        .execute("delete_item", &params, Some(&proof), 20, |_| {
            deleted_count += 1;
            Ok(json!({"deleted": true}))
        })
        .unwrap();
    assert_eq!(outcome.value, json!({"deleted": true}));
    assert_eq!(deleted_count, 1);

    // Replay with the exact same proof must fail closed without executing again.
    let replay_err = gate
        .execute("delete_item", &params, Some(&proof), 30, |_| {
            deleted_count += 1;
            Ok(json!({"deleted": true}))
        })
        .unwrap_err();
    assert_eq!(
        replay_err,
        FormaError::HitlApprovalRequired {
            tool: "delete_item".into(),
        }
    );
    assert_eq!(deleted_count, 1);

    let recs = gate.audit().records();
    assert_eq!(recs.len(), 3);
    assert_eq!(recs[0].verdict, AuditVerdict::Blocked);
    assert_eq!(recs[1].verdict, AuditVerdict::Approved);
    assert_eq!(recs[2].verdict, AuditVerdict::Blocked);

    // Persist audit records through AuditJournal and verify hash chain + tamper detection.
    let tmp = TempDirGuard::new("journal");
    let mut journal = AuditJournal::open(&tmp.0).unwrap();
    for rec in recs {
        journal.append("local-test", "w41-t4", rec).unwrap();
    }
    let clean = verify_dir(&tmp.0);
    assert!(clean.records >= 3, "got {}", clean.records);
    assert!(clean.first_break.is_none(), "{clean:?}");

    let seg = fs::read_dir(&tmp.0)
        .unwrap()
        .map(|e| e.unwrap().path())
        .find(|p| p.extension().is_some_and(|ext| ext == "jsonl"))
        .unwrap();
    let mut raw = fs::read_to_string(&seg).unwrap();
    let pos = raw.find("delete_item").unwrap();
    raw.replace_range(pos..pos + 1, "x");
    fs::write(&seg, raw).unwrap();
    let tampered = verify_dir(&tmp.0);
    assert!(tampered.first_break.is_some(), "{tampered:?}");
}

#[test]
fn a2ui_sandbox_accepts_valid_jsonl_and_blocks_xss_unlisted_and_ungated_destructive() {
    let compiler = A2uiCompiler::default_a2ui();
    let mut hitl = HitlLedger::new();

    let valid = r#"{"type":"Column","children":[{"type":"Button","label":"Save"}]}"#;
    let compiled = compiler
        .compile_jsonl_at(valid, &mut hitl, None, 1_000)
        .unwrap();
    assert_eq!(compiled.node_count, 2);
    assert!(!compiled.commands.is_empty());

    let rejected_cases = [
        (
            "script tag",
            r#"{"type":"Text","label":"<script>alert(1)</script>"}"#,
        ),
        (
            "javascript href",
            r#"{"type":"Button","label":"Go","href":"javascript:alert(1)"}"#,
        ),
        (
            "unlisted component",
            r#"{"type":"WebView","label":"Embed"}"#,
        ),
        (
            "unlisted onClick prop",
            r#"{"type":"Button","label":"Click","onClick":"alert(1)"}"#,
        ),
        (
            "destructive without proof",
            r#"{"type":"Button","label":"Wipe","destructive":true}"#,
        ),
    ];
    for (name, payload) in rejected_cases {
        let res = compiler.compile_jsonl_at(payload, &mut hitl, None, 1_000);
        assert!(res.is_err(), "expected A2UI rejection for {name}");
    }
}

#[test]
fn live_ax_bridge_sse_enforces_auth_and_coalesces_at_30hz_deterministically() {
    let mut bridge = LiveAxBridge::from_config(LiveAxConfig {
        tcp_addr: Some("127.0.0.1:0".parse().unwrap()),
        unix_socket: None,
        named_pipe: None,
        bearer_token: "w41-sse-secret".into(),
        profile: SessionProfile::Sandbox,
    })
    .unwrap();
    let addr = bridge.tcp_addr().unwrap();
    let host = format!("127.0.0.1:{}", addr.port());

    let graph = ReactiveGraph::new();
    let mut engine = FrameEngine::new(Size {
        width: 400.0,
        height: 300.0,
    });
    let root = engine.create_node();
    let btn = engine.create_node();
    engine.insert_child(root, btn, InsertPos::Append).unwrap();
    engine.register_ax(btn, Role::Button, "Initial").unwrap();
    engine.tick(&graph, root).unwrap();

    let mut hitl = HitlLedger::new();
    let mut actions = NoopActions;
    let mut ctx = AxContext {
        graph: &graph,
        engine: &mut engine,
        root,
        hitl: &mut hitl,
        actions: &mut actions,
    };

    // Unauthenticated GET /events must return 401.
    let mut unauth = TcpStream::connect(addr).unwrap();
    write!(
        unauth,
        "GET /events HTTP/1.1\r\nHost: {host}\r\nAccept: text/event-stream\r\n\r\n"
    )
    .unwrap();
    let mut unauth_resp = String::new();
    unauth.read_to_string(&mut unauth_resp).unwrap();
    assert!(unauth_resp.starts_with("HTTP/1.1 401"), "{unauth_resp}");

    // Authenticated GET /events upgrades to SSE and receives coalesced frames.
    let mut sse = TcpStream::connect(addr).unwrap();
    sse.set_read_timeout(Some(Duration::from_millis(500)))
        .unwrap();
    write!(
        sse,
        "GET /events HTTP/1.1\r\nHost: {host}\r\nAuthorization: Bearer w41-sse-secret\r\nAccept: text/event-stream\r\n\r\n"
    )
    .unwrap();
    let deadline = Instant::now() + Duration::from_millis(500);
    while bridge.poll_once(&mut ctx).unwrap() == 0 && Instant::now() < deadline {
        thread::yield_now();
    }

    let mut header_buf = [0u8; 256];
    let n = sse.read(&mut header_buf).unwrap();
    let headers = String::from_utf8_lossy(&header_buf[..n]);
    assert!(headers.starts_with("HTTP/1.1 200"), "{headers}");
    assert!(headers.contains("text/event-stream"), "{headers}");

    // Deterministic baseline (t=0) returns None.
    assert!(bridge.emit_semantics_if_changed(ctx.engine, 1, 0).is_none());

    // First mutation at t=0 emits immediately.
    ctx.engine.register_ax(btn, Role::Button, "Step 1").unwrap();
    let ev1 = bridge
        .emit_semantics_if_changed(ctx.engine, 2, 0)
        .expect("first diff emitted");

    let mut frame_buf = [0u8; 1024];
    let fn_read = sse.read(&mut frame_buf).unwrap();
    let frame_text = String::from_utf8_lossy(&frame_buf[..fn_read]);
    assert!(frame_text.contains("event: semantics_diff"), "{frame_text}");
    assert!(frame_text.contains("Step 1"), "{frame_text}");

    // Mutation inside the 30 Hz window (10 ms < 33.333 ms) is coalesced.
    const { assert!(10_000_000 < SSE_MIN_INTERVAL_NS) };
    ctx.engine.register_ax(btn, Role::Button, "Step 2").unwrap();
    assert!(
        bridge
            .emit_semantics_if_changed(ctx.engine, 3, 10_000_000)
            .is_none()
    );

    // Past the 30 Hz window (40 ms >= 33.333 ms), the coalesced diff emits with next generation.
    let ev2 = bridge
        .emit_semantics_if_changed(ctx.engine, 4, 40_000_000)
        .expect("coalesced diff emitted");
    assert_eq!(ev2.semantics_gen, ev1.semantics_gen + 1);
    assert!(ev2.diff.contains("Step 2"), "{}", ev2.diff);
}
