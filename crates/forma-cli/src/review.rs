//! `forma review`:ai-native §5.3 Doer/Reviewer 职责分离的确定性裁决面
//! (详设 `docs/design/PHASE-8-REVIEW-PACK-M1.md`)。
//!
//! Reviewer 严禁继承 Doer 思考链,其输入严格限定为客观证据:① 原始需求
//! 规格;② 最小 git diff;③ arch-lint 结构化证据;④ audit 结构化证据;
//! ⑤ 修改测试文件清单(重点审查 Doer 是否删改/弱化既有断言)。裁决仅
//! `APPROVE`(exit 0)或带精确行号 findings 的 `REQUEST_CHANGES`
//! (第 1 轮 exit 3;第 2 轮仍打回 ⇒ §5.4 `ReviewerSecondReject` 升级,
//! exit 6,复用 [`crate::escalate::render_brief`])。

use std::path::{Path, PathBuf};

use forma_kernel::FormaError;

use crate::CliError;

/// §5.3 裁决(最多打回 Doer 1 轮,二次否决直接升级人类)。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Verdict {
    /// 通过。
    Approve,
    /// 打回(必须携带精确行号 findings)。
    RequestChanges,
}

impl Verdict {
    /// CLI 旗标值。
    #[must_use]
    pub fn flag(self) -> &'static str {
        match self {
            Self::Approve => "approve",
            Self::RequestChanges => "request-changes",
        }
    }

    /// 从旗标值解析;未知值返回 `None`(调用方转 exit 1)。
    #[must_use]
    pub fn from_flag(flag: &str) -> Option<Self> {
        match flag {
            "approve" => Some(Self::Approve),
            "request-changes" => Some(Self::RequestChanges),
            _ => None,
        }
    }

    /// 裁决书标题行的英文裁决名(§5.3 协议原文词汇)。
    #[must_use]
    pub fn title(self) -> &'static str {
        match self {
            Self::Approve => "APPROVE",
            Self::RequestChanges => "REQUEST_CHANGES",
        }
    }
}

/// §5.3 隔离执行协议的四份客观证据 + 修改测试清单路径。
#[derive(Debug, Clone, Default, PartialEq)]
pub struct Evidence {
    /// ① 原始需求规格。
    pub spec: Option<PathBuf>,
    /// ② 最小 git diff。
    pub diff: Option<PathBuf>,
    /// ③ `forma arch-lint` 结构化证据(JSON)。
    pub arch_lint: Option<PathBuf>,
    /// ④ `forma audit --matrix ci` 结构化证据(JSON)。
    pub audit: Option<PathBuf>,
}

impl Evidence {
    /// 按协议顺序返回 (名称, 路径) 列表,供 fail-fast 校验与裁决书渲染。
    #[must_use]
    pub fn items(&self) -> [(&'static str, Option<&Path>); 4] {
        [
            ("spec(需求规格)", self.spec.as_deref()),
            ("diff(git diff)", self.diff.as_deref()),
            ("arch-lint(架构红线证据)", self.arch_lint.as_deref()),
            ("audit(人体工学审计证据)", self.audit.as_deref()),
        ]
    }
}

/// 一条打回 finding:`<path>:<line> <契约缺口>`(§5.3 要求精确行号)。
#[derive(Debug, Clone, PartialEq)]
pub struct Finding {
    /// 文件路径。
    pub path: String,
    /// 1-based 行号。
    pub line: u64,
    /// 契约缺口描述。
    pub gap: String,
}

/// `forma review` 全部输入。
#[derive(Debug, Clone, Default, PartialEq)]
pub struct ReviewConfig {
    /// 任务标识(必填)。
    pub task_id: String,
    /// 审查轮次(1 或 2;必填,`Default` 仅满足派生)。
    pub round: Option<u8>,
    /// 裁决(必填)。
    pub verdict: Option<Verdict>,
    /// 裁决署名(必填,M-15):verdict 必须可归属到具名 Reviewer。
    pub reviewer: Option<String>,
    /// 五份客观证据。
    pub evidence: Evidence,
    /// 修改测试文件清单(逗号分隔;必填)。
    pub changed_tests: Vec<String>,
    /// 打回 findings(仅 request-changes 时要求非空)。
    pub findings: Vec<Finding>,
    /// 输出单行 JSON 信封而非 Markdown。
    pub json: bool,
    /// 另落盘 `<dir>/<task-id>-review.md` 的目录。
    pub artifact_dir: Option<PathBuf>,
}

/// 渲染裁决书(MD);骨架七段恒完整。
#[must_use]
pub fn render_verdict(config: &ReviewConfig) -> String {
    let verdict = config.verdict.unwrap_or(Verdict::Approve);
    let mut out = String::new();
    out.push_str(&format!(
        "## [FormaUI Review] 任务 #{} — {} (第 {} 轮)\n\n",
        config.task_id,
        verdict.title(),
        config.round.unwrap_or(1)
    ));
    out.push_str(&format!(
        "- **Reviewer(署名归属)**: {}\n\n",
        config.reviewer.as_deref().unwrap_or("(未署名)")
    ));
    out.push_str("- **四份客观证据**(Reviewer 零共享 Doer 会话历史):\n");
    for (name, path) in config.evidence.items() {
        let shown = path.map_or_else(|| "(缺失)".to_string(), |p| p.display().to_string());
        out.push_str(&format!("  - {name}: {shown}\n"));
    }
    out.push_str(&format!(
        "- **修改测试文件清单**:{}\n",
        if config.changed_tests.is_empty() {
            "(缺失)".to_string()
        } else {
            config.changed_tests.join(", ")
        }
    ));
    if verdict == Verdict::RequestChanges {
        out.push_str("- **契约缺口(精确行号)**:\n");
        for finding in &config.findings {
            out.push_str(&format!(
                "  - `{}:{}` {}\n",
                finding.path, finding.line, finding.gap
            ));
        }
        out.push_str(&format!(
            "- **处理**:打回 Doer 修正(第 {} 轮;最多打回 1 轮,二次否决直接升级人类 §5.4)\n",
            config.round.unwrap_or(1)
        ));
    } else {
        out.push_str("- **处理**:APPROVE,允许进入合入流程\n");
    }
    out
}

/// 校验证据文件可读性;返回首个缺失证据名。
///
/// # Errors
/// 任一证据路径缺失/不可读 ⇒ `FormaError::InvalidOperation` 包装的
/// [`CliError`](exit 1)。
fn check_evidence(evidence: &Evidence) -> Result<(), CliError> {
    for (name, path) in evidence.items() {
        let Some(path) = path else {
            return Err(CliError::from(FormaError::InvalidOperation {
                reason: format!("review requires evidence --{name}"),
            }));
        };
        if std::fs::metadata(path).is_err() {
            return Err(CliError::from(FormaError::InvalidOperation {
                reason: format!("review evidence unreadable: {} ({name})", path.display()),
            }));
        }
    }
    Ok(())
}

/// 执行裁决输出,产出 (输出文本, 退出码)。
///
/// # Errors
/// 缺 task-id/round/verdict、round∉{{1,2}}、证据缺失、request-changes 无
/// findings 或 finding 缺行号 ⇒ exit 1;协议内打回/升级按详设退出码表。
pub fn run_review(config: &ReviewConfig) -> Result<(String, i32), CliError> {
    if config.task_id.is_empty() {
        return Err(CliError::from(FormaError::InvalidOperation {
            reason: "review requires --task-id".to_string(),
        }));
    }
    let round = config.round.unwrap_or(0);
    if round != 1 && round != 2 {
        return Err(CliError::from(FormaError::InvalidOperation {
            reason: "review requires --round <1|2>".to_string(),
        }));
    }
    let Some(verdict) = config.verdict else {
        return Err(CliError::from(FormaError::InvalidOperation {
            reason: "review requires --verdict <approve|request-changes>".to_string(),
        }));
    };
    // M-15:裁决必须署名归属;空串与纯空白视同未署名。
    let reviewer = config
        .reviewer
        .as_deref()
        .map(str::trim)
        .filter(|name| !name.is_empty());
    let Some(reviewer) = reviewer else {
        return Err(CliError::from(FormaError::InvalidOperation {
            reason: "review requires --reviewer <name>".to_string(),
        }));
    };
    if config.changed_tests.is_empty() {
        return Err(CliError::from(FormaError::InvalidOperation {
            reason: "review requires --changed-tests <comma-separated list>".to_string(),
        }));
    }
    check_evidence(&config.evidence)?;

    // round 2 仍打回 ⇒ §5.4 ReviewerSecondReject 升级简报。
    if verdict == Verdict::RequestChanges && round == 2 {
        let brief_config = crate::escalate::EscalationConfig {
            task_id: config.task_id.clone(),
            reason: Some(crate::escalate::EscalationReason::ReviewerSecondReject),
            passed: vec![
                "四份客观证据已核验".to_string(),
                "Reviewer 第 1 轮打回后 Doer 修正仍不达标".to_string(),
            ],
            blocking: config
                .findings
                .first()
                .map(|f| format!("`{}:{}` {}", f.path, f.line, f.gap)),
            ..crate::escalate::EscalationConfig::default()
        };
        let brief = crate::escalate::render_brief(&brief_config);
        let output = if config.json {
            let envelope = serde_json::json!({
                "task_id": config.task_id,
                "reviewer": reviewer,
                "verdict": verdict.flag(),
                "round": round,
                "exit_code": crate::EXIT_ESCALATION,
                "escalated": true,
                "brief": brief,
            });
            format!("{envelope}\n")
        } else {
            brief
        };
        write_artifact(config, &output)?;
        return Ok((output, crate::EXIT_ESCALATION));
    }

    if verdict == Verdict::RequestChanges && config.findings.is_empty() {
        return Err(CliError::from(FormaError::InvalidOperation {
            reason: "request-changes requires at least one --finding \"<path>:<line> <gap>\""
                .to_string(),
        }));
    }

    let report = render_verdict(config);
    let output = if config.json {
        let envelope = serde_json::json!({
            "task_id": config.task_id,
            "reviewer": reviewer,
            "verdict": verdict.flag(),
            "round": round,
            "exit_code": verdict_exit(verdict, round),
            "findings": config.findings.iter().map(|f| serde_json::json!({
                "path": f.path,
                "line": f.line,
                "gap": f.gap,
            })).collect::<Vec<_>>(),
            "report": report,
        });
        format!("{envelope}\n")
    } else {
        report.clone()
    };
    write_artifact(config, &report)?;
    Ok((output, verdict_exit(verdict, round)))
}

/// 详设退出码表:approve=0;round1 打回=3。
#[must_use]
pub fn verdict_exit(verdict: Verdict, _round: u8) -> i32 {
    match verdict {
        Verdict::Approve => crate::EXIT_OK,
        Verdict::RequestChanges => crate::EXIT_ERGONOMIC,
    }
}

/// 落盘裁决书(`<dir>/<task-id>-review.md`);目录不可写视为运行时错误。
fn write_artifact(config: &ReviewConfig, report: &str) -> Result<(), CliError> {
    let Some(dir) = &config.artifact_dir else {
        return Ok(());
    };
    let path = dir.join(format!("{}-review.md", config.task_id));
    std::fs::create_dir_all(dir).map_err(|source| {
        CliError::from(FormaError::InvalidOperation {
            reason: format!("artifact dir {} unreachable: {source}", dir.display()),
        })
    })?;
    std::fs::write(&path, report.as_bytes()).map_err(|source| {
        CliError::from(FormaError::InvalidOperation {
            reason: format!("artifact {} unwritable: {source}", path.display()),
        })
    })?;
    Ok(())
}

/// 解析 `--finding "<path>:<line> <gap>"`;缺行号段 ⇒ `None`(exit 1)。
#[must_use]
pub fn parse_finding(raw: &str) -> Option<Finding> {
    let (loc, gap) = raw.split_once(' ')?;
    let (path, line) = loc.rsplit_once(':')?;
    if path.is_empty() {
        return None;
    }
    let line = line.parse::<u64>().ok()?;
    if gap.is_empty() {
        return None;
    }
    Some(Finding {
        path: path.to_string(),
        line,
        gap: gap.to_string(),
    })
}

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used, clippy::expect_used)]
    use super::*;

    /// 测试专用临时证据文件(进程 cwd 内相对路径,测后清理)。
    fn make_evidence(tag: &str) -> Evidence {
        let dir = std::env::temp_dir().join(format!("forma-review-{tag}"));
        std::fs::create_dir_all(&dir).unwrap();
        let mk = |name: &str| {
            let p = dir.join(name);
            std::fs::write(&p, b"{}").unwrap();
            p
        };
        Evidence {
            spec: Some(mk("spec.md")),
            diff: Some(mk("diff.patch")),
            arch_lint: Some(mk("arch-lint.json")),
            audit: Some(mk("audit.json")),
        }
    }

    fn approve_config(tag: &str) -> ReviewConfig {
        ReviewConfig {
            task_id: "TASK-42".to_string(),
            round: Some(1),
            verdict: Some(Verdict::Approve),
            reviewer: Some("reviewer-a".to_string()),
            evidence: make_evidence(tag),
            changed_tests: vec!["forma-design/tests/scrim.rs".to_string()],
            findings: Vec::new(),
            json: false,
            artifact_dir: None,
        }
    }

    #[test]
    fn review_requires_task_id_round_verdict_and_tests() {
        let mut config = approve_config("req");
        config.task_id = String::new();
        assert_eq!(run_review(&config).unwrap_err().code, crate::EXIT_RUNTIME);
        let mut config = approve_config("req");
        config.round = None;
        assert_eq!(run_review(&config).unwrap_err().code, crate::EXIT_RUNTIME);
        let mut config = approve_config("req");
        config.round = Some(3);
        assert_eq!(run_review(&config).unwrap_err().code, crate::EXIT_RUNTIME);
        let mut config = approve_config("req");
        config.verdict = None;
        assert_eq!(run_review(&config).unwrap_err().code, crate::EXIT_RUNTIME);
        let mut config = approve_config("req");
        config.changed_tests.clear();
        assert_eq!(run_review(&config).unwrap_err().code, crate::EXIT_RUNTIME);
    }

    #[test]
    fn review_requires_explicit_reviewer() {
        let mut config = approve_config("rev");
        config.reviewer = None;
        let error = run_review(&config).unwrap_err();
        assert_eq!(error.code, crate::EXIT_RUNTIME);
        assert!(
            error.message.contains("--reviewer"),
            "msg: {}",
            error.message
        );
    }

    #[test]
    fn review_output_names_signed_reviewer() {
        let mut config = approve_config("rev-name");
        config.reviewer = Some("rev-a".to_string());
        let (out, code) = run_review(&config).expect("approve ok");
        assert_eq!(code, crate::EXIT_OK);
        assert!(out.contains("rev-a"), "md missing reviewer: {out}");
        config.json = true;
        let (json_out, json_code) = run_review(&config).expect("json ok");
        assert_eq!(json_code, crate::EXIT_OK);
        assert!(
            json_out.contains("\"reviewer\""),
            "json missing reviewer: {json_out}"
        );
        assert!(json_out.contains("rev-a"));
    }

    #[test]
    fn missing_evidence_rejected_with_evidence_name() {
        let mut config = approve_config("miss");
        config.evidence.audit = None;
        let error = run_review(&config).unwrap_err();
        assert_eq!(error.code, crate::EXIT_RUNTIME);
        assert!(error.message.contains("audit"), "msg: {}", error.message);
    }

    #[test]
    fn approve_exits_zero_with_full_report() {
        let (out, code) = run_review(&approve_config("ok")).expect("approve ok");
        assert_eq!(code, crate::EXIT_OK);
        for section in [
            "APPROVE",
            "四份客观证据",
            "spec(需求规格)",
            "arch-lint(架构红线证据)",
            "修改测试文件清单",
        ] {
            assert!(out.contains(section), "missing: {section}");
        }
    }

    #[test]
    fn request_changes_without_findings_rejected() {
        let mut config = approve_config("nf");
        config.verdict = Some(Verdict::RequestChanges);
        assert_eq!(run_review(&config).unwrap_err().code, crate::EXIT_RUNTIME);
    }

    #[test]
    fn round_one_reject_exits_three_with_line_numbered_findings() {
        let mut config = approve_config("r1");
        config.verdict = Some(Verdict::RequestChanges);
        config.findings = vec![Finding {
            path: "crates/forma-design/src/scrim.rs".to_string(),
            line: 88,
            gap: "Scrim 叠加后对比度契约缺口".to_string(),
        }];
        let (out, code) = run_review(&config).expect("reject ok");
        assert_eq!(code, crate::EXIT_ERGONOMIC);
        assert!(out.contains("scrim.rs:88"));
        assert!(out.contains("最多打回 1 轮"));
    }

    #[test]
    fn round_two_reject_escalates_with_exit_six() {
        let mut config = approve_config("r2");
        config.round = Some(2);
        config.verdict = Some(Verdict::RequestChanges);
        config.findings = vec![Finding {
            path: "a.rs".to_string(),
            line: 1,
            gap: "仍缺".to_string(),
        }];
        let (out, code) = run_review(&config).expect("escalate ok");
        assert_eq!(code, crate::EXIT_ESCALATION);
        assert!(out.contains("Reviewer 二次否决"));
    }

    #[test]
    fn json_envelope_carries_exit_code_and_findings() {
        let mut config = approve_config("js");
        config.json = true;
        config.verdict = Some(Verdict::RequestChanges);
        config.findings = vec![Finding {
            path: "x.rs".to_string(),
            line: 7,
            gap: "g".to_string(),
        }];
        let (out, code) = run_review(&config).expect("json ok");
        assert_eq!(code, crate::EXIT_ERGONOMIC);
        let value: serde_json::Value = serde_json::from_str(out.trim()).expect("valid json");
        assert_eq!(value["exit_code"], 3);
        assert_eq!(value["findings"][0]["line"], 7);
    }

    #[test]
    fn parse_finding_requires_path_line_and_gap() {
        assert!(parse_finding("a.rs:88 对比度缺口").is_some());
        assert!(parse_finding("a.rs 88 缺行号冒号").is_none());
        assert!(parse_finding("a.rs:abc 行号非数字").is_none());
        assert!(parse_finding("a.rs:88").is_none());
        assert!(parse_finding(":88 空路径").is_none());
    }
}
