//! FormaBench-50 回归用例集注册表(ai-native §6.2/§8.3 Phase 4)。
//!
//! M1 只承载"注册表 + 加载/校验":50 条用例的静态契约
//! (`formabench/suite.json`)与确定性校验;用例执行面留给
//! FormaBench 引擎后续里程碑(详设 `docs/design/PHASE-8-FORMABENCH-SUITE-M1.md`)。

use std::path::Path;

use forma_ax::audit::audit_with;
use forma_engine::FrameEngine;
use forma_kernel::{FormaError, InsertPos, ReactiveGraph, Role};
use forma_layout::{Dimension, Size, Style};
use serde::Deserialize;

use crate::CliError;
use crate::inspect::build_scene;

/// 规范要求的用例总数(FormaBench-50 的 50)。
pub const SUITE_SIZE: usize = 50;
/// 缺省注册表路径(相对仓库根)。
pub const DEFAULT_SUITE_PATH: &str = "formabench/suite.json";

/// `bench-suite` 配置:缺省(无 `--validate`/`--run`)走 M1 校验语义。
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct BenchSuiteConfig {
    /// 显式注册表路径;`None` = [`DEFAULT_SUITE_PATH`]。
    pub path: Option<std::path::PathBuf>,
    /// 校验模式(M1 语义,exit 0/2)。
    pub validate: bool,
    /// 执行模式(M2 语义,exit 0/2/3;与 `validate` 互斥,解析层拒绝)。
    pub run: bool,
    /// `--run` 执行子集过滤。
    pub filter: RunFilter,
}

/// 单条用例。
#[derive(Clone, Debug, PartialEq, Eq, Deserialize)]
pub struct SuiteCase {
    /// 用例号(全局唯一,形如 `FB-01`)。
    pub id: String,
    /// 所属垂直切片。
    pub slice: String,
    /// 测试金字塔层(1|2|3)。
    pub tier: u8,
    /// 复现种子(§4.5 复现命令含 `--seed`;禁止 0)。
    pub seed: u64,
    /// 关联的 `EI-01..EI-08` 断言器。
    pub invariants: Vec<String>,
}

/// 注册表。
#[derive(Clone, Debug, PartialEq, Eq, Deserialize)]
pub struct SuiteManifest {
    /// 形制版本。
    pub version: u32,
    /// 套件名。
    pub name: String,
    /// 用例列表。
    pub cases: Vec<SuiteCase>,
}

/// 加载并反序列化注册表;I/O 或 JSON 非法都是运行期错误(exit 1)。
pub fn load_suite(path: &Path) -> Result<SuiteManifest, CliError> {
    let bytes = std::fs::read(path).map_err(|error| {
        CliError::runtime(format!("cannot read suite {}: {error}", path.display()))
    })?;
    serde_json::from_slice(&bytes).map_err(|error| {
        CliError::runtime(format!("cannot parse suite {}: {error}", path.display()))
    })
}

/// 确定性校验:返回逐条人读违例文案(空 = 通过)。
pub fn validate(manifest: &SuiteManifest) -> Vec<String> {
    let mut errors = Vec::new();
    if manifest.cases.len() != SUITE_SIZE {
        errors.push(format!(
            "case count {} != {SUITE_SIZE}",
            manifest.cases.len()
        ));
    }
    let mut seen: Vec<&str> = Vec::new();
    for case in &manifest.cases {
        if case.id.is_empty() {
            errors.push("empty case id".to_string());
        } else if seen.contains(&case.id.as_str()) {
            errors.push(format!("duplicate case id {}", case.id));
        } else {
            seen.push(case.id.as_str());
        }
        if !(1..=3).contains(&case.tier) {
            errors.push(format!("case {} has invalid tier {}", case.id, case.tier));
        }
        if case.seed == 0 {
            errors.push(format!("case {} has zero seed", case.id));
        }
        if case.slice.is_empty() {
            errors.push(format!("case {} has empty slice", case.id));
        }
        for invariant in &case.invariants {
            if !is_known_invariant(invariant) {
                errors.push(format!(
                    "case {} has unknown invariant {invariant}",
                    case.id
                ));
            }
        }
    }
    errors
}

/// `EI-01..EI-08` 白名单(§4.4 断言器全集)。
fn is_known_invariant(invariant: &str) -> bool {
    invariant.len() == 5
        && invariant.starts_with("EI-0")
        && invariant.as_bytes()[4].is_ascii_digit()
        && invariant.as_bytes()[4] != b'0'
        && invariant.as_bytes()[4] < b'9'
}

/// 校验入口:返回单行 JSON 摘要与退出码(0 通过 / 2 契约违例)。
pub fn run_suite_validate(path: &Path) -> Result<(String, i32), CliError> {
    let manifest = load_suite(path)?;
    let errors = validate(&manifest);
    let valid = errors.is_empty();
    let items: Vec<String> = errors
        .iter()
        .map(|error| format!("\"{}\"", escape_json(error)))
        .collect();
    let errors_json = if items.is_empty() {
        "[]".to_string()
    } else {
        format!("[{}]", items.join(","))
    };
    let summary = format!(
        "{{\"suite\":\"{}\",\"cases\":{},\"valid\":{},\"errors\":{errors_json}}}",
        manifest.name,
        manifest.cases.len(),
        valid
    );
    let code = if valid { 0 } else { 2 };
    Ok((summary, code))
}

/// JSON 字符串转义(引号/反斜杠/控制字符)。
fn escape_json(value: &str) -> String {
    let mut out = String::with_capacity(value.len());
    for ch in value.chars() {
        match ch {
            '"' => out.push_str("\\\""),
            '\\' => out.push_str("\\\\"),
            '\n' => out.push_str("\\n"),
            '\r' => out.push_str("\\r"),
            '\t' => out.push_str("\\t"),
            c if (c as u32) < 0x20 => out.push_str(&format!("\\u{:04x}", c as u32)),
            c => out.push(c),
        }
    }
    out
}

/// `--run` 的执行子集过滤(交集语义)。
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct RunFilter {
    /// 精确用例号(如 `FB-07`)。
    pub id: Option<String>,
    /// 切片名精确匹配。
    pub slice: Option<String>,
    /// 金字塔层。
    pub tier: Option<u8>,
}

impl RunFilter {
    fn matches(&self, case: &SuiteCase) -> bool {
        self.id.as_ref().is_none_or(|v| v == &case.id)
            && self.slice.as_ref().is_none_or(|v| v == &case.slice)
            && self.tier.is_none_or(|v| v == case.tier)
    }
}

/// 单条用例的执行结果。
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct CaseOutcome {
    /// 用例号。
    pub id: String,
    /// 声明不变量中实际触发违例的那些(空 = 通过)。
    pub violations: Vec<String>,
}

impl CaseOutcome {
    /// 触发违例为空即通过。
    pub fn pass(&self) -> bool {
        self.violations.is_empty()
    }
}

/// 执行单条用例:确定性场景(seed 复现)→ 真实帧循环 → EI 断言器。
///
/// `violation_injection` 为负向对照专用:注入 10×10 小目标,验证探针可失败。
pub fn run_case(case: &SuiteCase, violation_injection: bool) -> Result<CaseOutcome, FormaError> {
    let mut engine = FrameEngine::new(Size {
        width: 320.0,
        height: 240.0,
    });
    let scene = build_scene(&mut engine, 3 + (case.seed % 5) as usize)?;
    let button = engine.tree.create_node();
    engine
        .tree
        .insert_child(scene.list, button, InsertPos::Append)?;
    engine.ax.register(button, Role::Button, "示例按钮")?;
    let size = if violation_injection { 10.0 } else { 48.0 };
    engine.styles.insert(
        button,
        Style {
            size: Size {
                width: Dimension::length(size),
                height: Dimension::length(size),
            },
            ..Style::default()
        },
    );
    engine.tick(&ReactiveGraph::new(), scene.root)?;

    let report = audit_with(&engine, 24.0);
    let violations = report
        .violations
        .iter()
        .filter(|v| case.invariants.contains(&v.invariant.to_string()))
        .map(|v| v.invariant.to_string())
        .collect();
    Ok(CaseOutcome {
        id: case.id.clone(),
        violations,
    })
}

/// `--run` 入口:先按 M1 六规则校验(违例 exit 2 不执行),再逐用例执行。
///
/// 退出码:0 全过 / 2 套件校验违例 / 3 任一用例不变量违例(§2.4
/// `ERGONOMIC_INVARIANT_FAIL`)。
pub fn run_suite_run(path: &Path, filter: &RunFilter) -> Result<(String, i32), CliError> {
    let manifest = load_suite(path)?;
    let errors = validate(&manifest);
    if !errors.is_empty() {
        let items: Vec<String> = errors
            .iter()
            .map(|error| format!("\"{}\"", escape_json(error)))
            .collect();
        let summary = format!(
            "{{\"suite\":\"{}\",\"valid\":false,\"errors\":[{}]}}",
            manifest.name,
            items.join(",")
        );
        return Ok((summary, 2));
    }
    let mut outcomes = Vec::new();
    for case in &manifest.cases {
        if filter.matches(case) {
            outcomes.push(run_case(case, false)?);
        }
    }
    let passed = outcomes.iter().filter(|o| o.pass()).count();
    let failed = outcomes.len() - passed;
    let items: Vec<String> = outcomes
        .iter()
        .map(|o| {
            let violations: Vec<String> = o.violations.iter().map(|v| format!("\"{v}\"")).collect();
            format!(
                "{{\"id\":\"{}\",\"violations\":[{}]}}",
                o.id,
                violations.join(",")
            )
        })
        .collect();
    let summary = format!(
        "{{\"suite\":\"{}\",\"ran\":{},\"passed\":{},\"failed\":{},\"cases\":[{}]}}",
        manifest.name,
        outcomes.len(),
        passed,
        failed,
        items.join(",")
    );
    let code = if failed == 0 { 0 } else { 3 };
    Ok((summary, code))
}

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used, clippy::expect_used)]

    use super::*;
    use serde_json::json;
    use std::path::PathBuf;

    fn tempdir(tag: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!("forma-suite-{tag}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        dir
    }

    fn write_suite(dir: &Path, value: serde_json::Value) -> PathBuf {
        let path = dir.join("suite.json");
        std::fs::write(&path, serde_json::to_string(&value).unwrap()).unwrap();
        path
    }

    fn case_json(i: usize) -> serde_json::Value {
        json!({
            "id": format!("FB-{i:02}"),
            "slice": "kernel",
            "tier": (i % 3) + 1,
            "seed": i as u64,
            "invariants": ["EI-01"],
        })
    }

    fn suite_of(count: usize) -> serde_json::Value {
        json!({
            "version": 1,
            "name": "formabench-50",
            "cases": (1..=count).map(case_json).collect::<Vec<_>>(),
        })
    }

    #[test]
    fn valid_suite_of_50_passes_with_exit_0() {
        let dir = tempdir("valid");
        let path = write_suite(&dir, suite_of(50));
        let manifest = load_suite(&path).unwrap();
        assert_eq!(validate(&manifest), Vec::<String>::new());
        let (summary, code) = run_suite_validate(&path).unwrap();
        assert_eq!(code, 0);
        assert!(summary.contains(r#""valid":true"#));
        assert!(summary.contains(r#""cases":50"#));
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn forty_nine_cases_fail_with_case_count_error() {
        let dir = tempdir("count");
        let path = write_suite(&dir, suite_of(49));
        let manifest = load_suite(&path).unwrap();
        let errors = validate(&manifest);
        assert_eq!(errors.len(), 1);
        assert_eq!(errors[0], "case count 49 != 50");
        assert_eq!(run_suite_validate(&path).unwrap().1, 2);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn duplicate_case_id_is_reported() {
        let dir = tempdir("dup");
        let mut cases: Vec<serde_json::Value> = (1..=49).map(case_json).collect();
        cases.insert(0, case_json(1));
        let path = write_suite(
            &dir,
            json!({"version":1,"name":"formabench-50","cases":cases}),
        );
        let manifest = load_suite(&path).unwrap();
        let errors = validate(&manifest);
        assert!(errors.contains(&"duplicate case id FB-01".to_string()));
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn invalid_tier_is_reported() {
        let dir = tempdir("tier");
        let mut value = suite_of(50);
        value["cases"][7]["tier"] = json!(4);
        let path = write_suite(&dir, value);
        let manifest = load_suite(&path).unwrap();
        let errors = validate(&manifest);
        assert!(
            errors
                .iter()
                .any(|error| error.contains("invalid tier 4") && error.contains("FB-08"))
        );
        assert_eq!(run_suite_validate(&path).unwrap().1, 2);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn zero_seed_is_reported() {
        let dir = tempdir("seed");
        let mut value = suite_of(50);
        value["cases"][2]["seed"] = json!(0);
        let path = write_suite(&dir, value);
        let manifest = load_suite(&path).unwrap();
        assert!(
            validate(&manifest)
                .iter()
                .any(|error| error.contains("zero seed") && error.contains("FB-03"))
        );
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn malformed_json_is_runtime_error() {
        let dir = tempdir("badjson");
        let path = dir.join("suite.json");
        std::fs::write(&path, "not json").unwrap();
        let error = load_suite(&path).unwrap_err();
        assert!(error.message.contains("cannot parse suite"));
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn unknown_invariant_is_reported() {
        let dir = tempdir("inv");
        let mut value = suite_of(50);
        value["cases"][4]["invariants"] = json!(["EI-09"]);
        let path = write_suite(&dir, value);
        let manifest = load_suite(&path).unwrap();
        assert!(
            validate(&manifest)
                .iter()
                .any(|error| error.contains("unknown invariant EI-09"))
        );
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn run_mode_on_valid_suite_reports_all_passes_exit_0() {
        let dir = tempdir("run-all");
        let path = write_suite(&dir, suite_of(50));
        let (summary, code) = run_suite_run(&path, &RunFilter::default()).unwrap();
        assert_eq!(code, 0);
        assert!(summary.contains(r#""ran":50"#));
        assert!(summary.contains(r#""passed":50"#));
        assert!(summary.contains(r#""failed":0"#));
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn slice_filter_runs_only_matching_cases() {
        let dir = tempdir("run-slice");
        let mut value = suite_of(50);
        for (i, case) in value["cases"]
            .as_array_mut()
            .unwrap()
            .iter_mut()
            .enumerate()
        {
            case["slice"] = json!(if i % 2 == 0 { "kernel" } else { "layout" });
        }
        let path = write_suite(&dir, value);
        let filter = RunFilter {
            slice: Some("kernel".to_string()),
            ..RunFilter::default()
        };
        let (summary, code) = run_suite_run(&path, &filter).unwrap();
        assert_eq!(code, 0);
        assert!(summary.contains(r#""ran":25"#));
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn injected_violation_fails_its_case() {
        // 负向对照:10×10 小目标必然触发声明子集里的 EI-01;探针可失败才算探针。
        let case = SuiteCase {
            id: "FB-T0".to_string(),
            slice: "kernel".to_string(),
            tier: 1,
            seed: 7,
            invariants: vec!["EI-01".to_string()],
        };
        let ok = run_case(&case, false).unwrap();
        assert!(ok.pass());
        let bad = run_case(&case, true).unwrap();
        assert!(!bad.pass());
        assert!(bad.violations.contains(&"EI-01".to_string()));
    }

    #[test]
    fn unknown_filter_id_reports_zero_ran_exit_0() {
        let dir = tempdir("run-filter");
        let path = write_suite(&dir, suite_of(50));
        let filter = RunFilter {
            id: Some("FB-99".to_string()),
            ..RunFilter::default()
        };
        let (summary, code) = run_suite_run(&path, &filter).unwrap();
        assert_eq!(code, 0);
        assert!(summary.contains(r#""ran":0"#));
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn invalid_suite_is_blocked_before_run_exit_2() {
        let dir = tempdir("run-invalid");
        let path = write_suite(&dir, suite_of(49));
        let (summary, code) = run_suite_run(&path, &RunFilter::default()).unwrap();
        assert_eq!(code, 2);
        assert!(summary.contains(r#""valid":false"#));
        assert!(!summary.contains(r#""ran""#));
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn validate_and_run_flags_are_mutex() {
        let error = crate::run(&[
            "bench-suite".to_string(),
            "--validate".to_string(),
            "--run".to_string(),
        ])
        .unwrap_err();
        assert!(error.message.contains("mutually exclusive"));
    }
}
