//! `forma arch-lint --baseline`:棘轮基线 M1 水位线 + M2 治理面(详设
//! `docs/design/PHASE-8-ARCH-LINT-RATCHET-M{1,2}.md`)。
//!
//! 规范锚点:ai-native §3.4(机制 2「只减不增」+ 机制 3「豁免 TTL 衰减与
//! 不可豁免红线」)、§2.4 L271(退出码 2)。M2 = non_exemptible 校验 +
//! 逾期豁免阻断 + `--ratchet-tighten --apply` 写回;豁免语义指纹对拍 /
//! exit 6 防篡改 / `--mode diff` defer M3。

use std::collections::BTreeMap;
use std::path::Path;

use serde::{Deserialize, Serialize};

use crate::arch_lint::{ArchLintOutput, Violation};
use crate::{CliError, EXIT_ARCH_OR_LINT, EXIT_OK};

/// 棘轮基线文件 `.forma/ratchet-baseline.json` 的 M1 子集(§3.4 完整
/// 形制的 rule_watermarks 字段;serde 默认忽略未知字段保证前向兼容)。
#[derive(Debug, Default, Deserialize, Serialize)]
pub struct RatchetBaseline {
    /// 规则 → 违例数水位线;当前计数超过即阻断,低于即建议收紧。
    #[serde(default)]
    pub rule_watermarks: BTreeMap<String, usize>,
    /// §3.4 policy 面:不可豁免红线规则 + 豁免最长 TTL(天数,备查)。
    #[serde(default)]
    pub policy: RatchetPolicy,
    /// 豁免条目(M2 只做结构校验与 TTL 判定;指纹对拍 defer M3)。
    #[serde(default)]
    pub exemptions: Vec<RatchetExemption>,
}

/// §3.4 基线 policy 面(serde 默认忽略未知字段)。
#[derive(Debug, Default, Clone, Deserialize, Serialize)]
pub struct RatchetPolicy {
    /// 不允许写基线豁免的红线规则(机制 3)。
    #[serde(default)]
    pub non_exemptible_rules: Vec<String>,
    /// 豁免最长 TTL 天数(§3.4 缺省 90;M2 备查不强制)。
    pub max_exemption_ttl_days: Option<u64>,
}

/// 豁免条目子集(其余字段由 serde 忽略,前向兼容)。
#[derive(Debug, Clone, Deserialize, Serialize)]
pub struct RatchetExemption {
    /// 抗行号漂移语义指纹(机制 1;M2 不对拍仅透传保留)。
    pub fingerprint: String,
    /// 被豁免的规则 id。
    pub rule_id: String,
    /// 逾期日 `YYYY-MM-DD`,逾期即阻断(机制 3)。
    pub expires_at: String,
}

/// 对拍裁决:blocked = 超水位(阻断),tighten = 低于水位(建议收紧)。
#[derive(Debug, Default, PartialEq)]
pub struct RatchetVerdict {
    /// (rule, 当前计数, 水位线)。
    pub blocked: Vec<(String, usize, usize)>,
    /// (rule, 当前计数, 水位线)。
    pub tighten: Vec<(String, usize, usize)>,
    /// 逾期豁免:(rule_id, expires_at)(机制 3,逾期即阻断)。
    pub expired_exemptions: Vec<(String, String)>,
    /// 本轮被有效豁免扣除的违例 (rule, fingerprint)(M3 §2.2,详设 PHASE-8-ARCH-LINT-RATCHET-M3)。
    pub exempted: Vec<(String, String)>,
}

/// 读取基线文件(不存在/非法 JSON 均走 usage 通道)。
///
/// # Errors
/// 文件读不出或 JSON 反序列化失败时报 usage。
pub fn load_baseline(path: &Path) -> Result<RatchetBaseline, CliError> {
    let raw = std::fs::read_to_string(path)
        .map_err(|error| CliError::usage(&format!("baseline unreadable: {error}")))?;
    let baseline: RatchetBaseline = serde_json::from_str(&raw)
        .map_err(|error| CliError::usage(&format!("baseline invalid: {error}")))?;
    validate_baseline(&baseline)?;
    Ok(baseline)
}

/// 基线结构校验(§3.4 机制 3,读入即验):
/// ① 豁免条目命中不可豁免红线 → 错误;② expires_at 非 ISO 日期 → 错误。
fn validate_baseline(baseline: &RatchetBaseline) -> Result<(), CliError> {
    for exemption in &baseline.exemptions {
        if baseline
            .policy
            .non_exemptible_rules
            .contains(&exemption.rule_id)
        {
            return Err(CliError::usage(&format!(
                "exemption for non-exemptible rule: {}",
                exemption.rule_id
            )));
        }
        if !is_iso_date(&exemption.expires_at) {
            return Err(CliError::usage(&format!(
                "exemption expires_at not YYYY-MM-DD: {}",
                exemption.expires_at
            )));
        }
    }
    Ok(())
}

/// `YYYY-MM-DD` 严格形制校验(长度/分隔符/数字段)。
fn is_iso_date(text: &str) -> bool {
    let bytes = text.as_bytes();
    bytes.len() == 10
        && bytes[4] == b'-'
        && bytes[7] == b'-'
        && bytes
            .iter()
            .enumerate()
            .all(|(index, byte)| index == 4 || index == 7 || byte.is_ascii_digit())
}

/// 纯 std 推导今天:`SystemTime` epoch 天数经 civil-from-days(Hinnant 算法)。
fn today_iso() -> String {
    let days = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|elapsed| elapsed.as_secs() / 86_400)
        .unwrap_or(0) as i64;
    let (year, month, day) = civil_from_days(days);
    format!("{year:04}-{month:02}-{day:02}")
}

/// Hinnant civil-from-days:epoch 天数 → (年, 月, 日)。
fn civil_from_days(days: i64) -> (i64, u32, u32) {
    let z = days + 719_468;
    let era = z.div_euclid(146_097);
    let doe = z.rem_euclid(146_097);
    let yoe = (doe - doe / 1460 + doe / 36_524 - doe / 146_096) / 365;
    let year = yoe + era * 400;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let day = (doy - (153 * mp + 2) / 5 + 1) as u32;
    let month = if mp < 10 { mp + 3 } else { mp - 9 } as u32;
    (if month <= 2 { year + 1 } else { year }, month, day)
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
    let mut verdict = RatchetVerdict::default();
    // M3 指纹对拍:未逾期豁免的指纹命中违例 → 扣除计数(机制 3 语义落地)。
    let today = today_iso();
    let mut exempt = std::collections::BTreeSet::new();
    for exemption in &baseline.exemptions {
        if exemption.expires_at.as_str() < today.as_str() {
            verdict
                .expired_exemptions
                .push((exemption.rule_id.clone(), exemption.expires_at.clone()));
        } else {
            exempt.insert(exemption.fingerprint.as_str());
        }
    }
    let active: Vec<Violation> = output
        .violations
        .iter()
        .filter(|violation| {
            let matched = exempt.contains(violation.fingerprint.as_str());
            if matched {
                verdict
                    .exempted
                    .push((violation.rule.to_string(), violation.fingerprint.clone()));
            }
            !matched
        })
        .cloned()
        .collect();
    let counts = counts_by_rule(&active);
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
    for (rule, expires_at) in &verdict.expired_exemptions {
        text.push_str(&format!(
            "- expired exemption: {rule} (until {expires_at})\n"
        ));
    }
    for (rule, fingerprint) in &verdict.exempted {
        text.push_str(&format!("- exempted: {rule} {fingerprint}\n"));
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
    if verdict.blocked.is_empty() && verdict.expired_exemptions.is_empty() {
        EXIT_OK
    } else {
        EXIT_ARCH_OR_LINT
    }
}

/// `--ratchet-tighten --apply`:把收紧建议写回基线(§3.4 机制 2 自动收紧)。
/// 有阻断(超水位或逾期豁免)时拒绝写回;临时文件 + rename 原子替换。
///
/// # Errors
/// 基线序列化或写盘失败时报 usage。
pub fn tighten_apply(
    baseline: &RatchetBaseline,
    verdict: &RatchetVerdict,
    path: &Path,
) -> Result<String, CliError> {
    if !verdict.blocked.is_empty() || !verdict.expired_exemptions.is_empty() {
        return Err(CliError::usage(
            "blocked verdicts present; resolve violations before tightening",
        ));
    }
    if verdict.tighten.is_empty() {
        return Ok(String::new());
    }
    let mut updated = RatchetBaseline {
        rule_watermarks: baseline.rule_watermarks.clone(),
        policy: RatchetPolicy {
            non_exemptible_rules: baseline.policy.non_exemptible_rules.clone(),
            max_exemption_ttl_days: baseline.policy.max_exemption_ttl_days,
        },
        exemptions: baseline.exemptions.clone(),
    };
    let mut lines = String::new();
    for (rule, current, _watermark) in &verdict.tighten {
        updated.rule_watermarks.insert(rule.clone(), *current);
        lines.push_str(&format!("- tightened: {rule} watermark -> {current}\n"));
    }
    let text = serde_json::to_string_pretty(&updated)
        .map_err(|error| CliError::usage(&format!("baseline serialize failed: {error}")))?;
    let tmp = path.with_extension("json.tmp");
    std::fs::write(&tmp, &text)
        .map_err(|error| CliError::usage(&format!("baseline write failed: {error}")))?;
    std::fs::rename(&tmp, path)
        .map_err(|error| CliError::usage(&format!("baseline rename failed: {error}")))?;
    Ok(lines)
}

#[cfg(test)]
#[allow(clippy::unwrap_used, clippy::expect_used)]
mod tests {
    use super::*;

    fn exemption_baseline(fp: &str, expires_at: &str, watermark: usize) -> RatchetBaseline {
        let mut baseline = baseline(&[("RULE_A", watermark)]);
        baseline.exemptions.push(RatchetExemption {
            fingerprint: fp.to_string(),
            rule_id: String::from("RULE_A"),
            expires_at: expires_at.to_string(),
        });
        baseline
    }

    #[test]
    fn fingerprint_exempt_deducts_count_and_expired_blocks() {
        let v = violation("RULE_A");
        let verdict = check(
            &output_with(vec![v]),
            &exemption_baseline("fnv1a64:none", "2999-12-31", 1),
        );
        assert!(verdict.blocked.is_empty());
        assert_eq!(verdict.exempted.len(), 1);
        assert!(render(&verdict).contains("exempted: RULE_A fnv1a64:none"));
        // 逾期豁免:同指纹不豁免,照旧阻断 + 逾期上报。
        let verdict = check(
            &output_with(vec![violation("RULE_A")]),
            &exemption_baseline("fnv1a64:none", "2000-01-01", 0),
        );
        assert_eq!(verdict.blocked.len(), 1);
        assert_eq!(verdict.expired_exemptions.len(), 1);
        assert!(verdict.exempted.is_empty());
        // 指纹不符:违例照常计数。
        let verdict = check(
            &output_with(vec![violation("RULE_A")]),
            &exemption_baseline("fnv1a64:other", "2999-12-31", 0),
        );
        assert_eq!(verdict.blocked.len(), 1);
        assert!(verdict.exempted.is_empty());
    }

    fn violation(rule: &'static str) -> Violation {
        Violation {
            crate_name: "forma-x".to_string(),
            dep: "forma-y".to_string(),
            rule,
            fingerprint: String::from("fnv1a64:none"),
        }
    }

    fn output_with(violations: Vec<Violation>) -> ArchLintOutput {
        ArchLintOutput {
            crates_checked: 2,
            violations,
            unlinted: Vec::new(),
        }
    }

    fn baseline(watermarks: &[(&str, usize)]) -> RatchetBaseline {
        RatchetBaseline {
            rule_watermarks: watermarks
                .iter()
                .map(|(rule, count)| ((*rule).to_string(), *count))
                .collect(),
            policy: RatchetPolicy::default(),
            exemptions: Vec::new(),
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
    fn non_exemptible_rule_exemption_rejected_at_load() {
        let mut baseline = baseline(&[]);
        baseline
            .policy
            .non_exemptible_rules
            .push("FORMA_ARCH_KERNEL_CYCLE".to_string());
        baseline.exemptions.push(RatchetExemption {
            fingerprint: "sha256:41bc82e9f01a".to_string(),
            rule_id: "FORMA_ARCH_KERNEL_CYCLE".to_string(),
            expires_at: "2027-02-13".to_string(),
        });
        assert!(validate_baseline(&baseline).is_err());

        baseline.exemptions[0].rule_id = "FORMA_ARCH_SIBLING_DEP".to_string();
        assert!(validate_baseline(&baseline).is_ok());
    }

    #[test]
    fn malformed_expires_at_rejected_but_wellformed_passes() {
        let mut baseline = baseline(&[]);
        baseline.exemptions.push(RatchetExemption {
            fingerprint: "sha256:aa".to_string(),
            rule_id: "RULE_A".to_string(),
            expires_at: "2027-2-13".to_string(),
        });
        assert!(validate_baseline(&baseline).is_err());

        baseline.exemptions[0].expires_at = "2027-02-13".to_string();
        assert!(validate_baseline(&baseline).is_ok());
    }

    #[test]
    fn expired_exemption_blocks_and_renders() {
        let mut baseline = baseline(&[]);
        baseline.exemptions.push(RatchetExemption {
            fingerprint: "sha256:aa".to_string(),
            rule_id: "RULE_A".to_string(),
            expires_at: "2000-01-01".to_string(),
        });
        let verdict = check(&output_with(vec![]), &baseline);
        assert_eq!(
            verdict.expired_exemptions,
            vec![("RULE_A".to_string(), "2000-01-01".to_string())]
        );
        assert_eq!(exit_code(&verdict), EXIT_ARCH_OR_LINT);
        assert!(render(&verdict).contains("expired exemption: RULE_A (until 2000-01-01)"));
    }

    #[test]
    fn civil_from_days_matches_known_epochs() {
        assert_eq!(civil_from_days(0), (1970, 1, 1));
        assert_eq!(civil_from_days(19_723), (2024, 1, 1));
        assert_eq!(civil_from_days(20_680), (2026, 8, 15));
    }

    #[test]
    fn tighten_apply_lowers_watermarks_and_refuses_when_blocked() {
        let dir = std::env::temp_dir().join(format!("forma-ratchet-m2-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join("baseline.json");
        let baseline = baseline(&[("RULE_A", 3), ("RULE_B", 1)]);
        std::fs::write(&path, serde_json::to_string(&baseline).unwrap()).unwrap();

        let verdict = check(&output_with(vec![]), &baseline);
        let report = tighten_apply(&baseline, &verdict, &path).unwrap();
        assert!(report.contains("tightened: RULE_A watermark -> 0"));
        let rewritten: RatchetBaseline =
            serde_json::from_str(&std::fs::read_to_string(&path).unwrap()).unwrap();
        assert_eq!(rewritten.rule_watermarks.get("RULE_A"), Some(&0));
        assert_eq!(rewritten.rule_watermarks.get("RULE_B"), Some(&0));

        let blocked = RatchetVerdict {
            blocked: vec![("RULE_C".to_string(), 2, 1)],
            tighten: vec![("RULE_A".to_string(), 0, 1)],
            expired_exemptions: vec![],
            exempted: vec![],
        };
        assert!(tighten_apply(&baseline, &blocked, &path).is_err());

        let no_tighten = RatchetVerdict::default();
        assert_eq!(tighten_apply(&baseline, &no_tighten, &path).unwrap(), "");

        std::fs::remove_dir_all(&dir).unwrap();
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
