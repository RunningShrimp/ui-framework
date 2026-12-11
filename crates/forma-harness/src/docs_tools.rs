//! 本地文档阅读工具(ai-native §2.3 族 3 `forma/read_docs_local`,详设
//! `docs/design/PHASE-8-HARNESS-DOCS-TOOL-M1.md`)。
//!
//! M1 语义:仓库根相对路径 + 可选 `##` 章节滑窗,输出硬顶截断;
//! 路径守卫拒绝 `..` 与绝对路径;章节未命中列出可用标题(零幻觉)。

use std::path::{Path, PathBuf};

use alloc::string::{String, ToString};
use alloc::vec;
use alloc::vec::Vec;
use forma_kernel::extension::{
    AgentToolCall, AgentToolProvider, AgentToolResult, AgentToolSpec, HitlApprovalProof, RiskTier,
    require_hitl_approval,
};
use forma_kernel::{FormaError, PayloadValue};

/// 工具名:按章节读取本地文档。
pub const TOOL_READ_DOCS_LOCAL: &str = "forma/read_docs_local";

/// 输出字符硬顶(§2.3 ≤ 2,000 tok ≈ 8,000 字符)。
pub const MAX_OUTPUT_CHARS: usize = 8_000;
/// 输出缺省预算。
const DEFAULT_OUTPUT_CHARS: usize = 8_000;

/// 文档阅读命令(与 CLI 共享的唯一执行体)。
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ReadDocsCommand {
    /// 仓库根。
    pub repo: PathBuf,
    /// 仓库根相对文档路径。
    pub path: String,
    /// 可选 `##` 章节标题(精确匹配)。
    pub section: Option<String>,
    /// 输出预算(字符;≤ [`MAX_OUTPUT_CHARS`])。
    pub max_chars: usize,
}

/// 执行阅读,返回带行锚的文本。
pub fn execute(command: &ReadDocsCommand) -> Result<String, FormaError> {
    let full = Path::new(&command.path);
    if full.is_absolute() {
        return Err(invalid("path must be repo-relative"));
    }
    if full
        .components()
        .any(|component| matches!(component, std::path::Component::ParentDir))
    {
        return Err(invalid("path must not contain `..`"));
    }
    let file = command.repo.join(&command.path);
    let text = std::fs::read_to_string(&file).map_err(|error| FormaError::InvalidOperation {
        reason: format!("cannot read {}: {error}", command.path),
    })?;

    let Some(section) = command.section.as_deref() else {
        return truncate(&text, command.max_chars, &command.path, 1);
    };
    let mut slice = String::new();
    let mut start_line = 0usize;
    let mut in_section = false;
    let mut titles: Vec<&str> = Vec::new();
    for (index, line) in text.lines().enumerate() {
        if let Some(title) = heading_title(line) {
            titles.push(title);
        }
        if !in_section {
            if is_section_start(line, section) {
                in_section = true;
                start_line = index + 1;
                slice.push_str(line);
                slice.push('\n');
            }
            continue;
        }
        // 章节体:遇到同级或更高级标题即止。
        if is_boundary(line) {
            return Ok(format!(
                "{} @ L{}\n{}",
                command.path,
                start_line,
                truncate(&slice, command.max_chars, &command.path, start_line)?
            ));
        }
        slice.push_str(line);
        slice.push('\n');
    }
    if !in_section {
        return Err(invalid(&format!(
            "section `## {section}` not found; available headings: {}",
            titles
                .iter()
                .take(5)
                .map(ToString::to_string)
                .collect::<Vec<_>>()
                .join(", ")
        )));
    }
    Ok(format!(
        "{} @ L{}\n{}",
        command.path,
        start_line,
        truncate(&slice, command.max_chars, &command.path, start_line)?
    ))
}

/// 提取 `#`/`##`/`###` 标题文本(去 `#` 与空白)。
fn heading_title(line: &str) -> Option<&str> {
    let trimmed = line.trim_start();
    let hashes = trimmed.chars().take_while(|c| *c == '#').count();
    if hashes == 0 || hashes > 3 {
        return None;
    }
    let rest = &trimmed[hashes..];
    let title = rest.trim_start();
    if title.is_empty() { None } else { Some(title) }
}

/// 是否目标章节起点(`## <section>` 精确匹配)。
fn is_section_start(line: &str, section: &str) -> bool {
    line.trim_end() == format!("## {section}")
}

/// 章节边界:下一个 `##`/`#`。
fn is_boundary(line: &str) -> bool {
    let trimmed = line.trim_start();
    trimmed.starts_with("## ") || trimmed == "#" || trimmed.starts_with("# ")
}

/// 按预算截断;超限追加截断标记。
fn truncate(
    text: &str,
    max_chars: usize,
    path: &str,
    start_line: usize,
) -> Result<String, FormaError> {
    let budget = max_chars.min(MAX_OUTPUT_CHARS);
    if text.chars().count() <= budget {
        return Ok(text.to_string());
    }
    let cut: String = text.chars().take(budget).collect();
    Ok(format!(
        "{cut}\n…(truncated at {budget} chars; {path} @ L{start_line})"
    ))
}

fn invalid(reason: &str) -> FormaError {
    FormaError::InvalidOperation {
        reason: reason.to_string(),
    }
}

/// MCP 工具 provider(ReadOnly,§2.3)。
#[derive(Clone, Copy, Debug, Default)]
pub struct DocsProvider;

impl DocsProvider {
    /// 全部工具名(便于宿主目录校验)。
    #[must_use]
    pub const fn tool_names() -> [&'static str; 1] {
        [TOOL_READ_DOCS_LOCAL]
    }
}

impl AgentToolProvider for DocsProvider {
    fn list_tools(&self) -> Vec<AgentToolSpec> {
        vec![AgentToolSpec {
            name: TOOL_READ_DOCS_LOCAL.to_string(),
            description: String::from(
                "按章节读取仓库本地文档/`SKILL.md`(带行锚,输出硬顶 8000 字符)",
            ),
            input_schema: String::from(
                "{\"type\":\"object\",\"properties\":{\
                 \"path\":{\"type\":\"string\",\"description\":\"仓库根相对路径\"},\
                 \"section\":{\"type\":\"string\",\"description\":\"可选 `##` 章节标题(精确匹配)\"},\
                 \"max_chars\":{\"type\":\"integer\",\"minimum\":1,\"maximum\":8000}},\
                 \"required\":[\"path\"]}",
            ),
            risk_tier: RiskTier::ReadOnly,
        }]
    }

    fn execute_tool(
        &self,
        call: &AgentToolCall,
        approval: Option<HitlApprovalProof>,
    ) -> Result<AgentToolResult, FormaError> {
        let command = command_from_call(call)?;
        require_hitl_approval(command_risk(), &call.tool, approval.as_ref())?;
        let text = execute(&command)?;
        Ok(AgentToolResult {
            output: PayloadValue::Str(text),
        })
    }
}

/// 本工具风险分级:纯读。
const fn command_risk() -> RiskTier {
    RiskTier::ReadOnly
}

fn command_from_call(call: &AgentToolCall) -> Result<ReadDocsCommand, FormaError> {
    let PayloadValue::Map(map) = &call.payload else {
        return Err(invalid("read_docs_local expects an object payload"));
    };
    let path = match map.get("path") {
        Some(PayloadValue::Str(value)) if !value.is_empty() => value.clone(),
        _ => return Err(invalid("path must be a non-empty string")),
    };
    let section = match map.get("section") {
        Some(PayloadValue::Str(value)) if !value.is_empty() => Some(value.clone()),
        Some(_) => return Err(invalid("section must be a non-empty string")),
        None => None,
    };
    let max_chars = match map.get("max_chars") {
        Some(PayloadValue::Num(value)) if *value >= 1.0 && value.fract() == 0.0 => *value as usize,
        Some(_) => return Err(invalid("max_chars must be a positive integer")),
        None => DEFAULT_OUTPUT_CHARS,
    };
    let repo = match map.get("repo") {
        Some(PayloadValue::Str(repo)) => PathBuf::from(repo),
        _ => PathBuf::from("."),
    };
    Ok(ReadDocsCommand {
        repo,
        path,
        section,
        max_chars,
    })
}

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used, clippy::expect_used)]
    use super::*;

    // 不引 tempfile 依赖:std temp_dir + 唯一子目录,测试尾随删除留重试容忍。
    fn write_repo() -> (PathBuf, PathBuf) {
        let unique = format!(
            "forma-docs-tool-{}-{}",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .expect("clock")
                .as_nanos()
        );
        let repo = std::env::temp_dir().join(unique);
        std::fs::create_dir_all(&repo).expect("mkdir");
        std::fs::write(
            repo.join("GUIDE.md"),
            "# Guide\nintro\n## Alpha\nalpha body L3\nalpha body L4\n## Beta\nbeta body\n",
        )
        .expect("write");
        (repo.clone(), repo)
    }

    fn command(
        repo: &Path,
        path: &str,
        section: Option<&str>,
        max_chars: usize,
    ) -> ReadDocsCommand {
        ReadDocsCommand {
            repo: repo.to_path_buf(),
            path: path.to_string(),
            section: section.map(ToString::to_string),
            max_chars,
        }
    }

    #[test]
    fn read_whole_file_without_section() {
        let (dir, repo) = write_repo();
        let out = execute(&command(&repo, "GUIDE.md", None, 8_000)).unwrap();
        assert!(out.contains("# Guide") && out.contains("beta body"));
        std::fs::remove_dir_all(dir).ok();
    }

    #[test]
    fn read_section_slice_between_headings() {
        let (dir, repo) = write_repo();
        let out = execute(&command(&repo, "GUIDE.md", Some("Alpha"), 8_000)).unwrap();
        assert!(out.contains("GUIDE.md @ L3"));
        assert!(out.contains("alpha body L4"));
        assert!(!out.contains("beta body"));
        assert!(!out.contains("# Guide"));
        std::fs::remove_dir_all(dir).ok();
    }

    #[test]
    fn section_not_found_lists_titles() {
        let (dir, repo) = write_repo();
        let error = execute(&command(&repo, "GUIDE.md", Some("Gamma"), 8_000)).unwrap_err();
        let FormaError::InvalidOperation { reason } = error else {
            panic!("expected InvalidOperation");
        };
        assert!(reason.contains("## Gamma"));
        assert!(reason.contains("Guide, Alpha, Beta"));
        std::fs::remove_dir_all(dir).ok();
    }

    #[test]
    fn path_escape_and_absolute_are_rejected() {
        let (dir, repo) = write_repo();
        for bad in ["../GUIDE.md", "a/../../b.md", "/etc/passwd"] {
            assert!(execute(&command(&repo, bad, None, 8_000)).is_err(), "{bad}");
        }
        std::fs::remove_dir_all(dir).ok();
    }

    #[test]
    fn truncation_marks_budget() {
        let (dir, repo) = write_repo();
        let out = execute(&command(&repo, "GUIDE.md", None, 10)).unwrap();
        assert!(out.contains("truncated at 10 chars"));
        std::fs::remove_dir_all(dir).ok();
    }

    #[test]
    fn provider_lists_read_docs_local_read_only() {
        let specs = DocsProvider.list_tools();
        assert_eq!(specs.len(), 1);
        assert_eq!(specs[0].name, TOOL_READ_DOCS_LOCAL);
        assert_eq!(specs[0].risk_tier, RiskTier::ReadOnly);
    }
}
