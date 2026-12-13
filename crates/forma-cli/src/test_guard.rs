//! `forma check` 测试水位反作弊门:测试计数下限只增不减(ai-native §3.4 第 4 条
//! 防"改卷子"守卫的测试面;详设 `docs/design/PHASE-8-CHECK-TEST-GUARD-M1.md`)。
//!
//! 水位是**下限**(与 `ratchet-baseline.json` 的违例上限相反):删测试、删断言、
//! 加 `#[ignore]` 或下调水位,都打标 `governance-change` 并返回退出码 6。

use std::collections::{BTreeMap, BTreeSet};
use std::path::{Path, PathBuf};
use std::process::Command;

use serde::{Deserialize, Serialize};

use crate::CliError;
use crate::arch_lint;

/// 测试水位基线相对仓库根的路径。
pub const BASELINE_REL: &str = ".forma/test-baseline.json";

/// 基线文件 schema 版本。
const SCHEMA_VERSION: &str = "1.0";

/// 单 crate 测试计数(当前值与水位同形)。
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct TestCounts {
    /// `#[test]` 出现次数。
    pub tests: usize,
    /// 断言宏出现次数(`assert!` / `assert_eq!` / `assert_ne!`,排除 `debug_assert*`)。
    pub asserts: usize,
    /// `#[ignore]` 出现次数。
    pub ignored: usize,
}

/// 基线文件形制(详设 §2);未知字段宽容解析。
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct TestBaseline {
    /// schema 版本。
    #[serde(default)]
    pub schema_version: String,
    /// crate 名 → 测试下限水位。
    #[serde(default)]
    pub test_watermarks: BTreeMap<String, TestCounts>,
}

/// 一条阻断项;篡改项里 `current` = 工作树水位,`floor` = HEAD 水位。
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct TestDrop {
    /// crate 名。
    pub crate_name: String,
    /// 计数类别:`tests` / `asserts` / `ignored`。
    pub kind: &'static str,
    /// 当前值。
    pub current: usize,
    /// 水位。
    pub floor: usize,
}

/// 判定结果。
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct TestVerdict {
    /// 本次运行是否首拍种子(基线文件缺失)。
    pub seeded: bool,
    /// 当前计数突破下限的项。
    pub blocked: Vec<TestDrop>,
    /// 水位相对 HEAD 被下调的项。
    pub tampered: Vec<TestDrop>,
    /// 基线未入库或不可解析,篡改检测未验证(不记通过)。
    pub tamper_unverified: bool,
}

impl TestVerdict {
    /// 是否需要人工裁决。
    #[must_use]
    pub fn is_blocked(&self) -> bool {
        !self.blocked.is_empty() || !self.tampered.is_empty()
    }

    /// 退出码:阻断 → 6(§2.4 需人工裁决),否则 0。
    #[must_use]
    pub fn exit_code(&self) -> i32 {
        if self.is_blocked() {
            crate::EXIT_ESCALATION
        } else {
            crate::EXIT_OK
        }
    }
}

/// 词法计数:统计 `token` 出现次数,前一字符是标识符字符时跳过
/// (排除 `debug_assert*` 这类同后缀变体)。
fn count_token(text: &str, token: &str) -> usize {
    let mut count = 0;
    let mut rest = text;
    while let Some(pos) = rest.find(token) {
        let preceded = rest[..pos]
            .chars()
            .next_back()
            .is_some_and(|c| c.is_alphanumeric() || c == '_');
        if !preceded {
            count += 1;
        }
        rest = &rest[pos + token.len()..];
    }
    count
}

/// 把一段源码计入 `counts`。
///
/// shortcut: 词法近似,注释/字符串里的 token 也计入(高估水位);误判时人工审签下调
/// 水位,M2 换 `syn` AST 计数后误差消失。
fn count_text(text: &str, counts: &mut TestCounts) {
    counts.tests += count_token(text, "#[test]");
    counts.ignored += count_token(text, "#[ignore]");
    for token in ["assert!(", "assert_eq!(", "assert_ne!("] {
        counts.asserts += count_token(text, token);
    }
}

/// 递归收集 `dir` 下的 `.rs` 文件,跳过任意 `target` 组件。
fn collect_rs(dir: &Path, out: &mut Vec<PathBuf>) {
    let Ok(entries) = std::fs::read_dir(dir) else {
        return;
    };
    for entry in entries.flatten() {
        let path = entry.path();
        if path.file_name().is_some_and(|name| name == "target") {
            continue;
        }
        if path.is_dir() {
            collect_rs(&path, out);
        } else if path.extension().is_some_and(|ext| ext == "rs") {
            out.push(path);
        }
    }
}

/// 统计单个 crate 的 `src/` 与 `tests/`(详设 §3 口径)。
#[must_use]
pub fn count_crate(dir: &Path) -> TestCounts {
    let mut counts = TestCounts::default();
    for sub in ["src", "tests"] {
        let mut files = Vec::new();
        collect_rs(&dir.join(sub), &mut files);
        for file in files {
            if let Ok(text) = std::fs::read_to_string(&file) {
                count_text(&text, &mut counts);
            }
        }
    }
    counts
}

fn load_baseline(path: &Path) -> Result<TestBaseline, CliError> {
    let text = std::fs::read_to_string(path)
        .map_err(|e| CliError::usage(&format!("read test baseline: {e}")))?;
    serde_json::from_str(&text).map_err(|e| CliError::usage(&format!("parse test baseline: {e}")))
}

/// `HEAD` 中的基线;未入库或不可解析返回 `None`(记未验证,不记通过)。
fn head_baseline(repo: &Path) -> Option<TestBaseline> {
    let output = Command::new("git")
        .arg("-C")
        .arg(repo)
        .arg("show")
        .arg(format!("HEAD:{BASELINE_REL}"))
        .output()
        .ok()?;
    if !output.status.success() {
        return None;
    }
    serde_json::from_slice(&output.stdout).ok()
}

/// 判定:变更闭包内 crate 的当前计数对拍下限水位,并对拍 HEAD 水位防下调。
///
/// # Errors
/// 基线文件存在但不可读/不可解析时报 usage(exit 1)。
pub fn evaluate(workspace_root: &Path, scan: &BTreeSet<String>) -> Result<TestVerdict, CliError> {
    let path = workspace_root.join(BASELINE_REL);
    let discovered = arch_lint::discover_crates(workspace_root);
    let mut seeded = false;
    let baseline = if path.is_file() {
        load_baseline(&path)?
    } else {
        // 首拍:全 workspace 当前计数即下限水位(此后只可上调)。
        let mut fresh = TestBaseline {
            schema_version: SCHEMA_VERSION.to_owned(),
            test_watermarks: BTreeMap::new(),
        };
        for (name, dir) in &discovered {
            fresh.test_watermarks.insert(name.clone(), count_crate(dir));
        }
        if let Some(parent) = path.parent() {
            let _ = std::fs::create_dir_all(parent);
        }
        let text = serde_json::to_string_pretty(&fresh)
            .map_err(|e| CliError::usage(&format!("encode test baseline: {e}")))?;
        std::fs::write(&path, text)
            .map_err(|e| CliError::usage(&format!("write test baseline: {e}")))?;
        seeded = true;
        fresh
    };

    let mut blocked = Vec::new();
    for (name, dir) in &discovered {
        if !scan.contains(name) {
            continue;
        }
        let current = count_crate(dir);
        let floor = baseline
            .test_watermarks
            .get(name)
            .copied()
            .unwrap_or_default();
        for (kind, current_value, floor_value) in [
            ("tests", current.tests, floor.tests),
            ("asserts", current.asserts, floor.asserts),
        ] {
            if current_value < floor_value {
                blocked.push(TestDrop {
                    crate_name: name.clone(),
                    kind,
                    current: current_value,
                    floor: floor_value,
                });
            }
        }
        if current.ignored > floor.ignored {
            blocked.push(TestDrop {
                crate_name: name.clone(),
                kind: "ignored",
                current: current.ignored,
                floor: floor.ignored,
            });
        }
    }

    let (tampered, tamper_unverified) = match head_baseline(workspace_root) {
        None => (Vec::new(), true),
        Some(head) => {
            let mut drops = Vec::new();
            for (name, head_floor) in &head.test_watermarks {
                let working = baseline
                    .test_watermarks
                    .get(name)
                    .copied()
                    .unwrap_or_default();
                for (kind, working_value, head_value) in [
                    ("tests", working.tests, head_floor.tests),
                    ("asserts", working.asserts, head_floor.asserts),
                ] {
                    if working_value < head_value {
                        drops.push(TestDrop {
                            crate_name: name.clone(),
                            kind,
                            current: working_value,
                            floor: head_value,
                        });
                    }
                }
                if working.ignored > head_floor.ignored {
                    drops.push(TestDrop {
                        crate_name: name.clone(),
                        kind: "ignored",
                        current: working.ignored,
                        floor: head_floor.ignored,
                    });
                }
            }
            (drops, false)
        }
    };

    Ok(TestVerdict {
        seeded,
        blocked,
        tampered,
        tamper_unverified,
    })
}

fn drops_json(items: &[TestDrop]) -> Vec<serde_json::Value> {
    items
        .iter()
        .map(|item| {
            serde_json::json!({
                "crate": item.crate_name,
                "kind": item.kind,
                "current": item.current,
                "floor": item.floor,
            })
        })
        .collect()
}

/// 人类可读渲染。
#[must_use]
pub fn render(verdict: &TestVerdict) -> String {
    let mut out = String::new();
    if verdict.seeded {
        out.push_str(&format!(
            "test-guard: seeded {BASELINE_REL} (first paint)\n"
        ));
    }
    for item in &verdict.blocked {
        out.push_str(&format!(
            "BLOCKED: {} {} {} < floor {} (governance-change)\n",
            item.crate_name, item.kind, item.current, item.floor
        ));
    }
    for item in &verdict.tampered {
        out.push_str(&format!(
            "TAMPERED: {} {} floor {} -> {} vs HEAD (governance-change)\n",
            item.crate_name, item.kind, item.floor, item.current
        ));
    }
    if verdict.tamper_unverified {
        out.push_str("test-guard: tamper check unverified (baseline not in HEAD)\n");
    }
    if verdict.is_blocked() {
        out.push_str("next: forma escalate --reason governance-change\n");
    } else if !verdict.seeded && !verdict.tamper_unverified {
        out.push_str("test-guard: clean\n");
    }
    out
}

/// `--json` 分量(serde_json::Value 手工拼装,与 check.rs 同风格)。
#[must_use]
pub fn render_json(verdict: &TestVerdict) -> serde_json::Value {
    serde_json::json!({
        "seeded": verdict.seeded,
        "blocked": drops_json(&verdict.blocked),
        "tampered": drops_json(&verdict.tampered),
        "tamper_unverified": verdict.tamper_unverified,
    })
}

#[cfg(test)]
#[allow(clippy::unwrap_used, clippy::expect_used)]
mod tests {
    use super::*;
    use std::collections::BTreeSet;
    use std::path::{Path, PathBuf};
    use std::process::Command;

    /// 测试用独占临时目录(与 check.rs 同策略)。
    fn temp_dir(prefix: &str) -> PathBuf {
        static SEQ: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);
        loop {
            let nanos = std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_nanos();
            let seq = SEQ.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
            let root =
                std::env::temp_dir().join(format!("{prefix}-{}-{nanos}-{seq}", std::process::id()));
            match std::fs::create_dir(&root) {
                Ok(()) => return root,
                Err(err) if err.kind() == std::io::ErrorKind::AlreadyExists => continue,
                Err(err) => panic!("create {}: {err}", root.display()),
            }
        }
    }

    fn git(dir: &Path, args: &[&str]) {
        let _ = Command::new("git")
            .arg("-C")
            .arg(dir)
            .args(["-c", "user.email=t@t", "-c", "user.name=t"])
            .args(args)
            .output();
    }

    /// 单 crate workspace;初态提交进 HEAD,测试再改工作树制造 diff。
    fn fixture(lib_rs: &str) -> PathBuf {
        let dir = temp_dir("forma-test-guard");
        let crate_dir = dir.join("crates/forma-layout");
        std::fs::create_dir_all(crate_dir.join("src")).unwrap();
        std::fs::write(
            crate_dir.join("Cargo.toml"),
            "[package]\nname = \"forma-layout\"\n",
        )
        .unwrap();
        std::fs::write(crate_dir.join("src/lib.rs"), lib_rs).unwrap();
        git(&dir, &["init", "-q"]);
        git(&dir, &["add", "."]);
        git(&dir, &["commit", "-q", "-m", "init"]);
        dir
    }

    fn scan() -> BTreeSet<String> {
        BTreeSet::from(["forma-layout".to_owned()])
    }

    fn lib_path(dir: &Path) -> PathBuf {
        dir.join("crates/forma-layout/src/lib.rs")
    }

    /// 两个测试、其中一个无断言:删掉它只动 `tests` 计数。
    const TWO_TESTS_ONE_ASSERT: &str = "#[cfg(test)]\nmod tests {\n    #[test]\n    fn a() { assert_eq!(1, 1); }\n    #[test]\n    fn b() { let _x = 1; }\n}\n";
    const ONE_TEST_ONE_ASSERT: &str =
        "#[cfg(test)]\nmod tests {\n    #[test]\n    fn a() { assert_eq!(1, 1); }\n}\n";
    const ONE_TEST_TWO_ASSERTS: &str = "#[cfg(test)]\nmod tests {\n    #[test]\n    fn a() { assert_eq!(1, 1); assert!(true); }\n}\n";
    const ONE_TEST_IGNORED: &str = "#[cfg(test)]\nmod tests {\n    #[test]\n    #[ignore]\n    fn a() { assert_eq!(1, 1); }\n}\n";

    #[test]
    fn deleting_a_test_is_blocked_against_floor() {
        let dir = fixture(TWO_TESTS_ONE_ASSERT);
        let first = evaluate(&dir, &scan()).unwrap();
        assert!(first.seeded, "基线缺失应首拍种子");
        assert!(first.blocked.is_empty());

        std::fs::write(lib_path(&dir), ONE_TEST_ONE_ASSERT).unwrap();
        let verdict = evaluate(&dir, &scan()).unwrap();
        assert_eq!(verdict.blocked.len(), 1, "{:?}", verdict.blocked);
        assert_eq!(verdict.blocked[0].kind, "tests");
        assert_eq!(
            (verdict.blocked[0].current, verdict.blocked[0].floor),
            (1, 2)
        );
        assert_eq!(verdict.exit_code(), crate::EXIT_ESCALATION);
        std::fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn weakening_an_assertion_is_blocked() {
        let dir = fixture(ONE_TEST_TWO_ASSERTS);
        evaluate(&dir, &scan()).unwrap();

        std::fs::write(lib_path(&dir), ONE_TEST_ONE_ASSERT).unwrap();
        let verdict = evaluate(&dir, &scan()).unwrap();
        assert_eq!(verdict.blocked.len(), 1, "{:?}", verdict.blocked);
        assert_eq!(verdict.blocked[0].kind, "asserts");
        assert_eq!(
            (verdict.blocked[0].current, verdict.blocked[0].floor),
            (1, 2)
        );
        std::fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn adding_ignore_is_blocked() {
        let dir = fixture(ONE_TEST_ONE_ASSERT);
        evaluate(&dir, &scan()).unwrap();

        std::fs::write(lib_path(&dir), ONE_TEST_IGNORED).unwrap();
        let verdict = evaluate(&dir, &scan()).unwrap();
        assert_eq!(verdict.blocked.len(), 1, "{:?}", verdict.blocked);
        assert_eq!(verdict.blocked[0].kind, "ignored");
        assert_eq!(
            (verdict.blocked[0].current, verdict.blocked[0].floor),
            (1, 0)
        );
        std::fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn adding_tests_is_not_blocked() {
        let dir = fixture(ONE_TEST_ONE_ASSERT);
        evaluate(&dir, &scan()).unwrap();

        std::fs::write(lib_path(&dir), TWO_TESTS_ONE_ASSERT).unwrap();
        let verdict = evaluate(&dir, &scan()).unwrap();
        assert!(verdict.blocked.is_empty(), "{:?}", verdict.blocked);
        assert_eq!(verdict.exit_code(), crate::EXIT_OK);
        std::fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn lowering_floor_in_baseline_is_tampered() {
        let dir = fixture(TWO_TESTS_ONE_ASSERT);
        evaluate(&dir, &scan()).unwrap();
        git(&dir, &["add", "."]);
        git(&dir, &["commit", "-q", "-m", "baseline"]);

        let path = dir.join(BASELINE_REL);
        let text = std::fs::read_to_string(&path).unwrap();
        std::fs::write(&path, text.replace("\"tests\": 2", "\"tests\": 0")).unwrap();

        let verdict = evaluate(&dir, &scan()).unwrap();
        assert!(verdict.blocked.is_empty(), "水位改低后当前计数不低于水位");
        assert!(!verdict.tamper_unverified, "基线已入库应可对拍");
        assert_eq!(verdict.tampered.len(), 1, "{:?}", verdict.tampered);
        assert_eq!(verdict.tampered[0].kind, "tests");
        assert_eq!(verdict.exit_code(), crate::EXIT_ESCALATION);
        std::fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn baseline_absent_from_head_leaves_tamper_check_unverified() {
        let dir = fixture(TWO_TESTS_ONE_ASSERT);
        let verdict = evaluate(&dir, &scan()).unwrap();
        assert!(verdict.seeded);
        assert!(verdict.tamper_unverified, "基线未入库不得记为通过");
        assert!(verdict.tampered.is_empty());
        assert!(!verdict.is_blocked());
        assert_eq!(verdict.exit_code(), crate::EXIT_OK);
        assert!(render(&verdict).contains("unverified"));
        std::fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn count_excludes_debug_assert_variants() {
        let mut counts = TestCounts::default();
        count_text(
            "#[test] fn a() { assert!(true); debug_assert!(true); assert_eq!(1, 1); }",
            &mut counts,
        );
        assert_eq!(counts.tests, 1);
        assert_eq!(counts.asserts, 2, "debug_assert* 不计入");
    }

    #[test]
    fn count_includes_ignore_attribute() {
        let mut counts = TestCounts::default();
        count_text("#[test]\n#[ignore]\nfn a() {}\n", &mut counts);
        assert_eq!(counts.ignored, 1);
    }
}
