//! `forma arch-lint`:架构红线机器校验(H-M8 M1)。
//!
//! 规范锚点:AGENTS.md 红线 1/2/2b、ai-native §2.4 退出码 2;详设
//! `docs/design/PHASE-7-CLI-ARCH-LINT-M1.md`。

use std::path::{Path, PathBuf};

use crate::{CliError, EXIT_ARCH_OR_LINT, EXIT_OK};

/// 依赖违例。
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Violation {
    /// 违例 crate。
    pub crate_name: String,
    /// 违例依赖名。
    pub dep: String,
    /// 规则代号(红线 1/2/2b)。
    pub rule: &'static str,
}

/// 红线 1/2 三层的允许外部依赖(AGENTS.md 外部依赖登记表)。
fn allowed_externals(crate_name: &str) -> Option<&'static [&'static str]> {
    match crate_name {
        "forma-kernel" => Some(&[]),
        "forma-layout" => Some(&["taffy"]),
        "forma-text" => Some(&["parley", "ttf-parser"]),
        "forma-design" => Some(&[]),
        "forma-render" => Some(&["vello_cpu", "png", "wgpu", "vello", "pollster"]),
        "forma-engine" => Some(&[]),
        _ => None,
    }
}

/// 红线 1/2/2b 的允许 path 依赖。
fn allowed_path_deps(crate_name: &str) -> Option<&'static [&'static str]> {
    match crate_name {
        "forma-kernel" => Some(&[]),
        "forma-layout" | "forma-text" | "forma-design" | "forma-render" => Some(&["forma-kernel"]),
        "forma-engine" => Some(&["forma-kernel", "forma-layout", "forma-text"]),
        _ => None,
    }
}

/// 列出 workspace 的 crate 目录(含 Cargo.toml 者)。
pub fn discover_crates(workspace_root: &Path) -> Vec<(String, PathBuf)> {
    let mut found = Vec::new();
    let Ok(entries) = std::fs::read_dir(workspace_root.join("crates")) else {
        return found;
    };
    for entry in entries.flatten() {
        let manifest = entry.path().join("Cargo.toml");
        if !manifest.is_file() {
            continue;
        }
        if let Some(name) = manifest_crate_name(&manifest) {
            found.push((name, entry.path()));
        }
    }
    found.sort();
    found
}

/// 读 `[package] name = "…"`。
fn manifest_crate_name(manifest: &Path) -> Option<String> {
    for line in std::fs::read_to_string(manifest).ok()?.lines() {
        if let Some(name) = line
            .strip_prefix("name = \"")
            .and_then(|rest| rest.split('"').next())
        {
            return Some(name.to_owned());
        }
    }
    None
}

/// 抽取 `[dependencies]` 段的依赖名(path 或普通声明;跳过 target/dev 段)。
pub fn dependency_names(manifest: &Path) -> Vec<String> {
    let Ok(text) = std::fs::read_to_string(manifest) else {
        return Vec::new();
    };
    let mut deps = Vec::new();
    let mut in_section = false;
    for raw in text.lines() {
        let line = raw.trim();
        if line.starts_with('[') {
            in_section = line == "[dependencies]";
            continue;
        }
        if !in_section || line.is_empty() || line.starts_with('#') {
            continue;
        }
        let Some((name, _)) = line.split_once('=') else {
            continue;
        };
        deps.push(name.trim().to_owned());
    }
    deps
}

/// 校验单个 crate;`None` 白名单 = L6,M1 不校验。
pub fn lint_crate(crate_name: &str, manifest: &Path) -> Vec<Violation> {
    let Some(path_allow) = allowed_path_deps(crate_name) else {
        return Vec::new();
    };
    let external_allow = allowed_externals(crate_name).unwrap_or(&[]);
    let mut violations = Vec::new();
    for dep in dependency_names(manifest) {
        let is_path = dep.starts_with("forma-");
        let rule = if is_path {
            "red-1/2/2b"
        } else {
            "external-registry"
        };
        let allowed = if is_path { path_allow } else { external_allow };
        if !allowed.contains(&dep.as_str()) {
            violations.push(Violation {
                crate_name: crate_name.to_owned(),
                dep,
                rule,
            });
        }
    }
    violations
}

/// 全 workspace 校验结果。
pub struct ArchLintOutput {
    /// 检查的 crate 数。
    pub crates_checked: usize,
    /// 违例(已按 crate 排序)。
    pub violations: Vec<Violation>,
}

impl ArchLintOutput {
    /// 渲染为人类可读输出(§3)。
    #[must_use]
    pub fn render(&self) -> String {
        if self.violations.is_empty() {
            return format!(
                "arch-lint: clean ({} crates checked)\n",
                self.crates_checked
            );
        }
        let mut text = String::new();
        for v in &self.violations {
            text.push_str(&format!(
                "- {}: dep `{}` violates {}\n",
                v.crate_name, v.dep, v.rule
            ));
        }
        text.push_str(&format!(
            "arch-lint: {} violations\n",
            self.violations.len()
        ));
        text
    }

    /// 退出码(§2.4):违例 → 2。
    #[must_use]
    pub fn exit_code(&self) -> i32 {
        if self.violations.is_empty() {
            EXIT_OK
        } else {
            EXIT_ARCH_OR_LINT
        }
    }
}

/// 扫描 workspace 并校验。
///
/// # Errors
/// workspace 根无 `crates/` 时报 usage(与其它命令一致)。
pub fn run_arch_lint(workspace_root: &Path) -> Result<ArchLintOutput, CliError> {
    let crates = discover_crates(workspace_root);
    if crates.is_empty() {
        return Err(CliError::usage("no crates found under crates/"));
    }
    let mut violations = Vec::new();
    for (name, dir) in &crates {
        violations.extend(lint_crate(name, &dir.join("Cargo.toml")));
    }
    Ok(ArchLintOutput {
        crates_checked: crates.len(),
        violations,
    })
}

#[cfg(test)]
#[allow(clippy::unwrap_used, clippy::expect_used)]
mod tests {
    use super::*;

    fn write_manifest(dir: &Path, text: &str) -> PathBuf {
        std::fs::create_dir_all(dir).unwrap();
        let manifest = dir.join("Cargo.toml");
        std::fs::write(&manifest, text).unwrap();
        manifest
    }

    #[test]
    fn clean_workspace_passes() {
        let output = run_arch_lint(
            Path::new(env!("CARGO_MANIFEST_DIR"))
                .join("../..")
                .as_path(),
        )
        .expect("workspace");
        assert!(
            output.violations.is_empty(),
            "real workspace must be clean: {:?}",
            output.violations
        );
        assert_eq!(output.exit_code(), EXIT_OK);
    }

    #[test]
    fn kernel_external_dependency_is_a_violation() {
        let dir = std::env::temp_dir().join("forma-arch-lint-kernel");
        let manifest = write_manifest(
            &dir,
            "[package]\nname = \"forma-kernel\"\n\n[dependencies]\nserde = \"1\"\n",
        );
        let violations = lint_crate("forma-kernel", &manifest);
        assert_eq!(violations.len(), 1);
        assert_eq!(violations[0].dep, "serde");
        assert_eq!(violations[0].rule, "external-registry");
    }

    #[test]
    fn engine_dependency_on_render_is_a_violation() {
        let dir = std::env::temp_dir().join("forma-arch-lint-engine");
        let manifest = write_manifest(
            &dir,
            "[package]\nname = \"forma-engine\"\n\n[dependencies]\nforma-render = { path = \"../forma-render\" }\n",
        );
        let violations = lint_crate("forma-engine", &manifest);
        assert_eq!(violations.len(), 1);
        assert_eq!(violations[0].rule, "red-1/2/2b");
    }

    #[test]
    fn render_output_and_exit_code() {
        let output = ArchLintOutput {
            crates_checked: 2,
            violations: vec![Violation {
                crate_name: "forma-kernel".to_owned(),
                dep: "serde".to_owned(),
                rule: "external-registry",
            }],
        };
        let text = output.render();
        assert!(text.contains("- forma-kernel"));
        assert!(text.contains("arch-lint: 1 violations"));
        assert_eq!(output.exit_code(), EXIT_ARCH_OR_LINT);
    }
}
