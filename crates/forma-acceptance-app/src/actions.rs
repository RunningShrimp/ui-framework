//! 审批动作与治理接线(E9-M1):三类风险工具经治理门执行,F4 HITL 台账,
//! F8 审计 1:1 投影 + 哈希链落盘。
//!
//! 出处:验收计划 §3 F3/F4/F8;治理语义 = forma-ax `GovernanceGate`
//(E7:统一治理门/哈希链 journal/audit-verify)。应用层不绕门。

use std::path::Path;

use forma_ax::{AuditJournal, AuditRecord, GovernanceGate, ToolOutcome};
use forma_kernel::{ApprovalRequestId, FormaError, HitlApprovalProof, InputSource, RiskTier};
use serde_json::Value;

use crate::model::{OrderState, Store};
use crate::workbench::AuditRow;

/// 批准(ReadOnly)。
pub const TOOL_APPROVE: &str = "workbench.approve";
/// 驳回(ReversibleMutation,事务检查点)。
pub const TOOL_REJECT: &str = "workbench.reject";
/// 回滚删除(Destructive,HITL 审批盾)。
pub const TOOL_ROLLBACK_DELETE: &str = "workbench.rollback_delete";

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

/// 工作台运行时:治理门 + 领域存储 + 审计日志 + 拒绝留痕。
pub struct Workbench {
    gate: GovernanceGate,
    store: Store,
    journal: Option<AuditJournal>,
    refusals: Vec<RefusalEntry>,
    next_refusal_seq: u64,
    actor: String,
    session: String,
}

impl Workbench {
    /// 构建工作台:登记三风险工具;`journal_dir` 给出时开启哈希链落盘。
    ///
    /// # Errors
    /// 审计日志目录不可用时返回 `InvalidOperation`(台账不可用不得静默降级)。
    pub fn new(total: usize, journal_dir: Option<&Path>) -> Result<Self, FormaError> {
        let mut gate = GovernanceGate::new(0);
        gate.register_tool(TOOL_APPROVE, RiskTier::ReadOnly);
        gate.register_tool(TOOL_REJECT, RiskTier::ReversibleMutation);
        gate.register_tool(TOOL_ROLLBACK_DELETE, RiskTier::Destructive);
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

    /// 可变领域存储(F13 场景脚本的直接选择操作走此通道)。
    #[must_use]
    pub fn store_mut(&mut self) -> &mut Store {
        &mut self.store
    }

    /// 审计记录只读访问(F8 对账源)。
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

    /// 审计导出(F8 对账载体):canonical JSON 数组,每条
    /// `{seq, tick_ns, tool, verdict, params_digest, checkpoint}`;与
    /// [`Self::audit_records`] 1:1,`checkpoint` 缺省为 `null`。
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

    /// 统一执行入口:任何工具调用必经治理门,并同步落哈希链日志。
    ///
    /// # Errors
    /// 治理门拒绝或日志写盘失败时返回错误(不静默丢失审计)。
    pub fn run(
        &mut self,
        tool: &str,
        params: &Value,
        proof: Option<&HitlApprovalProof>,
        tick_ns: u64,
    ) -> Result<ToolOutcome, FormaError> {
        let store = &mut self.store;
        let outcome = self.gate.execute(tool, params, proof, tick_ns, |params| {
            apply_tool(store, tool, params)
        })?;
        self.seal_journal(tool)?;
        Ok(outcome)
    }

    /// 登记一次破坏性工具调用(审批盾弹出)。
    ///
    /// # Errors
    /// 待决队列满时返回 `ApprovalQueueFull`。
    pub fn request_destructive(&mut self) -> Result<ApprovalRequestId, FormaError> {
        self.gate
            .ledger_mut()
            .request_approval(TOOL_ROLLBACK_DELETE)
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

    /// 人工撤销待决请求(拒绝也留痕,但无证明产生)。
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

    /// 追加一条拒绝留痕。
    fn record_refusal(&mut self, tick_ns: u64, reason: String) {
        self.refusals.push(RefusalEntry {
            seq: self.next_refusal_seq,
            tick_ns,
            reason,
        });
        self.next_refusal_seq += 1;
    }

    /// 把本次执行的审计记录同步进哈希链日志。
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

/// 工具处理器:参数 `{"id": u64}`;破坏性动作迁移为 `RolledBack`。
fn apply_tool(store: &mut Store, tool: &str, params: &Value) -> Result<Value, FormaError> {
    let Some(id) = params.get("id").and_then(Value::as_u64) else {
        return Err(FormaError::InvalidOperation {
            reason: String::from("参数缺少数值 id"),
        });
    };
    let id = u32::try_from(id).map_err(|_| FormaError::InvalidOperation {
        reason: format!("id 越界: {id}"),
    })?;
    let to = match tool {
        TOOL_APPROVE => OrderState::Approved,
        TOOL_REJECT => OrderState::Rejected,
        TOOL_ROLLBACK_DELETE => OrderState::RolledBack,
        other => {
            return Err(FormaError::InvalidOperation {
                reason: format!("未知工具: {other}"),
            });
        }
    };
    if !store.apply_state(id, to) {
        return Err(FormaError::InvalidOperation {
            reason: format!("状态迁移未生效(id={id}, 可能未知或同态)"),
        });
    }
    Ok(serde_json::json!({ "id": id, "state": format!("{to:?}") }))
}

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used, clippy::expect_used)]

    use super::*;
    use forma_ax::AuditVerdict;
    use forma_kernel::FormaError;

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
    fn readonly_approve_executes_and_audits_allowed() {
        let mut wb = Workbench::new(16, None).unwrap();
        let outcome = wb
            .run(TOOL_APPROVE, &params_of(0), None, 1_000_000)
            .unwrap();
        assert_eq!(outcome.checkpoint, None, "只读工具不开事务");
        assert_eq!(wb.store().orders()[0].state, OrderState::Approved);
        let records = wb.audit_records();
        assert_eq!(records.len(), 1);
        assert!(matches!(records[0].verdict, AuditVerdict::Allowed));
    }

    #[test]
    fn reversible_reject_commits_checkpoint_and_audits() {
        let mut wb = Workbench::new(16, None).unwrap();
        let outcome = wb.run(TOOL_REJECT, &params_of(1), None, 2_000_000).unwrap();
        assert!(outcome.checkpoint.is_some(), "可逆工具必须带事务检查点");
        assert_eq!(wb.store().orders()[1].state, OrderState::Rejected);
        let records = wb.audit_records();
        assert_eq!(records.len(), 1);
        assert!(records[0].checkpoint.is_some());
    }

    #[test]
    fn unregistered_tool_is_blocked_and_audited() {
        let mut wb = Workbench::new(16, None).unwrap();
        let error = wb
            .run("workbench.dropped_table", &params_of(0), None, 3_000_000)
            .unwrap_err();
        assert!(matches!(error, FormaError::InvalidOperation { .. }));
        let records = wb.audit_records();
        assert_eq!(records.len(), 1);
        assert!(matches!(records[0].verdict, AuditVerdict::Blocked));
    }

    #[test]
    fn destructive_without_proof_is_blocked_not_executed() {
        let mut wb = Workbench::new(16, None).unwrap();
        let error = wb
            .run(TOOL_ROLLBACK_DELETE, &params_of(2), None, 4_000_000)
            .unwrap_err();
        assert!(matches!(error, FormaError::HitlApprovalRequired { .. }));
        assert_eq!(wb.store().orders()[2].state, OrderState::Pending);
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
        assert_eq!(wb.pending_len(), 1, "合成确认后请求仍在待决");
        assert_eq!(wb.refusals().len(), 1, "拒绝必须留痕");
        // 同一请求改由人类确认仍可签发(请求未被合成路径污染)。
        assert!(
            wb.confirm_destructive(id, InputSource::Human, 6_000_000)
                .is_ok()
        );
    }

    #[test]
    fn human_confirmation_executes_once_and_replay_fails() {
        let mut wb = Workbench::new(16, None).unwrap();
        let proof = human_proof(&mut wb, 7_000_000);
        let outcome = wb
            .run(TOOL_ROLLBACK_DELETE, &params_of(2), Some(&proof), 8_000_000)
            .unwrap();
        assert_eq!(outcome.audit_seq, 0);
        assert_eq!(wb.store().orders()[2].state, OrderState::RolledBack);
        assert!(matches!(
            wb.audit_records()[0].verdict,
            AuditVerdict::Approved
        ));
        // 重放:同 serial 已核销 → Blocked 审计 + 拒绝执行。
        let error = wb
            .run(TOOL_ROLLBACK_DELETE, &params_of(3), Some(&proof), 9_000_000)
            .unwrap_err();
        assert!(matches!(error, FormaError::HitlApprovalRequired { .. }));
        assert_eq!(wb.store().orders()[3].state, OrderState::Pending);
        assert_eq!(wb.audit_records().len(), 2);
        assert!(matches!(
            wb.audit_records()[1].verdict,
            AuditVerdict::Blocked
        ));
    }

    #[test]
    fn cancel_is_refused_trace_without_proof() {
        let mut wb = Workbench::new(16, None).unwrap();
        let id = wb.request_destructive().unwrap();
        let tool = wb.cancel_destructive(id, 10_000_000).unwrap();
        assert_eq!(tool, TOOL_ROLLBACK_DELETE);
        assert_eq!(wb.pending_len(), 0);
        assert_eq!(wb.refusals().len(), 1);
    }

    #[test]
    fn journal_seals_every_call_and_chain_grows() {
        let dir = std::env::temp_dir().join(format!("forma-e9-journal-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        {
            let mut wb = Workbench::new(16, Some(&dir)).unwrap();
            wb.run(TOOL_APPROVE, &params_of(0), None, 11_000_000)
                .unwrap();
            wb.run(TOOL_REJECT, &params_of(1), None, 12_000_000)
                .unwrap();
            assert_eq!(wb.audit_records().len(), 2);
        }
        let report = forma_ax::journal::verify_dir(&dir);
        assert_eq!(report.records, 2, "两条调用都应入链");
        assert_eq!(report.first_break, None, "哈希链必须干净; {report:?}");
        std::fs::remove_dir_all(&dir).ok();
    }
}
