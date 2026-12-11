//! `forma escalate`:ai-native §5.4 有界人工升级协议(Bounded Escalation Brief)
//! (详设 `docs/design/PHASE-8-ESCALATION-BRIEF-M1.md`)。
//!
//! 熔断/治理变更/Destructive 缺 HITL/Reviewer 二次否决时,严禁向人类倾倒
//! 全量日志,而是产出严格 1 页内的结构化升级简报并以确定性退出码
//! `EXIT_ESCALATION`(6)挂起任务(ai-native §2.4 退出码表第 6 行)。

use std::path::Path;

use forma_kernel::FormaError;

use crate::CliError;

/// §5.4「1 页以内(人类 ≤2 分钟可决策)」的机器化判级
/// (规范常量;超预算裁内容不裁骨架,见 [`render_brief`])。
pub const ESCALATION_BRIEF_BUDGET_CHARS: usize = 2000;

/// §5.4 触发原因(ai-native §2.4 退出码 6 工程含义的枚举化)。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum EscalationReason {
    /// 连续 2 次相同失败指纹(§5.3 熔断)。
    RepeatFingerprint,
    /// 步数/Token 预算耗尽。
    BudgetExhausted,
    /// 修改棘轮/门禁规则(`governance-change`)。
    GovernanceChange,
    /// `Destructive` 外部副作用缺 HITL 授权。
    DestructiveNeedsHitl,
    /// Reviewer 二次否决(§5.3 最多打回 1 轮)。
    ReviewerSecondReject,
}

impl EscalationReason {
    /// CLI 旗标名(kebab-case)。
    #[must_use]
    pub fn flag(self) -> &'static str {
        match self {
            Self::RepeatFingerprint => "repeat-fingerprint",
            Self::BudgetExhausted => "budget-exhausted",
            Self::GovernanceChange => "governance-change",
            Self::DestructiveNeedsHitl => "destructive-needs-hitl",
            Self::ReviewerSecondReject => "reviewer-second-reject",
        }
    }

    /// 简报「触发原因」行的中文标签(§5.4 模板)。
    #[must_use]
    pub fn label(self) -> &'static str {
        match self {
            Self::RepeatFingerprint => "连续 2 次相同失败指纹(熔断)",
            Self::BudgetExhausted => "步数/Token 预算熔断",
            Self::GovernanceChange => "修改棘轮/门禁规则需人工裁决",
            Self::DestructiveNeedsHitl => "Destructive 外部副作用缺 HITL 授权",
            Self::ReviewerSecondReject => "Reviewer 二次否决(直接升级)",
        }
    }

    /// 从旗标名解析;未知值返回 `None`(调用方转 exit 1)。
    #[must_use]
    pub fn from_flag(flag: &str) -> Option<Self> {
        match flag {
            "repeat-fingerprint" => Some(Self::RepeatFingerprint),
            "budget-exhausted" => Some(Self::BudgetExhausted),
            "governance-change" => Some(Self::GovernanceChange),
            "destructive-needs-hitl" => Some(Self::DestructiveNeedsHitl),
            "reviewer-second-reject" => Some(Self::ReviewerSecondReject),
            _ => None,
        }
    }
}

/// 一次人工升级简报的全部输入(§5.4 七段模板字段)。
#[derive(Debug, Clone, Default, PartialEq)]
pub struct EscalationConfig {
    /// 任务标识(必填)。
    pub task_id: String,
    /// 触发原因(必填;`Default` 仅满足结构体派生,执行前必校验)。
    pub reason: Option<EscalationReason>,
    /// 失败指纹(repeat-fingerprint 时应提供)。
    pub fingerprint: Option<String>,
    /// 已自动回滚到的检查点 id。
    pub checkpoint: Option<String>,
    /// 已消耗步数。
    pub steps: Option<u64>,
    /// 已消耗 Token 数。
    pub tokens: Option<u64>,
    /// 已耗时(秒)。
    pub elapsed_secs: Option<u64>,
    /// 已验证通过项(可多条)。
    pub passed: Vec<String>,
    /// 精确阻塞点。
    pub blocking: Option<String>,
    /// 根因假设。
    pub hypothesis: Option<String>,
    /// 最小差异统计(如 `+34/-8, 仅 features/x`)。
    pub diff_stat: Option<String>,
    /// 视觉/遥测证据路径。
    pub evidence: Option<String>,
    /// 建议决策选项(可多条)。
    pub options: Vec<String>,
    /// 输出单行 JSON 信封而非 Markdown。
    pub json: bool,
    /// 另落盘 `<dir>/<task-id>.md` 的目录。
    pub artifact_dir: Option<std::path::PathBuf>,
}

/// 消耗量段「N 步 / M Tokens / 耗时 T」(缺项打 `(未统计)`)。
#[must_use]
pub fn format_consumption(steps: Option<u64>, tokens: Option<u64>, elapsed: Option<u64>) -> String {
    let mut parts = Vec::new();
    match steps {
        Some(n) => parts.push(format!("{n} 步")),
        None => parts.push("步数 (未统计)".to_string()),
    }
    match tokens {
        Some(n) => parts.push(format!("{n} Tokens")),
        None => parts.push("Tokens (未统计)".to_string()),
    }
    match elapsed {
        Some(s) => parts.push(format!("耗时 {}", format_elapsed(s))),
        None => parts.push("耗时 (未统计)".to_string()),
    }
    parts.join(" / ")
}

/// 秒数 → `4m12s` / `18s` / `1h3m` 形式。
#[must_use]
pub fn format_elapsed(secs: u64) -> String {
    if secs >= 3600 {
        format!("{}h{}m", secs / 3600, (secs % 3600) / 60)
    } else if secs >= 60 {
        format!("{}m{}s", secs / 60, secs % 60)
    } else {
        format!("{secs}s")
    }
}

/// 按预算截断列表:保留前 `keep` 条,余量以 `(…N 项省略)` 收尾。
fn truncate_list(items: &[String], max_chars: usize) -> (Vec<String>, usize) {
    let mut kept = Vec::new();
    let mut used = 0usize;
    let mut dropped = 0usize;
    for item in items {
        let cost = item.chars().count() + 5;
        if used + cost > max_chars && !kept.is_empty() {
            dropped = items.len() - kept.len();
            break;
        }
        used += cost;
        kept.push(item.clone());
    }
    (kept, dropped)
}

/// 单条文本按字符预算截断(§2.4 `--max-tokens` 硬预算同型语义)。
fn clamp_text(text: &str, max_chars: usize) -> String {
    if text.chars().count() <= max_chars {
        text.to_string()
    } else {
        let head: String = text.chars().take(max_chars.saturating_sub(1)).collect();
        format!("{head}…")
    }
}

/// 渲染 §5.4 七段模板简报;整体 ≤
/// [`ESCALATION_BRIEF_BUDGET_CHARS`] 字符(裁列表/截长文本,骨架恒完整)。
#[must_use]
pub fn render_brief(config: &EscalationConfig) -> String {
    let reason_label = config
        .reason
        .map_or("(未提供)".to_string(), |r| r.label().to_string());
    // 触发原因补充:指纹/检查点。
    let mut cause = reason_label.to_string();
    if let Some(fp) = &config.fingerprint {
        cause.push_str(&format!(";指纹 {fp}"));
    }
    if let Some(ckpt) = &config.checkpoint {
        cause.push_str(&format!(";已回滚至 {ckpt}"));
    }

    // 预算内先给骨架留 ~1200 chars,列表部分共享剩余。
    let list_budget = ESCALATION_BRIEF_BUDGET_CHARS.saturating_sub(1200);
    let (passed, passed_dropped) = truncate_list(&config.passed, list_budget / 2);
    let (options, options_dropped) = truncate_list(&config.options, list_budget / 2);

    let mut out = String::new();
    out.push_str(&format!(
        "## [FormaUI Escalation] 任务 #{} 需要人工裁决(退出码 6)\n\n",
        config.task_id
    ));
    out.push_str(&format!("- **触发原因**:{cause}\n"));
    out.push_str(&format!(
        "- **当前消耗**:{}\n",
        format_consumption(config.steps, config.tokens, config.elapsed_secs)
    ));
    let passed_line = if passed.is_empty() {
        "(未提供)".to_string()
    } else {
        let mut line = passed.join("、");
        if passed_dropped > 0 {
            line.push_str(&format!("(…{passed_dropped} 项省略)"));
        }
        line
    };
    out.push_str(&format!("- **已验证通过项**:{passed_line}\n"));
    out.push_str(&format!(
        "- **精确阻塞点**:{}\n",
        config
            .blocking
            .as_deref()
            .map_or("(未提供)".to_string(), |b| clamp_text(b, 200))
    ));
    out.push_str(&format!(
        "- **根因假设**:{}\n",
        config
            .hypothesis
            .as_deref()
            .map_or("(未提供)".to_string(), |h| clamp_text(h, 200))
    ));
    let evidence_line = config
        .evidence
        .as_deref()
        .map_or("(无)".to_string(), std::string::ToString::to_string);
    out.push_str(&format!(
        "- **最小差异与视觉证据**:Diff({})| 证据 {evidence_line}\n",
        config.diff_stat.as_deref().unwrap_or("(未提供)")
    ));
    if options.is_empty() {
        out.push_str("- **建议决策**:(需人工给出决策,见阻塞点)\n");
    } else {
        out.push_str("- **建议决策**:\n");
        for opt in &options {
            out.push_str(&format!("  - [ ] {}\n", clamp_text(opt, 160)));
        }
        if options_dropped > 0 {
            out.push_str(&format!("  - (…{options_dropped} 项省略)\n"));
        }
    }

    // 整体兜底:仍超预算则截尾并标注(骨架首段永不裁)。
    if out.chars().count() > ESCALATION_BRIEF_BUDGET_CHARS {
        out = clamp_text(&out, ESCALATION_BRIEF_BUDGET_CHARS);
        out.push_str("\n(简报超预算已截尾)\n");
    }
    out
}

/// 执行升级简报渲染,产出 (输出文本, [`crate::EXIT_ESCALATION`])。
///
/// # Errors
/// 缺 `--task-id`/`--reason` 或未知 reason ⇒ `FormaError::InvalidOperation`
/// 包装的 [`CliError`](exit 1;参数错不是升级语义)。
pub fn run_escalate(config: &EscalationConfig) -> Result<(String, i32), CliError> {
    if config.task_id.is_empty() {
        return Err(CliError::from(FormaError::InvalidOperation {
            reason: "escalate requires --task-id".to_string(),
        }));
    }
    let Some(reason) = config.reason else {
        return Err(CliError::from(FormaError::InvalidOperation {
            reason: "escalate requires --reason <repeat-fingerprint|budget-exhausted|governance-change|destructive-needs-hitl|reviewer-second-reject>"
                .to_string(),
        }));
    };

    let mut brief_config = config.clone();
    brief_config.reason = Some(reason);
    let brief = render_brief(&brief_config);

    let output = if config.json {
        // 单行 JSON 信封(ai-native §2.4 --json 约定;serde_json 已登记)。
        let envelope = serde_json::json!({
            "task_id": config.task_id,
            "reason": reason.flag(),
            "exit_code": crate::EXIT_ESCALATION,
            "brief": brief,
            "brief_chars": brief.chars().count(),
            "budget_chars": ESCALATION_BRIEF_BUDGET_CHARS,
        });
        format!("{envelope}\n")
    } else {
        brief.clone()
    };

    if let Some(dir) = &config.artifact_dir {
        let path = artifact_path(dir, &config.task_id);
        std::fs::create_dir_all(dir).map_err(|source| {
            CliError::from(FormaError::InvalidOperation {
                reason: format!("artifact dir {} unreachable: {source}", dir.display()),
            })
        })?;
        std::fs::write(&path, brief.as_bytes()).map_err(|source| {
            CliError::from(FormaError::InvalidOperation {
                reason: format!("artifact {} unwritable: {source}", path.display()),
            })
        })?;
    }

    Ok((output, crate::EXIT_ESCALATION))
}

/// 显式路径变体占位(与 agents.rs 同型;M1 暂无文件输入,保留命名一致性)。
#[must_use]
pub fn artifact_path(dir: &Path, task_id: &str) -> std::path::PathBuf {
    dir.join(format!("{task_id}.md"))
}

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used, clippy::expect_used)]
    use super::*;

    fn full_config() -> EscalationConfig {
        EscalationConfig {
            task_id: "TASK-418".to_string(),
            reason: Some(EscalationReason::RepeatFingerprint),
            fingerprint: Some("FORMA_EI02_LOW_CONTRAST".to_string()),
            checkpoint: Some("ckpt-09".to_string()),
            steps: Some(11),
            tokens: Some(42_300),
            elapsed_secs: Some(252),
            passed: vec![
                "arch-lint --mode diff".to_string(),
                "Tier 1 行为单测 14/14".to_string(),
                "4/5 DLP 矩阵".to_string(),
            ],
            blocking: Some("glass_opacity=0.9 下 APCA 实测 Lc 63(红线 ≥75)".to_string()),
            hypothesis: Some("brand.warning 明度过高,Scrim 叠加已达上限".to_string()),
            diff_stat: Some("+34/-8 行,仅 features/workspace-settings".to_string()),
            evidence: Some(".forma/artifacts/run-88/e6_apca.png".to_string()),
            options: vec![
                "下调 brand.warning HCT 明度全局满足 EI-02".to_string(),
                "SurfaceRole 由 Chrome 改为 Elevated".to_string(),
            ],
            json: false,
            artifact_dir: None,
        }
    }

    #[test]
    fn escalate_requires_task_id_and_reason() {
        let mut config = full_config();
        config.task_id = String::new();
        assert_eq!(run_escalate(&config).unwrap_err().code, crate::EXIT_RUNTIME);
        let mut config = full_config();
        config.reason = None;
        assert_eq!(run_escalate(&config).unwrap_err().code, crate::EXIT_RUNTIME);
    }

    #[test]
    fn unknown_reason_rejected_as_runtime_error() {
        assert_eq!(EscalationReason::from_flag("oops"), None);
        assert_eq!(
            EscalationReason::from_flag("governance-change"),
            Some(EscalationReason::GovernanceChange)
        );
    }

    #[test]
    fn brief_contains_all_template_sections() {
        let brief = render_brief(&full_config());
        for section in [
            "任务 #TASK-418 需要人工裁决(退出码 6)",
            "**触发原因**",
            "**当前消耗**",
            "**已验证通过项**",
            "**精确阻塞点**",
            "**根因假设**",
            "**最小差异与视觉证据**",
            "**建议决策**",
        ] {
            assert!(brief.contains(section), "missing: {section}");
        }
        assert!(brief.contains("4m12s"), "elapsed format");
        assert!(brief.contains("Lc 63"));
    }

    #[test]
    fn brief_budget_truncates_lists_not_skeleton() {
        let mut config = full_config();
        config.passed = (0..40)
            .map(|i| format!("通过项-{i:03}-很长的一段验证描述文本"))
            .collect();
        config.options = (0..40)
            .map(|i| format!("选项-{i:03}-很长的一段建议决策文本"))
            .collect();
        let brief = render_brief(&config);
        assert!(
            brief.chars().count() <= ESCALATION_BRIEF_BUDGET_CHARS,
            "brief {} chars over budget",
            brief.chars().count()
        );
        for section in ["**触发原因**", "**精确阻塞点**", "**建议决策**"] {
            assert!(brief.contains(section), "skeleton lost: {section}");
        }
        assert!(brief.contains("项省略"));
    }

    #[test]
    fn escalate_always_exits_with_code_six() {
        let (_, code) = run_escalate(&full_config()).expect("render ok");
        assert_eq!(code, crate::EXIT_ESCALATION);
        assert_eq!(crate::EXIT_ESCALATION, 6);
    }

    #[test]
    fn json_envelope_reports_exit_code_six() {
        let mut config = full_config();
        config.json = true;
        let (out, code) = run_escalate(&config).expect("render ok");
        assert_eq!(code, crate::EXIT_ESCALATION);
        let value: serde_json::Value = serde_json::from_str(out.trim()).expect("valid json");
        assert_eq!(value["exit_code"], 6);
        assert_eq!(value["reason"], "repeat-fingerprint");
        assert_eq!(value["task_id"], "TASK-418");
        assert!(value["brief_chars"].as_u64().unwrap() > 0);
    }

    #[test]
    fn format_elapsed_covers_all_scales() {
        assert_eq!(format_elapsed(18), "18s");
        assert_eq!(format_elapsed(252), "4m12s");
        assert_eq!(format_elapsed(3780), "1h3m");
    }

    #[test]
    fn artifact_path_joins_task_file() {
        assert_eq!(
            artifact_path(Path::new(".forma/artifacts"), "T-1"),
            Path::new(".forma/artifacts/T-1.md")
        );
    }
}
