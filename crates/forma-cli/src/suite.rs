//! FormaBench-50 回归用例集注册表(ai-native §6.2/§8.3 Phase 4)。
//!
//! M1 只承载"注册表 + 加载/校验":50 条用例的静态契约
//! (`formabench/suite.json`)与确定性校验;用例执行面留给
//! FormaBench 引擎后续里程碑(详设 `docs/design/PHASE-8-FORMABENCH-SUITE-M1.md`)。

use std::path::Path;

use serde::Deserialize;

use crate::CliError;

/// 规范要求的用例总数(FormaBench-50 的 50)。
pub const SUITE_SIZE: usize = 50;
/// 缺省注册表路径(相对仓库根)。
pub const DEFAULT_SUITE_PATH: &str = "formabench/suite.json";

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
}
