//! 观察折叠器(ai-native §2.2 Context Engineering:保留近 5 轮,旧观察折叠为摘要)。

use alloc::string::String;
use alloc::vec::Vec;

/// 保留的最近轮数(§2.2「保留近 5 轮」)。
pub const KEEP_RECENT_ROUNDS: usize = 5;
/// 折叠摘要的字符上限(防摘要本身撑爆上下文)。
pub const MAX_SUMMARY_CHARS: usize = 1_200;

/// 一条观察(某一轮的输出摘要)。
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Observation {
    /// 轮次(单调递增)。
    pub round: u32,
    /// 观察正文。
    pub text: String,
}

/// 折叠视图:最近轮次原文 + 更早轮次的摘要。
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct CollapsedView<'a> {
    /// 最近 `KEEP_RECENT_ROUNDS` 轮(保持原始顺序)。
    pub recent: &'a [Observation],
    /// 更早轮次的折叠摘要(可能截断)。
    pub summary: String,
    /// 被折叠的轮数。
    pub collapsed: usize,
}

/// 观察日志(按轮追加,读取时折叠)。
#[derive(Clone, Debug, Default)]
pub struct ObservationLog {
    entries: Vec<Observation>,
}

impl ObservationLog {
    /// 空日志。
    pub fn new() -> Self {
        Self::default()
    }

    /// 追加一轮观察(旧轮次自动进入折叠区)。
    pub fn push(&mut self, round: u32, text: &str) {
        self.entries.push(Observation {
            round,
            text: alloc::string::ToString::to_string(text),
        });
    }

    /// 全部条目(原始顺序)。
    pub fn entries(&self) -> &[Observation] {
        &self.entries
    }

    /// 折叠视图(最近 5 轮原文 + 更早摘要)。
    pub fn view(&self) -> CollapsedView<'_> {
        let split = self.entries.len().saturating_sub(KEEP_RECENT_ROUNDS);
        let (old, recent) = self.entries.split_at(split);
        let mut summary = String::new();
        for obs in old {
            let line = alloc::format!("r{}: {}", obs.round, obs.text);
            if summary.len() + line.len() + 1 > MAX_SUMMARY_CHARS {
                summary.push('…');
                break;
            }
            if !summary.is_empty() {
                summary.push('\n');
            }
            summary.push_str(&line);
        }
        CollapsedView {
            recent,
            summary,
            collapsed: old.len(),
        }
    }
}

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used, clippy::expect_used)]
    use super::*;

    #[test]
    fn keeps_the_five_most_recent_rounds_verbatim() {
        let mut log = ObservationLog::new();
        for round in 1..=8 {
            log.push(round, "ok");
        }
        let view = log.view();
        assert_eq!(view.recent.len(), KEEP_RECENT_ROUNDS);
        assert_eq!(view.recent[0].round, 4);
        assert_eq!(view.collapsed, 3);
        assert!(view.summary.contains("r1: ok"));
    }

    #[test]
    fn summary_is_capped_and_never_exceeds_budget() {
        let mut log = ObservationLog::new();
        let long = "x".repeat(200);
        for round in 1..=20 {
            log.push(round, &long);
        }
        let view = log.view();
        assert!(view.summary.len() <= MAX_SUMMARY_CHARS + 4);
        assert!(view.summary.ends_with('…'));
    }

    #[test]
    fn fewer_than_five_rounds_need_no_collapsing() {
        let mut log = ObservationLog::new();
        log.push(1, "a");
        log.push(2, "b");
        let view = log.view();
        assert_eq!(view.collapsed, 0);
        assert!(view.summary.is_empty());
        assert_eq!(view.recent.len(), 2);
    }
}
