//! 源码窗口阅读工具(ai-native §2.3 族 3 `forma/code_view`,详设
//! `docs/design/PHASE-8-HARNESS-CODE-VIEW-M1.md`)。
//!
//! M1 语义:仓库根相对路径 + 1 基行号窗口(含端),输出逐行
//! `<line_no>: <content>` 带 `path @ L<start>-L<end>` 锚,字符硬顶截断;
//! 路径守卫拒绝 `..` 与绝对路径;越界给出总行数(零幻觉),
//! 为 M2 `code_edit_atomic` 提供补丁定位坐标。

use std::path::{Path, PathBuf};

use alloc::string::{String, ToString};
use alloc::vec;
use alloc::vec::Vec;
use forma_kernel::extension::{
    AgentToolCall, AgentToolProvider, AgentToolResult, AgentToolSpec, HitlApprovalProof, RiskTier,
    require_hitl_approval,
};
use forma_kernel::{FormaError, PayloadValue};

/// 工具名:按行号窗口读取源码。
pub const TOOL_CODE_VIEW: &str = "forma/code_view";

/// 输出字符硬顶(§2.3 ≤ 2,000 tok ≈ 8,000 字符)。
pub const MAX_OUTPUT_CHARS: usize = 8_000;
/// 输出缺省预算。
const DEFAULT_OUTPUT_CHARS: usize = 8_000;
/// 缺省窗口行数(end_line 缺省时 start_line + WINDOW_LINES - 1)。
const WINDOW_LINES: usize = 100;

/// 源码窗口阅读命令(与 CLI 共享的唯一执行体)。
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ReadCodeCommand {
    /// 仓库根。
    pub repo: PathBuf,
    /// 仓库根相对源码路径。
    pub path: String,
    /// 1 基起始行(缺省 1)。
    pub start_line: usize,
    /// 1 基结束行,含端(缺省 start_line + 99,超文件尾自动夹紧)。
    pub end_line: Option<usize>,
    /// 输出预算(字符;≤ [`MAX_OUTPUT_CHARS`])。
    pub max_chars: usize,
}

/// 执行窗口阅读,返回带行号与锚的文本。
pub fn execute(command: &ReadCodeCommand) -> Result<String, FormaError> {
    validate_path(&command.path)?;
    if command.start_line == 0 {
        return Err(invalid("start_line is 1-based (>= 1)"));
    }
    if let Some(end) = command.end_line
        && end < command.start_line
    {
        return Err(invalid(&format!(
            "end_line {end} < start_line {}",
            command.start_line
        )));
    }
    let file = command.repo.join(&command.path);
    let text = std::fs::read_to_string(&file).map_err(|error| FormaError::InvalidOperation {
        reason: format!("cannot read {}: {error}", command.path),
    })?;
    let total = text.lines().count();
    if command.start_line > total {
        return Err(invalid(&format!(
            "start_line {} beyond end of file; total lines: {total}",
            command.start_line
        )));
    }
    let end = command
        .end_line
        .unwrap_or(command.start_line + WINDOW_LINES - 1)
        .min(total);
    let mut out = String::new();
    for (index, line) in text.lines().enumerate() {
        let line_no = index + 1;
        if line_no < command.start_line || line_no > end {
            continue;
        }
        out.push_str(&line_no.to_string());
        out.push_str(": ");
        out.push_str(line);
        out.push('\n');
    }
    Ok(format!(
        "{} @ L{}-L{}\n{trunc}",
        command.path,
        command.start_line,
        end,
        trunc = truncate(&out, command.max_chars)?
    ))
}

/// 仓库相对路径守卫(与 read_docs_local 行为一致)。
fn validate_path(raw: &str) -> Result<(), FormaError> {
    let full = Path::new(raw);
    if full.is_absolute() {
        return Err(invalid("path must be repo-relative"));
    }
    if full
        .components()
        .any(|component| matches!(component, std::path::Component::ParentDir))
    {
        return Err(invalid("path must not contain `..`"));
    }
    Ok(())
}

/// 按预算整行截断;超限追加截断标记。
fn truncate(text: &str, max_chars: usize) -> Result<String, FormaError> {
    let budget = max_chars.min(MAX_OUTPUT_CHARS);
    if text.chars().count() <= budget {
        return Ok(text.to_string());
    }
    let cut: String = text.chars().take(budget).collect();
    Ok(format!("{cut}\n…(truncated at {budget} chars)"))
}

fn invalid(reason: &str) -> FormaError {
    FormaError::InvalidOperation {
        reason: reason.to_string(),
    }
}

/// MCP 工具 provider(ReadOnly,§2.3)。
#[derive(Clone, Copy, Debug, Default)]
pub struct CodeViewProvider;

impl CodeViewProvider {
    /// 全部工具名(便于宿主目录校验)。
    #[must_use]
    pub const fn tool_names() -> [&'static str; 1] {
        [TOOL_CODE_VIEW]
    }
}

impl AgentToolProvider for CodeViewProvider {
    fn list_tools(&self) -> Vec<AgentToolSpec> {
        vec![AgentToolSpec {
            name: TOOL_CODE_VIEW.to_string(),
            description: String::from(
                "按 1 基行号窗口读取仓库本地源码(逐行 <line_no>: 前缀,输出硬顶 8000 字符)",
            ),
            input_schema: String::from(
                "{\"type\":\"object\",\"properties\":{\
                 \"path\":{\"type\":\"string\",\"description\":\"仓库根相对路径\"},\
                 \"start_line\":{\"type\":\"integer\",\"minimum\":1,\"description\":\"1 基起始行,缺省 1\"},\
                 \"end_line\":{\"type\":\"integer\",\"minimum\":1,\"description\":\"1 基结束行(含端),缺省 start_line+99\"},\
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
        require_hitl_approval(RiskTier::ReadOnly, &call.tool, approval.as_ref())?;
        let text = execute(&command)?;
        Ok(AgentToolResult {
            output: PayloadValue::Str(text),
        })
    }
}

fn command_from_call(call: &AgentToolCall) -> Result<ReadCodeCommand, FormaError> {
    let PayloadValue::Map(map) = &call.payload else {
        return Err(invalid("code_view expects an object payload"));
    };
    let path = match map.get("path") {
        Some(PayloadValue::Str(value)) if !value.is_empty() => value.clone(),
        _ => return Err(invalid("path must be a non-empty string")),
    };
    let start_line = match map.get("start_line") {
        Some(PayloadValue::Num(value)) if *value >= 1.0 && value.fract() == 0.0 => *value as usize,
        Some(_) => return Err(invalid("start_line must be a positive integer")),
        None => 1,
    };
    let end_line = match map.get("end_line") {
        Some(PayloadValue::Num(value)) if *value >= 1.0 && value.fract() == 0.0 => {
            Some(*value as usize)
        }
        Some(_) => return Err(invalid("end_line must be a positive integer")),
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
    Ok(ReadCodeCommand {
        repo,
        path,
        start_line,
        end_line,
        max_chars,
    })
}

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used, clippy::expect_used)]
    use super::*;

    // 不引 tempfile 依赖:std temp_dir + 唯一子目录,测试尾随删除。
    fn write_repo() -> (PathBuf, PathBuf) {
        let unique = format!(
            "forma-code-view-{}-{}",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .expect("clock")
                .as_nanos()
        );
        let repo = std::env::temp_dir().join(unique);
        std::fs::create_dir_all(&repo).expect("mkdir");
        let mut body = String::new();
        for index in 1..=5 {
            body.push_str(&format!("line {index}\n"));
        }
        std::fs::write(repo.join("SRC.rs"), body).expect("write");
        (repo.clone(), repo)
    }

    fn command(
        repo: &Path,
        path: &str,
        start_line: usize,
        end_line: Option<usize>,
        max_chars: usize,
    ) -> ReadCodeCommand {
        ReadCodeCommand {
            repo: repo.to_path_buf(),
            path: path.to_string(),
            start_line,
            end_line,
            max_chars,
        }
    }

    #[test]
    fn read_window_with_line_numbers() {
        let (dir, repo) = write_repo();
        let out = execute(&command(&repo, "SRC.rs", 2, Some(4), 8_000)).unwrap();
        assert!(out.contains("SRC.rs @ L2-L4"));
        assert!(out.contains("2: line 2"));
        assert!(out.contains("4: line 4"));
        assert!(!out.contains("line 1"));
        assert!(!out.contains("line 5"));
        std::fs::remove_dir_all(dir).ok();
    }

    #[test]
    fn default_window_is_100_lines_and_clamped() {
        let (dir, repo) = write_repo();
        let out = execute(&command(&repo, "SRC.rs", 1, None, 8_000)).unwrap();
        assert!(out.contains("SRC.rs @ L1-L5"));
        assert!(out.contains("5: line 5"));
        std::fs::remove_dir_all(dir).ok();
    }

    #[test]
    fn out_of_range_start_lists_total_lines() {
        let (dir, repo) = write_repo();
        let error = execute(&command(&repo, "SRC.rs", 99, None, 8_000)).unwrap_err();
        let FormaError::InvalidOperation { reason } = error else {
            panic!("expected InvalidOperation");
        };
        assert!(reason.contains("total lines: 5"));
        std::fs::remove_dir_all(dir).ok();
    }

    #[test]
    fn end_before_start_rejected() {
        let (dir, repo) = write_repo();
        assert!(execute(&command(&repo, "SRC.rs", 4, Some(2), 8_000)).is_err());
        assert!(execute(&command(&repo, "SRC.rs", 0, None, 8_000)).is_err());
        std::fs::remove_dir_all(dir).ok();
    }

    #[test]
    fn path_escape_and_absolute_are_rejected() {
        let (dir, repo) = write_repo();
        for bad in ["../SRC.rs", "a/../../b.rs", "/etc/passwd"] {
            assert!(
                execute(&command(&repo, bad, 1, None, 8_000)).is_err(),
                "{bad}"
            );
        }
        std::fs::remove_dir_all(dir).ok();
    }

    #[test]
    fn truncation_marks_budget() {
        let (dir, repo) = write_repo();
        let out = execute(&command(&repo, "SRC.rs", 1, None, 10)).unwrap();
        assert!(out.contains("truncated at 10 chars"));
        std::fs::remove_dir_all(dir).ok();
    }

    #[test]
    fn provider_lists_code_view_read_only() {
        let dir = write_repo().0;
        let specs = CodeViewProvider.list_tools();
        assert_eq!(specs.len(), 1);
        assert_eq!(specs[0].name, TOOL_CODE_VIEW);
        assert_eq!(specs[0].risk_tier, RiskTier::ReadOnly);
        std::fs::remove_dir_all(dir).ok();
    }
}
