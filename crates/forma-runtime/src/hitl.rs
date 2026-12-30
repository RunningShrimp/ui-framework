//! HITL 审批盾运行时侧:一次性审批证明的签发与核销台账(core-engine §6.3)。
//!
//! 出处:core-engine §6.3 条 3(`RiskTier::Destructive` 调用时挂起执行,
//! 绘制受保护审批盾;**审批盾确认按钮屏蔽一切 Agent/MCP 合成点击,
//! 仅接受人类真实硬件键鼠/触控确认后签发一次性 `HitlApprovalProof`**)、
//! §5.2(`require_hitl_approval` 闸)。本模块维护证明的生命周期台账:
//! 签发(仅人类源)→ 串绑工具 → **一次性核销**(重放即失效)。
//!
//! 与 `forma_kernel::events` 审批盾的分工:内核 events 盾在事件派发层拦截合成点击;
//! 本模块在工具调用层核销证明。两层共同保证「合成路径拿不到有效批准」。
//!
//! 护栏常量 [`MAX_PENDING_APPROVALS`]:待决审批队列上界,防人类不响应时
//! 请求无限堆积(超限拒绝新请求,不静默淘汰旧请求)。

use std::collections::BTreeMap;
use std::sync::atomic::{AtomicU64, Ordering};

use forma_kernel::{FormaError, InputSource};

/// 待决审批请求队列上界(实现护栏:人类长期不响应时熔断新请求)。
pub const MAX_PENDING_APPROVALS: usize = 64;

/// 已签发未核销审批证明上界(实现护栏:防确认后长期不核销导致台账无限增长)。
pub const MAX_OUTSTANDING_APPROVALS: usize = MAX_PENDING_APPROVALS * 4;

static NEXT_LEDGER_ID: AtomicU64 = AtomicU64::new(1);

/// 审批请求句柄(Copy 代际无关:请求 id 单调递增不复用)。
#[derive(Copy, Clone, Debug, Eq, PartialEq, Ord, PartialOrd, Hash)]
pub struct ApprovalRequestId(pub u64);

/// HITL 一次性审批证明(规范 §6.3:仅人类真实键鼠/触控确认后经 [`HitlLedger`] 签发)。
///
/// 字段私有且不实现 `Clone`:外部 crate 无法伪造字面量构造或复制重放(SPEC-02-R3.3)。
#[derive(Debug, PartialEq, Eq)]
pub struct HitlApprovalProof {
    /// 签发台账唯一标识(拒绝跨台账核销)。
    ledger_id: u64,
    /// 证明序号(签发方保证一次性消费)。
    serial: u64,
    /// 被批准的工具名(串绑工具,不可转用)。
    tool: String,
    /// 可选绑定的动作标识。
    action: Option<String>,
    /// 可选绑定的参数摘要(如 SHA-256 十六进制)。
    params_digest: Option<String>,
    /// 可选过期时间戳(毫秒,到达或超过即失效)。
    expires_at_ms: Option<u64>,
}

impl HitlApprovalProof {
    /// 构造无额外绑定的证明(仅限 `hitl::HitlLedger` 签发路径与内部测试)。
    #[cfg_attr(not(test), allow(dead_code))]
    pub(crate) fn new(ledger_id: u64, serial: u64, tool: String) -> Self {
        Self::new_bound(ledger_id, serial, tool, None, None, None)
    }

    /// 构造可选绑定动作/参数摘要/过期时间的证明(仅限 `hitl::HitlLedger` 签发路径)。
    pub(crate) fn new_bound(
        ledger_id: u64,
        serial: u64,
        tool: String,
        action: Option<String>,
        params_digest: Option<String>,
        expires_at_ms: Option<u64>,
    ) -> Self {
        Self {
            ledger_id,
            serial,
            tool,
            action,
            params_digest,
            expires_at_ms,
        }
    }

    /// 签发台账标识(只读)。
    #[must_use]
    pub const fn ledger_id(&self) -> u64 {
        self.ledger_id
    }

    /// 证明序号(只读)。
    #[must_use]
    pub const fn serial(&self) -> u64 {
        self.serial
    }

    /// 被批准的工具名(只读)。
    #[must_use]
    pub fn tool(&self) -> &str {
        &self.tool
    }

    /// 可选绑定动作标识(只读)。
    #[must_use]
    pub fn action(&self) -> Option<&str> {
        self.action.as_deref()
    }

    /// 可选绑定参数摘要(只读)。
    #[must_use]
    pub fn params_digest(&self) -> Option<&str> {
        self.params_digest.as_deref()
    }

    /// 可选过期时间戳(毫秒,只读)。
    #[must_use]
    pub const fn expires_at_ms(&self) -> Option<u64> {
        self.expires_at_ms
    }

    fn has_binding(&self) -> bool {
        self.action.is_some() || self.params_digest.is_some() || self.expires_at_ms.is_some()
    }
}

#[derive(Debug, PartialEq, Eq)]
struct OutstandingApproval {
    tool: String,
    action: Option<String>,
    params_digest: Option<String>,
    expires_at_ms: Option<u64>,
}

impl OutstandingApproval {
    fn has_binding(&self) -> bool {
        self.action.is_some() || self.params_digest.is_some() || self.expires_at_ms.is_some()
    }
}

/// HITL 核销台账:签发仅限人类源,证明串绑台账与工具,核销一次性。
///
/// 不变量:
/// - 每个台账实例持有全局唯一的 `ledger_id`,拒绝其他台账签发的证明;
/// - 证明 serial 单调递增,永不复用;
/// - `redeem`/`redeem_bound` 成功即从台账移除,同一 serial 第二次核销必失败;
/// - 台账中 serial 与工具及可选绑定字段一一对应,不可转用。
#[derive(Debug)]
pub struct HitlLedger {
    ledger_id: u64,
    next_id: u64,
    pending: BTreeMap<ApprovalRequestId, String>,
    /// 已签发未核销:serial -> 串绑元数据。
    outstanding: BTreeMap<u64, OutstandingApproval>,
}

impl Default for HitlLedger {
    fn default() -> Self {
        Self::new()
    }
}

impl HitlLedger {
    /// 新台账(分配全局唯一 `ledger_id`)。
    #[must_use]
    pub fn new() -> Self {
        Self {
            ledger_id: NEXT_LEDGER_ID.fetch_add(1, Ordering::Relaxed),
            next_id: 0,
            pending: BTreeMap::new(),
            outstanding: BTreeMap::new(),
        }
    }

    /// 返回本台账唯一标识。
    #[must_use]
    pub const fn ledger_id(&self) -> u64 {
        self.ledger_id
    }

    /// 登记一次破坏性工具调用,返回审批请求 id(审批盾据此绘制并等待人类)。
    ///
    /// 待决队列达到 [`MAX_PENDING_APPROVALS`] 时拒绝新请求
    /// ([`FormaError::ApprovalQueueFull`]),不静默淘汰在决请求。
    pub fn request_approval(&mut self, tool: &str) -> Result<ApprovalRequestId, FormaError> {
        if self.pending.len() >= MAX_PENDING_APPROVALS {
            return Err(FormaError::ApprovalQueueFull {
                limit: MAX_PENDING_APPROVALS as u32,
            });
        }
        let id = ApprovalRequestId(self.next_id);
        self.next_id += 1;
        self.pending.insert(id, tool.to_string());
        Ok(id)
    }

    /// 人类在审批盾上确认后签发一次性证明(规范 §6.3 条 3)。
    ///
    /// 仅 [`InputSource::Human`] 可签发;`Agent`/`System` 源返回
    /// [`FormaError::HitlApprovalRequired`](有效批准不存在,且不可由此产生)。
    /// 签发即从待决队列移除,请求 id 不可重复确认。
    pub fn confirm(
        &mut self,
        id: ApprovalRequestId,
        source: InputSource,
    ) -> Result<HitlApprovalProof, FormaError> {
        self.confirm_bound(id, source, None, None, None)
    }

    /// 人类确认并可选绑定动作名、参数摘要与过期时间(毫秒)。
    ///
    /// 带绑定字段的证明必须经 [`HitlLedger::redeem_bound`] 核销,
    /// 调用无绑定的 [`HitlLedger::redeem`] 会被拒绝。
    pub fn confirm_bound(
        &mut self,
        id: ApprovalRequestId,
        source: InputSource,
        action: Option<String>,
        params_digest: Option<String>,
        expires_at_ms: Option<u64>,
    ) -> Result<HitlApprovalProof, FormaError> {
        let tool = self
            .pending
            .remove(&id)
            .ok_or(FormaError::HitlApprovalRequired {
                tool: String::from("<unknown>"),
            })?;
        if source != InputSource::Human {
            // 拒绝合成确认:请求保留在待决队列,等待真实人类裁决。
            self.pending.insert(id, tool.clone());
            return Err(FormaError::HitlApprovalRequired { tool });
        }
        if self.outstanding.len() >= MAX_OUTSTANDING_APPROVALS {
            // 未核销证明达上限时保留原待决请求,防止静默丢失人类审批。
            self.pending.insert(id, tool);
            return Err(FormaError::ApprovalQueueFull {
                limit: MAX_OUTSTANDING_APPROVALS as u32,
            });
        }
        let serial = self.next_serial();
        self.outstanding.insert(
            serial,
            OutstandingApproval {
                tool: tool.clone(),
                action: action.clone(),
                params_digest: params_digest.clone(),
                expires_at_ms,
            },
        );
        Ok(HitlApprovalProof::new_bound(
            self.ledger_id,
            serial,
            tool,
            action,
            params_digest,
            expires_at_ms,
        ))
    }

    /// 取消待决请求(人类驳回/请求方撤销)。
    pub fn cancel(&mut self, id: ApprovalRequestId) -> Result<String, FormaError> {
        self.pending
            .remove(&id)
            .ok_or(FormaError::HitlApprovalRequired {
                tool: String::from("<unknown>"),
            })
    }

    /// 核销证明:`require_hitl_approval` 通过后,执行方凭此销账。
    ///
    /// 一次性:核销成功即移除台账条目,同 serial 重放返回
    /// [`FormaError::HitlApprovalRequired`];跨台账证明、工具不匹配或带绑定字段的证明同样拒绝。
    pub fn redeem(&mut self, proof: &HitlApprovalProof) -> Result<(), FormaError> {
        if proof.ledger_id() != self.ledger_id {
            // 先校验台账归属再出队,避免他账伪造证明烧毁本台账同序号合法批准。
            return Err(FormaError::HitlApprovalRequired {
                tool: String::from(proof.tool()),
            });
        }
        let bound =
            self.outstanding
                .remove(&proof.serial())
                .ok_or(FormaError::HitlApprovalRequired {
                    tool: String::from(proof.tool()),
                })?;
        if bound.tool != proof.tool() || bound.has_binding() || proof.has_binding() {
            // 串绑校验失败:条目已移除,重放同一 serial 依然失败(一次性语义)。
            return Err(FormaError::HitlApprovalRequired {
                tool: String::from(proof.tool()),
            });
        }
        Ok(())
    }

    /// 核销绑定证明:严格校验台账归属、工具名、动作、参数摘要与过期时间(`now_ms < expires_at_ms`)。
    pub fn redeem_bound(
        &mut self,
        proof: &HitlApprovalProof,
        expected_tool: &str,
        expected_action: Option<&str>,
        expected_params_digest: Option<&str>,
        now_ms: u64,
    ) -> Result<(), FormaError> {
        if proof.ledger_id() != self.ledger_id {
            return Err(FormaError::HitlApprovalRequired {
                tool: String::from(expected_tool),
            });
        }
        let bound =
            self.outstanding
                .remove(&proof.serial())
                .ok_or(FormaError::HitlApprovalRequired {
                    tool: String::from(expected_tool),
                })?;
        let tool_ok = bound.tool == proof.tool() && bound.tool == expected_tool;
        let action_ok =
            bound.action.as_deref() == proof.action() && bound.action.as_deref() == expected_action;
        let digest_ok = bound.params_digest.as_deref() == proof.params_digest()
            && bound.params_digest.as_deref() == expected_params_digest;
        let expiry_ok = bound.expires_at_ms == proof.expires_at_ms()
            && bound.expires_at_ms.is_none_or(|exp| now_ms < exp);
        if !(tool_ok && action_ok && digest_ok && expiry_ok) {
            return Err(FormaError::HitlApprovalRequired {
                tool: String::from(expected_tool),
            });
        }
        Ok(())
    }

    /// 证明是否尚未核销(查询不消费)。
    #[must_use]
    pub fn is_outstanding(&self, serial: u64) -> bool {
        self.outstanding.contains_key(&serial)
    }

    /// 待决请求数。
    #[must_use]
    pub fn pending_len(&self) -> usize {
        self.pending.len()
    }

    /// 未核销证明数(遥测:泄漏的批准)。
    #[must_use]
    pub fn outstanding_len(&self) -> usize {
        self.outstanding.len()
    }

    /// 请求/证明公共单调序号(不复用)。
    fn next_serial(&mut self) -> u64 {
        let serial = self.next_id;
        self.next_id += 1;
        serial
    }
}

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used, clippy::expect_used)]

    use super::*;

    fn proof_of(ledger: &mut HitlLedger, tool: &str) -> HitlApprovalProof {
        let id = ledger.request_approval(tool).unwrap();
        ledger.confirm(id, InputSource::Human).unwrap()
    }

    #[test]
    fn agent_confirmation_cannot_issue_proof() {
        let mut ledger = HitlLedger::new();
        let id = ledger.request_approval("delete_project").unwrap();
        let err = ledger.confirm(id, InputSource::Agent).unwrap_err();
        assert!(matches!(err, FormaError::HitlApprovalRequired { .. }));
        // 合成确认被拒后请求仍在队列,等待真实人类裁决。
        assert_eq!(ledger.pending_len(), 1);
        assert!(ledger.confirm(id, InputSource::Human).is_ok());
    }

    #[test]
    fn system_confirmation_is_rejected_like_agent() {
        let mut ledger = HitlLedger::new();
        let id = ledger.request_approval("purge_cache").unwrap();
        assert!(ledger.confirm(id, InputSource::System).is_err());
        assert_eq!(ledger.pending_len(), 1);
    }

    #[test]
    fn human_confirmation_issues_tool_bound_proof() {
        let mut ledger = HitlLedger::new();
        let proof = proof_of(&mut ledger, "delete_project");
        assert_eq!(proof.ledger_id(), ledger.ledger_id());
        assert_eq!(proof.tool(), "delete_project");
        assert!(ledger.is_outstanding(proof.serial()));
        assert_eq!(ledger.pending_len(), 0);
    }

    #[test]
    fn proof_redeems_exactly_once() {
        let mut ledger = HitlLedger::new();
        let proof = proof_of(&mut ledger, "delete_project");
        ledger.redeem(&proof).unwrap();
        assert!(!ledger.is_outstanding(proof.serial()));
        let err = ledger.redeem(&proof).unwrap_err();
        assert!(
            matches!(err, FormaError::HitlApprovalRequired { .. }),
            "重放必须失效"
        );
    }

    #[test]
    fn proof_cannot_be_transferred_to_another_tool() {
        let mut ledger = HitlLedger::new();
        let proof = proof_of(&mut ledger, "delete_project");
        let forged = HitlApprovalProof::new(
            ledger.ledger_id(),
            proof.serial(),
            String::from("purge_cache"),
        );
        assert!(ledger.redeem(&forged).is_err());
        // 串绑校验失败即销账:原证明重放同样失效。
        assert!(!ledger.is_outstanding(proof.serial()));
        assert!(ledger.redeem(&proof).is_err());
    }

    #[test]
    fn cross_ledger_proof_is_rejected_without_burning_victim_entry() {
        let mut ledger_a = HitlLedger::new();
        let mut ledger_b = HitlLedger::new();
        assert_ne!(ledger_a.ledger_id(), ledger_b.ledger_id());

        let proof_a = proof_of(&mut ledger_a, "delete_project");
        let proof_b = proof_of(&mut ledger_b, "delete_project");
        assert_eq!(proof_a.serial(), proof_b.serial());

        // Presenting ledger_a's proof to ledger_b must fail and leave ledger_b's proof intact.
        assert!(ledger_b.redeem(&proof_a).is_err());
        assert!(ledger_b.is_outstanding(proof_b.serial()));
        ledger_b.redeem(&proof_b).unwrap();
        assert!(ledger_a.is_outstanding(proof_a.serial()));
        ledger_a.redeem(&proof_a).unwrap();
    }

    #[test]
    fn bound_proof_validates_action_digest_expiry_and_blocks_unbound_redeem() {
        let mut ledger = HitlLedger::new();
        let id = ledger.request_approval("deploy").unwrap();
        let proof = ledger
            .confirm_bound(
                id,
                InputSource::Human,
                Some(String::from("rollback")),
                Some(String::from("sha256:abc")),
                Some(1_000),
            )
            .unwrap();
        assert_eq!(proof.action(), Some("rollback"));
        assert_eq!(proof.params_digest(), Some("sha256:abc"));
        assert_eq!(proof.expires_at_ms(), Some(1_000));

        // Happy path before expiry.
        ledger
            .redeem_bound(&proof, "deploy", Some("rollback"), Some("sha256:abc"), 999)
            .unwrap();
        // Replay must fail.
        assert!(
            ledger
                .redeem_bound(&proof, "deploy", Some("rollback"), Some("sha256:abc"), 999)
                .is_err()
        );

        // Unbound redeem must reject a bound proof.
        let id_unbound = ledger.request_approval("deploy").unwrap();
        let bound_for_unbound = ledger
            .confirm_bound(
                id_unbound,
                InputSource::Human,
                Some(String::from("rollback")),
                None,
                None,
            )
            .unwrap();
        assert!(ledger.redeem(&bound_for_unbound).is_err());

        // Wrong action rejects and burns serial.
        let id_act = ledger.request_approval("deploy").unwrap();
        let p_act = ledger
            .confirm_bound(
                id_act,
                InputSource::Human,
                Some(String::from("rollback")),
                Some(String::from("sha256:def")),
                Some(1_000),
            )
            .unwrap();
        assert!(
            ledger
                .redeem_bound(&p_act, "deploy", Some("destroy"), Some("sha256:def"), 500)
                .is_err()
        );
        assert!(!ledger.is_outstanding(p_act.serial()));

        // Wrong digest rejects.
        let id_dig = ledger.request_approval("deploy").unwrap();
        let p_dig = ledger
            .confirm_bound(
                id_dig,
                InputSource::Human,
                Some(String::from("rollback")),
                Some(String::from("sha256:111")),
                Some(1_000),
            )
            .unwrap();
        assert!(
            ledger
                .redeem_bound(&p_dig, "deploy", Some("rollback"), Some("sha256:222"), 500)
                .is_err()
        );

        // Expired proof rejects at now_ms == expires_at_ms.
        let id_exp = ledger.request_approval("deploy").unwrap();
        let p_exp = ledger
            .confirm_bound(
                id_exp,
                InputSource::Human,
                Some(String::from("rollback")),
                Some(String::from("sha256:333")),
                Some(1_000),
            )
            .unwrap();
        assert!(
            ledger
                .redeem_bound(
                    &p_exp,
                    "deploy",
                    Some("rollback"),
                    Some("sha256:333"),
                    1_000
                )
                .is_err()
        );
    }

    #[test]
    fn outstanding_proof_cap_preserves_pending_request() {
        let mut ledger = HitlLedger::new();
        let mut proofs = Vec::with_capacity(MAX_OUTSTANDING_APPROVALS);
        for i in 0..MAX_OUTSTANDING_APPROVALS {
            let id = ledger.request_approval(&format!("tool_{i}")).unwrap();
            proofs.push(ledger.confirm(id, InputSource::Human).unwrap());
        }
        assert_eq!(ledger.outstanding_len(), MAX_OUTSTANDING_APPROVALS);
        let extra = ledger.request_approval("overflow").unwrap();
        let err = ledger.confirm(extra, InputSource::Human).unwrap_err();
        assert_eq!(
            err,
            FormaError::ApprovalQueueFull {
                limit: MAX_OUTSTANDING_APPROVALS as u32
            }
        );
        assert_eq!(ledger.pending_len(), 1);
        ledger.redeem(&proofs[0]).unwrap();
        assert!(ledger.confirm(extra, InputSource::Human).is_ok());
    }

    #[test]
    fn unknown_or_cancelled_request_cannot_confirm() {
        let mut ledger = HitlLedger::new();
        let id = ledger.request_approval("delete_project").unwrap();
        assert!(ledger.cancel(id).is_ok());
        assert!(ledger.confirm(id, InputSource::Human).is_err());
        let ghost = ApprovalRequestId(9999);
        assert!(ledger.confirm(ghost, InputSource::Human).is_err());
    }

    #[test]
    fn pending_queue_cap_fuses_new_requests_without_eviction() {
        let mut ledger = HitlLedger::new();
        for i in 0..MAX_PENDING_APPROVALS {
            assert!(ledger.request_approval(&format!("tool_{i}")).is_ok());
        }
        let err = ledger.request_approval("overflow").unwrap_err();
        assert_eq!(
            err,
            FormaError::ApprovalQueueFull {
                limit: MAX_PENDING_APPROVALS as u32
            }
        );
        // 老请求未被静默淘汰;确认一个后新请求可入队。
        assert_eq!(ledger.pending_len(), MAX_PENDING_APPROVALS);
        ledger
            .confirm(ApprovalRequestId(0), InputSource::Human)
            .unwrap();
        assert!(ledger.request_approval("overflow").is_ok());
    }

    #[test]
    fn serials_and_request_ids_increase_monotonically() {
        let mut ledger = HitlLedger::new();
        let id_a = ledger.request_approval("a").unwrap();
        let id_b = ledger.request_approval("b").unwrap();
        assert!(id_b.0 > id_a.0);
        let proof_a = ledger.confirm(id_a, InputSource::Human).unwrap();
        let proof_b = ledger.confirm(id_b, InputSource::Human).unwrap();
        assert!(proof_b.serial() > proof_a.serial());
    }

    #[test]
    fn redeem_unknown_serial_is_rejected() {
        let mut ledger = HitlLedger::new();
        let ghost = HitlApprovalProof::new(ledger.ledger_id(), 42, String::from("delete_project"));
        assert!(ledger.redeem(&ghost).is_err());
    }
}
