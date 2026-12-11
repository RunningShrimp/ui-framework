//! `forma agents --check`:ai-native §7.2 `AGENTS.md` 字符预算告警门
//! (详设 `docs/design/PHASE-8-AGENTS-CONTRACT-M1.md`)。
//!
//! §7.2 语义是**告警**而非红线阻断:超预算默认 exit 0(逐项列出超出量),
//! `--strict` 才升级为 `EXIT_ERGONOMIC`(3)供 CI 选择性接入。

use std::path::Path;

use forma_kernel::FormaError;

use crate::CliError;

/// §7.2 标准仓库 `AGENTS.md` 字符预算(规范常量,~750 Tokens)。
pub const AGENTS_BUDGET_CHARS: usize = 3000;

/// `forma agents` 配置。
#[derive(Debug, Clone, Default, PartialEq)]
pub struct AgentsConfig {
    /// 超预算时从告警(exit 0)升级为违例(exit [`EXIT_ERGONOMIC`])。
    pub strict: bool,
}

/// (chars, bytes, lines) 三档计量;chars 是 §7.2 判级口径。
#[must_use]
pub fn measure(text: &str) -> (usize, usize, usize) {
    (
        text.chars().count(),
        text.len(),
        text.lines().count().max(1),
    )
}

/// §7.2 四段高杠杆模板段落名;超预算报告里提示对齐面。
const TEMPLATE_SECTIONS: [&str; 4] = [
    "Mandatory 4-Step Workflow",
    "Hard Architecture & Ergonomic Boundaries",
    "Inner & Outer Loop Commands (Headless JSON)",
    "Zero-Hallucination Local Docs (Version-Pinned)",
];

/// 执行预算检查,产出 (报告文本, 退出码)。
///
/// # Errors
/// `AGENTS.md` 不存在或不可读时返回 `FormaError::InvalidOperation`
/// 包装的 [`CliError`](exit 1)。
pub fn run_agents(config: &AgentsConfig) -> Result<(String, i32), CliError> {
    run_agents_in(Path::new("AGENTS.md"), config)
}

/// 显式路径变体(测试与 M2 扫描器复用;避免测试期 `set_current_dir` 竞态)。
///
/// # Errors
/// 同 [`run_agents`]。
pub fn run_agents_in(path: &Path, config: &AgentsConfig) -> Result<(String, i32), CliError> {
    let text = std::fs::read_to_string(path).map_err(|source| {
        CliError::from(FormaError::InvalidOperation {
            reason: format!("AGENTS.md unreadable at {}: {source}", path.display()),
        })
    })?;
    let (chars, bytes, lines) = measure(&text);
    if chars <= AGENTS_BUDGET_CHARS {
        return Ok((
            format!(
                "agents: ok ({chars} chars, budget {AGENTS_BUDGET_CHARS}; {bytes} bytes, {lines} lines)"
            ),
            crate::EXIT_OK,
        ));
    }
    let over = chars - AGENTS_BUDGET_CHARS;
    let mut report = format!(
        "agents: WARN {chars} chars exceeds budget {AGENTS_BUDGET_CHARS} by {over} ({bytes} bytes, {lines} lines)"
    );
    for section in TEMPLATE_SECTIONS {
        let present = text.contains(section);
        report.push_str(&format!(
            "\n  section {}{}",
            if present { "ok  " } else { "MISS" },
            section
        ));
    }
    report.push_str("\n  trim to the four high-leverage sections per ai-native §7.2");
    let code = if config.strict {
        crate::EXIT_ERGONOMIC
    } else {
        crate::EXIT_OK
    };
    Ok((report, code))
}

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used, clippy::expect_used)]

    use super::*;
    use std::path::PathBuf;

    fn unique_temp_dir(prefix: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!(
            "{prefix}-{}-{}",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .expect("clock before epoch")
                .as_nanos()
        ));
        std::fs::create_dir_all(&dir).expect("mkdir");
        dir
    }

    #[test]
    fn measure_reports_chars_bytes_lines() {
        let (chars, bytes, lines) = measure("ab\n中\n");
        assert_eq!(chars, 5); // a b \n 中 \n
        assert_eq!(bytes, 7); // 2 ASCII + 2 \n + 3-byte 中
        assert_eq!(lines, 2);
    }

    #[test]
    fn run_agents_passes_under_budget() {
        let dir = unique_temp_dir("forma-agents-ok");
        std::fs::write(dir.join("AGENTS.md"), "# small\nok\n").unwrap();
        let (text, code) = run_agents_in(&dir.join("AGENTS.md"), &AgentsConfig::default()).unwrap();
        assert_eq!(code, crate::EXIT_OK);
        assert!(text.starts_with("agents: ok"), "text={text}");
    }

    #[test]
    fn run_agents_warns_but_exits_zero_over_budget() {
        let dir = unique_temp_dir("forma-agents-warn");
        let big = format!("# big\n{}\n", "x".repeat(AGENTS_BUDGET_CHARS + 10));
        std::fs::write(dir.join("AGENTS.md"), big).unwrap();
        let (text, code) = run_agents_in(&dir.join("AGENTS.md"), &AgentsConfig::default()).unwrap();
        assert_eq!(code, crate::EXIT_OK);
        assert!(text.starts_with("agents: WARN"), "text={text}");
        assert!(text.contains("section MISS"));
    }

    #[test]
    fn strict_mode_exits_ergonomic_over_budget() {
        let dir = unique_temp_dir("forma-agents-strict");
        let big = format!("# big\n{}\n", "x".repeat(AGENTS_BUDGET_CHARS + 10));
        std::fs::write(dir.join("AGENTS.md"), big).unwrap();
        let (_, code) =
            run_agents_in(&dir.join("AGENTS.md"), &AgentsConfig { strict: true }).unwrap();
        assert_eq!(code, crate::EXIT_ERGONOMIC);
    }
}
