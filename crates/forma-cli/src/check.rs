//! `forma check --fast` —— 编辑后内环快检(ai-native L253,总纲 L240)。
//!
//! M1 范围裁决(详设 PHASE-7-CLI-CHECK-M1.md §1):切片门禁面 = 变更 crate
//! 及其 1 阶依赖闭包上跑 arch-lint 红线;Lint 面与 Tier 1 单测面输出
//! delegated 占位,不造假数字——前者复用 `forma audit`,后者由 CI 外环承接。

use crate::arch_lint::{self, Violation};
use std::collections::BTreeSet;
use std::path::Path;
use std::process::Command;

/// `forma check` 配置。
#[derive(Clone, Debug, Default, PartialEq)]
pub struct CheckConfig {
    /// 对比基线 ref(`--base`,缺省 HEAD)。
    pub base: Option<String>,
    /// 结构化输出(`--json`)。
    pub json: bool,
    /// 首拍显式同意:基线缺失且存在违例时,是否允许写入存量债基线(`--write-baseline`)。
    pub write_baseline: bool,
}

/// 快检结果。
#[derive(Debug, PartialEq)]
pub struct CheckReport {
    /// 检查的 crate 数(变更 crate ∪ 1 阶闭包)。
    pub crates_scanned: usize,
    /// 全部当前违例。
    pub violations: Vec<Violation>,
    /// 基线(存量债)违例数。
    pub baseline: usize,
    /// 本次运行是否为首拍播种(基线文件由当前违例写入)。
    pub baseline_seeded: bool,
    /// 基线之外的新增违例。
    pub new_violations: Vec<Violation>,
    /// 测试水位反作弊判定(ADR-012)。
    pub tests: crate::test_guard::TestVerdict,
}

impl CheckReport {
    /// 规范退出码:测试水位阻断 → 6(需人工裁决);新增违例 → 2(§2.4 ARCH_OR_LINT_VIOLATION)。
    pub fn exit_code(&self) -> i32 {
        if self.tests.is_blocked() {
            crate::EXIT_ESCALATION
        } else if self.new_violations.is_empty() {
            crate::EXIT_OK
        } else {
            crate::EXIT_ARCH_OR_LINT
        }
    }
}

/// 违例的稳定键(crate+dep+rule,不含行号,抗行号漂移——总纲 L240)。
fn violation_key(v: &Violation) -> String {
    format!("{}|{}|{}", v.crate_name, v.dep, v.rule)
}

/// 从 `git diff` 变更文件推断受影响 crate(路径首段 crates/<name>/)。
pub fn changed_crates(repo: &Path, base: Option<&str>) -> Vec<String> {
    let mut cmd = Command::new("git");
    cmd.arg("-C").arg(repo).arg("diff").arg("--name-only");
    // M-1 修订:缺省对比 HEAD(暂存与未暂存都算变更);旧行为只比工作树 vs 暂存区,
    // git add 之后 diff 为空 → scanned 0 → 假阴性 clean,与 `--base 缺省 HEAD` 的文档注释矛盾。
    match base {
        Some(base) => cmd.arg(base),
        None => cmd.arg("HEAD"),
    };
    let Ok(out) = cmd.output() else {
        return Vec::new();
    };
    let mut names = BTreeSet::new();
    for line in String::from_utf8_lossy(&out.stdout).lines() {
        let mut segs = Path::new(line).iter();
        if segs.next().is_some_and(|s| s == "crates")
            && let Some(name) = segs.next()
        {
            names.insert(name.to_string_lossy().into_owned());
        }
    }
    names.into_iter().collect()
}

/// 1 阶依赖闭包:受影响 crate 的 forma-* path 依赖(一跳)。
pub fn dependency_closure(workspace_root: &Path, crates: &[String]) -> (BTreeSet<String>, usize) {
    let discovered = arch_lint::discover_crates(workspace_root);
    let mut scan = BTreeSet::new();
    for name in crates {
        scan.insert(name.clone());
    }
    for (name, dir) in &discovered {
        if !scan.contains(name) {
            continue;
        }
        for dep in arch_lint::dependency_names(&dir.join("Cargo.toml")) {
            if dep.starts_with("forma-") {
                scan.insert(dep);
            }
        }
    }
    let scanned = scan.len();
    (scan, scanned)
}

/// 执行快检;基线文件 `.forma/check-baseline.json` 缺失时以当前违例首拍,
/// 但写入须经 `--write-baseline` 显式同意(M-1:拒绝静默把现存违例收编为存量债)。
pub fn run_check(
    workspace_root: &Path,
    config: &CheckConfig,
) -> Result<CheckReport, crate::CliError> {
    let changed = changed_crates(workspace_root, config.base.as_deref());
    let (scan, scanned) = dependency_closure(workspace_root, &changed);
    let mut violations = Vec::new();
    for (name, dir) in arch_lint::discover_crates(workspace_root) {
        if !scan.contains(&name) {
            continue;
        }
        violations.extend(arch_lint::lint_crate(&name, &dir.join("Cargo.toml")));
    }
    violations.sort_by_key(violation_key);

    let baseline_path = workspace_root.join(".forma/check-baseline.json");
    let mut baseline_seeded = false;
    let baseline: BTreeSet<String> = if baseline_path.is_file() {
        let text = std::fs::read_to_string(&baseline_path)
            .map_err(|e| crate::CliError::usage(&format!("read baseline: {e}")))?;
        serde_json::from_str::<Vec<String>>(&text)
            .map_err(|e| crate::CliError::usage(&format!("parse baseline: {e}")))?
            .into_iter()
            .collect()
    } else {
        // 首拍:当前全部违例即存量债基线(增量零容忍自此生效);
        // 有违例且未显式同意 → 拒绝(M-1:静默收编 = 假阴性源头)。
        if !config.write_baseline && !violations.is_empty() {
            return Err(crate::CliError::usage(&format!(
                "check baseline missing ({}): {} current violation(s) would be silently admitted as debt; rerun with --write-baseline to seed it",
                baseline_path.display(),
                violations.len(),
            )));
        }
        let keys: Vec<String> = violations.iter().map(violation_key).collect();
        if let Some(parent) = baseline_path.parent() {
            let _ = std::fs::create_dir_all(parent);
            let _ = std::fs::write(
                &baseline_path,
                serde_json::to_string_pretty(&keys).unwrap_or_else(|_| "[]".into()),
            );
        }
        baseline_seeded = true;
        keys.into_iter().collect()
    };
    let new_violations: Vec<Violation> = violations
        .iter()
        .filter(|v| !baseline.contains(&violation_key(v)))
        .cloned()
        .collect();
    let tests = crate::test_guard::evaluate(workspace_root, &scan)?;
    Ok(CheckReport {
        crates_scanned: scanned,
        violations,
        baseline: baseline.len(),
        baseline_seeded,
        new_violations,
        tests,
    })
}

/// 人类可读渲染。
pub fn render(report: &CheckReport) -> String {
    let mut out = String::new();
    out.push_str("lint: delegated (forma audit)\ntier1: delegated (cargo test in CI)\n");
    out.push_str(&format!("scanned {} crate(s)\n", report.crates_scanned));
    if report.baseline_seeded {
        out.push_str(&format!(
            "baseline: seeded {} violation(s) as debt (--write-baseline)\n",
            report.baseline,
        ));
    }
    if report.new_violations.is_empty() {
        out.push_str(&format!(
            "check: clean ({} new violation(s); {} admitted as baseline debt)\n",
            report.new_violations.len(),
            report.baseline,
        ));
    } else {
        for v in &report.new_violations {
            out.push_str(&format!(
                "NEW: {} depends on {} violating {}\n",
                v.crate_name, v.dep, v.rule,
            ));
        }
        out.push_str(&format!(
            "{} new violation(s) against baseline {}\n",
            report.new_violations.len(),
            report.baseline,
        ));
    }
    out.push_str(&crate::test_guard::render(&report.tests));
    out
}

/// `--json` 结构化渲染(serde_json::Value 手工拼装,无 derive 依赖)。
pub fn render_json(report: &CheckReport) -> String {
    let news: Vec<serde_json::Value> = report
        .new_violations
        .iter()
        .map(|v| {
            serde_json::json!({
                "crate": v.crate_name,
                "dep": v.dep,
                "rule": v.rule,
            })
        })
        .collect();
    serde_json::json!({
        "crates_scanned": report.crates_scanned,
       "violations": report.violations.len(),
       "baseline": report.baseline,
        "baseline_seeded": report.baseline_seeded,
       "new_violations": news,
        "lint": "delegated",
        "tier1": "delegated",
        "tests": crate::test_guard::render_json(&report.tests),
    })
    .to_string()
}

#[cfg(test)]
#[allow(clippy::unwrap_used, clippy::expect_used)]
mod tests {
    use super::*;

    /// 测试用独占临时目录(与 fix.rs 同策略)。
    fn temp_dir(prefix: &str) -> std::path::PathBuf {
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

    fn fixture() -> std::path::PathBuf {
        let dir = temp_dir("forma-check");
        std::fs::create_dir_all(dir.join(".forma")).unwrap();
        std::fs::write(
            dir.join(".forma/check-baseline.json"),
            r#"["forma-layout|forma-text|red-1/2/2b"]"#,
        )
        .unwrap();
        // 布局 crate 允许的 path 依赖 = kernel;注入违例 forma-text(键已入基线)。
        let layout = dir.join("crates/forma-layout");
        std::fs::create_dir_all(&layout).unwrap();
        std::fs::write(
            layout.join("Cargo.toml"),
            "[package]\nname = \"forma-layout\"\n[dependencies]\nforma-kernel = {}\nforma-text = {}\n",
        )
        .unwrap();
        // 带一个 #[test] 与一条断言,供测试水位门首拍种子。
        std::fs::create_dir_all(layout.join("src")).unwrap();
        std::fs::write(
            layout.join("src/lib.rs"),
            "#[cfg(test)]\nmod tests {\n    #[test]\n    fn a() { assert_eq!(1, 1); }\n}\n",
        )
        .unwrap();
        // 变更集走 git diff:fixture 需要 git 仓库并把初态提交进 HEAD,
        // 测试再对工作树追加依赖制造 diff。
        let git = |args: &[&str]| {
            let _ = Command::new("git")
                .args(["-C", dir.to_str().unwrap()])
                .args(["-c", "user.email=t@t", "-c", "user.name=t"])
                .args(args)
                .output();
        };
        git(&["init", "-q"]);
        git(&["add", "."]);
        git(&["commit", "-q", "-m", "init"]);
        dir
    }

    /// 首拍场景:同一 fixture 但基线文件缺失(首拍路径 M-1 行为)。
    fn fixture_without_baseline() -> std::path::PathBuf {
        let dir = fixture();
        std::fs::remove_file(dir.join(".forma/check-baseline.json")).unwrap();
        dir
    }

    #[test]
    fn baseline_admits_existing_debt() {
        let dir = fixture();
        let report = run_check(&dir, &CheckConfig::default()).unwrap();
        assert_eq!(report.baseline, 1);
        assert!(report.new_violations.is_empty());
        assert_eq!(report.exit_code(), 0);
        assert!(render(&report).contains("check: clean"));
        std::fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn new_dependency_violation_is_reported() {
        let dir = fixture();
        let layout = dir.join("crates/forma-layout/Cargo.toml");
        let text = std::fs::read_to_string(&layout).unwrap();
        std::fs::write(&layout, format!("{text}forma-render = {{}}\n")).unwrap();
        let report = run_check(&dir, &CheckConfig::default()).unwrap();
        assert_eq!(report.new_violations.len(), 1);
        assert_eq!(report.new_violations[0].dep, "forma-render");
        assert_eq!(report.exit_code(), 2);
        let json = render_json(&report);
        assert!(json.contains("\"dep\":\"forma-render\""));
        assert!(json.contains("\"new_violations\":[{"));
        std::fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn test_guard_block_takes_precedence_over_new_violation() {
        let dir = fixture();
        run_check(&dir, &CheckConfig::default()).unwrap();

        // 同时制造两类问题:删掉唯一的 #[test],并新增一条架构违例依赖。
        std::fs::write(dir.join("crates/forma-layout/src/lib.rs"), "// no tests\n").unwrap();
        let manifest = dir.join("crates/forma-layout/Cargo.toml");
        let text = std::fs::read_to_string(&manifest).unwrap();
        std::fs::write(&manifest, format!("{text}forma-render = {{}}\n")).unwrap();

        let report = run_check(&dir, &CheckConfig::default()).unwrap();
        assert_eq!(report.new_violations.len(), 1);
        assert!(report.tests.is_blocked(), "{:?}", report.tests);
        assert_eq!(report.exit_code(), crate::EXIT_ESCALATION);
        assert!(render(&report).contains("governance-change"));
        std::fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn empty_diff_scans_nothing() {
        // 空目录:无 crates/,diff 为空 → 扫描 0 crate,首拍空基线。
        let dir = temp_dir("forma-check-empty");
        std::fs::create_dir_all(dir.join(".forma")).unwrap();
        let report = run_check(&dir, &CheckConfig::default()).unwrap();
        assert_eq!(report.crates_scanned, 0);
        assert_eq!(report.exit_code(), 0);
        std::fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn json_output_carries_fields() {
        let dir = fixture();
        let report = run_check(&dir, &CheckConfig::default()).unwrap();
        let json = render_json(&report);
        for field in ["crates_scanned", "violations", "baseline", "lint", "tier1"] {
            assert!(json.contains(field), "missing {field}");
        }
        std::fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn first_shoot_requires_explicit_baseline_consent() {
        let dir = fixture_without_baseline();
        // 工作树追加一条未提交违例(forma-render 不在许可表):首拍可见 1 条现存违例。
        let manifest = dir.join("crates/forma-layout/Cargo.toml");
        let text = std::fs::read_to_string(&manifest).unwrap();
        std::fs::write(&manifest, format!("{text}forma-render = {{}}\n")).unwrap();

        let Err(err) = run_check(&dir, &CheckConfig::default()) else {
            panic!("first shoot without consent must fail");
        };
        assert!(err.message.contains("--write-baseline"), "{}", err.message);
        assert!(
            !dir.join(".forma/check-baseline.json").exists(),
            "baseline must not be written without consent"
        );

        // 显式同意后播种:当前全部违例(forma-text + forma-render)收编为存量债。
        let config = CheckConfig {
            write_baseline: true,
            ..CheckConfig::default()
        };
        let report = run_check(&dir, &config).unwrap();
        assert!(report.baseline_seeded);
        assert_eq!(report.baseline, 2);
        assert!(report.new_violations.is_empty());
        assert!(render(&report).contains("baseline: seeded 2"));
        std::fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn default_diff_base_is_head_not_index() {
        let dir = fixture();
        // 只暂存、未提交的违例:缺省口径必须与 HEAD 对比;
        // 旧实现比工作树 vs 暂存区 → diff 为空 → scanned 0 → 假阴性 clean(M-1)。
        let manifest = dir.join("crates/forma-layout/Cargo.toml");
        let text = std::fs::read_to_string(&manifest).unwrap();
        std::fs::write(&manifest, format!("{text}forma-render = {{}}\n")).unwrap();
        let _ = Command::new("git")
            .args(["-C", dir.to_str().unwrap(), "add", "."])
            .output();

        let report = run_check(&dir, &CheckConfig::default()).unwrap();
        assert!(
            report.crates_scanned >= 1,
            "scanned: {}",
            report.crates_scanned
        );
        assert_eq!(report.new_violations.len(), 1);
        assert_eq!(report.exit_code(), 2);
        std::fs::remove_dir_all(&dir).unwrap();
    }
}
