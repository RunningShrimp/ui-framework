//! Harness 会话状态机与四维熔断器(ai-native §3 Constrain→Inform→Verify→Correct→Escalate、§5.3)。

use alloc::string::{String, ToString};
use alloc::vec::Vec;

/// 最大执行步数(§5.3 默认 25;常量是护栏不是配置)。
pub const MAX_STEPS: u32 = 25;
/// Token/费用预算(§5.3 默认 120k)。
pub const MAX_BUDGET_TOKENS: u64 = 120_000;
/// 预算预警线(达到 80% 注入收敛警告)。
pub const BUDGET_WARN_RATIO: f64 = 0.8;
/// 单轮自愈重试上限(§5.3 默认 3)。
pub const MAX_SELF_HEAL_RETRIES: u32 = 3;
/// 重复失败指纹熔断阈值(同一指纹连续 2 次即 Doom Loop)。
pub const REPEAT_FINGERPRINT_LIMIT: u32 = 2;

/// 会话状态(§3 的确定性有限状态机,收敛到 Done 或 Escalate)。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SessionState {
    /// 约束:任务派发、预算/切片权限设定。
    Constrain,
    /// 告知:执行动作与观察。
    Inform,
    /// 验证:内环/外环门禁。
    Verify,
    /// 修正:针对报错回流修改。
    Correct,
    /// 有界升级:熔断或需要人工裁决。
    Escalate,
    /// 完成(全部门禁通过且 Reviewer 批准)。
    Done,
}

/// 升级原因(§5.3 四维熔断 + Reviewer 二次否决)。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum EscalationReason {
    /// 步数超限。
    MaxSteps,
    /// Token 预算耗尽。
    BudgetExhausted,
    /// 单轮自愈重试耗尽。
    SelfHealExhausted,
    /// 同一失败指纹连续触发(Doom Loop)。
    RepeatFingerprint,
    /// Reviewer 二次否决。
    ReviewerRejected,
}

impl EscalationReason {
    /// 稳定标识(用于升级简报与遥测)。
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::MaxSteps => "MAX_STEPS",
            Self::BudgetExhausted => "BUDGET_EXHAUSTED",
            Self::SelfHealExhausted => "SELF_HEAL_EXHAUSTED",
            Self::RepeatFingerprint => "REPEAT_FAILURE_FINGERPRINT",
            Self::ReviewerRejected => "REVIEWER_REJECTED",
        }
    }
}

/// 单步结果。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum StepOutcome {
    /// 继续。
    Continue,
    /// 预算已过 80% 预警线。
    ConvergeWarning,
    /// 熔断,必须升级。
    Escalate(EscalationReason),
}

/// Reviewer 裁决(§5.3 双角色分离:APPROVE 或带精确缺口的 REQUEST_CHANGES)。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ReviewVerdict {
    /// 批准。
    Approve,
    /// 打回(最多一次)。
    RequestChanges,
}

/// 会话记录快照(升级简报的数据源)。
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct SessionSnapshot {
    /// 已执行步数。
    pub steps: u32,
    /// 已消耗 Token。
    pub tokens: u64,
    /// 自愈重试次数。
    pub self_heal_retries: u32,
    /// 最近一次失败指纹。
    pub last_fingerprint: Option<String>,
    /// 同一指纹连续次数。
    pub fingerprint_streak: u32,
}

/// Harness 会话(状态机 + 四维熔断)。
#[derive(Clone, Debug)]
pub struct Session {
    state: SessionState,
    steps: u32,
    tokens: u64,
    self_heal_retries: u32,
    last_fingerprint: Option<String>,
    fingerprint_streak: u32,
    rejected_once: bool,
    passed_checks: Vec<String>,
    escalate_reason: Option<EscalationReason>,
}

impl Default for Session {
    fn default() -> Self {
        Self::new()
    }
}

impl Session {
    /// 新建会话,处于 `Constrain`。
    pub fn new() -> Self {
        Self {
            state: SessionState::Constrain,
            steps: 0,
            tokens: 0,
            self_heal_retries: 0,
            last_fingerprint: None,
            fingerprint_streak: 0,
            rejected_once: false,
            passed_checks: Vec::new(),
            escalate_reason: None,
        }
    }

    /// 当前状态。
    pub fn state(&self) -> SessionState {
        self.state
    }

    /// 升级原因(未升级为 `None`)。
    pub fn escalation_reason(&self) -> Option<EscalationReason> {
        self.escalate_reason
    }

    /// 已完成检查项(供升级简报「已验证通过项」)。
    pub fn passed_checks(&self) -> &[String] {
        &self.passed_checks
    }

    /// 记录一个通过的检查项。
    pub fn pass_check(&mut self, name: &str) {
        self.passed_checks.push(name.to_string());
    }

    /// 快照(供预算/简报消费)。
    pub fn snapshot(&self) -> SessionSnapshot {
        SessionSnapshot {
            steps: self.steps,
            tokens: self.tokens,
            self_heal_retries: self.self_heal_retries,
            last_fingerprint: self.last_fingerprint.clone(),
            fingerprint_streak: self.fingerprint_streak,
        }
    }

    /// 进入执行阶段(Constrain → Inform)。
    pub fn begin_work(&mut self) {
        if self.state == SessionState::Constrain {
            self.state = SessionState::Inform;
        }
    }

    /// 记录一步执行;返回预算/步数判定。
    pub fn record_step(&mut self, tokens: u64) -> StepOutcome {
        if self.state == SessionState::Escalate || self.state == SessionState::Done {
            return StepOutcome::Continue;
        }
        self.state = SessionState::Inform;
        self.steps += 1;
        self.tokens = self.tokens.saturating_add(tokens);
        if self.steps > MAX_STEPS {
            return self.escalate(EscalationReason::MaxSteps);
        }
        if self.tokens >= MAX_BUDGET_TOKENS {
            return self.escalate(EscalationReason::BudgetExhausted);
        }
        if self.tokens as f64 >= MAX_BUDGET_TOKENS as f64 * BUDGET_WARN_RATIO {
            return StepOutcome::ConvergeWarning;
        }
        StepOutcome::Continue
    }

    /// 记录一个失败指纹(同指纹连续 2 次 → Doom Loop 熔断)。
    pub fn note_failure(&mut self, fingerprint: &str) -> StepOutcome {
        if self.state == SessionState::Escalate || self.state == SessionState::Done {
            return StepOutcome::Continue;
        }
        self.state = SessionState::Verify;
        if self.last_fingerprint.as_deref() == Some(fingerprint) {
            self.fingerprint_streak += 1;
        } else {
            self.last_fingerprint = Some(fingerprint.to_string());
            self.fingerprint_streak = 1;
        }
        if self.fingerprint_streak >= REPEAT_FINGERPRINT_LIMIT {
            return self.escalate(EscalationReason::RepeatFingerprint);
        }
        StepOutcome::Continue
    }

    /// 记录一次自愈重试(超限 → 熔断)。
    pub fn retry_self_heal(&mut self) -> StepOutcome {
        if self.state == SessionState::Escalate || self.state == SessionState::Done {
            return StepOutcome::Continue;
        }
        self.self_heal_retries += 1;
        self.state = SessionState::Correct;
        if self.self_heal_retries >= MAX_SELF_HEAL_RETRIES {
            return self.escalate(EscalationReason::SelfHealExhausted);
        }
        StepOutcome::Continue
    }

    /// 检查通过:回到 Verify 并清空失败计数(仍待 Reviewer 裁决)。
    pub fn mark_verified(&mut self) {
        if self.state == SessionState::Escalate || self.state == SessionState::Done {
            return;
        }
        self.state = SessionState::Verify;
        self.self_heal_retries = 0;
        self.last_fingerprint = None;
        self.fingerprint_streak = 0;
    }

    /// 提交 Reviewer 裁决:批准 → Done;首次打回 → Correct;二次打回 → Escalate。
    pub fn record_review(&mut self, verdict: ReviewVerdict) -> StepOutcome {
        if self.state == SessionState::Escalate || self.state == SessionState::Done {
            return StepOutcome::Continue;
        }
        match verdict {
            ReviewVerdict::Approve => {
                self.state = SessionState::Done;
                StepOutcome::Continue
            }
            ReviewVerdict::RequestChanges => {
                if self.rejected_once {
                    return self.escalate(EscalationReason::ReviewerRejected);
                }
                self.rejected_once = true;
                self.state = SessionState::Correct;
                StepOutcome::Continue
            }
        }
    }

    /// 主动升级(例如触及 Destructive 授权或治理规则变更)。
    pub fn escalate_active(&mut self, reason: EscalationReason) -> StepOutcome {
        self.escalate(reason)
    }

    fn escalate(&mut self, reason: EscalationReason) -> StepOutcome {
        self.escalate_reason = Some(reason);
        self.state = SessionState::Escalate;
        StepOutcome::Escalate(reason)
    }
}

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used, clippy::expect_used)]
    use super::*;

    #[test]
    fn steps_over_max_escalate_and_rollback_reason_is_stable() {
        let mut s = Session::new();
        assert_eq!(s.state(), SessionState::Constrain);
        s.begin_work();
        for _ in 0..MAX_STEPS {
            assert_eq!(s.record_step(100), StepOutcome::Continue);
        }
        assert_eq!(
            s.record_step(100),
            StepOutcome::Escalate(EscalationReason::MaxSteps)
        );
        assert_eq!(s.escalation_reason(), Some(EscalationReason::MaxSteps));
        assert_eq!(s.escalation_reason().unwrap().as_str(), "MAX_STEPS");
    }

    #[test]
    fn budget_crossing_eighty_percent_warns_then_exhausts() {
        let mut s = Session::new();
        s.begin_work();
        let warn_at = (MAX_BUDGET_TOKENS as f64 * BUDGET_WARN_RATIO) as u64;
        assert_eq!(s.record_step(warn_at - 1), StepOutcome::Continue);
        assert_eq!(s.record_step(2), StepOutcome::ConvergeWarning);
        let rest = MAX_BUDGET_TOKENS - warn_at;
        assert_eq!(
            s.record_step(rest + 1),
            StepOutcome::Escalate(EscalationReason::BudgetExhausted)
        );
    }

    #[test]
    fn same_failure_fingerprint_twice_breaks_the_doom_loop() {
        let mut s = Session::new();
        s.begin_work();
        assert_eq!(s.note_failure("EI02_LOW_CONTRAST"), StepOutcome::Continue);
        assert_eq!(
            s.note_failure("EI02_LOW_CONTRAST"),
            StepOutcome::Escalate(EscalationReason::RepeatFingerprint)
        );
        assert_eq!(s.state(), SessionState::Escalate);
    }

    #[test]
    fn self_heal_retries_give_up_after_three_attempts() {
        let mut s = Session::new();
        s.begin_work();
        assert_eq!(s.retry_self_heal(), StepOutcome::Continue);
        assert_eq!(s.retry_self_heal(), StepOutcome::Continue);
        assert_eq!(
            s.retry_self_heal(),
            StepOutcome::Escalate(EscalationReason::SelfHealExhausted)
        );
    }

    #[test]
    fn reviewer_rejects_once_then_second_reject_escalates() {
        let mut s = Session::new();
        s.begin_work();
        s.mark_verified();
        assert_eq!(s.state(), SessionState::Verify);
        assert_eq!(
            s.record_review(ReviewVerdict::RequestChanges),
            StepOutcome::Continue
        );
        assert_eq!(s.state(), SessionState::Correct);
        s.mark_verified();
        assert_eq!(
            s.record_review(ReviewVerdict::RequestChanges),
            StepOutcome::Escalate(EscalationReason::ReviewerRejected)
        );
    }

    #[test]
    fn approve_moves_session_to_done_and_freezes_fuses() {
        let mut s = Session::new();
        s.begin_work();
        s.mark_verified();
        s.record_review(ReviewVerdict::Approve);
        assert_eq!(s.state(), SessionState::Done);
        assert_eq!(s.record_step(10_000), StepOutcome::Continue);
        assert_eq!(s.escalation_reason(), None);
    }
}
