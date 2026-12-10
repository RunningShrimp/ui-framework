//! `forma docs` 子命令:CLI 侧规范速查打印(H-M5 M1)。
//!
//! 规范锚点:core-engine L146 命令族(dev/inspect/audit/bench/fix/docs)。
//! M1 口径:内置静态速查文本,规范为真相源;不从 `docs/` 动态解析。

use forma_kernel::FormaError;

/// 文档主题:缺省 [`DocTopic::All`] 打印全部三节。
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum DocTopic {
    /// 命令族速查。
    Commands,
    /// 退出码语义。
    ErrorCodes,
    /// 护栏常量。
    Constants,
    /// 全部三节(缺省)。
    All,
}

/// `forma docs` 配置。
#[derive(Clone, Debug, PartialEq)]
pub struct DocsConfig {
    /// 打印的主题;`None` 等价 [`DocTopic::All`]。
    pub topic: Option<DocTopic>,
}

impl DocsConfig {
    /// 按主题渲染速查文本。
    pub fn run(&self) -> Result<String, FormaError> {
        run_docs(self)
    }
}

/// 主题渲染入口(供集成测试复用)。
pub fn run_docs(config: &DocsConfig) -> Result<String, FormaError> {
    let topic = config.topic.unwrap_or(DocTopic::All);
    let mut out = String::new();
    let print_commands = matches!(topic, DocTopic::Commands | DocTopic::All);
    let print_errors = matches!(topic, DocTopic::ErrorCodes | DocTopic::All);
    let print_constants = matches!(topic, DocTopic::Constants | DocTopic::All);
    if print_commands {
        out.push_str("forma commands\n");
        out.push_str("  checkpoint   状态保存/恢复;退出码 0/2\n");
        out.push_str("  bench        基线棘轮;--gate 超线退出 4\n");
        out.push_str("  inspect      紧凑语义快照;--diff 增量,--max-nodes 1..=150\n");
        out.push_str("  dev          --headless --mcp-stdio 无头 MCP 会话\n");
        out.push_str("  audit        EI 静态审计;违例退出 1,--min-target-px 下限\n");
        out.push_str("  docs         本速查;docs [topic]\n");
    }
    if print_errors {
        out.push_str("exit codes (ai-native §2.4)\n");
        out.push_str("  0  OK\n  1  RUNTIME_OR_ENV_ERROR\n  2  ARCH_OR_LINT_VIOLATION\n");
        out.push_str("  3  ERGONOMIC_INVARIANT_FAIL\n  4  PERF_OR_BUDGET_REGRESSION\n");
        out.push_str("  5  SECURITY_OR_HITL_BLOCKED\n  6  ESCALATION_REQUIRED\n");
    }
    if print_constants {
        out.push_str("guardrail constants\n");
        out.push_str("  MAX_REACTIVE_DEPTH=64\n  MAX_LAYOUT_PASSES=4\n");
        out.push_str("  LAYOUT_HYSTERESIS_DP=4.0\n  MAX_PENDING_APPROVALS=64\n");
        out.push_str("  MAX_COMPACT_NODES=150\n  MAX_COMPACT_TOKENS=2500\n");
    }
    Ok(out)
}

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used, clippy::expect_used)]
    use super::*;

    #[test]
    fn all_topic_prints_three_sections() {
        let out = run_docs(&DocsConfig { topic: None }).unwrap();
        assert!(out.contains("forma commands"));
        assert!(out.contains("exit codes"));
        assert!(out.contains("guardrail constants"));
    }

    #[test]
    fn single_topic_prints_only_its_section() {
        let out = run_docs(&DocsConfig {
            topic: Some(DocTopic::Constants),
        })
        .unwrap();
        assert!(out.contains("guardrail constants"));
        assert!(!out.contains("forma commands"));
        assert!(!out.contains("exit codes"));
    }

    #[test]
    fn constants_section_carries_spec_values() {
        let out = run_docs(&DocsConfig {
            topic: Some(DocTopic::Constants),
        })
        .unwrap();
        for line in [
            "MAX_REACTIVE_DEPTH=64",
            "MAX_LAYOUT_PASSES=4",
            "LAYOUT_HYSTERESIS_DP=4.0",
            "MAX_PENDING_APPROVALS=64",
            "MAX_COMPACT_NODES=150",
            "MAX_COMPACT_TOKENS=2500",
        ] {
            assert!(out.contains(line), "missing {line}");
        }
    }
}
