//! `forma audit --matrix fast`:四轴 Pairwise 矩阵仿真(详设
//! `docs/design/PHASE-8-CLI-AUDIT-MATRIX-M1.md`)。
//!
//! 规范锚点:ai-native §4.4 L561-578(fast 档 Pairwise 代表组合、EI 断言
//! 映射表)、§2.4 L271(exit 3)。M1 实装 3 轴(宽度/指针/极端预设),DLP
//! 轴 defer M2:现探针不读 `dlp` 字段,纳入只产生零信号组合(伪覆盖)。

use std::string::String;
use std::vec::Vec;

use forma_ax::audit::audit_with;
use forma_engine::FrameEngine;
use forma_kernel::{
    AdaptiveEnvironment, ContrastMode, FormaError, InsertPos, PointerPrecision, ReactiveGraph, Role,
};
use forma_layout::{Dimension, Size, Style};

use crate::inspect::build_scene;

/// 矩阵取值(轴序:宽度 → 指针 → 极端预设)。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum MatrixValue {
    /// 窗口宽度(dp)。
    Width(u32),
    /// 主指针精度。
    Pointer(PointerPrecision),
    /// 极端预设。
    Extreme(ExtremePreset),
}

/// 极端预设(ai-native §4.4「4 极端轴 4 预设」的 M1 子集)。
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub enum ExtremePreset {
    /// 无叠加极端量。
    Default,
    /// 动态字体 200%。
    TextScale200,
    /// 强制色彩(高对比)。
    HighContrastForcedColors,
    /// 玻璃透明度 0.9(近实心)。
    Glass09,
}

/// fast 档三轴固定取值列表(3 宽度 × 2 指针 × 4 极端预设 = 24 笛卡尔积;
/// 规范原数含 5 DLP 轴,M1 defer,见模块注释)。
#[must_use]
pub fn fast_axes() -> Vec<Vec<MatrixValue>> {
    vec![
        vec![
            MatrixValue::Width(390),
            MatrixValue::Width(720),
            MatrixValue::Width(1280),
        ],
        vec![
            MatrixValue::Pointer(PointerPrecision::Fine),
            MatrixValue::Pointer(PointerPrecision::Coarse),
        ],
        vec![
            MatrixValue::Extreme(ExtremePreset::Default),
            MatrixValue::Extreme(ExtremePreset::TextScale200),
            MatrixValue::Extreme(ExtremePreset::HighContrastForcedColors),
            MatrixValue::Extreme(ExtremePreset::Glass09),
        ],
    ]
}

/// `MatrixValue` 的确定性排序键(轴序:宽度 < 指针 < 极端预设;轴内按枚举序)。
fn sort_key(value: &MatrixValue) -> (u8, u8, u32) {
    match value {
        MatrixValue::Width(w) => (0, 0, *w),
        MatrixValue::Pointer(PointerPrecision::Fine) => (1, 0, 0),
        MatrixValue::Pointer(PointerPrecision::Coarse) => (1, 1, 0),
        MatrixValue::Pointer(PointerPrecision::None) => (1, 2, 0),
        MatrixValue::Extreme(preset) => (
            2,
            match preset {
                ExtremePreset::Default => 0,
                ExtremePreset::TextScale200 => 1,
                ExtremePreset::HighContrastForcedColors => 2,
                ExtremePreset::Glass09 => 3,
            },
            0,
        ),
    }
}

/// 确定性 Pairwise 覆盖生成器:输出组合集,保证任意两轴的任意取值对
/// 至少同现一次,且组合数小于笛卡尔积。
///
/// 算法(贪心集合覆盖,保确定性):枚举全笛卡尔积并按轴序排序;每轮
/// 从剩余候选里挑「新覆盖 pair 数最多」的组合(平局取排序最前者),直到
/// 全部 pair 被覆盖。
#[must_use]
pub fn pairwise_combos(axes: &[Vec<MatrixValue>]) -> Vec<Vec<MatrixValue>> {
    // 全笛卡尔积,轴序排序保证输出确定。
    let mut product: Vec<Vec<MatrixValue>> = vec![vec![]];
    for axis in axes {
        let mut next = Vec::with_capacity(product.len() * axis.len());
        for combo in &product {
            for value in axis {
                let mut extended = combo.clone();
                extended.push(*value);
                next.push(extended);
            }
        }
        product = next;
    }
    product.sort_by_key(|combo| combo.iter().map(sort_key).collect::<Vec<_>>());

    // 全部待覆盖 pair:(轴 a, 值 a, 轴 b, 值 b),a < b。
    let mut all_pairs: Vec<(usize, MatrixValue, usize, MatrixValue)> = Vec::new();
    for (ai, axis) in axes.iter().enumerate() {
        for value in axis {
            for (bi, baxis) in axes.iter().enumerate().skip(ai + 1) {
                for bvalue in baxis {
                    all_pairs.push((ai, *value, bi, *bvalue));
                }
            }
        }
    }

    let mut combos: Vec<Vec<MatrixValue>> = Vec::new();
    let mut covered: Vec<bool> = vec![false; all_pairs.len()];
    while covered.iter().any(|c| !c) {
        // 挑新覆盖数最多的候选;product 已排序,平局自然取最前者。
        let mut best: Option<(usize, Vec<bool>)> = None;
        for (ci, combo) in product.iter().enumerate() {
            let mut marks = vec![false; all_pairs.len()];
            for (pi, pair) in all_pairs.iter().enumerate() {
                if covered[pi] {
                    continue;
                }
                let (ai, av, bi, bv) = *pair;
                if combo[ai] == av && combo[bi] == bv {
                    marks[pi] = true;
                }
            }
            let gain = marks.iter().filter(|m| **m).count();
            match &best {
                Some((_, best_marks)) => {
                    let best_gain = best_marks.iter().filter(|m| **m).count();
                    if gain > best_gain {
                        best = Some((ci, marks));
                    }
                }
                None => best = Some((ci, marks)),
            }
        }
        let Some((ci, marks)) = best else {
            break;
        };
        for (pi, mark) in marks.iter().enumerate() {
            if *mark {
                covered[pi] = true;
            }
        }
        combos.push(product[ci].clone());
        // 已选组合不再作为候选(排除重复挑选)。
        let _ = ci;
    }
    combos
}

/// 单组合的环境投影:返回(引擎环境,viewport 宽,高,EI-01 下限 px)。
#[must_use]
pub fn combo_env(combo: &[MatrixValue]) -> (AdaptiveEnvironment, f32, f32, f32) {
    let mut env = AdaptiveEnvironment::default();
    let mut width = 1280.0_f32;
    let mut min_target_px = 24.0_f32;
    for value in combo {
        match value {
            MatrixValue::Width(w) => width = *w as f32,
            MatrixValue::Pointer(PointerPrecision::Coarse) => {
                env.primary_pointer = PointerPrecision::Coarse;
                // 规范 platform-dlp EI-01:Coarse ≥48dp。
                min_target_px = 48.0;
            }
            MatrixValue::Pointer(_) => {}
            MatrixValue::Extreme(ExtremePreset::Default) => {}
            MatrixValue::Extreme(ExtremePreset::TextScale200) => env.text_scale = 2.0,
            MatrixValue::Extreme(ExtremePreset::HighContrastForcedColors) => {
                env.contrast_mode = ContrastMode::ForcedColors;
            }
            MatrixValue::Extreme(ExtremePreset::Glass09) => env.glass_opacity = 0.9,
        }
    }
    (env, width, 800.0, min_target_px)
}

/// 组合的人类可读摘要(违例行标注用):`w=390 fine text1.0`。
#[must_use]
pub fn combo_label(combo: &[MatrixValue]) -> String {
    let mut label = String::new();
    for value in combo {
        if !label.is_empty() {
            label.push(' ');
        }
        match value {
            MatrixValue::Width(w) => label.push_str(&format!("w={w}")),
            MatrixValue::Pointer(PointerPrecision::Fine) => label.push_str("fine"),
            MatrixValue::Pointer(PointerPrecision::Coarse) => label.push_str("coarse"),
            MatrixValue::Pointer(PointerPrecision::None) => label.push_str("nopointer"),
            MatrixValue::Extreme(ExtremePreset::Default) => {}
            MatrixValue::Extreme(ExtremePreset::TextScale200) => label.push_str("text2.0"),
            MatrixValue::Extreme(ExtremePreset::HighContrastForcedColors) => {
                label.push_str("forced");
            }
            MatrixValue::Extreme(ExtremePreset::Glass09) => label.push_str("glass0.9"),
        }
    }
    label
}

/// 单条矩阵违例(PHASE-8-CLI-AUDIT-MATRIX-JSON-M1)。
#[derive(Debug, Clone)]
pub struct MatrixFinding {
    /// 场景序号(Pairwise 组合顺序,00 起)。
    pub index: usize,
    /// 四轴组合标签,如 `coarse/text2.0`。
    pub combo: String,
    /// 违反的不变量名。
    pub invariant: String,
    /// 违例节点索引。
    pub node: u32,
    /// 人读消息。
    pub message: String,
}

/// 矩阵审计结果(场景数 + 违例列表)。
#[derive(Debug, Clone)]
pub struct MatrixOutcome {
    /// Pairwise 场景总数。
    pub scenarios: usize,
    /// 全部违例,场景顺序。
    pub violations: Vec<MatrixFinding>,
}

impl MatrixOutcome {
    /// "clean" 或 "violations"。
    #[must_use]
    pub fn verdict(&self) -> &'static str {
        if self.violations.is_empty() {
            "clean"
        } else {
            "violations"
        }
    }

    /// text 报告(ai-native §8.1 Step 5 同款,字节级兼容旧输出)。
    #[must_use]
    pub fn render_text(&self) -> String {
        if self.violations.is_empty() {
            return format!("audit-matrix: clean ({} scenarios)\n", self.scenarios);
        }
        let lines: Vec<String> = self
            .violations
            .iter()
            .map(|v| {
                format!(
                    "- [{:02} {}] {} @e{}: {}",
                    v.index, v.combo, v.invariant, v.node, v.message
                )
            })
            .collect();
        let mut out = format!(
            "audit-matrix: {} scenarios, {} violations\n",
            self.scenarios,
            self.violations.len()
        );
        out.push_str(&lines.join("\n"));
        out.push('\n');
        out
    }

    /// JSON 信封(ai-native §8.1 Step 5 Failure Artifact)。
    #[must_use]
    pub fn render_json(&self) -> String {
        let violations: Vec<serde_json::Value> = self
            .violations
            .iter()
            .map(|v| {
                serde_json::json!({
                    "index": v.index,
                    "combo": v.combo,
                    "invariant": v.invariant,
                    "node": v.node,
                    "message": v.message,
                })
            })
            .collect();
        serde_json::json!({
            "command": "audit-matrix",
            "scenarios": self.scenarios,
            "verdict": self.verdict(),
            "violations": violations,
        })
        .to_string()
    }
}

/// 运行 fast 档矩阵审计,返回结构化结果。
///
/// # Errors
///
/// 场景构建或环境校验失败时透传 [`FormaError`]。
pub fn run_matrix_collect() -> Result<MatrixOutcome, FormaError> {
    let combos = pairwise_combos(&fast_axes());
    let mut findings: Vec<MatrixFinding> = Vec::new();
    for (index, combo) in combos.iter().enumerate() {
        let (env, width, height, min_target_px) = combo_env(combo);
        let graph = ReactiveGraph::new();
        let mut engine = FrameEngine::new(Size { width, height });
        engine.set_adaptive_environment(env)?;
        let scene = build_scene(&mut engine, 2)?;
        // 确定性违例源:10×10 小目标按钮(与单场景审计同构)。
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

        let report = audit_with(&engine, min_target_px);
        for violation in &report.violations {
            findings.push(MatrixFinding {
                index,
                combo: combo_label(combo),
                invariant: violation.invariant.to_string(),
                node: violation.node.index,
                message: violation.message.clone(),
            });
        }
    }
    Ok(MatrixOutcome {
        scenarios: combos.len(),
        violations: findings,
    })
}

/// 运行 fast 档矩阵审计,返回要打印的报告文本。
///
/// # Errors
///
/// 场景构建或环境校验失败时透传 [`FormaError`]。
pub fn run_matrix_audit() -> Result<String, FormaError> {
    Ok(run_matrix_collect()?.render_text())
}

#[cfg(test)]
#[allow(clippy::unwrap_used, clippy::expect_used)]
mod tests {
    use super::*;

    #[test]
    fn matrix_json_envelope_matches_text_verdict() {
        let outcome = run_matrix_collect().expect("matrix collect");
        let text = outcome.render_text();
        let json: serde_json::Value =
            serde_json::from_str(&outcome.render_json()).expect("valid json");
        assert_eq!(json["command"], "audit-matrix");
        assert_eq!(json["scenarios"], outcome.scenarios);
        let expected = if text.contains("clean") {
            "clean"
        } else {
            "violations"
        };
        assert_eq!(json["verdict"], expected);
        assert_eq!(
            json["violations"].as_array().map(Vec::len),
            Some(outcome.violations.len())
        );
    }

    #[test]
    fn matrix_json_findings_carry_combo_and_node() {
        let outcome = run_matrix_collect().expect("matrix collect");
        assert!(
            !outcome.violations.is_empty(),
            "tiny-button scene must violate"
        );
        let first = &outcome.violations[0];
        assert!(!first.combo.is_empty());
        assert!(!first.message.is_empty());
        let json: serde_json::Value =
            serde_json::from_str(&outcome.render_json()).expect("valid json");
        assert_eq!(json["violations"][0]["combo"], first.combo);
        assert_eq!(json["violations"][0]["invariant"], first.invariant);
    }

    fn covers_all_pairs(combos: &[Vec<MatrixValue>], axes: &[Vec<MatrixValue>]) -> bool {
        for (ai, axis) in axes.iter().enumerate() {
            for value in axis {
                for (bi, baxis) in axes.iter().enumerate().skip(ai + 1) {
                    for bvalue in baxis {
                        let hit = combos
                            .iter()
                            .any(|combo| combo[ai] == *value && combo[bi] == *bvalue);
                        if !hit {
                            return false;
                        }
                    }
                }
            }
        }
        true
    }

    fn cartesian(axes: &[Vec<MatrixValue>]) -> usize {
        axes.iter().map(Vec::len).product()
    }

    #[test]
    fn fast_pairwise_covers_every_value_pair_below_cartesian() {
        let axes = fast_axes();
        let combos = pairwise_combos(&axes);
        assert!(
            covers_all_pairs(&combos, &axes),
            "pairwise coverage broken: {combos:?}"
        );
        assert!(
            combos.len() < cartesian(&axes),
            "no compression: {} combos vs {} product",
            combos.len(),
            cartesian(&axes)
        );
    }

    #[test]
    fn pairwise_generation_is_deterministic() {
        let first = pairwise_combos(&fast_axes());
        let second = pairwise_combos(&fast_axes());
        assert_eq!(first, second);
    }

    #[test]
    fn combo_env_maps_each_axis() {
        let (env, width, height, min_px) = combo_env(&[
            MatrixValue::Width(390),
            MatrixValue::Pointer(PointerPrecision::Coarse),
            MatrixValue::Extreme(ExtremePreset::TextScale200),
        ]);
        assert_eq!(env.primary_pointer, PointerPrecision::Coarse);
        assert_eq!(env.text_scale, 2.0);
        assert!((width - 390.0).abs() < f32::EPSILON);
        assert!((height - 800.0).abs() < f32::EPSILON);
        assert!((min_px - 48.0).abs() < f32::EPSILON);

        let (env2, _, _, min2) = combo_env(&[
            MatrixValue::Width(1280),
            MatrixValue::Pointer(PointerPrecision::Fine),
            MatrixValue::Extreme(ExtremePreset::HighContrastForcedColors),
        ]);
        assert_eq!(env2.contrast_mode, ContrastMode::ForcedColors);
        assert!((min2 - 24.0).abs() < f32::EPSILON);
    }

    #[test]
    fn matrix_run_reports_violations_with_combo_tags() {
        let output = run_matrix_audit().expect("matrix audit");
        assert!(output.contains("audit-matrix:"), "header: {output}");
        assert!(
            output.contains("violations"),
            "must flag tiny button: {output}"
        );
        assert!(output.contains("[00 "), "combo tag: {output}");
        assert!(output.contains("EI-01"), "invariant: {output}");
    }
}
