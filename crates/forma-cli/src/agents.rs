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
    /// §2.4 `--json`:改输出单行 JSON 信封(判定口径与文本一致)。
    pub json: bool,
}

/// 结构化判定结果(文本与 JSON 两种渲染同源消费)。
#[derive(Debug, Clone, PartialEq)]
pub struct AgentReport {
    /// 字符数(§7.2 判级口径)。
    pub chars: usize,
    /// UTF-8 字节数。
    pub bytes: usize,
    /// 行数。
    pub lines: usize,
    /// 预算常量(= [`AGENTS_BUDGET_CHARS`])。
    pub budget_chars: usize,
    /// 超出量;达标为 `None`。
    pub over: Option<usize>,
    /// 仅超预算时报告的模板缺失段。
    pub missing_sections: Vec<&'static str>,
}

impl AgentReport {
    /// 判级退出码:达标 0;超预算 strict→3 否则 0(§7.2 告警语义)。
    #[must_use]
    pub fn exit_code(&self, strict: bool) -> i32 {
        if self.over.is_some() && strict {
            crate::EXIT_ERGONOMIC
        } else {
            crate::EXIT_OK
        }
    }

    /// 人类可读报告(与 M1 文本口径逐字一致)。
    #[must_use]
    pub fn render_text(&self) -> String {
        let (chars, bytes, lines) = (self.chars, self.bytes, self.lines);
        match self.over {
            None => format!(
                "agents: ok ({chars} chars, budget {budget}; {bytes} bytes, {lines} lines)",
                budget = self.budget_chars
            ),
            Some(over) => {
                let mut report = format!(
                    "agents: WARN {chars} chars exceeds budget {budget} by {over} ({bytes} bytes, {lines} lines)",
                    budget = self.budget_chars
                );
                for section in TEMPLATE_SECTIONS {
                    let missing = self.missing_sections.contains(&section);
                    report.push_str(&format!(
                        "\n  section {}{}",
                        if missing { "MISS" } else { "ok  " },
                        section
                    ));
                }
                report.push_str("\n  trim to the four high-leverage sections per ai-native §7.2");
                report
            }
        }
    }

    /// 单行 JSON 信封(§2.4)。
    #[must_use]
    pub fn render_json(&self, exit_code: i32) -> String {
        let envelope = serde_json::json!({
            "exit_code": exit_code,
            "chars": self.chars,
            "bytes": self.bytes,
            "lines": self.lines,
            "budget_chars": self.budget_chars,
            "over": self.over,
            "missing_sections": self.missing_sections,
        });
        format!("{envelope}\n")
    }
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

/// 结构化判定(渲染与测试共用;§7.2 告警语义)。
///
/// # Errors
/// 同 [`run_agents`]。
pub fn agent_report_in(path: &Path) -> Result<AgentReport, CliError> {
    let text = std::fs::read_to_string(path).map_err(|source| {
        CliError::from(FormaError::InvalidOperation {
            reason: format!("AGENTS.md unreadable at {}: {source}", path.display()),
        })
    })?;
    let (chars, bytes, lines) = measure(&text);
    let over = (chars > AGENTS_BUDGET_CHARS).then(|| chars - AGENTS_BUDGET_CHARS);
    let missing_sections = if over.is_some() {
        TEMPLATE_SECTIONS
            .iter()
            .copied()
            .filter(|section| !text.contains(section))
            .collect()
    } else {
        Vec::new()
    };
    Ok(AgentReport {
        chars,
        bytes,
        lines,
        budget_chars: AGENTS_BUDGET_CHARS,
        over,
        missing_sections,
    })
}

/// 执行预算检查,产出 (报告文本或 JSON 信封, 退出码)。
///
/// # Errors
/// 同 [`agent_report_in`]。
pub fn run_agents(config: &AgentsConfig) -> Result<(String, i32), CliError> {
    run_agents_in(Path::new("AGENTS.md"), config)
}

/// 显式路径变体(测试与 M2 扫描器复用;避免测试期 `set_current_dir` 竞态)。
///
/// # Errors
/// 同 [`agent_report_in`]。
pub fn run_agents_in(path: &Path, config: &AgentsConfig) -> Result<(String, i32), CliError> {
    let report = agent_report_in(path)?;
    let code = report.exit_code(config.strict);
    let output = if config.json {
        report.render_json(code)
    } else {
        report.render_text()
    };
    Ok((output, code))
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
        let (_, code) = run_agents_in(
            &dir.join("AGENTS.md"),
            &AgentsConfig {
                strict: true,
                json: false,
            },
        )
        .unwrap();
        assert_eq!(code, crate::EXIT_ERGONOMIC);
    }

    #[test]
    fn json_envelope_reports_ok_under_budget() {
        let dir = unique_temp_dir("forma-agents-json-ok");
        std::fs::write(dir.join("AGENTS.md"), "# small\n").unwrap();
        let (text, code) = run_agents_in(
            &dir.join("AGENTS.md"),
            &AgentsConfig {
                strict: false,
                json: true,
            },
        )
        .unwrap();
        let value: serde_json::Value = serde_json::from_str(text.trim()).unwrap();
        assert_eq!(value["exit_code"], 0);
        assert_eq!(value["budget_chars"], AGENTS_BUDGET_CHARS);
        assert_eq!(value["over"], serde_json::Value::Null);
        assert_eq!(value["missing_sections"], serde_json::json!([]));
        assert_eq!(code, crate::EXIT_OK);
    }

    #[test]
    fn json_envelope_over_budget_warns_exit_zero_with_missing_sections() {
        let dir = unique_temp_dir("forma-agents-json-warn");
        let big = format!("# big\n{}\n", "x".repeat(AGENTS_BUDGET_CHARS + 10));
        std::fs::write(dir.join("AGENTS.md"), big).unwrap();
        let (text, code) = run_agents_in(
            &dir.join("AGENTS.md"),
            &AgentsConfig {
                strict: false,
                json: true,
            },
        )
        .unwrap();
        let value: serde_json::Value = serde_json::from_str(text.trim()).unwrap();
        assert_eq!(value["exit_code"], 0);
        assert_eq!(value["over"], 17); // 6 头 + 3010 x + 1 尾 - 3000 预算
        let missing = value["missing_sections"].as_array().unwrap();
        assert_eq!(missing.len(), 4); // 占位大文件不含任一模板段名
        assert_eq!(code, crate::EXIT_OK);
    }

    #[test]
    fn json_envelope_strict_over_budget_exits_ergonomic() {
        let dir = unique_temp_dir("forma-agents-json-strict");
        let big = format!("# big\n{}\n", "x".repeat(AGENTS_BUDGET_CHARS + 10));
        std::fs::write(dir.join("AGENTS.md"), big).unwrap();
        let (text, code) = run_agents_in(
            &dir.join("AGENTS.md"),
            &AgentsConfig {
                strict: true,
                json: true,
            },
        )
        .unwrap();
        let value: serde_json::Value = serde_json::from_str(text.trim()).unwrap();
        assert_eq!(value["exit_code"], crate::EXIT_ERGONOMIC);
        assert_eq!(code, crate::EXIT_ERGONOMIC);
    }
}
