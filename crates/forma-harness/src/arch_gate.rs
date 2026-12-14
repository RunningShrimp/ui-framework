//! `forma/check_arch` + arch-lint 规则核心(单源同构,ai-native §2.1)。
//!
//! 规范锚点:ai-native §2.3 族 4(check_arch 行)、AGENTS.md 红线 1/2/2b +
//! 外部依赖登记表;详设 `docs/design/PHASE-8-HARNESS-CHECK-ARCH-M1.md`。
//! 规则核心自 forma-cli/src/arch_lint.rs 下沉,CLI 变薄绑定复用同一实现。

use std::path::{Path, PathBuf};

use alloc::format;
use alloc::string::{String, ToString};
use alloc::vec::Vec;
use forma_kernel::extension::{
    AgentToolCall, AgentToolProvider, AgentToolResult, AgentToolSpec, HitlApprovalProof, RiskTier,
    require_hitl_approval,
};
use forma_kernel::{FormaError, PayloadValue};

/// 违例上限(ai-native §2.3 族 4:≤ 50 项)。
const MAX_VIOLATIONS: usize = 50;
/// 输出字符硬顶(≤ 2,000 tok 量级护栏)。
const MAX_OUTPUT_CHARS: usize = 2_000;

/// `forma/check_arch` MCP 工具名。
pub const TOOL_CHECK_ARCH: &str = "forma/check_arch";

/// 依赖违例。
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Violation {
    /// 违例 crate。
    pub crate_name: String,
    /// 违例依赖名。
    pub dep: String,
    /// 规则代号(红线 1/2/2b)。
    pub rule: &'static str,
    /// 抗漂移语义指纹 `fnv1a64:<hex>`(ai-native §2.5;输入 rule\0crate\0dep,
    /// 详设 `PHASE-8-ARCH-LINT-RATCHET-M3.md`)。
    pub fingerprint: String,
}

/// FNV-1a 64 位(与 bench.rs 指纹同算法同前缀;arch_gate 与 CLI 不互通,就地手写)。
#[must_use]
pub fn violation_fingerprint(rule: &str, crate_name: &str, dep: &str) -> String {
    let mut hash: u64 = 0xcbf2_9ce4_8422_2325;
    for byte in [
        rule.as_bytes(),
        &[0],
        crate_name.as_bytes(),
        &[0],
        dep.as_bytes(),
    ]
    .concat()
    {
        hash ^= u64::from(byte);
        hash = hash.wrapping_mul(0x0000_0100_0000_01b3);
    }
    format!("fnv1a64:{hash:016x}")
}

/// 红线 1/2 三层的允许外部依赖(AGENTS.md 外部依赖登记表)。
pub fn allowed_externals(crate_name: &str) -> Option<&'static [&'static str]> {
    // M-5(ADR-015):全 23 crate 外部依赖对拍表,与 docs/design/DEPENDENCY-REGISTRY.md
    // 同步维护;新增依赖必须先改登记文档与本表,否则 arch-lint exit 2。
    match crate_name {
        "forma-kernel"
        | "forma-design"
        | "forma-engine"
        | "forma-parity"
        | "forma-rust-dsl"
        | "forma-shell"
        | "forma-shell-native"
        | "forma-shell-native-android"
        | "forma-shell-native-ios"
        | "forma-shell-native-harmonyos"
        | "forma-shell-native-linux" => Some(&[]),
        "forma-layout" => Some(&["taffy"]),
        "forma-text" => Some(&["parley", "ttf-parser"]),
        "forma-render" => Some(&["vello_cpu", "png", "wgpu", "vello", "pollster"]),
        // M6: TS 直跑示例(oxc 解析+transform 剥型+codegen),仅 dev-dependencies。
        "forma-runtime-ts" => Some(&[
            "rquickjs",
            "serde",
            "serde_json",
            "oxc_allocator",
            "oxc_codegen",
            "oxc_parser",
            "oxc_semantic",
            "oxc_span",
            "oxc_transformer",
        ]),
        "forma-ax" => Some(&["serde_json"]),
        // E9-M1: 验收应用(F8 审计 JSON 序列化,见 DEPENDENCY-REGISTRY.md)。
        "forma-acceptance-app" => Some(&["serde_json"]),
        "forma-cli" => Some(&["serde", "serde_json"]),
        "forma-harness" => Some(&["serde", "serde_json", "syn"]),
        "forma-shell-native-macos" => Some(&[
            "objc2",
            "objc2-app-kit",
            "objc2-core-foundation",
            "objc2-foundation",
            "objc2-quartz-core",
        ]),
        "forma-shell-native-win32" => Some(&["windows-sys"]),
        "forma-shell-web" | "forma-shell-web-demo" => Some(&["js-sys", "wasm-bindgen", "web-sys"]),
        _ => None,
    }
}

/// 红线 1/2/2b 的允许 path 依赖。
pub fn allowed_path_deps(crate_name: &str) -> Option<&'static [&'static str]> {
    // M-4(ADR-015):全 23 crate path 依赖对拍表(含 dev-dependencies;与实然
    // Cargo.toml 一致)。forma-ax 全栈只读视图与 forma-cli 编排直依为 ADR-015
    // 溯源豁免;方向一律自下而上,kernel 红线不动。
    match crate_name {
        "forma-kernel" => Some(&[]),
        "forma-design" | "forma-layout" | "forma-text" | "forma-render" => Some(&["forma-kernel"]),
        "forma-engine" => Some(&["forma-kernel", "forma-layout", "forma-text"]),
        "forma-runtime-ts" => Some(&[
            "forma-design",
            "forma-engine",
            "forma-kernel",
            "forma-layout",
            "forma-render",
            // M7:窗口宿主示例经 dev-dependencies 组合平台后端(ADR-008 边界内)。
            "forma-shell",
            "forma-shell-native",
            "forma-shell-native-macos",
            "forma-text",
        ]),
        "forma-rust-dsl" => Some(&[
            "forma-ax",
            "forma-design",
            "forma-engine",
            "forma-kernel",
            "forma-layout",
            "forma-render",
        ]),
        "forma-parity" => Some(&[
            "forma-design",
            "forma-engine",
            "forma-kernel",
            "forma-layout",
            "forma-render",
            "forma-runtime-ts",
            "forma-rust-dsl",
            "forma-text",
        ]),
        "forma-ax" => Some(&[
            "forma-design",
            "forma-engine",
            "forma-kernel",
            "forma-layout",
            "forma-render",
            "forma-rust-dsl",
            "forma-text",
        ]),
        // E9-M1: 验收应用(无头工作台;model/workbench/actions/headless 四模块)。
        "forma-acceptance-app" => Some(&[
            "forma-ax",
            "forma-engine",
            "forma-design",
            "forma-kernel",
            "forma-layout",
            "forma-render",
            "forma-rust-dsl",
        ]),
        "forma-harness" => Some(&["forma-kernel"]),
        "forma-cli" => Some(&[
            "forma-ax",
            // E6 G3:verify 平台绑定探针直依 forma-design 冻结期望表真源。
            "forma-design",
            "forma-engine",
            "forma-harness",
            "forma-kernel",
            "forma-layout",
            "forma-render",
        ]),
        "forma-shell" => Some(&[
            "forma-design",
            "forma-engine",
            "forma-kernel",
            "forma-layout",
            "forma-render",
            "forma-text",
        ]),
        "forma-shell-native" => Some(&[
            "forma-engine",
            "forma-kernel",
            "forma-layout",
            "forma-rust-dsl",
            "forma-shell",
        ]),
        "forma-shell-native-android" => Some(&[
            "forma-engine",
            "forma-kernel",
            "forma-layout",
            "forma-render",
            "forma-rust-dsl", // E4:NativeActivity 宿主(host.rs)构建 E2E 视图
            "forma-shell",
            "forma-shell-native",
        ]),
        "forma-shell-native-ios" | "forma-shell-native-harmonyos" => Some(&[
            "forma-engine",
            "forma-kernel",
            "forma-layout",
            "forma-render",
            "forma-shell",
            "forma-shell-native",
        ]),
        // Linux 骨架仅用 kernel/layout/shell/shell-native(engine/render 未用到;
        // 注意 forma-shell 仍传递引入 text→parley→fontique,linux-gnu 目标会拉
        // fontconfig-sys,故该 crate 的 gtk-ffi 类型检查需原生 Linux 容器,见
        // scripts/cross-check.sh 的 podman 分支)。
        "forma-shell-native-linux" => Some(&[
            "forma-kernel",
            "forma-layout",
            "forma-shell",
            "forma-shell-native",
        ]),
        "forma-shell-native-macos" | "forma-shell-native-win32" => Some(&[
            "forma-engine",
            "forma-kernel",
            "forma-layout",
            "forma-render",
            "forma-rust-dsl",
            "forma-shell",
            "forma-shell-native",
        ]),
        "forma-shell-web" => Some(&[
            "forma-engine",
            "forma-kernel",
            "forma-layout",
            "forma-shell",
        ]),
        "forma-shell-web-demo" => Some(&[
            "forma-engine",
            "forma-kernel",
            "forma-layout",
            "forma-render",
            "forma-rust-dsl",
            "forma-shell",
            "forma-shell-web",
        ]),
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

/// 依赖表段头处置(B-2 修订)。
#[derive(Clone, Debug, PartialEq, Eq)]
enum DepsHeader {
    /// 普通依赖表:`[dependencies]`/`[dev-dependencies]`/`[build-dependencies]`
    /// 及 `[target.'cfg…'.dependencies]` 等变体——键即依赖名。
    DepsTable,
    /// 嵌套依赖子表(如 `[target.'cfg(windows)'.dependencies.windows-sys]`):
    /// 头里点名了依赖,键是版本/特性,不得再当依赖名。
    NestedDeps(String),
    /// 非依赖段。
    Other,
}

/// 段头分类:按 `.` 切分定位 `dependencies`/`*-dependencies` 段;
/// 其后还有段名即嵌套子表。cfg 字符串内含 `.` 的情况不支持(仓内不存在)。
fn classify_header(inner: &str) -> DepsHeader {
    let segs: Vec<&str> = inner.split('.').collect();
    let Some(pos) = segs
        .iter()
        .position(|s| *s == "dependencies" || s.ends_with("-dependencies"))
    else {
        return DepsHeader::Other;
    };
    if pos + 1 == segs.len() {
        DepsHeader::DepsTable
    } else {
        DepsHeader::NestedDeps(segs[pos + 1].to_owned())
    }
}

fn push_dep(deps: &mut Vec<String>, name: &str) {
    if !name.is_empty() && !deps.iter().any(|d| d == name) {
        deps.push(name.to_owned());
    }
}

/// 抽取全部依赖表的依赖名(path 或普通声明)。B-2 修订:此前只读
/// `[dependencies]`,`[target.'cfg'.…]`/dev/build 段是逃逸面——kernel 加
/// `[target.'cfg(any())'.dependencies]` 即可绕过红线对拍(评审 B-2)。现在
/// 覆盖所有 `*dependencies` 表(含嵌套子表头点名的依赖),顺序保持、去重。
pub fn dependency_names(manifest: &Path) -> Vec<String> {
    let Ok(text) = std::fs::read_to_string(manifest) else {
        return Vec::new();
    };
    let mut deps: Vec<String> = Vec::new();
    let mut mode = DepsHeader::Other;
    for raw in text.lines() {
        let line = raw.trim();
        if line.starts_with('[') {
            let inner = line.trim_start_matches('[').trim_end_matches(']');
            mode = classify_header(inner);
            if let DepsHeader::NestedDeps(dep) = &mode {
                push_dep(&mut deps, dep);
            }
            continue;
        }
        if mode != DepsHeader::DepsTable || line.is_empty() || line.starts_with('#') {
            continue;
        }
        let Some((name, _)) = line.split_once('=') else {
            continue;
        };
        push_dep(&mut deps, name.trim());
    }
    deps
}

/// 校验单个 crate(ADR-015 后覆盖全 23 crate);`None` = 未登记新 crate,
/// 跳过对拍并进 unlinted 通道显式报告(新 crate 逃逸警报)。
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
            let fingerprint = violation_fingerprint(rule, crate_name, &dep);
            violations.push(Violation {
                crate_name: crate_name.to_owned(),
                dep,
                rule,
                fingerprint,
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
    /// 不在边界对拍表内的 crate(B-2 修订:显式呈现,不再静默跳过——
    /// 白名单外 crate 此前零输出,新增 crate 落在红线视野外无人知晓)。
    pub unlinted: Vec<String>,
}

impl ArchLintOutput {
    /// 渲染为人类可读输出(M1:上限 50 条 + 缩窄提示)。
    #[must_use]
    pub fn render(&self) -> String {
        let note = self.unlinted_note();
        if self.violations.is_empty() {
            return format!(
                "arch-gate: clean ({} crates checked)\n{}",
                self.crates_checked, note
            );
        }
        let total = self.violations.len();
        let shown = total.min(MAX_VIOLATIONS);
        let mut text = String::new();
        for v in &self.violations[..shown] {
            text.push_str(&format!(
                "- {}: dep `{}` violates {}\n",
                v.crate_name, v.dep, v.rule
            ));
        }
        text.push_str(&note);
        if total > shown {
            text.push_str(&format!(
                "truncated: {total} -> {shown}; narrow_hint: \"传 path 收紧单 crate 或先修前 50 条\"\n"
            ));
        }
        text.push_str(&format!("arch-gate: {total} violations\n"));
        text
    }

    /// 未登记 crate 提示行;为空时零输出(保持既有 clean 行格式不变)。
    #[must_use]
    pub fn unlinted_note(&self) -> String {
        if self.unlinted.is_empty() {
            return String::new();
        }
        format!(
            "arch-gate: {} crate(s) not in boundary map (unlinted): {}\n",
            self.unlinted.len(),
            self.unlinted.join(", ")
        )
    }

    /// 按 2,000 字符硬顶整行截断。
    #[must_use]
    pub fn render_capped(&self) -> String {
        let mut text = self.render();
        if text.chars().count() > MAX_OUTPUT_CHARS {
            let cut: String = text.chars().take(MAX_OUTPUT_CHARS).collect();
            let boundary = cut.rfind('\n').unwrap_or(cut.len());
            text = format!(
                "{}…(truncated at {} chars)\n",
                &cut[..boundary],
                MAX_OUTPUT_CHARS
            );
        }
        text
    }
}

/// 扫描 workspace 并校验(核心;CLI 与 MCP 共用)。
///
/// # Errors
/// workspace 根无 `crates/` 时报 invalid(usage 语义)。
pub fn run_arch_scan(workspace_root: &Path) -> Result<ArchLintOutput, FormaError> {
    let crates = discover_crates(workspace_root);
    if crates.is_empty() {
        return Err(invalid("no crates found under crates/"));
    }
    let mut violations = Vec::new();
    let mut unlinted = Vec::new();
    for (name, dir) in &crates {
        if allowed_path_deps(name).is_none() {
            unlinted.push(name.clone());
        }
        violations.extend(lint_crate(name, &dir.join("Cargo.toml")));
    }
    Ok(ArchLintOutput {
        crates_checked: crates.len(),
        violations,
        unlinted,
    })
}

fn invalid(message: &str) -> FormaError {
    FormaError::InvalidOperation {
        reason: message.to_owned(),
    }
}

/// `forma/check_arch` 命令(ai-native §2.3 族 4)。
#[derive(Clone, Debug)]
pub struct CheckArchCommand {
    /// 仓库根(绝对路径)。
    pub repo: String,
    /// "diff"(默认)或 "audit";M1 两态同一扫描,diff 范围收紧延后 M2。
    pub mode: CheckArchMode,
}

/// 门禁模式。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum CheckArchMode {
    /// 默认:对比式门禁(M1 与 audit 同口径)。
    Diff,
    /// 全量审计。
    Audit,
}

fn command_from_call(call: &AgentToolCall) -> Result<CheckArchCommand, FormaError> {
    let PayloadValue::Map(map) = &call.payload else {
        return Err(invalid("check_arch expects an object payload"));
    };
    let repo = match map.get("repo") {
        Some(PayloadValue::Str(value)) if !value.trim().is_empty() => value.trim().to_owned(),
        _ => return Err(invalid("repo must be a non-empty absolute path")),
    };
    let mode = match map.get("mode") {
        None => CheckArchMode::Diff,
        Some(PayloadValue::Str(s)) if s == "diff" => CheckArchMode::Diff,
        Some(PayloadValue::Str(s)) if s == "audit" => CheckArchMode::Audit,
        Some(other) => {
            return Err(invalid(&format!(
                "mode must be \"diff\" or \"audit\", got {other:?}"
            )));
        }
    };
    Ok(CheckArchCommand { repo, mode })
}

/// 执行 `forma/check_arch`。
///
/// # Errors
/// repo 不存在、无 `crates/` 目录或 mode 非法时报 invalid。
pub fn execute(command: &CheckArchCommand) -> Result<String, FormaError> {
    let root = Path::new(command.repo.as_str());
    if !root.is_dir() {
        return Err(invalid("repo must be an existing directory"));
    }
    let output = run_arch_scan(root)?;
    Ok(output.render_capped())
}

/// `forma/check_arch` 工具提供者(ReadOnly)。
#[derive(Clone, Copy, Debug)]
pub struct ArchGateProvider;

impl AgentToolProvider for ArchGateProvider {
    fn list_tools(&self) -> Vec<AgentToolSpec> {
        vec![AgentToolSpec {
            name: TOOL_CHECK_ARCH.to_string(),
            description: String::from(
                "执行垂直切片边界门禁(红线 1/2/2b + 外部依赖登记对拍);mode=diff(默认)或 audit,输出违例清单与缩窄提示",
            ),
            input_schema: String::from(
                "{\"type\":\"object\",\"properties\":{\
                 \"repo\":{\"type\":\"string\",\"description\":\"仓库根绝对路径\"},\
                 \"mode\":{\"type\":\"string\",\"enum\":[\"diff\",\"audit\"]}},\
                 \"required\":[\"repo\"]}",
            ),
            risk_tier: RiskTier::ReadOnly,
        }]
    }

    fn execute_tool(
        &self,
        call: &AgentToolCall,
        approval: Option<HitlApprovalProof>,
    ) -> Result<AgentToolResult, FormaError> {
        let command = command_from_call(call)?;
        require_hitl_approval(RiskTier::ReadOnly, &call.tool, approval.as_ref())?;
        let text = execute(&command)?;
        Ok(AgentToolResult {
            output: PayloadValue::Str(text),
        })
    }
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
        let output = run_arch_scan(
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
    }

    #[test]
    fn kernel_external_dependency_is_a_violation() {
        let dir = std::env::temp_dir().join("forma-arch-gate-kernel");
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
        let dir = std::env::temp_dir().join("forma-arch-gate-engine");
        let manifest = write_manifest(
            &dir,
            "[package]\nname = \"forma-engine\"\n\n[dependencies]\nforma-render = { path = \"../forma-render\" }\n",
        );
        let violations = lint_crate("forma-engine", &manifest);
        assert_eq!(violations.len(), 1);
        assert_eq!(violations[0].rule, "red-1/2/2b");
    }

    #[test]
    fn target_section_dependency_is_linted() {
        let dir =
            std::env::temp_dir().join(format!("forma-arch-gate-target-{}", std::process::id(),));
        let manifest = write_manifest(
            &dir,
            "[package]\nname = \"forma-kernel\"\n\n[target.'cfg(any())'.dependencies]\nforma-layout = { path = \"../forma-layout\" }\n",
        );
        let violations = lint_crate("forma-kernel", &manifest);
        assert_eq!(violations.len(), 1, "{violations:?}");
        assert_eq!(violations[0].dep, "forma-layout");
        assert_eq!(violations[0].rule, "red-1/2/2b");
    }

    #[test]
    fn nested_dependency_table_declares_dep_without_feature_keys() {
        let dir =
            std::env::temp_dir().join(format!("forma-arch-gate-nested-{}", std::process::id(),));
        let manifest = write_manifest(
            &dir,
            "[package]\nname = \"forma-kernel\"\n\n[target.'cfg(windows)'.dependencies.windows-sys]\nversion = \"0.59\"\nfeatures = [\"Win32_Graphics\"]\n",
        );
        let violations = lint_crate("forma-kernel", &manifest);
        assert_eq!(violations.len(), 1, "{violations:?}");
        assert_eq!(violations[0].dep, "windows-sys");
        assert_eq!(violations[0].rule, "external-registry");
    }

    // M-4(PHASE-8-DEPSURFACE-GATE-M2/ADR-015):forma-ax path 依赖表外即违例,
    // 不再因整 crate 逃逸对拍而静默。
    #[test]
    fn forma_ax_unknown_path_dep_is_a_violation() {
        let dir =
            std::env::temp_dir().join(format!("forma-arch-gate-ax-path-{}", std::process::id(),));
        let manifest = write_manifest(
            &dir,
            "[package]\nname = \"forma-ax\"\n\n[dependencies]\nforma-harness = { path = \"../forma-harness\" }\n",
        );
        let violations = lint_crate("forma-ax", &manifest);
        assert_eq!(violations.len(), 1, "{violations:?}");
        assert_eq!(violations[0].dep, "forma-harness");
        assert_eq!(violations[0].rule, "red-1/2/2b");
    }

    // M-5(同上):外部依赖按宿主 crate 对拍——syn 只允许挂在 forma-harness,
    // 挂到 runtime-ts 必须报 external-registry。
    #[test]
    fn external_dep_registered_only_for_its_host_is_a_violation_elsewhere() {
        let dir =
            std::env::temp_dir().join(format!("forma-arch-gate-ext-host-{}", std::process::id(),));
        let manifest = write_manifest(
            &dir,
            "[package]\nname = \"forma-runtime-ts\"\n\n[dependencies]\nsyn = \"2\"\n",
        );
        let violations = lint_crate("forma-runtime-ts", &manifest);
        assert_eq!(violations.len(), 1, "{violations:?}");
        assert_eq!(violations[0].dep, "syn");
        assert_eq!(violations[0].rule, "external-registry");
    }

    // M-4/M-5 防回归锚:真实 forma-ax/forma-cli manifest 必须通过全量对拍
    // (ADR-015 溯源豁免集;依赖面一旦漂移即红)。
    #[test]
    fn forma_ax_and_cli_real_manifests_pass_full_surface_gate() {
        let workspace = Path::new(env!("CARGO_MANIFEST_DIR")).join("../..");
        for (crate_name, dir) in [("forma-ax", "forma-ax"), ("forma-cli", "forma-cli")] {
            let manifest = workspace.join("crates").join(dir).join("Cargo.toml");
            let violations = lint_crate(crate_name, &manifest);
            assert!(
                violations.is_empty(),
                "real {crate_name} manifest must pass full-surface gate: {violations:?}"
            );
        }
    }

    #[test]
    fn execute_clean_repo_reports_crate_count() {
        let root = std::env::temp_dir().join("forma-arch-gate-clean");
        std::fs::create_dir_all(root.join("crates/demo")).unwrap();
        write_manifest(
            &root.join("crates/demo"),
            "[package]\nname = \"demo-app\"\n\n[dependencies]\nanyhow = \"1\"\n",
        );
        let command = CheckArchCommand {
            repo: root.to_string_lossy().into_owned(),
            mode: CheckArchMode::Diff,
        };
        let text = execute(&command).unwrap();
        assert!(
            text.contains("arch-gate: clean (1 crates checked)"),
            "{text}"
        );
    }

    #[test]
    fn execute_rejects_bad_mode() {
        let payload = PayloadValue::Map(
            [
                (
                    "repo".to_owned(),
                    PayloadValue::Str(env!("CARGO_MANIFEST_DIR").to_owned()),
                ),
                ("mode".to_owned(), PayloadValue::Str("patch".to_owned())),
            ]
            .into_iter()
            .collect(),
        );
        let call = AgentToolCall {
            tool: TOOL_CHECK_ARCH.to_owned(),
            payload,
        };
        let error = command_from_call(&call).unwrap_err();
        assert!(error.to_string().contains("diff"), "{error}");
    }

    #[test]
    fn unlinted_crates_are_reported_not_skipped_silently() {
        let root =
            std::env::temp_dir().join(format!("forma-arch-gate-unlinted-{}", std::process::id(),));
        std::fs::create_dir_all(root.join("crates/demo")).unwrap();
        write_manifest(
            &root.join("crates/demo"),
            "[package]\nname = \"demo-app\"\n\n[dev-dependencies]\ninsta = \"1\"\n",
        );
        let output = run_arch_scan(&root).expect("scan");
        assert!(output.violations.is_empty());
        assert_eq!(output.unlinted, vec!["demo-app".to_owned()]);
        let text = output.render();
        assert!(
            text.contains("not in boundary map (unlinted): demo-app"),
            "{text}"
        );
    }

    #[test]
    fn render_truncates_over_cap() {
        let violations: Vec<Violation> = (0..60)
            .map(|i| Violation {
                crate_name: format!("forma-kernel-{i}"),
                dep: "serde".to_owned(),
                rule: "external-registry",
                fingerprint: String::from("fnv1a64:test"),
            })
            .collect();
        let output = ArchLintOutput {
            crates_checked: 60,
            violations,
            unlinted: Vec::new(),
        };
        let text = output.render_capped();
        // 50 行渲染已超 2000 字符硬顶,字符截断优先于条数截断行(ai-native §2.3 ≤2000 tok 语义)。
        assert!(text.contains("truncated at 2000 chars"), "{text}");
        assert!(text.chars().count() <= MAX_OUTPUT_CHARS + 64);
    }

    #[test]
    fn usage_error_when_no_crates_dir() {
        let root = std::env::temp_dir().join("forma-arch-gate-empty");
        std::fs::create_dir_all(&root).unwrap();
        let command = CheckArchCommand {
            repo: root.to_string_lossy().into_owned(),
            mode: CheckArchMode::Audit,
        };
        let error = execute(&command).unwrap_err();
        assert!(error.to_string().contains("no crates"), "{error}");
    }
}
