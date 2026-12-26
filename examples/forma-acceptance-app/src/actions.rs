//! 审批动作、单一 `RiskPolicy` 真源与治理接线(SPEC-01-R4.2)。
//!
//! 出处:验收计划 §3 F3/F4/F8;治理语义 = forma-ax `GovernanceGate`。
//! 应用层不绕门;所有工具名与 [`RiskTier`] 映射统一读取 [`RiskPolicy`]。

use std::collections::BTreeMap;
use std::path::Path;

use forma_ax::{
    AgentActionDispatcher, AgentActionSpec, AuditJournal, AuditRecord, GovernanceGate, ToolOutcome,
};
use forma_kernel::{
    ApprovalRequestId, CheckpointId, FormaError, HitlApprovalProof, InputSource, PayloadValue,
    RiskTier,
};
use serde_json::Value;

use crate::domain::{OrderSnapshot, OrderState, Store};
use crate::workbench::AuditRow;

/// 单一工具风险策略真源(SPEC-01-R4.2)。
///
/// 工具栏(`workbench.rs`)、治理门(`Workbench::new`)与 Agent/MCP 分发器
/// (`WorkbenchActions`)全部统一读取此类型,消除重复 `RiskTier` 映射表。
pub struct RiskPolicy;

impl RiskPolicy {
    /// 查询变更单(严格只读:零领域变更、零检查点、零业务审计写入)。
    pub const TOOL_QUERY_ORDER: &'static str = "workbench.query_order";
    /// 批准变更单(可逆变更:创建检查点并支持回滚至 `Pending`)。
    pub const TOOL_APPROVE: &'static str = "workbench.approve";
    /// 驳回变更单(可逆变更:创建检查点并支持回滚至 `Pending`)。
    pub const TOOL_REJECT: &'static str = "workbench.reject";
    /// 回滚清除变更单(破坏性终态:必须携带有效 HITL 审批证明)。
    pub const TOOL_ROLLBACK_PURGE: &'static str = "workbench.rollback_purge";

    /// 全部已登记工具与风险等级。
    pub const ALL: &'static [(&'static str, RiskTier)] = &[
        (Self::TOOL_QUERY_ORDER, RiskTier::ReadOnly),
        (Self::TOOL_APPROVE, RiskTier::ReversibleMutation),
        (Self::TOOL_REJECT, RiskTier::ReversibleMutation),
        (Self::TOOL_ROLLBACK_PURGE, RiskTier::Destructive),
    ];

    /// 查询工具名对应的风险等级;未登记返回 `None`。
    #[must_use]
    pub fn tier_of(tool: &str) -> Option<RiskTier> {
        Self::ALL
            .iter()
            .find(|(name, _)| *name == tool)
            .map(|(_, tier)| *tier)
    }

    /// 返回变更类工具的目标状态;只读或未登记工具返回 `None`。
    #[must_use]
    pub fn target_state(tool: &str) -> Option<OrderState> {
        match tool {
            Self::TOOL_APPROVE => Some(OrderState::Approved),
            Self::TOOL_REJECT => Some(OrderState::Rejected),
            Self::TOOL_ROLLBACK_PURGE => Some(OrderState::RolledBack),
            _ => None,
        }
    }
}

/// 审批盾拒绝留痕(F4:合成确认/人工撤销的台账外记录)。
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct RefusalEntry {
    /// 应用层单调序号(自 0 起)。
    pub seq: u64,
    /// 虚拟时钟刻度。
    pub tick_ns: u64,
    /// 拒绝原因。
    pub reason: String,
}

/// 工作台运行时:治理门 + 纯领域存储 + 检查点快照 + 审计日志 + 拒绝留痕。
pub struct Workbench {
    gate: GovernanceGate,
    store: Store,
    checkpoints: BTreeMap<CheckpointId, OrderSnapshot>,
    journal: Option<AuditJournal>,
    refusals: Vec<RefusalEntry>,
    next_refusal_seq: u64,
    actor: String,
    session: String,
}

impl Workbench {
    /// 构建工作台:按 [`RiskPolicy::ALL`] 登记全部工具;`journal_dir` 给出时开启哈希链落盘。
    ///
    /// # Errors
    /// 审计日志目录不可用时返回 `InvalidOperation`。
    pub fn new(total: usize, journal_dir: Option<&Path>) -> Result<Self, FormaError> {
        let mut gate = GovernanceGate::new(0);
        for &(tool, tier) in RiskPolicy::ALL {
            gate.register_tool(tool, tier);
        }
        let journal = match journal_dir {
            Some(dir) => {
                Some(
                    AuditJournal::open(dir).map_err(|error| FormaError::InvalidOperation {
                        reason: format!("审计日志不可用: {error}"),
                    })?,
                )
            }
            None => None,
        };
        Ok(Self {
            gate,
            store: Store::seed(total),
            checkpoints: BTreeMap::new(),
            journal,
            refusals: Vec::new(),
            next_refusal_seq: 0,
            actor: String::from("operator"),
            session: String::from("forma-e9-m1"),
        })
    }

    /// 只读领域存储。
    #[must_use]
    pub fn store(&self) -> &Store {
        &self.store
    }

    /// 治理审计记录只读访问(F8 对账源)。
    #[must_use]
    pub fn audit_records(&self) -> &[AuditRecord] {
        self.gate.audit().records()
    }

    /// 审计视图行投影(Debug 裁决名)。
    #[must_use]
    pub fn audit_rows(&self) -> Vec<AuditRow> {
        self.audit_records()
            .iter()
            .map(|record| AuditRow {
                seq: record.seq,
                tick_ns: record.tick_ns,
                tool: record.tool.clone(),
                verdict: format!("{:?}", record.verdict),
            })
            .collect()
    }

    /// 按工具名与裁决过滤审计行(F8 查询入口;`None` 表示不过滤该维)。
    #[must_use]
    pub fn audit_rows_matching(&self, tool: Option<&str>, verdict: Option<&str>) -> Vec<AuditRow> {
        self.audit_rows()
            .into_iter()
            .filter(|row| tool.is_none_or(|name| row.tool == name))
            .filter(|row| verdict.is_none_or(|name| row.verdict == name))
            .collect()
    }

    /// 审计导出(F8 对账载体):canonical JSON 数组,与 [`Self::audit_records`] 1:1。
    #[must_use]
    pub fn export_audit(&self) -> String {
        let entries: Vec<Value> = self
            .audit_records()
            .iter()
            .map(|record| {
                serde_json::json!({
                    "seq": record.seq,
                    "tick_ns": record.tick_ns,
                    "tool": record.tool,
                    "verdict": record.verdict.as_str(),
                    "params_digest": record.params_digest,
                    "checkpoint": record.checkpoint.map(|checkpoint| checkpoint.0),
                })
            })
            .collect();
        serde_json::to_string(&entries).unwrap_or_else(|_| String::from("[]"))
    }

    /// 拒绝留痕只读访问。
    #[must_use]
    pub fn refusals(&self) -> &[RefusalEntry] {
        &self.refusals
    }

    /// 待决审批数(审批盾角标)。
    #[must_use]
    pub fn pending_len(&self) -> usize {
        self.gate.ledger().pending_len()
    }

    /// 统一执行入口:所有工具调用必经治理门并同步落哈希链日志。
    ///
    /// - `ReadOnly`(`query_order`):仅持有不可变 `&Store` 引用,零状态/版本/业务审计变更,无检查点。
    /// - `ReversibleMutation`(`approve`/`reject`):保存变更前快照并绑定返回的 `CheckpointId`。
    /// - `Destructive`(`rollback_purge`):必须携带有效一次性 HITL 审批证明。
    ///
    /// # Errors
    /// 治理门拒绝、非法状态迁移或日志写盘失败时返回错误。
    pub fn run(
        &mut self,
        tool: &str,
        params: &Value,
        proof: Option<&HitlApprovalProof>,
        tick_ns: u64,
    ) -> Result<ToolOutcome, FormaError> {
        let mut pending_snapshot: Option<OrderSnapshot> = None;
        let store = &mut self.store;
        let outcome = self.gate.execute(tool, params, proof, tick_ns, |params| {
            let (value, snapshot) = dispatch_tool(store, tool, params)?;
            pending_snapshot = snapshot;
            Ok(value)
        })?;
        if let (Some(checkpoint), Some(snapshot)) = (outcome.checkpoint, pending_snapshot) {
            self.checkpoints.insert(checkpoint, snapshot);
        }
        self.seal_journal(tool)?;
        Ok(outcome)
    }

    /// 按可逆变更检查点回滚变更单(如将 `approve`/`reject` 干净恢复至 `Pending`)。
    ///
    /// # Errors
    /// 检查点不存在/已消费时返回 `TransactionStale`;目标订单已清除时返回 `InvalidOperation`。
    pub fn rollback_checkpoint(
        &mut self,
        checkpoint: CheckpointId,
    ) -> Result<OrderSnapshot, FormaError> {
        let Some(snapshot) = self.checkpoints.remove(&checkpoint) else {
            return Err(FormaError::TransactionStale { checkpoint });
        };
        self.store.rollback_to_snapshot(snapshot)?;
        Ok(snapshot)
    }

    /// 登记一次破坏性工具调用(审批盾弹出)。
    ///
    /// # Errors
    /// 待决队列满时返回 `ApprovalQueueFull`。
    pub fn request_destructive(&mut self) -> Result<ApprovalRequestId, FormaError> {
        self.gate
            .ledger_mut()
            .request_approval(RiskPolicy::TOOL_ROLLBACK_PURGE)
    }

    /// 审批盾确认:仅人类输入可签发;合成确认被拒并留痕。
    ///
    /// # Errors
    /// 非人类源/未知请求返回 `HitlApprovalRequired`。
    pub fn confirm_destructive(
        &mut self,
        id: ApprovalRequestId,
        source: InputSource,
        tick_ns: u64,
    ) -> Result<HitlApprovalProof, FormaError> {
        match self.gate.ledger_mut().confirm(id, source) {
            Ok(proof) => Ok(proof),
            Err(error) => {
                self.record_refusal(tick_ns, format!("审批盾确认被拒({source:?}): {error}"));
                Err(error)
            }
        }
    }

    /// 人工撤销待决请求(拒绝留痕,无证明产生)。
    ///
    /// # Errors
    /// 未知请求返回 `HitlApprovalRequired`。
    pub fn cancel_destructive(
        &mut self,
        id: ApprovalRequestId,
        tick_ns: u64,
    ) -> Result<String, FormaError> {
        let tool = self.gate.ledger_mut().cancel(id)?;
        self.record_refusal(tick_ns, format!("待决审批已撤销: {tool}"));
        Ok(tool)
    }

    fn record_refusal(&mut self, tick_ns: u64, reason: String) {
        self.refusals.push(RefusalEntry {
            seq: self.next_refusal_seq,
            tick_ns,
            reason,
        });
        self.next_refusal_seq += 1;
    }

    fn seal_journal(&mut self, tool: &str) -> Result<(), FormaError> {
        let Some(journal) = self.journal.as_mut() else {
            return Ok(());
        };
        let Some(record) = self
            .gate
            .audit()
            .records()
            .iter()
            .rev()
            .find(|record| record.tool == tool)
        else {
            return Ok(());
        };
        journal
            .append(&self.actor, &self.session, record)
            .map(|_hash| ())
            .map_err(|error| FormaError::InvalidOperation {
                reason: format!("审计日志写入失败: {error}"),
            })
    }
}

/// 将 UI-as-API 动作桥接为 [`AgentActionDispatcher`],复用 [`RiskPolicy::tier_of`] 真源。
pub struct WorkbenchActions<'a> {
    workbench: &'a mut Workbench,
    tick_ns: u64,
}

impl<'a> WorkbenchActions<'a> {
    /// 构建绑定到工作台的动作分发器。
    #[must_use]
    pub fn new(workbench: &'a mut Workbench) -> Self {
        Self {
            workbench,
            tick_ns: 0,
        }
    }
}

impl AgentActionDispatcher for WorkbenchActions<'_> {
    fn describe(&self, action: &str) -> Option<AgentActionSpec> {
        let risk = RiskPolicy::tier_of(action)?;
        Some(AgentActionSpec {
            action: action.to_owned(),
            risk,
        })
    }

    fn invoke(&mut self, action: &str, payload: &PayloadValue) -> Result<PayloadValue, FormaError> {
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

fn parse_order_id(params: &Value) -> Result<u32, FormaError> {
    let Some(id) = params.get("id").and_then(Value::as_u64) else {
        return Err(FormaError::InvalidOperation {
            reason: String::from("参数缺少数值 id"),
        });
    };
    u32::try_from(id).map_err(|_| FormaError::InvalidOperation {
        reason: format!("id 越界: {id}"),
    })
}

/// 纯只读查询处理器:签名仅接受不可变 `&Store`,编译期杜绝领域写入。
fn query_order(store: &Store, id: u32) -> Result<Value, FormaError> {
    let Some(order) = store.order(id) else {
        return Err(FormaError::InvalidOperation {
            reason: format!("未知变更单 id={id}"),
        });
    };
    Ok(serde_json::json!({
        "id": order.id,
        "title": order.title,
        "severity": format!("{:?}", order.severity),
        "state": format!("{:?}", order.state()),
        "version": order.version(),
    }))
}

fn dispatch_tool(
    store: &mut Store,
    tool: &str,
    params: &Value,
) -> Result<(Value, Option<OrderSnapshot>), FormaError> {
    let id = parse_order_id(params)?;
    if tool == RiskPolicy::TOOL_QUERY_ORDER {
        return query_order(store, id).map(|value| (value, None));
    }
    let Some(to) = RiskPolicy::target_state(tool) else {
        return Err(FormaError::InvalidOperation {
            reason: format!("未知工具: {tool}"),
        });
    };
    let snapshot = store.apply_transition(id, to)?;
    let value = serde_json::json!({
        "id": id,
        "state": format!("{to:?}"),
        "version": store.order(id).map_or(snapshot.version, |o| o.version()),
    });
    let saved =
        (RiskPolicy::tier_of(tool) == Some(RiskTier::ReversibleMutation)).then_some(snapshot);
    Ok((value, saved))
}

fn payload_to_json(payload: &PayloadValue) -> Value {
    match payload {
        PayloadValue::Null => Value::Null,
        PayloadValue::Bool(flag) => Value::Bool(*flag),
        PayloadValue::Num(number) => serde_json::json!(number),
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

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used, clippy::expect_used)]

    use super::*;
    use forma_ax::AuditVerdict;

    fn params_of(id: u64) -> Value {
        serde_json::json!({ "id": id })
    }

    fn human_proof(workbench: &mut Workbench, tick_ns: u64) -> HitlApprovalProof {
        let id = workbench.request_destructive().unwrap();
        workbench
            .confirm_destructive(id, InputSource::Human, tick_ns)
            .unwrap()
    }

    #[test]
    fn readonly_query_order_never_mutates_state() {
        let mut wb = Workbench::new(16, None).unwrap();
        let state_before = wb.store().order(0).unwrap().state();
        let version_before = wb.store().order(0).unwrap().version();
        let changes_before = wb.store().changes().to_vec();

        let outcome = wb
            .run(RiskPolicy::TOOL_QUERY_ORDER, &params_of(0), None, 1_000_000)
            .unwrap();

        assert_eq!(outcome.checkpoint, None, "只读查询禁止创建检查点");
        assert_eq!(outcome.value["id"], 0);
        assert_eq!(outcome.value["state"], "Pending");
        assert_eq!(outcome.value["version"], 0);
        assert_eq!(wb.store().order(0).unwrap().state(), state_before);
        assert_eq!(wb.store().order(0).unwrap().version(), version_before);
        assert_eq!(wb.store().changes(), changes_before.as_slice());
        assert_eq!(wb.audit_records().len(), 1);
        assert!(matches!(
            wb.audit_records()[0].verdict,
            AuditVerdict::Allowed
        ));
        assert_eq!(wb.audit_records()[0].checkpoint, None);
    }

    #[test]
    fn approve_requires_checkpoint_and_reverts_cleanly() {
        let mut wb = Workbench::new(16, None).unwrap();
        let outcome = wb
            .run(RiskPolicy::TOOL_APPROVE, &params_of(0), None, 1_000_000)
            .unwrap();
        let checkpoint = outcome
            .checkpoint
            .expect("approve 属可逆变更,必须返回检查点");
        assert_eq!(wb.store().order(0).unwrap().state(), OrderState::Approved);
        assert!(wb.audit_records()[0].checkpoint.is_some());

        wb.rollback_checkpoint(checkpoint).unwrap();
        assert_eq!(
            wb.store().order(0).unwrap().state(),
            OrderState::Pending,
            "回滚检查点后必须恢复 Pending"
        );
        // 同一检查点不可二次回滚。
        assert!(matches!(
            wb.rollback_checkpoint(checkpoint),
            Err(FormaError::TransactionStale { .. })
        ));

        // 合法推进到终态 RolledBack 后,尝试 RolledBack -> Approved 必须报错。
        wb.run(RiskPolicy::TOOL_APPROVE, &params_of(0), None, 2_000_000)
            .unwrap();
        let proof = human_proof(&mut wb, 3_000_000);
        wb.run(
            RiskPolicy::TOOL_ROLLBACK_PURGE,
            &params_of(0),
            Some(&proof),
            4_000_000,
        )
        .unwrap();
        assert_eq!(wb.store().order(0).unwrap().state(), OrderState::RolledBack);
        assert!(
            wb.run(RiskPolicy::TOOL_APPROVE, &params_of(0), None, 5_000_000)
                .is_err(),
            "RolledBack -> Approved 非法迁移必须返回 Err"
        );
    }

    #[test]
    fn destructive_rollback_purge_requires_hitl() {
        let mut wb = Workbench::new(16, None).unwrap();
        wb.run(RiskPolicy::TOOL_APPROVE, &params_of(2), None, 1_000_000)
            .unwrap();
        let error = wb
            .run(
                RiskPolicy::TOOL_ROLLBACK_PURGE,
                &params_of(2),
                None,
                4_000_000,
            )
            .unwrap_err();
        assert!(matches!(error, FormaError::HitlApprovalRequired { .. }));
        assert_eq!(wb.store().order(2).unwrap().state(), OrderState::Approved);
        assert!(matches!(
            wb.audit_records()[1].verdict,
            AuditVerdict::Blocked
        ));
    }

    #[test]
    fn reversible_reject_commits_checkpoint_and_reverts() {
        let mut wb = Workbench::new(16, None).unwrap();
        let outcome = wb
            .run(RiskPolicy::TOOL_REJECT, &params_of(1), None, 2_000_000)
            .unwrap();
        let checkpoint = outcome.checkpoint.expect("reject 必须返回检查点");
        assert_eq!(wb.store().order(1).unwrap().state(), OrderState::Rejected);
        wb.rollback_checkpoint(checkpoint).unwrap();
        assert_eq!(wb.store().order(1).unwrap().state(), OrderState::Pending);
    }

    #[test]
    fn unregistered_tool_is_blocked_and_audited() {
        let mut wb = Workbench::new(16, None).unwrap();
        let error = wb
            .run("workbench.dropped_table", &params_of(0), None, 3_000_000)
            .unwrap_err();
        assert!(matches!(error, FormaError::InvalidOperation { .. }));
        assert_eq!(wb.audit_records().len(), 1);
        assert!(matches!(
            wb.audit_records()[0].verdict,
            AuditVerdict::Blocked
        ));
    }

    #[test]
    fn agent_confirmation_is_refused_recorded_and_pending_survives() {
        let mut wb = Workbench::new(16, None).unwrap();
        let id = wb.request_destructive().unwrap();
        let error = wb
            .confirm_destructive(id, InputSource::Agent, 5_000_000)
            .unwrap_err();
        assert!(matches!(error, FormaError::HitlApprovalRequired { .. }));
        assert_eq!(wb.pending_len(), 1);
        assert_eq!(wb.refusals().len(), 1);
        assert!(
            wb.confirm_destructive(id, InputSource::Human, 6_000_000)
                .is_ok()
        );
    }

    #[test]
    fn human_confirmation_executes_once_and_replay_fails() {
        let mut wb = Workbench::new(16, None).unwrap();
        wb.run(RiskPolicy::TOOL_APPROVE, &params_of(2), None, 1_000_000)
            .unwrap();
        let proof = human_proof(&mut wb, 7_000_000);
        let outcome = wb
            .run(
                RiskPolicy::TOOL_ROLLBACK_PURGE,
                &params_of(2),
                Some(&proof),
                8_000_000,
            )
            .unwrap();
        assert_eq!(outcome.audit_seq, 1);
        assert_eq!(wb.store().order(2).unwrap().state(), OrderState::RolledBack);
        assert!(matches!(
            wb.audit_records()[1].verdict,
            AuditVerdict::Approved
        ));
        // 重放:同 serial 已核销 → Blocked 审计 + 拒绝执行。
        let error = wb
            .run(
                RiskPolicy::TOOL_ROLLBACK_PURGE,
                &params_of(3),
                Some(&proof),
                9_000_000,
            )
            .unwrap_err();
        assert!(matches!(error, FormaError::HitlApprovalRequired { .. }));
        assert_eq!(wb.store().order(3).unwrap().state(), OrderState::Pending);
        assert!(matches!(
            wb.audit_records()[2].verdict,
            AuditVerdict::Blocked
        ));
    }

    #[test]
    fn cancel_is_refused_trace_without_proof() {
        let mut wb = Workbench::new(16, None).unwrap();
        let id = wb.request_destructive().unwrap();
        let tool = wb.cancel_destructive(id, 10_000_000).unwrap();
        assert_eq!(tool, RiskPolicy::TOOL_ROLLBACK_PURGE);
        assert_eq!(wb.pending_len(), 0);
        assert_eq!(wb.refusals().len(), 1);
    }

    #[test]
    fn journal_seals_every_call_and_chain_grows() {
        let dir = std::env::temp_dir().join(format!("forma-e9-journal-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        {
            let mut wb = Workbench::new(16, Some(&dir)).unwrap();
            wb.run(RiskPolicy::TOOL_APPROVE, &params_of(0), None, 11_000_000)
                .unwrap();
            wb.run(RiskPolicy::TOOL_REJECT, &params_of(1), None, 12_000_000)
                .unwrap();
            assert_eq!(wb.audit_records().len(), 2);
        }
        let report = forma_ax::journal::verify_dir(&dir);
        assert_eq!(report.records, 2);
        assert_eq!(report.first_break, None, "哈希链必须干净; {report:?}");
        std::fs::remove_dir_all(&dir).ok();
    }

    #[test]
    fn risk_policy_is_single_source_for_dispatcher() {
        let mut wb = Workbench::new(4, None).unwrap();
        let dispatcher = WorkbenchActions::new(&mut wb);
        for &(tool, expected) in RiskPolicy::ALL {
            let spec = dispatcher.describe(tool).expect("已登记工具应可描述");
            assert_eq!(spec.risk, expected);
        }
        assert!(dispatcher.describe("workbench.unknown").is_none());
    }
}
