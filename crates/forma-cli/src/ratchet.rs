//! `forma arch-lint --baseline`:棘轮水位线基线 M1(详设
//! `docs/design/PHASE-8-ARCH-LINT-RATCHET-M1.md`)。
//!
//! 规范锚点:ai-native §3.4(棘轮基线引擎机制 2「只减不增」)、§2.4
//! L271(退出码 2)。M1 子集 = 水位线对拍 + can_tighten 报告;豁免/TTL/
//! exit 6 防篡改与 `--mode diff` 增量闭包均 defer M2(详设 §1 表)。

use std::collections::BTreeMap;
use std::path::Path;

use serde::Deserialize;

use crate::arch_lint::{ArchLintOutput, Violation};
use crate::{CliError, EXIT_ARCH_OR_LINT, EXIT_OK};

/// 棘轮基线文件 `.forma/ratchet-baseline.json` 的 M1 子集(§3.4 完整
/// 形制的 rule_watermarks 字段;serde 默认忽略未知字段保证前向兼容)。
#[derive(Debug, Deserialize)]
pub struct RatchetBaseline {
    /// 规则 → 违例数水位线;当前计数超过即阻断,低于即建议收紧。
    #[serde(default)]
    pub rule_watermarks: BTreeMap<String, usize>,
}

/// 对拍裁决:blocked = 超水位(阻断),tighten = 低于水位(建议收紧)。
#[derive(Debug, Default, PartialEq)]
pub struct RatchetVerdict {
    /// (rule, 当前计数, 水位线)。
    pub blocked: Vec<(String, usize, usize)>,
    /// (rule, 当前计数, 水位线)。
    pub tighten: Vec<(String, usize, usize)>,
}

/// 读取基线文件(不存在/非法 JSON 均走 usage 通道)。
///
/// # Errors
/// 文件读不出或 JSON 反序列化失败时报 usage。
pub fn load_baseline(path: &Path) -> Result<RatchetBaseline, CliError> {
    let raw = std::fs::read_to_string(path)
        .map_err(|error| CliError::usage(&format!("baseline unreadable: {error}")))?;
    serde_json::from_str(&raw)
        .map_err(|error| CliError::usage(&format!("baseline invalid: {error}")))
}

/// 违例按规则计数(单遍;BTreeMap 保输出确定)。
fn counts_by_rule(violations: &[Violation]) -> BTreeMap<String, usize> {
    let mut counts: BTreeMap<String, usize> = BTreeMap::new();
    for violation in violations {
        *counts.entry(violation.rule.to_string()).or_default() += 1;
    }
    counts
}

/// 对拍扫描结果与基线水位线(§3.4 机制 2)。
#[must_use]
pub fn check(output: &ArchLintOutput, baseline: &RatchetBaseline) -> RatchetVerdict {
    let counts = counts_by_rule(&output.violations);
    let mut verdict = RatchetVerdict::default();
    for (rule, watermark) in &baseline.rule_watermarks {
        let current = counts.get(rule).copied().unwrap_or(0);
        if current > *watermark {
            verdict.blocked.push((rule.clone(), current, *watermark));
        } else if current < *watermark {
            verdict.tighten.push((rule.clone(), current, *watermark));
        }
    }
    // 基线未登记但出现违例的规则:水位按 0 处理,即新增违例直接阻断。
    for (rule, current) in &counts {
        if !baseline.rule_watermarks.contains_key(rule) {
            verdict.blocked.push((rule.clone(), *current, 0));
        }
    }
    verdict
}

/// 渲染对拍报告(§3.4 三态:clean / can_tighten / above watermark)。
#[must_use]
pub fn render(verdict: &RatchetVerdict) -> String {
    let mut text = String::new();
    for (rule, current, watermark) in &verdict.blocked {
        text.push_str(&format!(
            "- {rule}: {current} violations > watermark {watermark}\n"
        ));
    }
    for (rule, current, watermark) in &verdict.tighten {
        text.push_str(&format!(
            "- can_tighten: {rule} {current} < watermark {watermark}\n"
        ));
    }
    if verdict.blocked.is_empty() && verdict.tighten.is_empty() {
        text.push_str("baseline: clean (all rules at watermark)\n");
    } else if verdict.blocked.is_empty() {
        text.push_str("baseline: can_tighten available (informational)\n");
    } else {
        text.push_str(&format!(
            "baseline: {} rules above watermark\n",
            verdict.blocked.len()
        ));
    }
    text
}

/// 退出码(§2.4):超水位 → 2,其余 → 0。
#[must_use]
pub fn exit_code(verdict: &RatchetVerdict) -> i32 {
    if verdict.blocked.is_empty() {
        EXIT_OK
    } else {
        EXIT_ARCH_OR_LINT
    }
}

#[cfg(test)]
#[allow(clippy::unwrap_used, clippy::expect_used)]
mod tests {
    use super::*;

    fn violation(rule: &'static str) -> Violation {
        Violation {
            crate_name: "forma-x".to_string(),
            dep: "forma-y".to_string(),
            rule,
        }
    }

    fn output_with(violations: Vec<Violation>) -> ArchLintOutput {
        ArchLintOutput {
            crates_checked: 2,
            violations,
        }
    }

    fn baseline(watermarks: &[(&str, usize)]) -> RatchetBaseline {
        RatchetBaseline {
            rule_watermarks: watermarks
                .iter()
                .map(|(rule, count)| ((*rule).to_string(), *count))
                .collect(),
        }
    }

    #[test]
    fn above_watermark_blocks_with_exit_two() {
        let output = output_with(vec![violation("RULE_A"), violation("RULE_A")]);
        let verdict = check(&output, &baseline(&[("RULE_A", 1)]));
        assert_eq!(verdict.blocked, vec![("RULE_A".to_string(), 2, 1)]);
        assert_eq!(exit_code(&verdict), EXIT_ARCH_OR_LINT);
        assert!(render(&verdict).contains("2 violations > watermark 1"));
    }

    #[test]
    fn below_watermark_reports_can_tighten_without_blocking() {
        let verdict = check(&output_with(vec![]), &baseline(&[("RULE_A", 3)]));
        assert_eq!(verdict.blocked, vec![]);
        assert_eq!(verdict.tighten, vec![("RULE_A".to_string(), 0, 3)]);
        assert_eq!(exit_code(&verdict), EXIT_OK);
        assert!(render(&verdict).contains("can_tighten: RULE_A 0 < watermark 3"));
    }

    #[test]
    fn unregistered_rule_counts_as_zero_watermark() {
        let output = output_with(vec![violation("RULE_NEW")]);
        let verdict = check(&output, &baseline(&[("RULE_A", 0)]));
        assert_eq!(verdict.blocked, vec![("RULE_NEW".to_string(), 1, 0)]);
    }

    #[test]
    fn all_at_watermark_is_clean() {
        let output = output_with(vec![violation("RULE_A")]);
        let verdict = check(&output, &baseline(&[("RULE_A", 1)]));
        assert_eq!(verdict.blocked, vec![]);
        assert_eq!(verdict.tighten, vec![]);
        assert!(render(&verdict).contains("baseline: clean"));
    }

    #[test]
    fn load_baseline_parses_and_rejects_bad_json() {
        let dir = std::env::temp_dir().join(format!("forma-ratchet-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let good = dir.join("good.json");
        std::fs::write(
            &good,
            r#"{"schema_version":"1.0","rule_watermarks":{"RULE_A":2}}"#,
        )
        .unwrap();
        let loaded = load_baseline(&good).unwrap();
        assert_eq!(loaded.rule_watermarks.get("RULE_A"), Some(&2));

        let bad = dir.join("bad.json");
        std::fs::write(&bad, "not json").unwrap();
        assert!(load_baseline(&bad).is_err());
        assert!(load_baseline(&dir.join("missing.json")).is_err());

        std::fs::remove_dir_all(&dir).unwrap();
    }
}
