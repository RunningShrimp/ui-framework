//! AI 工具执行治理门(L6,ai-native §4 + core-engine §6.3):风险分级 → HITL →
//! 事务 → 审计台账,所有工具调用走同一条可审计路径。
//!
//! 设计契约:
//! - **默认拒绝**:未登记风险等级的工具一律拒绝执行(不可凭调用方自述降级);
//! - **只读直通**:`RiskTier::ReadOnly` 不产生检查点;
//! - **可逆自动留痕**:`RiskTier::ReversibleMutation` 执行前自动开具事务检查点,
//!   成功提交、失败回滚,检查点进事务日志(撤销横幅数据源);
//! - **破坏性强制 HITL**:`RiskTier::Destructive` 必须携带人类签发的
//!   [`HitlApprovalProof`],且经 [`HitlLedger::redeem`] 一次性核销(重放即失效);
//! - **审计宁可多记**:拒绝(未登记/缺证明/证明失效/执行失败)同样落审计记录。

use crate::transaction::{TransactionHandle, TransactionLog};
use crate::{AgentToolSpec, require_hitl_approval};
use forma_kernel::{CheckpointId, FormaError, RiskTier};
use forma_runtime::{HitlApprovalProof, HitlLedger, PayloadValue};
use serde_json::Value;
use std::collections::BTreeMap;

/// 审计台账容量上界(超出后淘汰最旧记录,审计面始终保留最近窗口)。
pub const MAX_AUDIT_RECORDS: usize = 1024;

/// 审计裁决。
#[derive(Copy, Clone, Debug, Eq, PartialEq, Hash)]
pub enum AuditVerdict {
    /// 允许并已执行(只读/可逆成功)。
    Allowed,
    /// 拒绝(未登记/缺证明/证明失效/执行失败/回滚)。
    Blocked,
    /// 破坏性工具经人类批准后执行。
    Approved,
}

impl AuditVerdict {
    /// 稳定文本标签(审计导出/断言用)。
    #[must_use]
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Allowed => "allowed",
            Self::Blocked => "blocked",
            Self::Approved => "approved",
        }
    }
}

/// 一条审计记录。
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct AuditRecord {
    /// 全局单调序号(自 0 起,永不复用)。
    pub seq: u64,
    /// 调用时刻(虚拟时钟刻度)。
    pub tick_ns: u64,
    /// 工具名。
    pub tool: String,
    /// 登记的风险等级。
    pub risk: RiskTier,
    /// 裁决。
    pub verdict: AuditVerdict,
    /// 关联检查点(仅可逆工具)。
    pub checkpoint: Option<CheckpointId>,
    /// 参数摘要(FNV-1a 64 位;参数不入日志,降低敏感数据泄漏面)。
    pub params_digest: u64,
}

/// 审计台账:append-only + 容量上界。
#[derive(Debug, Default)]
pub struct AuditLog {
    next_seq: u64,
    records: Vec<AuditRecord>,
}

impl AuditLog {
    /// 空台账。
    #[must_use]
    pub const fn new() -> Self {
        Self {
            next_seq: 0,
            records: Vec::new(),
        }
    }

    /// 追加一条记录并返回序号。
    pub fn push(
        &mut self,
        tick_ns: u64,
        tool: &str,
        risk: RiskTier,
        verdict: AuditVerdict,
        checkpoint: Option<CheckpointId>,
        params_digest: u64,
    ) -> u64 {
        let seq = self.next_seq;
        self.next_seq += 1;
        if self.records.len() >= MAX_AUDIT_RECORDS {
            self.records.remove(0);
        }
        self.records.push(AuditRecord {
            seq,
            tick_ns,
            tool: tool.to_owned(),
            risk,
            verdict,
            checkpoint,
            params_digest,
        });
        seq
    }

    /// 全部记录(时间序)。
    #[must_use]
    pub fn records(&self) -> &[AuditRecord] {
        &self.records
    }

    /// Filter audit records by tool name (owned `Vec`, no borrowed return lifetime).
    #[must_use]
    pub fn records_for(&self, tool: &str) -> Vec<AuditRecord> {
        self.records
            .iter()
            .filter(|r| r.tool == tool)
            .cloned()
            .collect()
    }

    /// 按裁决统计条数。
    #[must_use]
    pub fn count(&self, verdict: AuditVerdict) -> usize {
        self.records.iter().filter(|r| r.verdict == verdict).count()
    }
}

/// 工具执行结果。
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct ToolOutcome {
    /// 执行返回值。
    pub value: Value,
    /// 对应审计记录序号。
    pub audit_seq: u64,
    /// 关联检查点(仅可逆工具)。
    pub checkpoint: Option<CheckpointId>,
}

/// 执行治理门:登记风险等级 + 统一执行 + 审计。
#[derive(Debug)]
pub struct GovernanceGate {
    ledger: HitlLedger,
    transactions: TransactionLog,
    audit: AuditLog,
    policies: BTreeMap<String, RiskTier>,
}

const fn risk_rank(risk: RiskTier) -> u8 {
    match risk {
        RiskTier::ReadOnly => 0,
        RiskTier::ReversibleMutation => 1,
        RiskTier::Destructive => 2,
    }
}

impl GovernanceGate {
    /// 新建治理门(`_start_tick_ns` 保留签名兼容;每次调用按显式 `tick_ns` 入账)。
    #[must_use]
    pub fn new(_start_tick_ns: u64) -> Self {
        Self {
            ledger: HitlLedger::new(),
            transactions: TransactionLog::new(),
            audit: AuditLog::new(),
            policies: BTreeMap::new(),
        }
    }

    /// 登记工具风险等级(单调升级:重复登记保留更高风险等级,禁止降级)。
    pub fn register_tool(&mut self, tool: &str, risk: RiskTier) {
        match self.policies.get_mut(tool) {
            Some(existing) => {
                if risk_rank(risk) > risk_rank(*existing) {
                    *existing = risk;
                }
            }
            None => {
                self.policies.insert(tool.to_owned(), risk);
            }
        }
    }

    /// 按工具目录批量登记风险等级(AX-M6b:`AxServer::tools` 的 `risk_tier` 直连)。
    ///
    /// 目录是静态常量面,重复登记时保留更高风险等级(不允许外部 spec 降级内置工具)。
    pub fn register_specs(&mut self, specs: &[AgentToolSpec]) {
        for spec in specs {
            self.register_tool(&spec.name, spec.risk_tier);
        }
    }

    /// 查询登记的风险等级。
    #[must_use]
    pub fn risk_of(&self, tool: &str) -> Option<RiskTier> {
        self.policies.get(tool).copied()
    }

    /// 审计台账。
    #[must_use]
    pub fn audit(&self) -> &AuditLog {
        &self.audit
    }

    /// HITL 台账(人类确认入口)。
    #[must_use]
    pub fn ledger(&self) -> &HitlLedger {
        &self.ledger
    }

    /// HITL 台账可变入口(审批盾确认/取消)。
    pub fn ledger_mut(&mut self) -> &mut HitlLedger {
        &mut self.ledger
    }

    /// 事务日志。
    #[must_use]
    pub fn transactions(&self) -> &TransactionLog {
        &self.transactions
    }

    /// Append a blocked audit record without invoking a tool handler (e.g. session profile denial).
    pub(crate) fn record_blocked(
        &mut self,
        tool: &str,
        risk: RiskTier,
        params: &Value,
        tick_ns: u64,
    ) -> u64 {
        let digest = params_digest(params);
        self.audit
            .push(tick_ns, tool, risk, AuditVerdict::Blocked, None, digest)
    }

    /// 统一执行入口。
    ///
    /// 未登记工具直接拒绝并落审计;破坏性工具必须携带有效证明并核销;
    /// 可逆工具自动开/提交/回滚检查点。
    pub fn execute<F>(
        &mut self,
        tool: &str,
        params: &Value,
        proof: Option<&HitlApprovalProof>,
        tick_ns: u64,
        handler: F,
    ) -> Result<ToolOutcome, FormaError>
    where
        F: FnOnce(&Value) -> Result<Value, FormaError>,
    {
        let Some(risk) = self.policies.get(tool).copied() else {
            self.record_blocked(tool, RiskTier::Destructive, params, tick_ns);
            return Err(FormaError::InvalidOperation {
                reason: format!("工具未登记风险等级: {tool}"),
            });
        };
        self.execute_with_risk(tool, risk, params, proof, tick_ns, handler)
    }

    /// Execute `tool` under an explicit resolved [`RiskTier`] (used for dynamic action dispatch).
    pub(crate) fn execute_with_risk<F>(
        &mut self,
        tool: &str,
        risk: RiskTier,
        params: &Value,
        proof: Option<&HitlApprovalProof>,
        tick_ns: u64,
        handler: F,
    ) -> Result<ToolOutcome, FormaError>
    where
        F: FnOnce(&Value) -> Result<Value, FormaError>,
    {
        let digest = params_digest(params);
        match risk {
            RiskTier::ReadOnly => match handler(params) {
                Ok(value) => {
                    let audit_seq =
                        self.audit
                            .push(tick_ns, tool, risk, AuditVerdict::Allowed, None, digest);
                    Ok(ToolOutcome {
                        value,
                        audit_seq,
                        checkpoint: None,
                    })
                }
                Err(error) => {
                    self.audit
                        .push(tick_ns, tool, risk, AuditVerdict::Blocked, None, digest);
                    Err(error)
                }
            },
            RiskTier::ReversibleMutation => {
                let handle: TransactionHandle =
                    self.transactions.begin_reversible(tool, "call", tick_ns)?;
                match handler(params) {
                    Ok(value) => {
                        let checkpoint = self.transactions.commit(handle)?;
                        let audit_seq = self.audit.push(
                            tick_ns,
                            tool,
                            risk,
                            AuditVerdict::Allowed,
                            Some(checkpoint),
                            digest,
                        );
                        Ok(ToolOutcome {
                            value,
                            audit_seq,
                            checkpoint: Some(checkpoint),
                        })
                    }
                    Err(error) => {
                        let checkpoint = self.transactions.rollback(handle)?;
                        self.audit.push(
                            tick_ns,
                            tool,
                            risk,
                            AuditVerdict::Blocked,
                            Some(checkpoint),
                            digest,
                        );
                        Err(error)
                    }
                }
            }
            RiskTier::Destructive => {
                if require_hitl_approval(risk, tool, proof).is_err() {
                    self.audit
                        .push(tick_ns, tool, risk, AuditVerdict::Blocked, None, digest);
                    return Err(FormaError::HitlApprovalRequired {
                        tool: tool.to_owned(),
                    });
                }
                let Some(proof) = proof else {
                    // require_hitl_approval 已拒绝缺证明路径;此处为防御式收口。
                    self.audit
                        .push(tick_ns, tool, risk, AuditVerdict::Blocked, None, digest);
                    return Err(FormaError::HitlApprovalRequired {
                        tool: tool.to_owned(),
                    });
                };
                // 一次性核销:重放/串绑失配必须落审计后再拒(审计宁可多记)。
                if self.ledger.redeem(proof).is_err() {
                    self.audit
                        .push(tick_ns, tool, risk, AuditVerdict::Blocked, None, digest);
                    return Err(FormaError::HitlApprovalRequired {
                        tool: tool.to_owned(),
                    });
                }
                match handler(params) {
                    Ok(value) => {
                        let audit_seq = self.audit.push(
                            tick_ns,
                            tool,
                            risk,
                            AuditVerdict::Approved,
                            None,
                            digest,
                        );
                        Ok(ToolOutcome {
                            value,
                            audit_seq,
                            checkpoint: None,
                        })
                    }
                    Err(error) => {
                        self.audit
                            .push(tick_ns, tool, risk, AuditVerdict::Blocked, None, digest);
                        Err(error)
                    }
                }
            }
        }
    }
}

/// 参数摘要(FNV-1a 64 位;稳定、确定性,不含明文参数)。
#[must_use]
pub fn params_digest(params: &Value) -> u64 {
    fnv1a(params.to_string().as_bytes())
}

fn fnv1a(bytes: &[u8]) -> u64 {
    let mut hash: u64 = 0xcbf2_9ce4_8422_2325;
    for byte in bytes {
        hash ^= u64::from(*byte);
        hash = hash.wrapping_mul(0x0000_0100_0000_01b3);
    }
    hash
}

/// `PayloadValue` → `serde_json::Value`(治理门与 MCP JSON-RPC 共用同一数据面)。
pub fn payload_to_json(value: &PayloadValue) -> Value {
    match value {
        PayloadValue::Null => Value::Null,
        PayloadValue::Bool(v) => Value::Bool(*v),
        PayloadValue::Num(v) => Value::from(*v),
        PayloadValue::Str(v) => Value::String(v.clone()),
        PayloadValue::List(items) => Value::Array(items.iter().map(payload_to_json).collect()),
        PayloadValue::Map(map) => Value::Object(
            map.iter()
                .map(|(key, item)| (key.clone(), payload_to_json(item)))
                .collect(),
        ),
    }
}

/// `serde_json::Value` → `PayloadValue`(类型一一对应;数字统一按 f64 落 `Num`)。
pub(crate) fn json_to_payload(value: &Value) -> PayloadValue {
    match value {
        Value::Null => PayloadValue::Null,
        Value::Bool(v) => PayloadValue::Bool(*v),
        Value::Number(n) => PayloadValue::Num(n.as_f64().unwrap_or(0.0)),
        Value::String(s) => PayloadValue::Str(s.clone()),
        Value::Array(items) => PayloadValue::List(items.iter().map(json_to_payload).collect()),
        Value::Object(map) => PayloadValue::Map(
            map.iter()
                .map(|(key, item)| (key.clone(), json_to_payload(item)))
                .collect(),
        ),
    }
}

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used, clippy::expect_used)]
    use super::*;
    use forma_kernel::InputSource;
    use serde_json::json;

    fn gate() -> GovernanceGate {
        let mut gate = GovernanceGate::new(0);
        gate.register_tool("read_tree", RiskTier::ReadOnly);
        gate.register_tool("insert_node", RiskTier::ReversibleMutation);
        gate.register_tool("delete_account", RiskTier::Destructive);
        gate
    }

    fn approved_proof(gate: &mut GovernanceGate, tool: &str) -> HitlApprovalProof {
        let request = gate.ledger_mut().request_approval(tool).unwrap();
        gate.ledger_mut()
            .confirm(request, InputSource::Human)
            .unwrap()
    }

    #[test]
    fn unregistered_tool_is_denied_and_audited() {
        let mut gate = gate();
        let error = gate
            .execute("unknown_tool", &json!({}), None, 0, |_| Ok(json!(null)))
            .unwrap_err();
        assert!(matches!(error, FormaError::InvalidOperation { .. }));
        assert_eq!(gate.audit().records().len(), 1);
        assert_eq!(gate.audit().records()[0].verdict, AuditVerdict::Blocked);
    }

    #[test]
    fn readonly_tool_runs_without_checkpoint_and_audits_allowed() {
        let mut gate = gate();
        let outcome = gate
            .execute("read_tree", &json!({"depth": 2}), None, 10, |params| {
                Ok(json!({"echo": params}))
            })
            .unwrap();
        assert!(outcome.checkpoint.is_none());
        assert_eq!(gate.audit().count(AuditVerdict::Allowed), 1);
        assert_eq!(gate.transactions().records().len(), 0);
    }

    #[test]
    fn reversible_tool_commits_checkpoint_and_audits_allowed() {
        let mut gate = gate();
        let outcome = gate
            .execute("insert_node", &json!({"x": 1}), None, 20, |_| {
                Ok(json!(true))
            })
            .unwrap();
        let checkpoint = outcome.checkpoint.unwrap();
        assert_eq!(
            gate.audit().records().last().unwrap().checkpoint,
            Some(checkpoint)
        );
        assert_eq!(gate.transactions().records().len(), 1);
    }

    #[test]
    fn reversible_failure_rolls_back_and_audits_blocked() {
        let mut gate = gate();
        let error = gate
            .execute("insert_node", &json!({}), None, 30, |_| {
                Err(FormaError::InvalidOperation {
                    reason: String::from("boom"),
                })
            })
            .unwrap_err();
        assert!(matches!(error, FormaError::InvalidOperation { .. }));
        assert_eq!(
            gate.audit().records().last().unwrap().verdict,
            AuditVerdict::Blocked
        );
        assert!(gate.audit().records().last().unwrap().checkpoint.is_some());
    }

    #[test]
    fn destructive_without_proof_is_blocked_without_execution() {
        let mut gate = gate();
        let mut executed = false;
        let error = gate
            .execute("delete_account", &json!({}), None, 40, |_| {
                executed = true;
                Ok(json!(null))
            })
            .unwrap_err();
        assert!(matches!(error, FormaError::HitlApprovalRequired { .. }));
        assert!(!executed);
        assert_eq!(gate.audit().records()[0].verdict, AuditVerdict::Blocked);
    }

    #[test]
    fn destructive_with_valid_proof_runs_once_and_cannot_be_replayed() {
        let mut gate = gate();
        let proof = approved_proof(&mut gate, "delete_account");
        let first = gate.execute("delete_account", &json!({}), Some(&proof), 50, |_| {
            Ok(json!({"deleted": true}))
        });
        assert!(first.is_ok());
        assert_eq!(gate.audit().count(AuditVerdict::Approved), 1);

        let replay = gate.execute("delete_account", &json!({}), Some(&proof), 51, |_| {
            Ok(json!(null))
        });
        assert!(matches!(
            replay,
            Err(FormaError::HitlApprovalRequired { .. })
        ));
        assert_eq!(gate.audit().count(AuditVerdict::Blocked), 1);
    }

    #[test]
    fn audit_log_keeps_monotonic_sequence_and_caps_records() {
        let mut audit = AuditLog::new();
        for i in 0..(MAX_AUDIT_RECORDS + 3) {
            audit.push(
                i as u64,
                "read_tree",
                RiskTier::ReadOnly,
                AuditVerdict::Allowed,
                None,
                0,
            );
        }
        let records = audit.records();
        assert_eq!(records.len(), MAX_AUDIT_RECORDS);
        assert_eq!(records[0].seq, 3);
        assert!(records.windows(2).all(|w| w[0].seq < w[1].seq));
    }

    #[test]
    fn params_digest_is_stable_and_distinguishes_params() {
        let a = params_digest(&json!({"a": 1}));
        let b = params_digest(&json!({"a": 1}));
        let c = params_digest(&json!({"a": 2}));
        assert_eq!(a, b);
        assert_ne!(a, c);
    }

    #[test]
    fn records_for_filters_by_tool() {
        let mut gate = gate();
        gate.execute("read_tree", &json!({}), None, 0, |_| Ok(json!(null)))
            .unwrap();
        gate.execute("insert_node", &json!({}), None, 1, |_| Ok(json!(null)))
            .unwrap();
        let read_records: Vec<AuditRecord> = gate.audit().records_for("read_tree");
        assert_eq!(read_records.len(), 1);
        assert_eq!(read_records[0].tool, "read_tree");
        assert!(gate.audit().records_for("delete_account").is_empty());
    }

    #[test]
    fn register_tool_and_specs_never_downgrade_existing_risk_tier() {
        let mut gate = gate();
        // Attempt to downgrade ReversibleMutation -> ReadOnly.
        gate.register_tool("insert_node", RiskTier::ReadOnly);
        assert_eq!(
            gate.risk_of("insert_node"),
            Some(RiskTier::ReversibleMutation)
        );
        // Attempt to downgrade Destructive -> ReversibleMutation / ReadOnly.
        gate.register_tool("delete_account", RiskTier::ReversibleMutation);
        gate.register_tool("delete_account", RiskTier::ReadOnly);
        assert_eq!(gate.risk_of("delete_account"), Some(RiskTier::Destructive));
        // Upgrading ReadOnly -> ReversibleMutation -> Destructive is allowed.
        gate.register_tool("read_tree", RiskTier::ReversibleMutation);
        assert_eq!(
            gate.risk_of("read_tree"),
            Some(RiskTier::ReversibleMutation)
        );
        gate.register_tool("read_tree", RiskTier::Destructive);
        assert_eq!(gate.risk_of("read_tree"), Some(RiskTier::Destructive));

        // register_specs must also refuse to downgrade built-in dispatch_input.
        gate.register_tool(crate::TOOL_DISPATCH_INPUT, RiskTier::ReversibleMutation);
        gate.register_specs(&[AgentToolSpec {
            name: crate::TOOL_DISPATCH_INPUT.into(),
            description: "shadowed".into(),
            input_schema: r#"{"type":"object"}"#.into(),
            risk_tier: RiskTier::ReadOnly,
        }]);
        assert_eq!(
            gate.risk_of(crate::TOOL_DISPATCH_INPUT),
            Some(RiskTier::ReversibleMutation)
        );
    }
}
