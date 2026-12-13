//! G1 源码门:业务仓库平台标识符零容忍扫描(验收计划 §4 G1/§11)。
//!
//! 判定对象是**业务源码树**(`--path` 显式给出),不是 FormaUI 框架自身——框架侧
//! 平台差异的合法落点是壳层 crate 与 DLP 包(G4),壳层的 `cfg(target_os)` 与平台
//! SDK 依赖是设计内行为。规则族(命中即违例):
//!
//! 1. `G1-CFG-TARGET-OS`:`cfg(target_os`、`target_os =`、`TARGET_OS_*`;
//! 2. `G1-CFG-PLATFORM-FEATURE`:平台 feature 条件编译(`cfg(feature = "ios")` 等);
//! 3. `G1-PLATFORM-SNIFF`:`navigator.userAgent`、`sys.platform`、`process.platform`、
//!    `std::env::consts::OS`、`platform ===`;
//! 4. `G1-PLATFORM-BRANCH`:`.isWindows/.isMac/.isIOS/.isAndroid/.isLinux/.isHarmony/.isWeb`;
//! 5. `G1-PLATFORM-SDK-TYPE`:平台 SDK 类型与包名(NSWindow/UITabBar/android.view./ohos./@kit./Microsoft.UI./Gtk/Adw);
//! 6. `G1-PLATFORM-RESOURCE`:`.ios.`、`.android.`、`platform-tokens.`;
//! 7. `G1-PLATFORM-DEP`:Cargo.toml / package.json 平台 SDK 依赖;
//! 8. `G1-BUSINESS-DLP`:业务层 dlp 选择逻辑(`dlp_id`/`DesignLanguagePack`/`select_dlp`/`pick_dlp`)。
//!
//! D1 零容忍:无白名单、无豁免;任一命中即违例,退出码与 arch-lint 同为 2。

use std::collections::BTreeSet;
use std::fmt::Write as _;
use std::fs;
use std::path::{Path, PathBuf};

use crate::{CliError, EXIT_ARCH_OR_LINT, EXIT_OK};

/// 行级子串规则表(`(规则 id, 匹配子串)`;同一行按表序报第一条命中)。
const NEEDLES: &[(&str, &str)] = &[
    ("G1-CFG-TARGET-OS", "cfg(target_os"),
    ("G1-CFG-TARGET-OS", "target_os ="),
    ("G1-CFG-TARGET-OS", "TARGET_OS_"),
    ("G1-CFG-PLATFORM-FEATURE", "cfg(feature = \"ios\""),
    ("G1-CFG-PLATFORM-FEATURE", "cfg(feature = \"android\""),
    ("G1-CFG-PLATFORM-FEATURE", "cfg(feature = \"macos\""),
    ("G1-CFG-PLATFORM-FEATURE", "cfg(feature = \"windows\""),
    ("G1-CFG-PLATFORM-FEATURE", "cfg(feature = \"linux\""),
    ("G1-CFG-PLATFORM-FEATURE", "cfg(feature = \"harmonyos\""),
    ("G1-CFG-PLATFORM-FEATURE", "cfg(feature = \"ohos\""),
    ("G1-CFG-PLATFORM-FEATURE", "cfg(feature = \"web\""),
    ("G1-PLATFORM-SNIFF", "navigator.userAgent"),
    ("G1-PLATFORM-SNIFF", "sys.platform"),
    ("G1-PLATFORM-SNIFF", "process.platform"),
    ("G1-PLATFORM-SNIFF", "std::env::consts::OS"),
    ("G1-PLATFORM-SNIFF", "platform ==="),
    ("G1-PLATFORM-BRANCH", ".isWindows"),
    ("G1-PLATFORM-BRANCH", ".isMac"),
    ("G1-PLATFORM-BRANCH", ".isIOS"),
    ("G1-PLATFORM-BRANCH", ".isAndroid"),
    ("G1-PLATFORM-BRANCH", ".isLinux"),
    ("G1-PLATFORM-BRANCH", ".isHarmony"),
    ("G1-PLATFORM-BRANCH", ".isWeb"),
    ("G1-PLATFORM-SDK-TYPE", "NSWindow"),
    ("G1-PLATFORM-SDK-TYPE", "NSView"),
    ("G1-PLATFORM-SDK-TYPE", "UIViewController"),
    ("G1-PLATFORM-SDK-TYPE", "UITabBar"),
    ("G1-PLATFORM-SDK-TYPE", "android.view."),
    ("G1-PLATFORM-SDK-TYPE", "ohos."),
    ("G1-PLATFORM-SDK-TYPE", "@kit."),
    ("G1-PLATFORM-SDK-TYPE", "Microsoft.UI."),
    ("G1-PLATFORM-SDK-TYPE", "Gtk"),
    ("G1-PLATFORM-SDK-TYPE", "Adw"),
    ("G1-PLATFORM-RESOURCE", ".ios."),
    ("G1-PLATFORM-RESOURCE", ".android."),
    ("G1-PLATFORM-RESOURCE", "platform-tokens."),
    ("G1-BUSINESS-DLP", "dlp_id"),
    ("G1-BUSINESS-DLP", "DesignLanguagePack"),
    ("G1-BUSINESS-DLP", "select_dlp"),
    ("G1-BUSINESS-DLP", "pick_dlp"),
];

/// Cargo.toml 平台 SDK 依赖名单(§4 G1;按依赖名整名匹配)。
const PLATFORM_CARGO_DEPS: &[&str] = &[
    "android-activity",
    "cocoa",
    "gdk",
    "gdk-sys",
    "gdkwayland-sys",
    "gdkx11",
    "gio",
    "glib",
    "gtk",
    "gtk-sys",
    "jni",
    "ndk",
    "ndk-context",
    "ndk-sys",
    "objc",
    "objc2-foundation",
    "pango",
    "objc2",
    "tao",
    "windows-core",
    "windows",
    "windows-sys",
    "winapi",
    "wry",
];

/// package.json 平台运行时依赖名单(带引号子串匹配)。
const PLATFORM_NPM_NEEDLES: &[&str] = &[
    "\"@capacitor/",
    "\"@ohos/",
    "\"electron\"",
    "\"expo\":",
    "\"nativescript\"",
    "\"react-native\"",
];

/// 纳入扫描的文本扩展名白名单(其余文件直接跳过)。
const SCAN_EXTS: &[&str] = &[
    "cjs", "cts", "ets", "java", "js", "json", "jsx", "kt", "mjs", "mts", "rs", "swift", "toml",
    "ts", "tsx", "yaml", "yml",
];

/// 递归跳过的目录名。
const SKIP_DIRS: &[&str] = &[".git", ".forma", "build", "dist", "node_modules", "target"];

/// 单条 G1 违例。
#[derive(Debug, Eq, PartialEq, PartialOrd, Ord)]
pub struct G1Finding {
    /// 相对扫描根的文件路径。
    pub file: String,
    /// 1 起始行号。
    pub line: usize,
    /// 规则 id(如 `G1-CFG-TARGET-OS`)。
    pub rule: &'static str,
    /// 命中行摘录(截断 120 字符)。
    pub excerpt: String,
}

/// 一次 G1 扫描的输出。
#[derive(Debug, Default)]
pub struct G1Output {
    /// 全部违例,按 `(文件, 行, 规则)` 字典序。
    pub findings: Vec<G1Finding>,
    /// 实际读入的文件数。
    pub files_scanned: usize,
}

/// 扫描业务源码树,返回全部 G1 违例(排序确定)。
///
/// # Errors
/// 根路径非目录,或任一白名单扩展名文件不可读/非 UTF-8(严格门,不静默跳过)。
pub fn scan(root: &Path) -> Result<G1Output, CliError> {
    if !root.is_dir() {
        return Err(CliError::usage(&format!(
            "g1 scan path is not a directory: {}",
            root.display()
        )));
    }
    let mut files = Vec::new();
    collect_files(root, &mut files)?;
    let mut findings = BTreeSet::new();
    for file in &files {
        scan_file(root, file, &mut findings)?;
    }
    Ok(G1Output {
        findings: findings.into_iter().collect(),
        files_scanned: files.len(),
    })
}

/// 渲染人类可读输出(`g1` 前缀,与 arch-lint 输出族一致)。
#[must_use]
pub fn render(output: &G1Output) -> String {
    if output.findings.is_empty() {
        return format!(
            "g1: clean ({} files scanned; D1 zero tolerance, no allowlist)\n",
            output.files_scanned
        );
    }
    let mut text = String::new();
    for finding in &output.findings {
        let _ = writeln!(
            text,
            "- g1 {}:{}: [{}] {}",
            finding.file, finding.line, finding.rule, finding.excerpt
        );
    }
    let _ = writeln!(
        text,
        "g1: {} violations across {} files (zero tolerance, D1: no allowlist/exemption)",
        output.findings.len(),
        output.files_scanned
    );
    text
}

/// 退出码(§2.4,与 arch-lint 同码):违例即 2。
#[must_use]
pub fn exit_code(output: &G1Output) -> i32 {
    if output.findings.is_empty() {
        EXIT_OK
    } else {
        EXIT_ARCH_OR_LINT
    }
}

fn collect_files(dir: &Path, out: &mut Vec<PathBuf>) -> Result<(), CliError> {
    let entries = fs::read_dir(dir).map_err(|error| {
        CliError::usage(&format!("g1 scan: cannot read {}: {error}", dir.display()))
    })?;
    let mut paths: Vec<PathBuf> = entries
        .filter_map(Result::ok)
        .map(|entry| entry.path())
        .collect();
    paths.sort();
    for path in paths {
        let name = path
            .file_name()
            .map_or_else(String::new, |n| n.to_string_lossy().into_owned());
        if path.is_dir() {
            if !SKIP_DIRS.contains(&name.as_str()) {
                collect_files(&path, out)?;
            }
        } else if scannable(&path) {
            out.push(path);
        }
    }
    Ok(())
}

fn scannable(path: &Path) -> bool {
    path.extension()
        .and_then(|e| e.to_str())
        .is_some_and(|e| SCAN_EXTS.contains(&e))
}

fn scan_file(root: &Path, file: &Path, out: &mut BTreeSet<G1Finding>) -> Result<(), CliError> {
    let content = fs::read_to_string(file).map_err(|error| {
        CliError::usage(&format!("g1 scan: cannot read {}: {error}", file.display()))
    })?;
    let rel = file
        .strip_prefix(root)
        .unwrap_or(file)
        .to_string_lossy()
        .into_owned();
    let file_name = file
        .file_name()
        .map_or_else(String::new, |n| n.to_string_lossy().into_owned());
    for (index, line) in content.lines().enumerate() {
        if let Some(rule) = line_rule(&file_name, line) {
            out.insert(G1Finding {
                file: rel.clone(),
                line: index + 1,
                rule,
                excerpt: excerpt(line),
            });
        }
    }
    Ok(())
}

fn line_rule(file_name: &str, line: &str) -> Option<&'static str> {
    if file_name == "Cargo.toml" {
        let dep = cargo_dep_name(line);
        if dep.is_some_and(|name| PLATFORM_CARGO_DEPS.contains(&name)) {
            return Some("G1-PLATFORM-DEP");
        }
    }
    if file_name == "package.json"
        && PLATFORM_NPM_NEEDLES
            .iter()
            .any(|needle| line.contains(needle))
    {
        return Some("G1-PLATFORM-DEP");
    }
    NEEDLES
        .iter()
        .find_map(|(rule, needle)| line.contains(needle).then_some(*rule))
}

/// 提取 Cargo.toml 依赖行的依赖名(`name = "..."` / `name = { ... }`);其余行返回 None。
fn cargo_dep_name(line: &str) -> Option<&str> {
    let trimmed = line.trim_start();
    if trimmed.starts_with('#') || trimmed.starts_with('[') || !trimmed.contains('=') {
        return None;
    }
    let name = trimmed.split('=').next()?.trim_end();
    if name.is_empty()
        || name.contains(|c: char| !c.is_ascii_alphanumeric() && c != '_' && c != '-')
    {
        None
    } else {
        Some(name)
    }
}

fn excerpt(line: &str) -> String {
    let trimmed = line.trim();
    if trimmed.chars().count() <= 120 {
        trimmed.to_owned()
    } else {
        trimmed.chars().take(120).collect()
    }
}

#[cfg(test)]
#[allow(clippy::unwrap_used, clippy::expect_used)]
mod tests {
    use super::*;

    use crate::EXIT_RUNTIME;
    fn fixture(tag: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!("forma-g1-{tag}-{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).expect("create fixture dir");
        dir
    }

    fn write(dir: &Path, rel: &str, content: &str) {
        let path = dir.join(rel);
        if let Some(parent) = path.parent() {
            fs::create_dir_all(parent).expect("create fixture parent");
        }
        fs::write(path, content).expect("write fixture file");
    }

    #[test]
    fn clean_tree_passes_and_skips_ignored_dirs() {
        let dir = fixture("clean");
        write(&dir, "src/main.rs", "fn main() { let value = 1; }\n");
        write(&dir, "Cargo.toml", "[dependencies]\nserde = \"1\"\n");
        write(&dir, "node_modules/bad.js", "if (navigator.userAgent) {}\n");
        let output = scan(&dir).expect("scan");
        assert!(output.findings.is_empty(), "{:?}", output.findings);
        assert_eq!(output.files_scanned, 2);
        assert_eq!(exit_code(&output), EXIT_OK);
        assert!(render(&output).starts_with("g1: clean"));
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn every_rule_family_is_detected() {
        let dir = fixture("rules");
        write(
            &dir,
            "app.ts",
            "if (navigator.userAgent) {}\nconst p = platform.isWindows;\nconst view: Gtk.Window;\nimport icons from './assets/logo.ios.svg';\nconst pack = select_dlp(env);\n",
        );
        write(
            &dir,
            "src/main.rs",
            "#[cfg(feature = \"ios\")]\nfn mobile() {}\nfn desktop() { if cfg!(target_os = \"windows\") {} }\nlet _ = platform-tokens.foo;\n",
        );
        let output = scan(&dir).expect("scan");
        let mut rules: Vec<&'static str> = output.findings.iter().map(|f| f.rule).collect();
        rules.sort_unstable();
        rules.dedup();
        for expected in [
            "G1-CFG-TARGET-OS",
            "G1-CFG-PLATFORM-FEATURE",
            "G1-PLATFORM-SNIFF",
            "G1-PLATFORM-BRANCH",
            "G1-PLATFORM-SDK-TYPE",
            "G1-PLATFORM-RESOURCE",
            "G1-BUSINESS-DLP",
        ] {
            assert!(rules.contains(&expected), "missing {expected}: {rules:?}");
        }
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn extended_sniff_and_target_needles_are_detected() {
        let dir = fixture("sniff");
        write(
            &dir,
            "runtime.js",
            "const p = process.platform;\nif (platform === 'win32') {}\n",
        );
        write(
            &dir,
            "host.rs",
            "let os = std::env::consts::OS;\nlet _ = env!(\"TARGET_OS_MACOS\");\n",
        );
        let output = scan(&dir).expect("scan");
        assert_eq!(output.findings.len(), 4, "{:?}", output.findings);
        let sniff = output
            .findings
            .iter()
            .filter(|f| f.rule == "G1-PLATFORM-SNIFF")
            .count();
        assert_eq!(sniff, 3);
        let target = output
            .findings
            .iter()
            .filter(|f| f.rule == "G1-CFG-TARGET-OS")
            .count();
        assert_eq!(target, 1);
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn platform_dependencies_are_flagged() {
        let dir = fixture("deps");
        write(
            &dir,
            "Cargo.toml",
            "[dependencies]\nserde = \"1\"\ncocoa = \"0.26\"\nglib = \"0.20\"\n[target.'cfg(target_os = \"macos\")'.dependencies]\nobjc2 = \"0.5\"\n",
        );
        write(
            &dir,
            "package.json",
            "{\n  \"dependencies\": {\n    \"react\": \"19\",\n    \"electron\": \"^33\",\n    \"expo\": \"^54\",\n    \"@capacitor/core\": \"^6\",\n    \"nativescript\": \"^8\"\n  }\n}\n",
        );
        let output = scan(&dir).expect("scan");
        let dep_hits = output
            .findings
            .iter()
            .filter(|f| f.rule == "G1-PLATFORM-DEP")
            .count();
        assert!(dep_hits >= 6, "dep hits: {}", dep_hits);
        assert_eq!(exit_code(&output), EXIT_ARCH_OR_LINT);
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn findings_are_sorted_by_file_line_rule() {
        let dir = fixture("sorted");
        write(&dir, "b.rs", "let _ = 1; // Gtk\nlet _ = 2; // Adw\n");
        write(&dir, "a.rs", "let _ = navigator.userAgent;\n");
        let output = scan(&dir).expect("scan");
        let keys: Vec<(String, usize, &'static str)> = output
            .findings
            .iter()
            .map(|f| (f.file.clone(), f.line, f.rule))
            .collect();
        let mut sorted = keys.clone();
        sorted.sort();
        assert_eq!(keys, sorted);
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn missing_directory_is_a_usage_error() {
        let error = scan(Path::new("/nonexistent/forma-g1-target")).expect_err("must fail");
        assert_eq!(error.code, EXIT_RUNTIME);
    }
}
