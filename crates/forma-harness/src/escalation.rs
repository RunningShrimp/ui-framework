//! 有界人工升级简报(ai-native §5.4:≤1 页 / ≤1500 tokens / 人类 2 分钟内可裁决)。

use alloc::format;
use alloc::string::{String, ToString};
use alloc::vec::Vec;

use crate::session::EscalationReason;

/// 简报 Token 上限(§5.4;按 4 char/token 估算)。
pub const MAX_BRIEF_TOKENS: usize = 1_500;

/// 结构化升级简报(渲染为 Markdown)。
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct EscalationBrief {
    /// 任务 id。
    pub task_id: String,
    /// 熔断原因。
    pub reason: Option<EscalationReason>,
    /// 触发细节(如指纹名与已回滚检查点)。
    pub reason_detail: String,
    /// 已消耗步数。
    pub steps: u32,
    /// 已消耗 Token。
    pub tokens: u64,
    /// 已耗时(毫秒)。
    pub elapsed_ms: u64,
    /// 已验证通过项。
    pub passed: Vec<String>,
    /// 精确阻塞点。
    pub blocker: Option<String>,
    /// 根因假设。
    pub hypotheses: Vec<String>,
    /// 建议决策选项(每项一行)。
    pub options: Vec<String>,
}

impl EscalationBrief {
    /// 渲染 Markdown;超出预算时截断并标注。
    pub fn render(&self) -> String {
        let mut out = String::new();
        if self.task_id.is_empty() {
            out.push_str("## [FormaUI Escalation] 需要人工裁决(退出码 6)\n\n");
        } else {
            out.push_str(&format!(
                "## [FormaUI Escalation] 任务 {} 需要人工裁决(退出码 6)\n\n",
                self.task_id
            ));
        }
        let reason = self
            .reason
            .map(EscalationReason::as_str)
            .unwrap_or("MANUAL_ESCALATION");
        out.push_str(&format!("- **触发原因**:`{reason}`"));
        if !self.reason_detail.is_empty() {
            out.push_str(&format!("({})", self.reason_detail));
        }
        out.push('\n');
        out.push_str(&format!(
            "- **当前消耗**:{} 步 / {:.1}k Tokens / 耗时 {}ms\n",
            self.steps,
            self.tokens as f64 / 1000.0,
            self.elapsed_ms
        ));
        if !self.passed.is_empty() {
            out.push_str("- **已验证通过项**:");
            out.push_str(&self.passed.join(" | "));
            out.push('\n');
        }
        if let Some(blocker) = &self.blocker {
            out.push_str(&format!("- **精确阻塞点**:{blocker}\n"));
        }
        if !self.hypotheses.is_empty() {
            out.push_str("- **根因假设**:");
            out.push_str(&self.hypotheses.join("; "));
            out.push('\n');
        }
        if !self.options.is_empty() {
            out.push_str("- **建议决策**:\n");
            for (index, option) in self.options.iter().enumerate() {
                out.push_str(&format!("  - [ ] 选项 {}:{option}\n", option_label(index)));
            }
        }
        self.truncate_to_budget(out)
    }

    /// 估算 Token(4 char/token,§5.4 的硬预算口径)。
    pub fn token_estimate(text: &str) -> usize {
        text.chars().count().div_ceil(4)
    }

    fn truncate_to_budget(&self, mut out: String) -> String {
        let limit = MAX_BRIEF_TOKENS * 4;
        if out.chars().count() <= limit {
            return out;
        }
        let head: String = out.chars().take(limit.saturating_sub(2)).collect();
        out = head;
        out.push('…');
        out
    }
}

fn option_label(index: usize) -> char {
    match index {
        0 => 'A',
        1 => 'B',
        2 => 'C',
        _ => '?',
    }
}

/// 便捷构造:从会话记录生成最小简报。
pub fn brief_from_session(
    task_id: &str,
    reason: EscalationReason,
    snapshot: &crate::session::SessionSnapshot,
    passed: &[String],
) -> EscalationBrief {
    EscalationBrief {
        task_id: task_id.to_string(),
        reason: Some(reason),
        reason_detail: snapshot
            .last_fingerprint
            .clone()
            .map(|fingerprint| format!("连续 {} 次 `{fingerprint}`", snapshot.fingerprint_streak))
            .unwrap_or_default(),
        steps: snapshot.steps,
        tokens: snapshot.tokens,
        elapsed_ms: 0,
        passed: passed.to_vec(),
        blocker: None,
        hypotheses: Vec::new(),
        options: Vec::new(),
    }
}

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used, clippy::expect_used)]
    use super::*;
    use alloc::string::ToString;

    fn sample() -> EscalationBrief {
        EscalationBrief {
            task_id: "TASK-418".to_string(),
            reason: Some(EscalationReason::RepeatFingerprint),
            reason_detail: "连续 2 次 `FORMA_EI02_LOW_CONTRAST`,已回滚至 ckpt-09".to_string(),
            steps: 11,
            tokens: 42_300,
            elapsed_ms: 252_000,
            passed: alloc::vec![
                "arch-lint --mode diff".to_string(),
                "Tier1 14/14".to_string()
            ],
            blocker: Some("glass_opacity=0.9 下 APCA Lc 63 < 75".to_string()),
            hypotheses: alloc::vec!["brand.warning 明度过高".to_string()],
            options: alloc::vec![
                "下调 brand.warning HCT 明度".to_string(),
                "SurfaceRole 改 Elevated".to_string()
            ],
        }
    }

    #[test]
    fn brief_carries_reason_exit_code_and_options() {
        let text = sample().render();
        assert!(text.contains("退出码 6"));
        assert!(text.contains("REPEAT_FAILURE_FINGERPRINT"));
        assert!(text.contains("11 步"));
        assert!(text.contains("选项 A"));
        assert!(text.contains("选项 B"));
        assert!(text.contains("TASK-418"));
    }

    #[test]
    fn oversized_brief_is_truncated_within_token_budget() {
        let mut brief = sample();
        brief.options = (0..200)
            .map(|index| format!("很长的选项内容 {index} {}", "x".repeat(80)))
            .collect();
        let text = brief.render();
        assert!(text.chars().count() <= MAX_BRIEF_TOKENS * 4);
        assert!(text.ends_with('…'));
        assert!(EscalationBrief::token_estimate(&text) <= MAX_BRIEF_TOKENS);
    }

    #[test]
    fn empty_optional_sections_are_omitted() {
        let mut brief = sample();
        brief.blocker = None;
        brief.hypotheses.clear();
        brief.options.clear();
        let text = brief.render();
        assert!(!text.contains("精确阻塞点"));
        assert!(!text.contains("根因假设"));
        assert!(!text.contains("建议决策"));
    }
}
