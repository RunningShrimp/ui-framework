//! `forma metrics triage`:ai-native §6.3 元环异常分诊矩阵的确定性落地
//! (详设 `docs/design/PHASE-8-META-TRIAGE-M1.md`)。
//!
//! 把 §6.3 五行「指标异常信号 → 优先根因假设 → 元环确定性修正动作」
//! 矩阵机器化:信号由编排器/人工观测传入,本命令只做确定性查表与
//! 动作展开,不采集指标(采集属 `forma metrics report`)。

use forma_kernel::FormaError;

use crate::CliError;

/// §6.3 分诊信号(ai-native 六指标异常观测的枚举化)。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum TriageSignal {
    /// `DER` 缺陷逃逸率上升。
    DerUp,
    /// 过约束:`HCE` 转负 / 步数与 Token 骤增 / 人工覆写率 > 15%。
    OverConstraint,
    /// `Pass@1` 下降但 `TRR` 稳定。
    Pass1DownTrrStable,
    /// `VT` 验证税上升但 `TRR` 很高。
    VtUpTrrHigh,
    /// 14 天翻修率(`Churn`)上升。
    ChurnUp,
}

impl TriageSignal {
    /// CLI 旗标名(kebab-case)。
    #[must_use]
    pub fn flag(self) -> &'static str {
        match self {
            Self::DerUp => "der-up",
            Self::OverConstraint => "over-constraint",
            Self::Pass1DownTrrStable => "pass1-down-trr-stable",
            Self::VtUpTrrHigh => "vt-up-trr-high",
            Self::ChurnUp => "churn-up",
        }
    }

    /// 人读信号名(§6.3 第一列)。
    #[must_use]
    pub fn label(self) -> &'static str {
        match self {
            Self::DerUp => "DER(缺陷逃逸率)上升",
            Self::OverConstraint => "过约束(HCE 转负/步数 Token 骤增/人工覆写率 > 15%)",
            Self::Pass1DownTrrStable => "Pass@1 下降但 TRR 稳定",
            Self::VtUpTrrHigh => "VT(验证税)上升但 TRR 很高",
            Self::ChurnUp => "Churn(14 天翻修率)上升",
        }
    }

    /// 从旗标名解析;未知值返回 `None`(调用方转 exit 1)。
    #[must_use]
    pub fn from_flag(flag: &str) -> Option<Self> {
        match flag {
            "der-up" => Some(Self::DerUp),
            "over-constraint" => Some(Self::OverConstraint),
            "pass1-down-trr-stable" => Some(Self::Pass1DownTrrStable),
            "vt-up-trr-high" => Some(Self::VtUpTrrHigh),
            "churn-up" => Some(Self::ChurnUp),
            _ => None,
        }
    }
}

/// 一行分诊矩阵:根因假设 + 确定性修正动作清单。
#[derive(Debug, Clone, PartialEq)]
pub struct TriageEntry {
    /// 优先根因分诊假设(§6.3 第二列)。
    pub hypothesis: &'static str,
    /// 元环确定性修正动作,按执行顺序(§6.3 第三列)。
    pub actions: &'static [&'static str],
}

/// §6.3 矩阵确定性查表:信号 → 根因假设 + 修正动作。
/// 表体逐行对齐规范;改表须先改规范并走 ADR。
#[must_use]
pub fn triage(signal: TriageSignal) -> TriageEntry {
    match signal {
        TriageSignal::DerUp => TriageEntry {
            hypothesis: "存在未被现有门禁覆盖的缺陷类别(如极端字号/IME 边界)",
            actions: &[
                "48 小时内沉淀 1 条 forma-test 行为回归用例",
                "若可静态化则新增 1 条 forma-arch-lint 规则",
                "更新对应包 SKILL.md 反例(禁止只往 AGENTS.md 贴自然语言警告)",
            ],
        },
        TriageSignal::OverConstraint => TriageEntry {
            hypothesis: "过约束:某条 Lint 规则误报率过高或复杂度阈值过低,阻滞合理重构",
            actions: &[
                "元环标红高误报规则",
                "放宽阈值、降级为 Warn 或直接移除",
                "用 FormaBench-50 验证 HCE 恢复正增益",
            ],
        },
        TriageSignal::Pass1DownTrrStable => TriageEntry {
            hypothesis: "内环诊断报错文案晦涩、本地 llms-local.txt 与新 API 漂移,或切片过大导致上下文稀释",
            actions: &[
                "审计高频重试 fingerprint",
                "重写对应错误 suggested_patch 文案",
                "运行 forma docs --llms-txt --verify-sync",
                "拆分超大视图文件",
            ],
        },
        TriageSignal::VtUpTrrHigh => TriageEntry {
            hypothesis: "PR 改动面过大(跨多个垂直切片)或人工审阅缺乏一目了然的行为证据",
            actions: &[
                "收紧单任务切片范围约束(建议单 PR ≤ 1 个主切片)",
                "增强 PR 自动摘要(嵌关键 DLP 裁剪对比图与 EI 检查绿标表)",
            ],
        },
        TriageSignal::ChurnUp => TriageEntry {
            hypothesis: "Doer 满足了测试但遗漏隐性业务契约,或切片 API 设计不清晰",
            actions: &[
                "强化需求规格的验收行为条款",
                "在独立 Reviewer 检查清单中补充契约一致性核验项",
            ],
        },
    }
}

/// `forma metrics triage` 配置。
#[derive(Debug, Clone, Default, PartialEq)]
pub struct TriageConfig {
    /// 分诊信号(必填;`Default` 仅满足结构体派生,执行前必校验)。
    pub signal: Option<TriageSignal>,
    /// 输出单行 JSON 信封而非 Markdown。
    pub json: bool,
    /// 外部证据文件路径(缺省 docs/evidence/external.json;只回显评级,不参与判定)。
    pub external_evidence: Option<std::path::PathBuf>,
}

/// 渲染分诊报告(Markdown)。
#[must_use]
pub fn render_md(signal: TriageSignal, entry: &TriageEntry) -> String {
    let mut out = format!("## [FormaUI Triage] {}(ai-native §6.3)\n\n", signal.label());
    out.push_str(&format!("- **根因假设**:{}\n", entry.hypothesis));
    out.push_str("- **确定性修正动作**:\n");
    for (i, action) in entry.actions.iter().enumerate() {
        out.push_str(&format!("  {}. {}\n", i + 1, action));
    }
    out
}

/// 渲染单行 JSON 信封。
#[must_use]
pub fn render_json(signal: TriageSignal, entry: &TriageEntry) -> String {
    let actions = entry
        .actions
        .iter()
        .map(|a| format!("\"{a}\""))
        .collect::<Vec<_>>()
        .join(",");
    format!(
        "{{\"signal\":\"{}\",\"label\":\"{}\",\"hypothesis\":\"{}\",\"actions\":[{}]}}",
        signal.flag(),
        signal.label(),
        entry.hypothesis,
        actions
    )
}

/// 执行分诊:缺信号 ⇒ 参数错(exit 1);成功恒 exit 0。
///
/// # Errors
/// 缺 `--signal` ⇒ `FormaError::InvalidOperation` 包装的
/// [`CliError`](exit 1)。
pub fn run_triage(config: &TriageConfig) -> Result<(String, i32), CliError> {
    let Some(signal) = config.signal else {
        return Err(CliError::from(FormaError::InvalidOperation {
            reason: "metrics triage requires --signal".to_string(),
        }));
    };
    let entry = triage(signal);
    // 外部证据评级只回显(ai-native §6:证据行让人看到 unknown 从哪来),不改变判定。
    let evidence_path = config
        .external_evidence
        .clone()
        .unwrap_or_else(|| std::path::PathBuf::from(crate::metrics::DEFAULT_EXTERNAL_EVIDENCE));
    let evidence_flag = crate::metrics::evidence_check(&evidence_path)
        .map(crate::metrics::EvidenceStatus::flag)
        .unwrap_or("evidence-absent");
    let output = if config.json {
        render_json(signal, &entry).replace("}", &format!(",\"external\":\"{evidence_flag}\"}}"))
    } else {
        format!(
            "{}\n- **External evidence**: {}\n",
            render_md(signal, &entry),
            evidence_flag
        )
    };
    Ok((output, 0))
}

#[cfg(test)]
#[allow(clippy::unwrap_used, clippy::expect_used)]
mod tests {
    use super::*;

    #[test]
    fn matrix_covers_all_five_signals_with_actions() {
        for signal in [
            TriageSignal::DerUp,
            TriageSignal::OverConstraint,
            TriageSignal::Pass1DownTrrStable,
            TriageSignal::VtUpTrrHigh,
            TriageSignal::ChurnUp,
        ] {
            let entry = triage(signal);
            assert!(!entry.hypothesis.is_empty(), "{} hypothesis", signal.flag());
            assert!(
                !entry.actions.is_empty(),
                "{} must list deterministic actions",
                signal.flag()
            );
        }
    }

    #[test]
    fn der_up_demands_escape_to_gate_within_48h() {
        let entry = triage(TriageSignal::DerUp);
        assert!(entry.actions[0].contains("48 小时"));
        assert!(entry.actions[2].contains("SKILL.md"));
        assert!(entry.actions[2].contains("禁止只往 AGENTS.md"));
    }

    #[test]
    fn over_constraint_verifies_hce_recovery_via_bench() {
        let entry = triage(TriageSignal::OverConstraint);
        assert!(entry.actions[1].contains("Warn"));
        assert!(entry.actions[2].contains("FormaBench-50"));
    }

    #[test]
    fn flag_roundtrips() {
        for signal in [
            TriageSignal::DerUp,
            TriageSignal::OverConstraint,
            TriageSignal::Pass1DownTrrStable,
            TriageSignal::VtUpTrrHigh,
            TriageSignal::ChurnUp,
        ] {
            assert_eq!(TriageSignal::from_flag(signal.flag()), Some(signal));
        }
        assert_eq!(TriageSignal::from_flag("nope"), None);
    }

    #[test]
    fn md_renders_signal_hypothesis_and_numbered_actions() {
        let entry = triage(TriageSignal::VtUpTrrHigh);
        let md = render_md(TriageSignal::VtUpTrrHigh, &entry);
        assert!(md.contains("[FormaUI Triage]"));
        assert!(md.contains("VT(验证税)"));
        assert!(md.contains("1. 收紧单任务切片"));
    }

    #[test]
    fn json_envelope_carries_all_fields() {
        let entry = triage(TriageSignal::ChurnUp);
        let json = render_json(TriageSignal::ChurnUp, &entry);
        let value: serde_json::Value = serde_json::from_str(&json).expect("valid json");
        assert_eq!(value["signal"], "churn-up");
        assert_eq!(value["actions"].as_array().map(Vec::len), Some(2));
    }

    #[test]
    fn missing_signal_is_usage_error_not_triage() {
        let err = run_triage(&TriageConfig::default()).expect_err("usage error");
        assert_eq!(err.code, 1);
        assert!(err.message.contains("--signal"));
    }

    #[test]
    fn run_triage_exits_zero_on_success() {
        let config = TriageConfig {
            signal: Some(TriageSignal::DerUp),
            json: false,
            external_evidence: None,
        };
        let (output, code) = run_triage(&config).expect("success");
        assert_eq!(code, 0);
        assert!(output.contains("48 小时"));
    }

    #[test]
    fn run_triage_embeds_external_evidence_flag() {
        let dir = std::env::temp_dir().join(format!(
            "forma-triage-ev-{}-{}",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
        let path = dir.join("external.json");
        crate::metrics::evidence_init(&path).expect("init");
        let config_md = TriageConfig {
            signal: Some(TriageSignal::ChurnUp),
            json: false,
            external_evidence: Some(path.clone()),
        };
        let (md, code) = run_triage(&config_md).expect("success");
        assert_eq!(code, 0);
        assert!(
            md.contains("- **External evidence**: evidence-baseline-partial"),
            "{md}"
        );
        let config_json = TriageConfig {
            signal: Some(TriageSignal::ChurnUp),
            json: true,
            external_evidence: Some(path),
        };
        let (json, _) = run_triage(&config_json).expect("success");
        assert!(
            json.contains("\"external\":\"evidence-baseline-partial\""),
            "{json}"
        );
    }
}
