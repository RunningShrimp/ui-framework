//! `forma arch-lint`:架构红线机器校验(H-M8 M1)。
//!
//! 规范锚点:AGENTS.md 红线 1/2/2b、ai-native §2.4 退出码 2;详设
//! `docs/design/PHASE-7-CLI-ARCH-LINT-M1.md` 与
//! `docs/design/PHASE-8-HARNESS-CHECK-ARCH-M1.md`(§3 单源同构下沉)。
//! 规则核心自 forma-harness::arch_gate 复用,本模块只做 CLI 绑定。

use std::path::Path;

use crate::{CliError, EXIT_ARCH_OR_LINT, EXIT_OK};
pub use forma_harness::arch_gate::{
    ArchLintOutput, Violation, allowed_externals, allowed_path_deps, dependency_names,
    discover_crates, lint_crate,
};

/// 渲染为人类可读输出(§3,arch-lint 前缀)。
#[must_use]
pub fn render(output: &ArchLintOutput) -> String {
    let note = output.unlinted_note();
    if output.violations.is_empty() {
        return format!(
            "arch-lint: clean ({} crates checked)\n{}",
            output.crates_checked, note
        );
    }
    let mut text = String::new();
    for v in &output.violations {
        text.push_str(&format!(
            "- {}: dep `{}` violates {}\n",
            v.crate_name, v.dep, v.rule
        ));
    }
    text.push_str(&note);
    text.push_str(&format!(
        "arch-lint: {} violations\n",
        output.violations.len()
    ));
    text
}

/// 退出码(§2.4):违例 → 2。
#[must_use]
pub fn exit_code(output: &ArchLintOutput) -> i32 {
    if output.violations.is_empty() {
        EXIT_OK
    } else {
        EXIT_ARCH_OR_LINT
    }
}

/// 扫描 workspace 并校验(CLI 面;MCP 面见 forma_harness::arch_gate::execute)。
///
/// # Errors
/// workspace 根无 `crates/` 时报 usage(与其它命令一致)。
pub fn run_arch_lint(workspace_root: &Path) -> Result<ArchLintOutput, CliError> {
    let scan = forma_harness::arch_gate::run_arch_scan(workspace_root).map_err(|error| {
        CliError::usage(error.to_string().trim_start_matches("InvalidOperation: "))
    })?;
    Ok(scan)
}

#[cfg(test)]
#[allow(clippy::unwrap_used, clippy::expect_used)]
mod tests {
    use super::*;
    use std::path::Path;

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
        assert_eq!(exit_code(&output), EXIT_OK);
        assert!(render(&output).starts_with("arch-lint: clean"));
    }
}
