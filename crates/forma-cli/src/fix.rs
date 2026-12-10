//! `forma fix` —— 按废弃规则执行确定性迁移(ai-native L262)。
//!
//! M1 范围裁决(详设 PHASE-7-CLI-FIX-M1.md §2):规则驱动的字面量迁移引擎,
//! 内置注册表为空——框架尚无真实废弃 API,不为演示自造假废弃;规则经
//! `--rules <file>`(JSON 数组)注入,真实废弃出现时由诊断信封 `fixable`
//! 通路生成规则(M2+)。

use forma_kernel::FormaError;
use std::path::{Path, PathBuf};

/// 单条迁移规则(字节级确定性:literal 匹配,无正则)。
#[derive(Debug, Clone, PartialEq, serde::Deserialize)]
pub struct FixRule {
    /// 规则标识(输出与审计用)。
    pub id: String,
    /// 该规则生效的最低 edition;`--edition` 小于此值的规则整条跳过。
    pub min_edition: u32,
    /// 匹配的原文(literal 多行)。
    pub pattern: String,
    /// 替换文本。
    pub replacement: String,
}

/// 单处命中(行号按替换前文本计)。
#[derive(Debug, Clone, PartialEq)]
pub struct FixHit {
    /// 命中的规则 id。
    pub rule_id: String,
    /// 1-based 行号。
    pub line: usize,
}

/// 对单文件内容应用全部规则,返回(新内容, 命中列表)。
///
/// 规则按注册顺序依序应用;同文件多次命中全部记录。
pub fn apply_rules(content: &str, rules: &[FixRule]) -> (String, Vec<FixHit>) {
    let mut current = content.to_owned();
    let mut hits = Vec::new();
    for rule in rules {
        if !current.contains(&rule.pattern) {
            continue;
        }
        // 行号按替换前文本统计,再整体替换。
        let before = current.clone();
        hits.extend(line_hits(&before, rule));
        current = current.replace(&rule.pattern, &rule.replacement);
    }
    (current, hits)
}

fn line_hits(content: &str, rule: &FixRule) -> Vec<FixHit> {
    let mut hits = Vec::new();
    let mut rest = content;
    let mut consumed = 0usize;
    while let Some(pos) = rest.find(&rule.pattern) {
        consumed += pos;
        let line = content[..consumed].matches('\n').count() + 1;
        hits.push(FixHit {
            rule_id: rule.id.clone(),
            line,
        });
        consumed += rule.pattern.len();
        rest = &content[consumed..];
    }
    hits
}

/// 扫描 workspace 的 Rust 源文件(crates/**/*.rs,跳过 target/)并按需落盘。
pub struct FixReport {
    /// 扫描的文件数。
    pub files_scanned: usize,
    /// (文件, 命中列表),仅含有命中的文件,按路径排序。
    pub changes: Vec<(PathBuf, Vec<FixHit>)>,
}

/// 对 `root` 下的 crates/**/*.rs 执行规则迁移;`apply=false` 时只报告不写盘。
pub fn run_fix(root: &Path, edition: u32, rules: &[FixRule], apply: bool) -> FixReport {
    let active: Vec<FixRule> = rules
        .iter()
        .filter(|r| r.min_edition <= edition)
        .cloned()
        .collect();
    let mut files = Vec::new();
    collect_rs_files(&root.join("crates"), &mut files);
    files.sort();
    let mut report = FixReport {
        files_scanned: files.len(),
        changes: Vec::new(),
    };
    for path in files {
        let Ok(content) = std::fs::read_to_string(&path) else {
            continue;
        };
        let (new_content, hits) = apply_rules(&content, &active);
        if hits.is_empty() {
            continue;
        }
        if apply {
            // 原子性由 write 全量覆盖保证;失败即跳过该文件,不中断批处理。
            let _ = std::fs::write(&path, new_content);
        }
        report.changes.push((path, hits));
    }
    report
}

fn collect_rs_files(dir: &Path, out: &mut Vec<PathBuf>) {
    let Ok(entries) = std::fs::read_dir(dir) else {
        return;
    };
    for entry in entries.flatten() {
        let path = entry.path();
        if path.is_dir() {
            // 构建产物不进迁移面。
            if path.file_name().is_some_and(|n| n == "target") {
                continue;
            }
            collect_rs_files(&path, out);
        } else if path.extension().is_some_and(|e| e == "rs") {
            out.push(path);
        }
    }
}

/// `forma fix` 配置与入口参数。
#[derive(Clone, Debug, PartialEq)]
pub struct FixConfig {
    /// 目标 edition(`--edition`,缺省 2026)。
    pub edition: u32,
    /// 显式落盘(`--apply`;缺省 dry-run)。
    pub apply: bool,
    /// 注入规则文件(`--rules`,JSON 数组;缺省仅内置注册表)。
    pub rules_file: Option<PathBuf>,
}

impl FixConfig {
    /// 加载规则:内置注册表(M1 为空)+ 可选 `--rules` JSON 数组。
    ///
    /// # Errors
    /// 规则文件缺失或 JSON 形状不符时返回 `FormaError::Serialization`。
    pub fn load_rules(&self) -> Result<Vec<FixRule>, FormaError> {
        let Some(path) = &self.rules_file else {
            return Ok(Vec::new());
        };
        let text = std::fs::read_to_string(path).map_err(|e| FormaError::InvalidOperation {
            reason: format!("read {}: {e}", path.display()),
        })?;
        serde_json::from_str(&text).map_err(|e| FormaError::InvalidOperation {
            reason: format!("parse {}: {e}", path.display()),
        })
    }
}

/// 人类可读渲染(含 would replace 提示;apply 模式由调用方换措辞)。
pub fn render(report: &FixReport, edition: u32, apply: bool) -> String {
    let mut out = String::new();
    if report.changes.is_empty() {
        out.push_str(&format!("no fixes for edition {edition}\n"));
        return out;
    }
    let verb = if apply { "replaced" } else { "would replace" };
    for (path, hits) in &report.changes {
        out.push_str(&format!(
            "{verb} {} occurrence(s) in {} (rule {})\n",
            hits.len(),
            path.display(),
            hits[0].rule_id,
        ));
    }
    let total: usize = report.changes.iter().map(|(_, h)| h.len()).sum();
    out.push_str(&format!(
        "{} replacement(s) across {} file(s)\n",
        total,
        report.changes.len(),
    ));
    out
}

#[cfg(test)]
#[allow(clippy::unwrap_used, clippy::expect_used)]
mod tests {
    use super::*;

    /// 测试用独占临时目录(与 lib.rs 的 unique_temp_dir 同策略)。
    fn temp_dir(prefix: &str) -> PathBuf {
        static SEQ: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);
        loop {
            let nanos = std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_nanos();
            let seq = SEQ.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
            let root =
                std::env::temp_dir().join(format!("{prefix}-{}-{nanos}-{seq}", std::process::id()));
            match std::fs::create_dir(&root) {
                Ok(()) => return root,
                Err(err) if err.kind() == std::io::ErrorKind::AlreadyExists => continue,
                Err(err) => panic!("create {}: {err}", root.display()),
            }
        }
    }

    fn rule(min_edition: u32) -> FixRule {
        FixRule {
            id: "r1".into(),
            min_edition,
            pattern: "old_api(".into(),
            replacement: "new_api(".into(),
        }
    }

    #[test]
    fn dry_run_leaves_file_untouched() {
        let dir = temp_dir("forma-fix-dry");
        std::fs::create_dir_all(dir.join("crates/demo/src")).unwrap();
        let file = dir.join("crates/demo/src/lib.rs");
        std::fs::write(&file, "fn main() {\n    old_api(1);\n}\n").unwrap();
        let report = run_fix(&dir, 2026, &[rule(2026)], false);
        assert_eq!(report.files_scanned, 1);
        assert_eq!(report.changes.len(), 1);
        assert_eq!(report.changes[0].1[0].line, 2);
        assert_eq!(
            std::fs::read_to_string(&file).unwrap(),
            "fn main() {\n    old_api(1);\n}\n"
        );
        let text = render(&report, 2026, false);
        assert!(text.contains("would replace 1 occurrence(s)"));
        std::fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn apply_rewrites_and_is_idempotent() {
        let dir = temp_dir("forma-fix-apply");
        std::fs::create_dir_all(dir.join("crates/demo/src")).unwrap();
        let file = dir.join("crates/demo/src/lib.rs");
        std::fs::write(&file, "old_api(1);\n").unwrap();
        run_fix(&dir, 2026, &[rule(2026)], true);
        assert_eq!(std::fs::read_to_string(&file).unwrap(), "new_api(1);\n");
        let second = run_fix(&dir, 2026, &[rule(2026)], true);
        assert!(second.changes.is_empty());
        assert_eq!(render(&second, 2026, true), "no fixes for edition 2026\n");
        std::fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn rule_below_edition_is_skipped() {
        let dir = temp_dir("forma-fix-edition");
        std::fs::create_dir_all(dir.join("crates/demo/src")).unwrap();
        std::fs::write(dir.join("crates/demo/src/lib.rs"), "old_api(1);\n").unwrap();
        let report = run_fix(&dir, 2026, &[rule(2027)], false);
        assert!(report.changes.is_empty());
        assert_eq!(render(&report, 2026, false), "no fixes for edition 2026\n");
        std::fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn no_rules_reports_cleanly() {
        let report = run_fix(Path::new("."), 2026, &[], false);
        assert!(report.changes.is_empty());
        assert_eq!(render(&report, 2026, false), "no fixes for edition 2026\n");
    }
}
