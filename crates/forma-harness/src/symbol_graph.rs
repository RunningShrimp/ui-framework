//! 符号检索工具(ai-native §2.3 族 3 `forma/symbol_graph`,详设
//! `docs/design/PHASE-8-HARNESS-SYMBOL-GRAPH-M1.md`)。
//!
//! M1 语义:`syn` AST 解析作语法闸门(解析失败即报错,零幻觉),
//! 定义定位用确定性文本锚扫描(fn/struct/enum/trait/type/mod/const/static
//! 七类项,精确名匹配,不做子串模糊),引用面跨文件标识符逐行分词;
//! 结果 ≤ [`MAX_RESULTS`] 项,超限截断并附 narrow_hint(§2.2 约束 1
//! 禁翻页原语);输出字符硬顶截断;路径守卫拒绝 `..` 与绝对路径。

use std::path::{Path, PathBuf};

use alloc::format;
use alloc::string::{String, ToString};
use alloc::vec;
use alloc::vec::Vec;
use forma_kernel::extension::{
    AgentToolCall, AgentToolProvider, AgentToolResult, AgentToolSpec, HitlApprovalProof, RiskTier,
    require_hitl_approval,
};
use forma_kernel::{FormaError, PayloadValue};
use syn::parse_file;

/// 工具名:符号定义与跨文件引用检索。
pub const TOOL_SYMBOL_GRAPH: &str = "forma/symbol_graph";

/// 结果硬上限(§2.3 ≤ 50 项;禁翻页原语,超限截断附缩窄提示)。
pub const MAX_RESULTS: usize = 50;
/// 输出字符硬顶(§2.3 ≤ 1,500 tok ≈ 6,000 字符)。
pub const MAX_OUTPUT_CHARS: usize = 6_000;
/// 缺省结果预算。
const DEFAULT_RESULTS: usize = 50;
/// 递归扫描文件数硬顶。
const MAX_FILES: usize = 500;
/// 递归扫描跳过的目录名。
const SKIP_DIRS: [&str; 4] = ["target", "assets", ".git", "node_modules"];
/// 定义类关键字(§2.3:AST 级符号定义)。
const DEF_KEYWORDS: [&str; 8] = [
    "fn", "struct", "enum", "trait", "type", "mod", "const", "static",
];

/// 符号检索命令(与 CLI 共享的唯一执行体)。
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct SymbolGraphCommand {
    /// 仓库根。
    pub repo: PathBuf,
    /// 精确符号名(非空;不做子串模糊)。
    pub query: String,
    /// 仓库根相对路径,可选:给定则仅扫描该文件。
    pub path: Option<String>,
    /// 结果预算(≤ [`MAX_RESULTS`])。
    pub max_results: usize,
}

/// 一条定义命中。
struct Definition {
    kind: &'static str,
    name: String,
    rel: String,
    line: usize,
    source: String,
}

/// 一条引用命中。
struct Reference {
    rel: String,
    line: usize,
    source: String,
}

/// 执行符号检索,返回定义 + 跨文件引用的紧凑图谱文本。
pub fn execute(command: &SymbolGraphCommand) -> Result<String, FormaError> {
    if command.query.is_empty() {
        return Err(invalid("query must be a non-empty symbol name"));
    }
    if let Some(path) = &command.path {
        validate_path(path)?;
    }
    let budget = command.max_results.min(MAX_RESULTS);
    let files = collect_files(&command.repo, command.path.as_deref())?;
    if files.is_empty() {
        return Err(invalid(&format!(
            "path not found or contains no .rs files: {}",
            command.path.as_deref().unwrap_or("<repo root>")
        )));
    }

    // 定义定位:仅对文本包含 query 的文件做 syn 解析(语法闸门)。
    let mut defs: Vec<Definition> = Vec::new();
    let mut sources: Vec<(String, String)> = Vec::new();
    for (rel, text) in &files {
        if !contains_ident(text, &command.query) {
            continue;
        }
        parse_file(text).map_err(|error| FormaError::InvalidOperation {
            reason: format!("cannot parse {rel}: {error}"),
        })?;
        for (index, line) in text.lines().enumerate() {
            if let Some(kind) = definition_kind(line, &command.query) {
                defs.push(Definition {
                    kind,
                    name: command.query.clone(),
                    rel: rel.clone(),
                    line: index + 1,
                    source: line.trim().to_string(),
                });
            }
        }
        sources.push((rel.clone(), text.clone()));
    }
    if defs.is_empty() {
        return Err(invalid(&format!("no symbol matching '{}'", command.query)));
    }

    // 引用面:排除定义行,逐行标识符分词。
    let mut refs: Vec<Reference> = Vec::new();
    for (rel, text) in &sources {
        let def_lines: Vec<usize> = defs
            .iter()
            .filter(|def| def.rel == *rel)
            .map(|def| def.line)
            .collect();
        for (index, line) in text.lines().enumerate() {
            let line_no = index + 1;
            if def_lines.contains(&line_no) || !contains_ident(line, &command.query) {
                continue;
            }
            refs.push(Reference {
                rel: rel.clone(),
                line: line_no,
                source: line.trim().to_string(),
            });
        }
    }

    let mut out = String::new();
    let mut emitted = 0usize;
    for def in &defs {
        if emitted >= budget {
            break;
        }
        out.push_str(&format!(
            "def  {} {}  {}:L{}  {}\n",
            def.kind, def.name, def.rel, def.line, def.source
        ));
        emitted += 1;
    }
    let mut refs_truncated = false;
    for r#ref in &refs {
        if emitted >= budget {
            refs_truncated = true;
            break;
        }
        out.push_str(&format!(
            "ref  {}:L{}  {}\n",
            r#ref.rel, r#ref.line, r#ref.source
        ));
        emitted += 1;
    }
    let total = defs.len() + refs.len();
    if total > emitted || refs_truncated {
        out.push_str(&format!(
            "truncated: {total} -> {emitted}; narrow_hint: \"请传入 path 钻取单文件\"\n"
        ));
    }
    Ok(truncate(&out))
}

/// 定义行判定:某关键字后紧跟的标识符等于 query。
fn definition_kind(line: &str, query: &str) -> Option<&'static str> {
    let trimmed = line.trim_start();
    if trimmed.starts_with("//") {
        return None;
    }
    let tokens = tokenize(line);
    for (index, token) in tokens.iter().enumerate() {
        if let Some(kind) = DEF_KEYWORDS.iter().find(|kind| **kind == *token)
            && tokens.get(index + 1).is_some_and(|next| *next == query)
        {
            return Some(kind);
        }
    }
    None
}

/// 行内标识符分词(字母/数字/下划线连续段)。
fn tokenize(line: &str) -> Vec<&str> {
    let mut tokens = Vec::new();
    let mut start: Option<usize> = None;
    for (index, ch) in line.char_indices() {
        if ch.is_ascii_alphanumeric() || ch == '_' {
            if start.is_none() {
                start = Some(index);
            }
        } else if let Some(from) = start.take() {
            tokens.push(&line[from..index]);
        }
    }
    if let Some(from) = start {
        tokens.push(&line[from..]);
    }
    tokens
}

/// 精确标识符包含判定(非子串)。
fn contains_ident(text: &str, query: &str) -> bool {
    tokenize(text).contains(&query)
}

/// 收集候选文件(相对路径,字典序确定);跳过 SKIP_DIRS,文件数硬顶。
fn collect_files(repo: &Path, single: Option<&str>) -> Result<Vec<(String, String)>, FormaError> {
    let mut out: Vec<(String, String)> = Vec::new();
    if let Some(rel) = single {
        let file = repo.join(rel);
        let text =
            std::fs::read_to_string(&file).map_err(|error| FormaError::InvalidOperation {
                reason: format!("cannot read {rel}: {error}"),
            })?;
        out.push((rel.to_string(), text));
        return Ok(out);
    }
    walk(repo, repo, &mut out)?;
    out.sort();
    Ok(out)
}

fn walk(root: &Path, dir: &Path, out: &mut Vec<(String, String)>) -> Result<(), FormaError> {
    if out.len() >= MAX_FILES {
        return Ok(());
    }
    let entries = match std::fs::read_dir(dir) {
        Ok(entries) => entries,
        Err(_) => return Ok(()),
    };
    let mut children: Vec<PathBuf> = entries.flatten().map(|entry| entry.path()).collect();
    children.sort();
    for child in children {
        let name = child
            .file_name()
            .map(|name| name.to_string_lossy().to_string())
            .unwrap_or_default();
        if child.is_dir() {
            if !SKIP_DIRS.contains(&name.as_str()) {
                walk(root, &child, out)?;
            }
        } else if name.ends_with(".rs")
            && let Ok(text) = std::fs::read_to_string(&child)
            && let Ok(rel) = child.strip_prefix(root)
        {
            out.push((rel.to_string_lossy().to_string(), text));
            if out.len() >= MAX_FILES {
                return Ok(());
            }
        }
    }
    Ok(())
}

/// 仓库相对路径守卫(与 code_view 一致)。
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

/// 按硬顶整行截断;超限追加截断标记。
fn truncate(text: &str) -> String {
    if text.chars().count() <= MAX_OUTPUT_CHARS {
        return text.to_string();
    }
    let cut: String = text.chars().take(MAX_OUTPUT_CHARS).collect();
    format!("{cut}\n…(truncated at {MAX_OUTPUT_CHARS} chars)")
}

fn invalid(reason: &str) -> FormaError {
    FormaError::InvalidOperation {
        reason: reason.to_string(),
    }
}

/// MCP 工具 provider(ReadOnly,§2.3)。
#[derive(Clone, Copy, Debug, Default)]
pub struct SymbolGraphProvider;

impl SymbolGraphProvider {
    /// 全部工具名(便于宿主目录校验)。
    #[must_use]
    pub const fn tool_names() -> [&'static str; 1] {
        [TOOL_SYMBOL_GRAPH]
    }
}

impl AgentToolProvider for SymbolGraphProvider {
    fn list_tools(&self) -> Vec<AgentToolSpec> {
        vec![AgentToolSpec {
            name: TOOL_SYMBOL_GRAPH.to_string(),
            description: String::from(
                "按精确符号名检索 Rust 定义位置与跨文件引用(≤50 项,超限截断附缩窄提示)",
            ),
            input_schema: String::from(
                "{\"type\":\"object\",\"properties\":{\
                 \"query\":{\"type\":\"string\",\"description\":\"精确符号名\"},\
                 \"path\":{\"type\":\"string\",\"description\":\"可选:仓库根相对路径,仅扫描该文件\"},\
                 \"max_results\":{\"type\":\"integer\",\"minimum\":1,\"maximum\":50}},\
                 \"required\":[\"query\"]}",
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

fn command_from_call(call: &AgentToolCall) -> Result<SymbolGraphCommand, FormaError> {
    let PayloadValue::Map(map) = &call.payload else {
        return Err(invalid("symbol_graph expects an object payload"));
    };
    let query = match map.get("query") {
        Some(PayloadValue::Str(value)) if !value.is_empty() => value.clone(),
        _ => return Err(invalid("query must be a non-empty string")),
    };
    let path = match map.get("path") {
        Some(PayloadValue::Str(value)) if !value.is_empty() => Some(value.clone()),
        Some(PayloadValue::Str(_)) => None,
        Some(_) => return Err(invalid("path must be a string")),
        None => None,
    };
    let max_results = match map.get("max_results") {
        Some(PayloadValue::Num(value)) if *value >= 1.0 && value.fract() == 0.0 => *value as usize,
        Some(_) => return Err(invalid("max_results must be a positive integer")),
        None => DEFAULT_RESULTS,
    };
    let repo = match map.get("repo") {
        Some(PayloadValue::Str(repo)) => PathBuf::from(repo),
        _ => PathBuf::from("."),
    };
    Ok(SymbolGraphCommand {
        repo,
        query,
        path,
        max_results,
    })
}

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used, clippy::expect_used)]
    use super::*;
    use std::fs;

    /// 唯一临时仓库夹具(pid+纳秒避免并行冲突)。
    fn write_repo() -> (PathBuf, PathBuf) {
        // 进程内计数器消歧:macOS 时钟粒度下纯纳秒命名可能同名,并发测试会互删 fixture。
        use std::sync::atomic::{AtomicU64, Ordering};
        static SEQ: AtomicU64 = AtomicU64::new(0);
        let seq = SEQ.fetch_add(1, Ordering::Relaxed);
        let dir = std::env::temp_dir().join(format!(
            "forma-symbol-graph-{}-{}-{seq}",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
        fs::create_dir_all(dir.join("src")).unwrap();
        let repo = dir.clone();
        fs::write(
            dir.join("src/lib.rs"),
            "pub fn forma_format(input: &str) -> bool {\n    true\n}\n\npub fn unused() {}\n",
        )
        .unwrap();
        fs::write(
            dir.join("src/main.rs"),
            "fn main() {\n    let ok = forma_format(\"x\");\n    assert!(ok);\n}\n",
        )
        .unwrap();
        (repo, dir)
    }

    fn command(repo: &Path, query: &str) -> SymbolGraphCommand {
        SymbolGraphCommand {
            repo: repo.to_path_buf(),
            query: query.to_string(),
            path: None,
            max_results: MAX_RESULTS,
        }
    }

    #[test]
    fn finds_fn_definition_with_line_anchor() {
        let (repo, dir) = write_repo();
        let out = execute(&command(&repo, "forma_format")).unwrap();
        assert!(out.contains("def  fn forma_format  src/lib.rs:L1"), "{out}");
        std::fs::remove_dir_all(dir).ok();
    }

    #[test]
    fn exact_query_does_not_match_substring() {
        let (repo, dir) = write_repo();
        let error = execute(&command(&repo, "forma_form")).unwrap_err();
        assert!(format!("{error:?}").contains("no symbol matching"));
        std::fs::remove_dir_all(dir).ok();
    }

    #[test]
    fn references_are_listed_across_files() {
        let (repo, dir) = write_repo();
        let out = execute(&command(&repo, "forma_format")).unwrap();
        assert!(out.contains("ref  src/main.rs:L2"), "{out}");
        std::fs::remove_dir_all(dir).ok();
    }

    #[test]
    fn definition_line_excluded_from_references() {
        let (repo, dir) = write_repo();
        let out = execute(&command(&repo, "forma_format")).unwrap();
        assert_eq!(
            out.lines().filter(|l| l.starts_with("def ")).count(),
            1,
            "{out}"
        );
        assert_eq!(
            out.lines().filter(|l| l.starts_with("ref ")).count(),
            1,
            "{out}"
        );
        std::fs::remove_dir_all(dir).ok();
    }

    #[test]
    fn results_capped_at_50_with_narrow_hint() {
        let (repo, dir) = write_repo();
        let mut text = String::from("pub fn target_fn() {}\n");
        for index in 0..60 {
            text.push_str(&format!("pub fn caller_{index}() {{ target_fn(); }}\n"));
        }
        fs::write(dir.join("src/lib.rs"), text).unwrap();
        let out = execute(&command(&repo, "target_fn")).unwrap();
        assert!(out.contains("truncated: 61 -> 50"), "{out}");
        assert!(out.contains("narrow_hint"), "{out}");
        std::fs::remove_dir_all(dir).ok();
    }

    #[test]
    fn path_escape_and_absolute_are_rejected() {
        let (repo, dir) = write_repo();
        for bad in ["../escape.rs", "/abs/path.rs"] {
            let command = SymbolGraphCommand {
                repo: repo.clone(),
                query: String::from("x"),
                path: Some(String::from(bad)),
                max_results: MAX_RESULTS,
            };
            assert!(execute(&command).is_err(), "{bad}");
        }
        std::fs::remove_dir_all(dir).ok();
    }

    #[test]
    fn syntax_error_reports_parse_failure() {
        let (repo, dir) = write_repo();
        fs::write(dir.join("src/lib.rs"), "pub fn broken( {").unwrap();
        let error = execute(&command(&repo, "broken")).unwrap_err();
        assert!(format!("{error:?}").contains("cannot parse"), "{error:?}");
        std::fs::remove_dir_all(dir).ok();
    }

    #[test]
    fn provider_lists_symbol_graph_read_only() {
        let tools = SymbolGraphProvider.list_tools();
        assert_eq!(tools.len(), 1);
        assert_eq!(tools[0].name, TOOL_SYMBOL_GRAPH);
        assert_eq!(tools[0].risk_tier, RiskTier::ReadOnly);
    }
}
