//! 源码原子补丁写工具(ai-native §2.3 族 3 `forma/code_edit_atomic`,详设
//! `docs/design/PHASE-8-HARNESS-CODE-EDIT-M2.md`)。
//!
//! M2 语义:一次调用携带多条 1 基含端行段替换,全部基于**原始文件行坐标**
//! 先验全量(越界/重叠/陈旧行数),任一失败整条拒绝、文件零改动;通过后按
//! `start_line` 降序拼接、一次覆盖写。回滚走 checkpoint Shadow Ref,故风险
//! 分级为 [`RiskTier::ReversibleMutation`](与 checkpoint_restore 同判)。

use std::path::{Path, PathBuf};

use alloc::string::{String, ToString};
use alloc::vec;
use alloc::vec::Vec;
use forma_kernel::extension::{
    AgentToolCall, AgentToolProvider, AgentToolResult, AgentToolSpec, HitlApprovalProof, RiskTier,
    require_hitl_approval,
};
use forma_kernel::{FormaError, PayloadValue};

/// 工具名:行号锚原子补丁写。
pub const TOOL_CODE_EDIT_ATOMIC: &str = "forma/code_edit_atomic";

/// 单次调用最大编辑条数(§2.3 族 3 预算护栏)。
pub const MAX_EDITS: usize = 64;

/// 一条行段替换(1 基含端;`new_text` 原样写入,空串即删除该段)。
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct LineEdit {
    /// 1 基起始行。
    pub start_line: usize,
    /// 1 基结束行,含端。
    pub end_line: usize,
    /// 替换文本(可为多行;空串删除)。
    pub new_text: String,
}

/// 原子补丁写命令(与 CLI/MCP 共享的唯一执行体)。
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct EditCodeCommand {
    /// 仓库根。
    pub repo: PathBuf,
    /// 仓库根相对源码路径。
    pub path: String,
    /// 行段替换列表(原始文件坐标,不得重叠)。
    pub edits: Vec<LineEdit>,
    /// 可选防陈旧读守卫:必须等于磁盘实际总行数才落盘。
    pub expected_total_lines: Option<usize>,
}

/// 执行原子补丁写,返回统计摘要。
pub fn execute(command: &EditCodeCommand) -> Result<String, FormaError> {
    validate_path(&command.path)?;
    if command.edits.is_empty() {
        return Err(invalid("edits must not be empty"));
    }
    if command.edits.len() > MAX_EDITS {
        return Err(invalid(&format!("edits exceed MAX_EDITS ({MAX_EDITS})")));
    }
    let file = command.repo.join(&command.path);
    let text = std::fs::read_to_string(&file).map_err(|error| FormaError::InvalidOperation {
        reason: format!("cannot read {}: {error}", command.path),
    })?;
    let total = text.lines().count();
    if let Some(expected) = command.expected_total_lines
        && expected != total
    {
        return Err(invalid(&format!(
            "stale read: expected_total_lines {expected} != actual {total}; re-read via forma/code_view"
        )));
    }
    for edit in &command.edits {
        if edit.start_line == 0 || edit.start_line > edit.end_line {
            return Err(invalid(&format!(
                "invalid range {}-{} (1-based, start <= end)",
                edit.start_line, edit.end_line
            )));
        }
        if edit.end_line > total {
            return Err(invalid(&format!(
                "end_line {} beyond end of file; total lines: {total}",
                edit.end_line
            )));
        }
    }
    // 排序后相邻比较:重叠或重复段整条拒绝。
    let mut sorted: Vec<&LineEdit> = command.edits.iter().collect();
    sorted.sort_by_key(|edit| edit.start_line);
    for pair in sorted.windows(2) {
        if pair[1].start_line <= pair[0].end_line {
            return Err(invalid(&format!(
                "overlapping edits: {}-{} and {}-{}",
                pair[0].start_line, pair[0].end_line, pair[1].start_line, pair[1].end_line
            )));
        }
    }
    // 降序拼接:高位先行,低位锚不受影响。
    let mut lines: Vec<&str> = text.lines().collect();
    let mut added = 0usize;
    let mut removed = 0usize;
    for edit in sorted.iter().rev() {
        let new_lines: Vec<&str> = if edit.new_text.is_empty() {
            Vec::new()
        } else {
            edit.new_text.split('\n').collect()
        };
        added += new_lines.len();
        removed += edit.end_line - edit.start_line + 1;
        let start = edit.start_line - 1;
        let end = edit.end_line;
        let mut replacement: Vec<&str> = new_lines;
        // split('\n') 把尾换行变成空尾段:与 `lines()` 语义对齐,去尾空段。
        if replacement.last().is_some_and(|last| last.is_empty()) && edit.new_text.ends_with('\n') {
            replacement.pop();
            added -= 1;
        }
        let tail = lines.split_off(end);
        lines.truncate(start);
        lines.extend(replacement);
        lines.extend(tail);
    }
    let mut out = String::new();
    for line in &lines {
        out.push_str(line);
        out.push('\n');
    }
    std::fs::write(&file, &out).map_err(|error| FormaError::InvalidOperation {
        reason: format!("cannot write {}: {error}", command.path),
    })?;
    Ok(format!(
        "{}: +{added} -{removed} lines ({} edits applied)",
        command.path,
        command.edits.len()
    ))
}

/// 仓库相对路径守卫(与 code_view 行为一致)。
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

fn invalid(reason: &str) -> FormaError {
    FormaError::InvalidOperation {
        reason: reason.to_string(),
    }
}

/// MCP 工具 provider(ReversibleMutation,回滚走 checkpoint)。
#[derive(Clone, Copy, Debug, Default)]
pub struct CodeEditProvider;

impl CodeEditProvider {
    /// 全部工具名(便于宿主目录校验)。
    #[must_use]
    pub const fn tool_names() -> [&'static str; 1] {
        [TOOL_CODE_EDIT_ATOMIC]
    }
}

impl AgentToolProvider for CodeEditProvider {
    fn list_tools(&self) -> Vec<AgentToolSpec> {
        vec![AgentToolSpec {
            name: TOOL_CODE_EDIT_ATOMIC.to_string(),
            description: String::from(
                "对仓库本地源码做原子补丁写:多条 1 基行段替换(原始坐标,不得重叠),全部校验通过才落盘;回滚用 forma/checkpoint_restore",
            ),
            input_schema: String::from(
                "{\"type\":\"object\",\"properties\":{\
                 \"path\":{\"type\":\"string\",\"description\":\"仓库根相对路径\"},\
                 \"edits\":{\"type\":\"array\",\"items\":{\"type\":\"object\",\"properties\":{\
                 \"start_line\":{\"type\":\"integer\",\"minimum\":1},\
                 \"end_line\":{\"type\":\"integer\",\"minimum\":1},\
                 \"new_text\":{\"type\":\"string\"}},\
                 \"required\":[\"start_line\",\"end_line\",\"new_text\"]}},\
                 \"expected_total_lines\":{\"type\":\"integer\",\"minimum\":1}},\
                 \"required\":[\"path\",\"edits\"]}",
            ),
            risk_tier: RiskTier::ReversibleMutation,
        }]
    }

    fn execute_tool(
        &self,
        call: &AgentToolCall,
        approval: Option<HitlApprovalProof>,
    ) -> Result<AgentToolResult, FormaError> {
        let command = command_from_call(call)?;
        require_hitl_approval(RiskTier::ReversibleMutation, &call.tool, approval.as_ref())?;
        let text = execute(&command)?;
        Ok(AgentToolResult {
            output: PayloadValue::Str(text),
        })
    }
}

fn command_from_call(call: &AgentToolCall) -> Result<EditCodeCommand, FormaError> {
    let PayloadValue::Map(map) = &call.payload else {
        return Err(invalid("code_edit_atomic expects an object payload"));
    };
    let path = match map.get("path") {
        Some(PayloadValue::Str(value)) if !value.is_empty() => value.clone(),
        _ => return Err(invalid("path must be a non-empty string")),
    };
    let Some(PayloadValue::List(raw_edits)) = map.get("edits") else {
        return Err(invalid("edits must be an array"));
    };
    let mut edits = Vec::new();
    for raw in raw_edits {
        let PayloadValue::Map(item) = raw else {
            return Err(invalid("each edit must be an object"));
        };
        let start_line = read_line_no(item, "start_line")?;
        let end_line = read_line_no(item, "end_line")?;
        let new_text = match item.get("new_text") {
            Some(PayloadValue::Str(value)) => value.clone(),
            _ => return Err(invalid("new_text must be a string")),
        };
        edits.push(LineEdit {
            start_line,
            end_line,
            new_text,
        });
    }
    let expected_total_lines = match map.get("expected_total_lines") {
        Some(PayloadValue::Num(value)) if *value >= 1.0 && value.fract() == 0.0 => {
            Some(*value as usize)
        }
        Some(_) => return Err(invalid("expected_total_lines must be a positive integer")),
        None => None,
    };
    let repo = match map.get("repo") {
        Some(PayloadValue::Str(repo)) => PathBuf::from(repo),
        _ => PathBuf::from("."),
    };
    Ok(EditCodeCommand {
        repo,
        path,
        edits,
        expected_total_lines,
    })
}

fn read_line_no(
    map: &alloc::collections::BTreeMap<String, PayloadValue>,
    key: &str,
) -> Result<usize, FormaError> {
    match map.get(key) {
        Some(PayloadValue::Num(value)) if *value >= 1.0 && value.fract() == 0.0 => {
            Ok(*value as usize)
        }
        _ => Err(invalid(&format!("{key} must be a positive integer"))),
    }
}

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used, clippy::expect_used)]
    use super::*;

    // 不引 tempfile 依赖:std temp_dir + 唯一子目录,测试尾随删除。
    fn write_repo(body: &str) -> (PathBuf, PathBuf) {
        let unique = format!(
            "forma-code-edit-{}-{}",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .expect("clock")
                .as_nanos()
        );
        let repo = std::env::temp_dir().join(unique);
        std::fs::create_dir_all(&repo).expect("mkdir");
        std::fs::write(repo.join("SRC.rs"), body).expect("write");
        (repo.clone(), repo)
    }

    fn edit(start_line: usize, end_line: usize, new_text: &str) -> LineEdit {
        LineEdit {
            start_line,
            end_line,
            new_text: new_text.to_string(),
        }
    }

    fn read(repo: &Path) -> String {
        std::fs::read_to_string(repo.join("SRC.rs")).expect("read back")
    }

    #[test]
    fn replaces_line_range_in_place() {
        let (dir, repo) = write_repo("line 1\nline 2\nline 3\n");
        let out = execute(&EditCodeCommand {
            repo: repo.clone(),
            path: String::from("SRC.rs"),
            edits: vec![edit(2, 2, "replaced 2")],
            expected_total_lines: None,
        })
        .unwrap();
        assert!(out.contains("+1 -1 lines (1 edits applied)"));
        assert_eq!(read(&repo), "line 1\nreplaced 2\nline 3\n");
        std::fs::remove_dir_all(dir).ok();
    }

    #[test]
    fn applies_multiple_edits_descending_without_anchor_drift() {
        let (dir, repo) = write_repo("a\nb\nc\nd\ne\n");
        execute(&EditCodeCommand {
            repo: repo.clone(),
            path: String::from("SRC.rs"),
            edits: vec![edit(1, 1, "A"), edit(3, 4, "C-D")],
            expected_total_lines: None,
        })
        .unwrap();
        assert_eq!(read(&repo), "A\nb\nC-D\ne\n");
        std::fs::remove_dir_all(dir).ok();
    }

    #[test]
    fn overlapping_edits_rejected_atomically() {
        let (dir, repo) = write_repo("a\nb\nc\n");
        let error = execute(&EditCodeCommand {
            repo: repo.clone(),
            path: String::from("SRC.rs"),
            edits: vec![edit(1, 2, "x"), edit(2, 3, "y")],
            expected_total_lines: None,
        })
        .unwrap_err();
        let FormaError::InvalidOperation { reason } = error else {
            panic!("expected InvalidOperation");
        };
        assert!(reason.contains("overlapping edits"));
        assert_eq!(read(&repo), "a\nb\nc\n");
        std::fs::remove_dir_all(dir).ok();
    }

    #[test]
    fn stale_expected_total_lines_rejected() {
        let (dir, repo) = write_repo("a\nb\n");
        assert!(
            execute(&EditCodeCommand {
                repo: repo.clone(),
                path: String::from("SRC.rs"),
                edits: vec![edit(1, 1, "x")],
                expected_total_lines: Some(3),
            })
            .is_err()
        );
        assert_eq!(read(&repo), "a\nb\n");
        std::fs::remove_dir_all(dir).ok();
    }

    #[test]
    fn out_of_range_end_reports_total() {
        let (dir, repo) = write_repo("a\nb\n");
        let error = execute(&EditCodeCommand {
            repo: repo.clone(),
            path: String::from("SRC.rs"),
            edits: vec![edit(1, 9, "x")],
            expected_total_lines: None,
        })
        .unwrap_err();
        let FormaError::InvalidOperation { reason } = error else {
            panic!("expected InvalidOperation");
        };
        assert!(reason.contains("total lines: 2"));
        std::fs::remove_dir_all(dir).ok();
    }

    #[test]
    fn path_escape_and_absolute_are_rejected() {
        let (dir, repo) = write_repo("a\n");
        for bad in ["../SRC.rs", "/etc/passwd"] {
            assert!(
                execute(&EditCodeCommand {
                    repo: repo.clone(),
                    path: bad.to_string(),
                    edits: vec![edit(1, 1, "x")],
                    expected_total_lines: None,
                })
                .is_err(),
                "{bad}"
            );
        }
        std::fs::remove_dir_all(dir).ok();
    }

    #[test]
    fn delete_range_with_empty_new_text() {
        let (dir, repo) = write_repo("a\nb\nc\n");
        execute(&EditCodeCommand {
            repo: repo.clone(),
            path: String::from("SRC.rs"),
            edits: vec![edit(2, 2, "")],
            expected_total_lines: None,
        })
        .unwrap();
        assert_eq!(read(&repo), "a\nc\n");
        std::fs::remove_dir_all(dir).ok();
    }

    #[test]
    fn provider_lists_code_edit_reversible_mutation() {
        let specs = CodeEditProvider.list_tools();
        assert_eq!(specs.len(), 1);
        assert_eq!(specs[0].name, TOOL_CODE_EDIT_ATOMIC);
        assert_eq!(specs[0].risk_tier, RiskTier::ReversibleMutation);
    }
}
