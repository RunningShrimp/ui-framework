//! `forma audit`:一次运行 EI 人体工学静态审计(详设 `docs/design/PHASE-7-CLI-AUDIT-M1.md`)。
//!
//! 规范锚点:core-engine §6.1(EI-01/02/03/04/08)与 L146 命令族;
//! 审计内核复用 `forma_ax::audit`(AX-M5)。

use forma_ax::audit::audit_with;
use forma_engine::FrameEngine;
use forma_kernel::{FormaError, InsertPos, ReactiveGraph, Role};
use forma_layout::{Dimension, Size, Style};

use crate::inspect::build_scene;

/// 审计配置:目标尺寸下限(规范默认 24px,Coarse 指针档由工具面另行抬高);
/// `matrix = Some("fast")` 走矩阵仿真(ai-native §4.4)。
#[derive(Clone, Debug, PartialEq)]
pub struct AuditConfig {
    /// EI-01 目标尺寸下限(px)。
    pub min_target_px: f32,
    /// 矩阵策略;`Some("fast")` = Pairwise 代表组合,M1 仅接受 `fast`。
    pub matrix: Option<String>,
    /// 矩阵结果输出为 JSON 信封(须与 matrix 同用)。
    pub matrix_json: bool,
    /// K10 审计器自检门:默认形态必须恰好 1 条 EI-01,计数/指纹漂移即红。
    pub gate: bool,
}

impl Default for AuditConfig {
    fn default() -> Self {
        Self {
            min_target_px: 24.0,
            matrix: None,
            matrix_json: false,
            gate: false,
        }
    }
}

/// 单场景审计结果:报告文本 + 结构化违例数(M-2:退出码以违例数为准)。
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct AuditOutcome {
    /// 人类可读报告(text 渲染)。
    pub text: String,
    /// 违例条数(结构化 verdict,与渲染文本解耦)。
    pub violations: usize,
}

/// 校验配置(非法值返回可读错误,供 CLI usage 通道)。
pub fn validate(config: &AuditConfig) -> Result<(), String> {
    if config.min_target_px <= 0.0 {
        return Err("--min-target-px must be positive".to_string());
    }
    if let Some(strategy) = &config.matrix
        && strategy != "fast"
    {
        return Err("--matrix only supports fast (ci/full defer M2)".to_string());
    }
    Ok(())
}

/// 运行一次审计,返回报告文本与结构化违例数。
pub fn run_audit(config: &AuditConfig) -> Result<AuditOutcome, FormaError> {
    let graph = ReactiveGraph::new();
    let mut engine = FrameEngine::new(Size {
        width: 320.0,
        height: 240.0,
    });
    let scene = build_scene(&mut engine, 4)?;
    // 确定性违例源:10×10 的小目标按钮(带名,只触发尺寸类违例)。
    let tiny = engine.tree.create_node();
    engine
        .tree
        .insert_child(scene.root, tiny, InsertPos::Append)?;
    engine.ax.register(tiny, Role::Button, "小按钮")?;
    engine.styles.insert(
        tiny,
        Style {
            size: Size {
                width: Dimension::length(10.0),
                height: Dimension::length(10.0),
            },
            ..Style::default()
        },
    );
    engine.tick(&graph, scene.root)?;

    let report = audit_with(&engine, config.min_target_px);
    let violations = report.violations.len();
    let mut out = format!(
        "audit: {} checked, {} violations\n",
        report.checked, violations
    );
    for violation in &report.violations {
        out.push_str(&format!(
            "- {} @e{}: {}\n",
            violation.invariant, violation.node.index, violation.message
        ));
    }
    if report.violations.is_empty() {
        out = format!("audit: clean ({} checked)\n", report.checked);
    }
    // E8:EI-05/06/07 覆盖状态逐行备案(有实现或书面豁免,不计违例)。
    for status in report.ei_status {
        out.push_str(&format!(
            "ei {} {}: {}\n",
            status.invariant,
            status.state.as_str(),
            status.evidence
        ));
    }
    Ok(AuditOutcome {
        text: out,
        violations,
    })
}

/// 违例时按 ai-native §2.4 返回退出码 3(`ERGONOMIC_INVARIANT_FAIL`),零违例 0。
///
/// M-2 修订(2026-12-13):入参从渲染文本改为结构化违例数。旧实现按
/// `contains(" violations")` 嗅探文本,紧凑 JSON 信封的 `"verdict":"violations"`
/// 不含该子串,导致 `audit --matrix --json` 红判 exit 0。
pub fn exit_code(violations: usize) -> i32 {
    if violations > 0 {
        crate::EXIT_ERGONOMIC
    } else {
        crate::EXIT_OK
    }
}

/// K10 审计器自检门:默认形态的确定性违例源必须恰好产出 1 条 EI-01。
///
/// `forma audit` 默认形态恒有 1 条 EI-01(刻意注入的 10×10 小按钮),直接挂 CI
/// 永红无意义;本门审计的是**审计器本身**——计数漂移(漏报/多报)或指纹漂移
/// (违例不再是 EI-01)都按 exit 3 红判。EI-05/06/07 扩充时须有意识更新本门。
pub fn gate_exit(outcome: &AuditOutcome) -> i32 {
    let ok = outcome.violations == 1 && outcome.text.contains("- EI-01 ");
    if ok {
        crate::EXIT_OK
    } else {
        crate::EXIT_ERGONOMIC
    }
}

#[cfg(test)]
#[allow(clippy::unwrap_used, clippy::expect_used)]
mod tests {
    use super::*;

    #[test]
    fn default_scene_reports_small_target_violation() {
        let outcome = run_audit(&AuditConfig::default()).expect("audit");
        assert!(
            outcome.text.contains("violations"),
            "header: {}",
            outcome.text
        );
        assert!(
            outcome.text.contains("EI-01"),
            "target rule: {}",
            outcome.text
        );
        assert!(outcome.text.contains("@e"), "node anchor: {}", outcome.text);
        assert!(outcome.violations > 0, "structured count must be nonzero");
    }

    #[test]
    fn ei_status_lines_rendered_in_text() {
        // E8-F3:EI-05/06/07 状态三行必须出现在 audit 文本输出。
        let outcome = run_audit(&AuditConfig::default()).expect("audit");
        assert!(
            outcome.text.contains("ei EI-05 implemented"),
            "EI-05 行: {}",
            outcome.text
        );
        assert!(
            outcome.text.contains("ei EI-06 exempted"),
            "EI-06 行: {}",
            outcome.text
        );
        assert!(
            outcome.text.contains("ei EI-07 exempted"),
            "EI-07 行: {}",
            outcome.text
        );
    }

    #[test]
    fn relaxed_floor_passes_the_scene() {
        let config = AuditConfig {
            min_target_px: 8.0,
            matrix: None,
            matrix_json: false,
            gate: false,
        };
        let outcome = run_audit(&config).expect("audit");
        assert!(outcome.text.contains("clean"), "report: {}", outcome.text);
        assert_eq!(outcome.violations, 0, "relaxed floor must be clean");
    }

    #[test]
    fn non_positive_floor_is_rejected() {
        let error = validate(&AuditConfig {
            min_target_px: 0.0,
            matrix: None,
            matrix_json: false,
            gate: false,
        })
        .expect_err("must reject");
        assert!(error.contains("positive"));
    }

    #[test]
    fn matrix_rejects_unknown_strategy() {
        let error = validate(&AuditConfig {
            min_target_px: 24.0,
            matrix: Some("full".to_string()),
            matrix_json: false,
            gate: false,
        })
        .expect_err("must reject");
        assert!(error.contains("--matrix"), "error: {error}");
    }

    #[test]
    fn matrix_accepts_fast() {
        assert!(
            validate(&AuditConfig {
                min_target_px: 24.0,
                matrix: Some("fast".to_string()),
                matrix_json: false,
                gate: false,
            })
            .is_ok()
        );
    }

    #[test]
    fn violation_count_maps_to_exit_three() {
        // M-2 修订:退出码由结构化违例数决定,与渲染措辞解耦。
        assert_eq!(exit_code(0), 0);
        assert_eq!(exit_code(1), crate::EXIT_ERGONOMIC);
        assert_eq!(exit_code(7), crate::EXIT_ERGONOMIC);
    }

    #[test]
    fn gate_exit_is_green_on_default_shape() {
        // K10:默认形态恒 1 条 EI-01,门必须绿;计数/指纹漂移即红(审计器自检)。
        let outcome = run_audit(&AuditConfig {
            gate: true,
            ..AuditConfig::default()
        })
        .expect("audit");
        assert_eq!(outcome.violations, 1, "default shape: {}", outcome.text);
        assert_eq!(gate_exit(&outcome), crate::EXIT_OK);
    }

    #[test]
    fn gate_exit_red_when_expected_violation_drifts() {
        // 漏报(0 条)或多报(2 条)都必须红——门盯的是审计器本身。
        let zero = AuditOutcome {
            text: "clean".to_string(),
            violations: 0,
        };
        let extra = AuditOutcome {
            text: "- EI-01 x\n- EI-01 y\n".to_string(),
            violations: 2,
        };
        assert_eq!(gate_exit(&zero), crate::EXIT_ERGONOMIC);
        assert_eq!(gate_exit(&extra), crate::EXIT_ERGONOMIC);
    }

    #[test]
    fn compact_json_envelope_carries_no_sniffable_violations_word() {
        // M-2 回归锚:紧凑 JSON 不含 " violations" 子串,文本嗅探必漏判
        //(评审附录A重放:--json verdict:violations 却 exit 0)。
        let outcome = crate::audit_matrix::run_matrix_collect().expect("matrix collect");
        assert!(
            !outcome.violations.is_empty(),
            "tiny-button scene must violate"
        );
        let json = outcome.render_json();
        assert!(!json.contains(" violations"), "compact json: {json}");
        assert_eq!(exit_code(outcome.violations.len()), crate::EXIT_ERGONOMIC);
    }
}
