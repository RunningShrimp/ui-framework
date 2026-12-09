//! HITL 审批盾内核侧:一次性审批证明的签发与核销台账(core-engine §6.3)。
//!
//! 出处:core-engine §6.3 条 3(`RiskTier::Destructive` 调用时内核挂起执行,
//! 绘制受保护审批盾;**审批盾确认按钮在内核层屏蔽一切 Agent/MCP 合成点击,
//! 仅接受人类真实硬件键鼠/触控确认后签发一次性 `HitlApprovalProof`**)、
//! §5.2(`require_hitl_approval` 闸,extension.rs 已落)。本模块补齐证明的
//! 生命周期台账:签发(仅人类源)→ 串绑工具 → **一次性核销**(重放即失效)。
//!
//! 与 [`crate::events`] 审批盾的分工:events 盾在事件派发层拦截合成点击;
//! 本模块在工具调用层核销证明。两层共同保证「合成路径拿不到有效批准」。
//!
//! 护栏常量 [`MAX_PENDING_APPROVALS`]:待决审批队列上界,防人类不响应时
//! 请求无限堆积(超限拒绝新请求,不静默淘汰旧请求)。

use crate::error::FormaError;
use crate::events::InputSource;
use crate::extension::HitlApprovalProof;
use alloc::collections::BTreeMap;
use alloc::string::{String, ToString};

/// 待决审批请求队列上界(实现护栏:人类长期不响应时熔断新请求)。
pub const MAX_PENDING_APPROVALS: usize = 64;

/// 审批请求句柄(Copy 代际无关:请求 id 单调递增不复用)。
#[derive(Copy, Clone, Debug, Eq, PartialEq, Ord, PartialOrd, Hash)]
pub struct ApprovalRequestId(pub u64);

/// 待决审批请求(审批盾展示:目标操作 + 工具名)。
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct PendingApproval {
    /// 请求内部分配序号(与证明 serial 同源单调)。
    pub id: ApprovalRequestId,
    /// 请求批准的工具名。
    pub tool: String,
}

/// HITL 核销台账:签发仅限人类源,证明串绑工具,核销一次性。
///
/// 不变量:
/// - 证明 serial 全局单调递增,永不复用;
/// - `redeem` 成功即从台账移除,同一 serial 第二次核销必失败;
/// - 台账中 serial 与工具一一对应,不可转用到其他工具。
#[derive(Debug, Default)]
pub struct HitlLedger {
    next_id: u64,
    pending: BTreeMap<ApprovalRequestId, String>,
    /// 已签发未核销:serial -> 串绑工具。
    outstanding: BTreeMap<u64, String>,
}

impl HitlLedger {
    /// 新台账。
    #[must_use]
    pub const fn new() -> Self {
        Self {
            next_id: 0,
            pending: BTreeMap::new(),
            outstanding: BTreeMap::new(),
        }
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
        let serial = self.next_serial();
        self.outstanding.insert(serial, tool.clone());
        Ok(HitlApprovalProof { serial, tool })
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
    /// [`FormaError::HitlApprovalRequired`];工具不匹配同样拒绝(串绑不可转用)。
    pub fn redeem(&mut self, proof: &HitlApprovalProof) -> Result<(), FormaError> {
        let bound_tool =
            self.outstanding
                .remove(&proof.serial)
                .ok_or(FormaError::HitlApprovalRequired {
                    tool: proof.tool.clone(),
                })?;
        if bound_tool != proof.tool {
            // 串绑校验失败:条目已移除,重放同一 serial 依然失败(一次性语义)。
            return Err(FormaError::HitlApprovalRequired {
                tool: proof.tool.clone(),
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
        assert_eq!(proof.tool, "delete_project");
        assert!(ledger.is_outstanding(proof.serial));
        assert_eq!(ledger.pending_len(), 0);
    }

    #[test]
    fn proof_redeems_exactly_once() {
        let mut ledger = HitlLedger::new();
        let proof = proof_of(&mut ledger, "delete_project");
        ledger.redeem(&proof).unwrap();
        assert!(!ledger.is_outstanding(proof.serial));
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
        let forged = HitlApprovalProof {
            serial: proof.serial,
            tool: String::from("purge_cache"),
        };
        assert!(ledger.redeem(&forged).is_err());
        // 串绑校验失败即销账:原证明重放同样失效。
        assert!(!ledger.is_outstanding(proof.serial));
        assert!(ledger.redeem(&proof).is_err());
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
            assert!(ledger.request_approval(&alloc::format!("tool_{i}")).is_ok());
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
        assert!(proof_b.serial > proof_a.serial);
    }

    #[test]
    fn redeem_unknown_serial_is_rejected() {
        let mut ledger = HitlLedger::new();
        let ghost = HitlApprovalProof {
            serial: 42,
            tool: String::from("delete_project"),
        };
        assert!(ledger.redeem(&ghost).is_err());
    }
}
