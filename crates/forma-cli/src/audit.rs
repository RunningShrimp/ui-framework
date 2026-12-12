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
}

impl Default for AuditConfig {
    fn default() -> Self {
        Self {
            min_target_px: 24.0,
            matrix: None,
            matrix_json: false,
        }
    }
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

/// 运行一次审计,返回要打印的报告文本。
pub fn run_audit(config: &AuditConfig) -> Result<String, FormaError> {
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
    let mut out = format!(
        "audit: {} checked, {} violations\n",
        report.checked,
        report.violations.len()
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
    Ok(out)
}

/// 违例时按 ai-native §2.4 返回退出码 3(`ERGONOMIC_INVARIANT_FAIL`),零违例 0。
pub fn exit_code(output: &str) -> i32 {
    if output.contains(" violations") {
        crate::EXIT_ERGONOMIC
    } else {
        crate::EXIT_OK
    }
}

#[cfg(test)]
#[allow(clippy::unwrap_used, clippy::expect_used)]
mod tests {
    use super::*;

    #[test]
    fn default_scene_reports_small_target_violation() {
        let output = run_audit(&AuditConfig::default()).expect("audit");
        assert!(output.contains("violations"), "header: {output}");
        assert!(output.contains("EI-01"), "target rule: {output}");
        assert!(output.contains("@e"), "node anchor: {output}");
    }

    #[test]
    fn relaxed_floor_passes_the_scene() {
        let config = AuditConfig {
            min_target_px: 8.0,
            matrix: None,
            matrix_json: false,
        };
        let output = run_audit(&config).expect("audit");
        assert!(output.contains("clean"), "report: {output}");
    }

    #[test]
    fn non_positive_floor_is_rejected() {
        let error = validate(&AuditConfig {
            min_target_px: 0.0,
            matrix: None,
            matrix_json: false,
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
            })
            .is_ok()
        );
    }

    #[test]
    fn violation_output_maps_to_exit_three() {
        assert_eq!(exit_code("audit: 5 checked, 1 violations\n"), 3);
        assert_eq!(exit_code("audit: clean (5 checked)\n"), 0);
    }
}
