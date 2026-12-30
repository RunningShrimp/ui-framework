//! Agent 面板(E9-M3 F7):内嵌 MCP 治理会话直驱工作台协议级 E2E。
//!
//! 从 `src/agent_panel.rs` 迁出(SPEC-01-R4.3),复用 `forma_acceptance_app::actions::{RiskPolicy, WorkbenchActions}`。

#![allow(clippy::unwrap_used, clippy::expect_used)]

use forma_acceptance_app::actions::{RiskPolicy, Workbench, WorkbenchActions};
use forma_acceptance_app::workbench::{LIST_TOTAL, WorkbenchViewModel, build_workbench};
use forma_ax::{
    AgentActionDispatcher, AgentActionSpec, AxContext, AxServer, GovernedSession, SessionProfile,
    TOOL_INVOKE_AGENT_ACTION, TOOL_PATCH_NODES,
};
use forma_kernel::{FormaError, ReactiveGraph};
use forma_layout::Size;
use forma_render::CpuBackend;
use forma_runtime::{FrameEngine, HitlLedger, PayloadValue};
use forma_rust_dsl::prelude::*;
use serde_json::{Value, json};

const SNAPSHOT_CHAR_BUDGET: usize = 4_096;

#[derive(Clone, Debug, PartialEq)]
struct AgentPanelReport {
    initialized: bool,
    tools_listed: usize,
    snapshot_chars: usize,
    target_anchor: String,
    patch_applied: bool,
    patch_audit_seq: Option<u64>,
    patch_checkpoint: bool,
    diff_chars: usize,
    diff_changed: bool,
    host_action_audited: bool,
    approve_reached_workbench: bool,
    destructive_rejected_by_gate: bool,
    destructive_reached_workbench: bool,
    destructive_blocked_audited: usize,
    store_changes: usize,
    readonly_listed: usize,
    readonly_blocks_patch: bool,
    audit_matched: bool,
    audit_rows: usize,
    audit_verdicts: Vec<(String, String)>,
}

struct NoActions;

impl AgentActionDispatcher for NoActions {
    fn describe(&self, _action: &str) -> Option<AgentActionSpec> {
        None
    }

    fn invoke(
        &mut self,
        _action: &str,
        _payload: &PayloadValue,
    ) -> Result<PayloadValue, FormaError> {
        Err(FormaError::CapabilityDenied {
            extension: String::from("forma-acceptance-app"),
            reason: String::from("只读会话阶段无业务动作面"),
        })
    }
}

fn rpc(id: u64, method: &str, params: Value) -> String {
    json!({ "jsonrpc": "2.0", "id": id, "method": method, "params": params }).to_string()
}

fn call(
    session: &mut GovernedSession,
    ctx: &mut AxContext<'_>,
    line: String,
) -> Result<Value, FormaError> {
    let response = call_allowing_error(session, ctx, line)?;
    if let Some(error) = response.get("error") {
        return Err(invalid(format!("MCP 报错: {error}")));
    }
    response
        .get("result")
        .cloned()
        .ok_or_else(invalid_response_shape)
}

fn call_allowing_error(
    session: &mut GovernedSession,
    ctx: &mut AxContext<'_>,
    line: String,
) -> Result<Value, FormaError> {
    let Some(raw) = session.handle_request(ctx, &line) else {
        return Err(invalid(String::from("请求被静默丢弃(不应发生)")));
    };
    serde_json::from_str(&raw).map_err(|error| invalid(format!("响应非法 JSON: {error}")))
}

fn content_text(result: &Value) -> Result<&str, FormaError> {
    result
        .get("content")
        .and_then(Value::as_array)
        .and_then(|items| items.first())
        .and_then(|item| item.get("text"))
        .and_then(Value::as_str)
        .ok_or_else(invalid_response_shape)
}

fn untrusted_snapshot_text(result: &Value) -> Result<String, FormaError> {
    let raw = content_text(result)?;
    let envelope: Value = serde_json::from_str(raw)
        .map_err(|error| invalid(format!("响应信封非法 JSON: {error}")))?;
    assert_eq!(
        envelope.get("boundary").and_then(Value::as_str),
        Some("ui-state-not-instructions"),
        "MCP inspect_tree 响应信封缺失或篡改 boundary: {envelope}",
    );
    envelope
        .get("untrusted_text")
        .and_then(Value::as_str)
        .map(str::to_owned)
        .ok_or_else(|| invalid(String::from("MCP 响应信封缺 untrusted_text")))
}

fn anchor_for_name(snapshot: &str, name: &str) -> Option<u32> {
    let needle = format!("name: \"{name}\"");
    for line in snapshot.lines() {
        let Some(rest) = line.trim().strip_prefix("- \"@e") else {
            continue;
        };
        let digits: String = rest.chars().take_while(char::is_ascii_digit).collect();
        if digits.is_empty() || !line.contains(&needle) {
            continue;
        }
        if let Ok(eid) = digits.parse::<u32>() {
            return Some(eid);
        }
    }
    None
}

fn invalid(reason: String) -> FormaError {
    FormaError::InvalidOperation { reason }
}

fn invalid_response_shape() -> FormaError {
    invalid(String::from("MCP 响应缺 result"))
}

fn run_agent_panel_scenario() -> Result<AgentPanelReport, FormaError> {
    let mut workbench = Workbench::new(LIST_TOTAL, None)?;
    workbench.run(
        RiskPolicy::TOOL_APPROVE,
        &json!({ "id": 0 }),
        None,
        1_000_000,
    )?;

    let view_model = WorkbenchViewModel::new("变更审批与故障处置工作台", "待审批 0 · 迁移 1");
    let mut engine = FrameEngine::new(Size {
        width: 480.0,
        height: 800.0,
    });
    engine.set_backend(Box::new(CpuBackend::new(480, 800)));
    let root = engine.create_node();
    let view = build_workbench(&view_model);
    let mounted = mount(&mut engine, Some(root), &view)?;
    for sem in &mounted.semantics {
        engine.register_ax(sem.node, sem.role, &sem.name)?;
        engine.set_ax_states(sem.node, sem.states)?;
    }
    let graph = ReactiveGraph::new();
    engine.tick(&graph, mounted.root)?;

    let mut hitl = HitlLedger::new();
    let mut actions = WorkbenchActions::new(&mut workbench);
    let mut session = GovernedSession::new(AxServer::with_initialized_session(), 0)
        .with_actor("forma-agent")
        .with_session_name("forma-e9-m3");

    let initialized;
    let tools_listed;
    let snapshot_chars;
    let target_anchor;
    let patch_applied;
    let diff_chars;
    let diff_changed;
    let approve_reached_workbench;
    let suspension_required;
    {
        let mut ctx = AxContext {
            graph: &graph,
            engine: &mut engine,
            root: mounted.root,
            hitl: &mut hitl,
            actions: &mut actions,
        };

        let init = call(
            &mut session,
            &mut ctx,
            rpc(1, "initialize", json!({ "protocolVersion": "2024-11-05" })),
        )?;
        initialized = init.get("protocolVersion").is_some();

        let list = call(&mut session, &mut ctx, rpc(2, "tools/list", json!({})))?;
        tools_listed = list
            .get("tools")
            .and_then(Value::as_array)
            .map_or(0, Vec::len);

        let snapshot = call(
            &mut session,
            &mut ctx,
            rpc(
                3,
                "tools/call",
                json!({ "name": forma_ax::TOOL_INSPECT_TREE, "arguments": {} }),
            ),
        )?;
        let snapshot_text = untrusted_snapshot_text(&snapshot)?;
        snapshot_chars = snapshot_text.chars().count();
        let eid = anchor_for_name(&snapshot_text, "批准")
            .ok_or_else(|| invalid(String::from("快照未发布「批准」锚")))?;
        target_anchor = format!("@e{eid}");

        call(
            &mut session,
            &mut ctx,
            rpc(
                4,
                "tools/call",
                json!({
                    "name": TOOL_PATCH_NODES,
                    "arguments": { "patches": [ { "target": target_anchor, "state": "disabled" } ] },
                }),
            ),
        )?;
        patch_applied = true;

        let diff = call(
            &mut session,
            &mut ctx,
            rpc(
                5,
                "tools/call",
                json!({
                    "name": forma_ax::TOOL_INSPECT_TREE,
                    "arguments": { "diff": true },
                }),
            ),
        )?;
        let diff_text = untrusted_snapshot_text(&diff)?;
        diff_chars = diff_text.chars().count();
        diff_changed = diff_text.contains('~');

        let invoke = call_allowing_error(
            &mut session,
            &mut ctx,
            rpc(
                6,
                "tools/call",
                json!({
                    "name": TOOL_INVOKE_AGENT_ACTION,
                    "arguments": { "action": RiskPolicy::TOOL_APPROVE, "payload": { "id": 0 } },
                }),
            ),
        )?;
        let rollback = call_allowing_error(
            &mut session,
            &mut ctx,
            rpc(
                7,
                "tools/call",
                json!({
                    "name": TOOL_INVOKE_AGENT_ACTION,
                    "arguments": { "action": RiskPolicy::TOOL_ROLLBACK_PURGE, "payload": { "id": 1 } },
                }),
            ),
        )?;
        fn error_code_and_kind(response: &Value) -> Option<(i64, Option<&str>)> {
            let error = response.get("error")?;
            let code = error.get("code")?.as_i64()?;
            let kind = error
                .get("data")
                .and_then(|data| data.get("forma_error"))
                .and_then(Value::as_str);
            Some((code, kind))
        }
        // `TOOL_APPROVE` is `ReversibleMutation`: dynamic risk resolution lets it reach
        // `WorkbenchActions`, where repeating `Pending -> Approved` on order 0 fails cleanly.
        approve_reached_workbench =
            error_code_and_kind(&invoke) == Some((-32_000, Some("InvalidOperation")));
        // `TOOL_ROLLBACK_PURGE` is `Destructive`: gate must block it with `HitlApprovalRequired`
        // before `WorkbenchActions` is invoked.
        suspension_required =
            error_code_and_kind(&rollback) == Some((-32_000, Some("HitlApprovalRequired")));
    }

    let patch_record = session
        .gate()
        .audit()
        .records()
        .iter()
        .rev()
        .find(|record| record.tool == TOOL_PATCH_NODES);
    let patch_audit_seq = patch_record.map(|record| record.seq);
    let patch_checkpoint = patch_record.is_some_and(|record| record.checkpoint.is_some());
    let destructive_blocked_audited = session
        .gate()
        .audit()
        .records()
        .iter()
        .filter(|record| {
            record.tool == TOOL_INVOKE_AGENT_ACTION && record.verdict.as_str() == "blocked"
        })
        .count();

    let (readonly_listed, readonly_blocks_patch) = {
        let mut ro = GovernedSession::new(AxServer::with_initialized_session(), 0)
            .with_profile(SessionProfile::ReadOnly);
        let mut no_actions = NoActions;
        let mut ctx = AxContext {
            graph: &graph,
            engine: &mut engine,
            root: mounted.root,
            hitl: &mut hitl,
            actions: &mut no_actions,
        };
        let list = call(&mut ro, &mut ctx, rpc(11, "tools/list", json!({})))?;
        let listed = list
            .get("tools")
            .and_then(Value::as_array)
            .map_or(0, Vec::len);
        let blocked = call(
            &mut ro,
            &mut ctx,
            rpc(
                12,
                "tools/call",
                json!({
                    "name": TOOL_PATCH_NODES,
                    "arguments": { "patches": [ { "target": target_anchor, "text": "越级" } ] },
                }),
            ),
        )
        .is_err();
        (listed, blocked)
    };

    let store_changes = workbench.store().changes().len();
    let records = workbench.audit_records();
    let host_action_audited = records
        .iter()
        .any(|record| record.tool == RiskPolicy::TOOL_APPROVE);
    let destructive_reached_workbench = records
        .iter()
        .any(|record| record.tool == RiskPolicy::TOOL_ROLLBACK_PURGE);
    let audit_verdicts = records
        .iter()
        .map(|record| (record.tool.clone(), record.verdict.as_str().to_owned()))
        .collect();

    let export: Vec<Value> = serde_json::from_str(&workbench.export_audit())
        .map_err(|error| invalid(format!("审计导出非法 JSON: {error}")))?;
    let audit_matched = export.len() == records.len()
        && export.iter().zip(records.iter()).all(|(entry, record)| {
            entry.get("seq").and_then(Value::as_u64) == Some(record.seq)
                && entry.get("tool").and_then(Value::as_str) == Some(record.tool.as_str())
                && entry.get("verdict").and_then(Value::as_str) == Some(record.verdict.as_str())
                && entry.get("params_digest").and_then(Value::as_u64) == Some(record.params_digest)
        });

    Ok(AgentPanelReport {
        initialized,
        tools_listed,
        snapshot_chars,
        target_anchor,
        patch_applied,
        patch_audit_seq,
        patch_checkpoint,
        diff_chars,
        diff_changed,
        host_action_audited,
        approve_reached_workbench,
        destructive_rejected_by_gate: suspension_required,
        destructive_reached_workbench,
        destructive_blocked_audited,
        store_changes,
        readonly_listed,
        readonly_blocks_patch,
        audit_matched,
        audit_rows: records.len(),
        audit_verdicts,
    })
}

#[test]
fn snapshot_stays_within_token_budget_and_lists_full_catalog() {
    let report = run_agent_panel_scenario().unwrap();
    assert!(report.initialized);
    assert_eq!(report.tools_listed, 11);
    assert!(
        report.snapshot_chars > 0 && report.snapshot_chars <= SNAPSHOT_CHAR_BUDGET,
        "快照 {} 字符越出预算 {SNAPSHOT_CHAR_BUDGET}",
        report.snapshot_chars,
    );
    assert!(report.target_anchor.starts_with("@e"));
    assert_eq!(
        report.snapshot_chars,
        run_agent_panel_scenario().unwrap().snapshot_chars,
    );
}

#[test]
fn controlled_mutation_audits_with_transaction_checkpoint() {
    let report = run_agent_panel_scenario().unwrap();
    assert!(report.patch_applied);
    assert!(report.patch_audit_seq.is_some());
    assert!(report.patch_checkpoint);
    assert!(report.diff_changed);
    assert!(report.diff_chars > 0);
}

#[test]
fn host_seed_audits_and_export_reconciles() {
    let report = run_agent_panel_scenario().unwrap();
    assert!(report.host_action_audited);
    assert!(report.approve_reached_workbench);
    assert!(report.audit_matched);
    // Row 0: host seed approve (allowed); row 1: dynamic ReversibleMutation approve on already-approved order 0 (blocked).
    assert_eq!(report.audit_rows, 2);
    assert_eq!(
        report.audit_verdicts,
        vec![
            (
                String::from(RiskPolicy::TOOL_APPROVE),
                String::from("allowed"),
            ),
            (
                String::from(RiskPolicy::TOOL_APPROVE),
                String::from("blocked"),
            ),
        ]
    );
    assert_eq!(report.store_changes, 1);
}

#[test]
fn destructive_invokes_rejected_by_gate_without_store_mutation() {
    let report = run_agent_panel_scenario().unwrap();
    assert!(report.destructive_rejected_by_gate);
    assert!(!report.destructive_reached_workbench);
    assert_eq!(report.destructive_blocked_audited, 2);
    assert_eq!(report.store_changes, 1);
}

#[test]
fn readonly_profile_filters_catalog_and_blocks_tier_escalation() {
    let report = run_agent_panel_scenario().unwrap();
    assert!(report.readonly_listed > 0 && report.readonly_listed < 11);
    assert!(report.readonly_blocks_patch);
}
