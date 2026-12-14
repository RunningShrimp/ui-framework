//! Agent 面板(E9-M3 F7):内嵌 MCP 治理会话直驱工作台——`@eN` 快照、增量 Diff、
//! 只读工具、受控变更与破坏性动作 HITL 挂起,全链走 JSON-RPC 协议级 E2E。
//!
//! 出处:验收计划 §3 F7(计划 :80)+ M1 详设移交;基础设施全部复用 `forma-ax`
//! (E7:`GovernedSession` 统一治理门/审计/HITL)。验证级别:进程内协议级,
//! 非网络级(网络面归 `forma mcp serve` 与 E10);Token 上限为本场景断言口径。

use std::collections::{BTreeMap, BTreeSet};

use forma_ax::{
    AgentActionDispatcher, AgentActionSpec, AxContext, AxServer, GovernedSession, SessionProfile,
    TOOL_INVOKE_AGENT_ACTION, TOOL_PATCH_NODES,
};
use forma_engine::FrameEngine;
use forma_kernel::{FormaError, HitlLedger, PayloadValue, ReactiveGraph, RiskTier};
use forma_layout::Size;
use forma_render::CpuBackend;
use forma_rust_dsl::prelude::*;
use serde_json::{Value, json};

use crate::actions::{TOOL_APPROVE, TOOL_ROLLBACK_DELETE, Workbench};
use crate::workbench::{AuditRow, LIST_TOTAL, WorkbenchModel, build_workbench};

/// 快照 Token 预算(F7 验收口径):工作台场景紧凑投影字符数必须落在预算内。
pub const SNAPSHOT_CHAR_BUDGET: usize = 4_096;

/// 一次 Agent 面板协议级场景的产物(全部为可断言标量)。
#[derive(Clone, Debug, PartialEq)]
pub struct AgentPanelReport {
    /// `initialize` 握手成功。
    pub initialized: bool,
    /// 全量工具目录数(11 内嵌工具)。
    pub tools_listed: usize,
    /// `@eN` 快照字符数(≤ [`SNAPSHOT_CHAR_BUDGET`])。
    pub snapshot_chars: usize,
    /// 受控变更命中的叶文本锚(如 `@e5`)。
    pub target_anchor: String,
    /// `patch_nodes` 受控变更被受理。
    pub patch_applied: bool,
    /// 受控变更审计序号(会话治理门)。
    pub patch_audit_seq: Option<u64>,
    /// 受控变更自动开事务(E7 可逆工具检查点)。
    pub patch_checkpoint: bool,
    /// 增量 Diff 字符数(patch 后非空)。
    pub diff_chars: usize,
    /// 增量 Diff 含变更行(`~` 标记)。
    pub diff_changed: bool,
    /// 宿主按钮批准经工作台门落审计(M1 F4 面,同门同账基准行)。
    pub host_action_audited: bool,
    /// 破坏性 invoke 经 MCP 被治理门拒(目录 Destructive;MCP 通道不携带 HITL
    /// 证明,transport 契约一律拒绝;挂起属宿主侧 HITL,M1 F4)。
    pub destructive_rejected_by_gate: bool,
    /// 门级拒绝落审计(Blocked,两次 invoke 各一条)。
    pub destructive_blocked_audited: usize,
    /// 工作台存储迁移条数(仅宿主按钮批准的 1 条;MCP 无法迁移)。
    pub store_changes: usize,
    /// 只读 profile 会话的工具目录数(< 全量)。
    pub readonly_listed: usize,
    /// 只读 profile 拦截越级变更(patch 被拒)。
    pub readonly_blocks_patch: bool,
    /// `export_audit()` 与治理审计记录 1:1 对账通过。
    pub audit_matched: bool,
    /// 工作台审计记录条数。
    pub audit_rows: usize,
}

/// 把 UI-as-API 动作桥接为 [`AgentActionDispatcher`]:`forma/invoke_agent_action`
/// 的执行路径统一走 [`Workbench::run`](crate::actions::Workbench::run)——业务
/// 变更与宿主按钮同门同账,应用层不绕门。注意:E7 transport 契约下 MCP 通道
/// 不携带 HITL 证明,`invoke_agent_action`(门目录 Destructive)经
/// [`GovernedSession`] 一律被拒;本桥接器服务于带证明的服务器级调用路径。
struct WorkbenchActions<'a> {
    workbench: &'a mut Workbench,
    tick_ns: u64,
}

impl<'a> WorkbenchActions<'a> {
    fn new(workbench: &'a mut Workbench) -> Self {
        Self {
            workbench,
            tick_ns: 0,
        }
    }
}

impl AgentActionDispatcher for WorkbenchActions<'_> {
    fn describe(&self, action: &str) -> Option<AgentActionSpec> {
        let risk = match action {
            name if name == TOOL_APPROVE => RiskTier::ReadOnly,
            name if name == crate::actions::TOOL_REJECT => RiskTier::ReversibleMutation,
            name if name == TOOL_ROLLBACK_DELETE => RiskTier::Destructive,
            _ => return None,
        };
        Some(AgentActionSpec {
            action: action.to_owned(),
            risk,
        })
    }

    fn invoke(&mut self, action: &str, payload: &PayloadValue) -> Result<PayloadValue, FormaError> {
        // 契约:Destructive 由工具面先挂 HITL,不会走到这里。
        let params = payload_to_json(payload);
        self.tick_ns = self.tick_ns.saturating_add(1_000_000);
        let outcome = self.workbench.run(action, &params, None, self.tick_ns)?;
        let mut out = BTreeMap::new();
        out.insert(String::from("executed"), PayloadValue::Bool(true));
        out.insert(
            String::from("audit_seq"),
            PayloadValue::Num(outcome.audit_seq as f64),
        );
        if let Some(checkpoint) = outcome.checkpoint {
            out.insert(
                String::from("checkpoint"),
                PayloadValue::Num(checkpoint.0 as f64),
            );
        }
        Ok(PayloadValue::Map(out))
    }
}

/// 面板只读会话复用引擎时的空分发器(只读阶段不发起业务动作)。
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

/// 构造一条 JSON-RPC 请求行。
fn rpc(id: u64, method: &str, params: Value) -> String {
    json!({ "jsonrpc": "2.0", "id": id, "method": method, "params": params }).to_string()
}

/// 发一条 MCP 请求并解析响应;JSON-RPC error 视为场景失败(不静默)。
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

/// 发一条 MCP 请求并解析完整响应(error 响应原样返回,供门级拒绝断言)。
fn call_allowing_error(
    session: &mut GovernedSession,
    ctx: &mut AxContext<'_>,
    line: String,
) -> Result<Value, FormaError> {
    let Some(raw) = session.handle_request(ctx, &line) else {
        return Err(notification_response());
    };
    serde_json::from_str(&raw).map_err(|error| invalid(format!("响应非法 JSON: {error}")))
}

/// `tools/call` 响应的第一段文本内容。
fn content_text(result: &Value) -> Result<&str, FormaError> {
    result
        .get("content")
        .and_then(Value::as_array)
        .and_then(|items| items.first())
        .and_then(|item| item.get("text"))
        .and_then(Value::as_str)
        .ok_or_else(invalid_response_shape)
}

/// 在紧凑投影(YAML 形制 `  - "@eN": { role: .., name: ".." }`)里定位名称为
/// `name` 的锚(仅交互节点/语义容器设锚;AX-M13)。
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

/// [`PayloadValue`] → `serde_json::Value`(JSON 同构子集,域不变)。
fn payload_to_json(payload: &PayloadValue) -> Value {
    match payload {
        PayloadValue::Null => Value::Null,
        PayloadValue::Bool(flag) => Value::Bool(*flag),
        PayloadValue::Num(number) => json!(number),
        PayloadValue::Str(text) => Value::String(text.clone()),
        PayloadValue::List(items) => Value::Array(items.iter().map(payload_to_json).collect()),
        PayloadValue::Map(entries) => {
            let mut out = serde_json::Map::new();
            for (key, value) in entries {
                out.insert(key.clone(), payload_to_json(value));
            }
            Value::Object(out)
        }
    }
}

fn invalid(reason: String) -> FormaError {
    FormaError::InvalidOperation { reason }
}

fn invalid_response_shape() -> FormaError {
    invalid(String::from("MCP 响应缺 result"))
}

fn notification_response() -> FormaError {
    invalid(String::from("请求被静默丢弃(不应发生)"))
}

/// 跑 Agent 面板协议级 E2E 场景(F7):主会话快照/受控变更/业务动作/破坏性挂起,
/// 只读会话目录过滤与越级拦截,最后对账工作台审计导出。
///
/// # Errors
/// 协议响应缺 result / MCP 报错 / 快照锚缺失时返回 `InvalidOperation`(场景
/// 输入为合法序列,不应发生;不静默吞协议异常)。
pub fn run_agent_panel_scenario() -> Result<AgentPanelReport, FormaError> {
    let mut workbench = Workbench::new(LIST_TOTAL, None)?;
    // 宿主按钮同门同账:先经工作台治理门批准 1 条(M1 F4 面),MCP 面板阶段
    // 的对账必须包含这条宿主行;invoke_agent_action 在 MCP 通道一律被门拦,
    // 业务变更不得经 MCP 绕过宿主 HITL(E7 transport 契约)。
    workbench.run(
        crate::actions::TOOL_APPROVE,
        &json!({ "id": 0 }),
        None,
        1_000_000,
    )?;

    let status = String::from("待审批 0 · 迁移 0");
    let selected = BTreeSet::<u32>::new();
    let audit_rows: Vec<AuditRow> = Vec::new();
    let mut engine = FrameEngine::new(Size {
        width: 480.0,
        height: 800.0,
    });
    engine.backend = Box::new(CpuBackend::new(480, 800));
    let root = engine.tree.create_node();
    let view = build_workbench(WorkbenchModel {
        heading: "变更审批与故障处置工作台",
        status: &status,
        selected: &selected,
        audit_rows: &audit_rows,
        list_scroll_px: 0.0,
    });
    let mounted = mount(&mut engine, Some(root), &view)?;
    for sem in &mounted.semantics {
        engine.ax.register(sem.node, sem.role, &sem.name)?;
        engine.ax.update_states(sem.node, sem.states)?;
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
        let snapshot_text = content_text(&snapshot)?.to_owned();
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
        let diff_text = content_text(&diff)?.to_owned();
        diff_chars = diff_text.chars().count();
        diff_changed = diff_text.contains('~');

        // 契约(transport.rs):MCP 通道不携带 HITL 证明,TOOL_INVOKE_AGENT_ACTION
        // 在门目录登记为 Destructive → 任何 invoke(含只读业务动作)必然被门拒。
        let invoke = call_allowing_error(
            &mut session,
            &mut ctx,
            rpc(
                6,
                "tools/call",
                json!({
                    "name": TOOL_INVOKE_AGENT_ACTION,
                    "arguments": { "action": TOOL_APPROVE, "payload": { "id": 0 } },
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
                    "arguments": { "action": TOOL_ROLLBACK_DELETE, "payload": { "id": 1 } },
                }),
            ),
        )?;
        suspension_required = [invoke, rollback].iter().all(|response| {
            response
                .get("error")
                .and_then(|error| error.get("code"))
                .and_then(Value::as_i64)
                .is_some_and(|code| code == -32_000)
        });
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
    let host_action_audited = records.iter().any(|record| record.tool == TOOL_APPROVE);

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
        destructive_rejected_by_gate: suspension_required,
        destructive_blocked_audited,
        store_changes,
        readonly_listed,
        readonly_blocks_patch,
        audit_matched,
        audit_rows: records.len(),
    })
}

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used, clippy::expect_used)]

    use super::*;

    #[test]
    fn snapshot_stays_within_token_budget_and_lists_full_catalog() {
        let report = run_agent_panel_scenario().unwrap();
        assert!(report.initialized, "initialize 握手应成功");
        assert_eq!(report.tools_listed, 11, "全量目录应为 11 内嵌工具");
        assert!(
            report.snapshot_chars > 0 && report.snapshot_chars <= SNAPSHOT_CHAR_BUDGET,
            "快照 {} 字符越出预算 {SNAPSHOT_CHAR_BUDGET}",
            report.snapshot_chars,
        );
        assert!(report.target_anchor.starts_with("@e"), "锚格式应为目标候选");
        assert_eq!(
            report.snapshot_chars,
            run_agent_panel_scenario().unwrap().snapshot_chars,
            "同输入快照字符数必须确定",
        );
    }

    #[test]
    fn controlled_mutation_audits_with_transaction_checkpoint() {
        let report = run_agent_panel_scenario().unwrap();
        assert!(report.patch_applied, "受控变更应被受理");
        assert!(report.patch_audit_seq.is_some(), "受控变更必须落审计");
        assert!(report.patch_checkpoint, "可逆工具应自动开事务检查点");
        assert!(report.diff_changed, "增量 Diff 应含变更行");
        assert!(report.diff_chars > 0, "增量 Diff 非空");
    }

    #[test]
    fn host_seed_audits_and_export_reconciles() {
        let report = run_agent_panel_scenario().unwrap();
        assert!(report.host_action_audited, "宿主批准必须经工作台门落审计");
        assert!(report.audit_matched, "export_audit 必须与审计记录 1:1 对账");
        assert_eq!(report.audit_rows, 1, "仅宿主批准 1 条(MCP 无法迁移)");
        assert_eq!(report.store_changes, 1, "存储仅宿主批准 1 条迁移");
    }

    #[test]
    fn destructive_invokes_rejected_by_gate_without_store_mutation() {
        let report = run_agent_panel_scenario().unwrap();
        assert!(
            report.destructive_rejected_by_gate,
            "invoke 动作经 MCP 必须被门拒(error.code=-32000)",
        );
        assert_eq!(
            report.destructive_blocked_audited, 2,
            "两次 invoke 各落一条 Blocked 审计",
        );
        assert_eq!(report.store_changes, 1, "拒绝后存储仍仅宿主批准 1 条");
    }

    #[test]
    fn readonly_profile_filters_catalog_and_blocks_tier_escalation() {
        let report = run_agent_panel_scenario().unwrap();
        assert!(
            report.readonly_listed > 0 && report.readonly_listed < 11,
            "只读目录应非空且小于全量: {}",
            report.readonly_listed,
        );
        assert!(report.readonly_blocks_patch, "只读会话必须拦截越级变更");
    }
}
