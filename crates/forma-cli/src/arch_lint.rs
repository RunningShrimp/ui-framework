//! `forma arch-lint`: `cargo metadata`-backed workspace architecture & `unsafe` gate (`SPEC-01-R2`).

use std::collections::{BTreeMap, BTreeSet};
use std::path::{Path, PathBuf};
use std::process::Command;

use forma_kernel::FormaError;
use serde::Serialize;
use serde_json::Value;

/// ADR-018 final 11 core crate allowlists: `(crate_name, space_separated_prod_deps, space_separated_dev_deps)`.
const CRATE_RULES: &[(&str, &str, &str)] = &[
    ("forma-kernel", "", ""),
    ("forma-layout", "forma-kernel taffy", ""),
    (
        "forma-text",
        "forma-kernel parley ttf-parser unicode-segmentation",
        "",
    ),
    (
        "forma-render",
        "forma-kernel png pollster vello vello_cpu wgpu",
        "",
    ),
    ("forma-design", "forma-kernel", ""),
    (
        "forma-runtime",
        "forma-design forma-kernel forma-layout forma-text",
        "forma-render",
    ),
    (
        "forma-platform",
        "forma-kernel forma-render forma-runtime js-sys objc2 objc2-app-kit objc2-core-foundation objc2-foundation objc2-quartz-core wasm-bindgen wayland-client wayland-protocols web-sys windows-sys",
        "",
    ),
    (
        "forma-rust-dsl",
        "forma-design forma-kernel forma-runtime",
        "forma-ax forma-layout forma-render",
    ),
    (
        "forma-runtime-ts",
        "forma-design forma-kernel forma-runtime rquickjs serde serde_json",
        "forma-layout forma-platform forma-render oxc_allocator oxc_codegen oxc_parser oxc_semantic oxc_span oxc_transformer",
    ),
    (
        "forma-ax",
        "base64 forma-design forma-kernel forma-platform forma-render forma-runtime serde_json",
        "forma-layout",
    ),
    (
        "forma-cli",
        "base64 clap forma-ax forma-design forma-kernel forma-platform forma-render forma-runtime forma-rust-dsl serde serde_json",
        "forma-platform forma-runtime-ts",
    ),
];

/// Registered non-core workspace packages under `examples/*`, `packages/*`, `tests/*`, and `bindings/*`.
const OUTER_MEMBERS: &[&str] = &[
    "forma-android-e2e",
    "forma-acceptance-app",
    "forma-embedded-demo",
    "forma-render-embedded",
    "forma-shell-web-demo",
    "forma-syntax",
    "forma-workbench",
    "forma-parity",
    "forma-uniffi",
];

/// Single architecture violation entry (`SPEC-01-R2.6`).
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct ArchViolation {
    /// Offending crate or workspace target name.
    #[serde(rename = "crate")]
    pub crate_name: String,
    /// Stable rule identifier.
    pub rule: String,
    /// Human-readable violation detail.
    pub detail: String,
    /// Workspace-relative file path.
    pub file: String,
    /// 1-based line number (`0` when manifest-level).
    pub line: usize,
}

/// Complete `arch-lint` report.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct ArchLintReport {
    /// Number of registered core crates checked.
    pub crates_checked: usize,
    /// All violations found.
    pub violations: Vec<ArchViolation>,
}

fn err_op(reason: impl Into<String>) -> FormaError {
    FormaError::InvalidOperation {
        reason: reason.into(),
    }
}

fn push_v(
    out: &mut Vec<ArchViolation>,
    c: &str,
    rule: &str,
    detail: String,
    file: &str,
    line: usize,
) {
    out.push(ArchViolation {
        crate_name: c.into(),
        rule: rule.into(),
        detail,
        file: file.into(),
        line,
    });
}

/// Standalone `[workspace]` manifests validated for external dependency registry coverage.
const STANDALONE_MANIFESTS: &[&str] = &[
    "apps/forma-inspect/Cargo.toml",
    "apps/forma-hmi-twin/Cargo.toml",
    "bindings/forma-ohos-napi/Cargo.toml",
    "bindings/forma-uniffi/Cargo.toml",
    "examples/forma-embedded-mcu/Cargo.toml",
    "examples/forma-embedded-rpi/Cargo.toml",
];

fn run_cargo_metadata(manifest_path: &Path) -> Result<String, FormaError> {
    let out = Command::new("cargo")
        .args([
            "metadata",
            "--format-version",
            "1",
            "--no-deps",
            "--manifest-path",
        ])
        .arg(manifest_path)
        .output()
        .map_err(|e| err_op(format!("cargo metadata failed: {e}")))?;
    if !out.status.success() {
        return Err(err_op(format!(
            "cargo metadata failed for {}: {}",
            manifest_path.display(),
            String::from_utf8_lossy(&out.stderr).trim()
        )));
    }
    String::from_utf8(out.stdout).map_err(|e| err_op(format!("metadata not utf-8: {e}")))
}

/// Run `cargo metadata --format-version 1 --no-deps` and validate the workspace.
pub fn run_arch_lint(workspace_root: &Path) -> Result<ArchLintReport, FormaError> {
    let json = run_cargo_metadata(&workspace_root.join("Cargo.toml"))?;
    let mut report = lint_metadata_json_inner(&json, workspace_root, true)?;
    let canon = workspace_root
        .canonicalize()
        .unwrap_or_else(|_| workspace_root.to_path_buf());
    let registry_path = canon.join("docs/design/DEPENDENCY-REGISTRY.md");
    if registry_path.is_file() {
        let md = std::fs::read_to_string(&registry_path)
            .map_err(|e| err_op(format!("read {}: {e}", registry_path.display())))?;
        let registered = parse_dependency_registry(&md);
        for rel_manifest in STANDALONE_MANIFESTS {
            let manifest_path = workspace_root.join(rel_manifest);
            if !manifest_path.is_file() {
                continue;
            }
            let standalone_json = run_cargo_metadata(&manifest_path)?;
            lint_standalone_manifest_json(
                &standalone_json,
                workspace_root,
                &registered,
                &mut report.violations,
            )?;
        }
    }
    let lsan_supp = canon.join("scripts/lsan-gpu.supp");
    if let Err(errs) = check_lsan_supp_breadth(&lsan_supp) {
        for detail in errs {
            push_v(
                &mut report.violations,
                "workspace",
                "lsan-supp-breadth",
                detail,
                "scripts/lsan-gpu.supp",
                0,
            );
        }
    }
    report.violations.sort_by(|a, b| {
        (&a.crate_name, &a.rule, &a.file, a.line, &a.detail).cmp(&(
            &b.crate_name,
            &b.rule,
            &b.file,
            b.line,
            &b.detail,
        ))
    });
    Ok(report)
}

fn lint_standalone_manifest_json(
    metadata_json: &str,
    workspace_root: &Path,
    registered: &BTreeSet<(String, String)>,
    violations: &mut Vec<ArchViolation>,
) -> Result<(), FormaError> {
    let canon = workspace_root
        .canonicalize()
        .unwrap_or_else(|_| workspace_root.to_path_buf());
    let doc: Value = serde_json::from_str(metadata_json)
        .map_err(|e| err_op(format!("invalid metadata json: {e}")))?;
    let member_ids: BTreeSet<&str> = doc
        .get("workspace_members")
        .and_then(Value::as_array)
        .ok_or_else(|| err_op("metadata missing workspace_members"))?
        .iter()
        .filter_map(Value::as_str)
        .collect();
    let packages = doc
        .get("packages")
        .and_then(Value::as_array)
        .ok_or_else(|| err_op("metadata missing packages"))?;
    for pkg in packages {
        let id = pkg.get("id").and_then(Value::as_str).unwrap_or_default();
        if !member_ids.contains(id) {
            continue;
        }
        let name = pkg.get("name").and_then(Value::as_str).unwrap_or_default();
        let mp = Path::new(
            pkg.get("manifest_path")
                .and_then(Value::as_str)
                .unwrap_or_default(),
        );
        let rel = mp
            .strip_prefix(&canon)
            .or_else(|_| mp.strip_prefix(workspace_root))
            .map(|p| p.to_string_lossy().replace('\\', "/"))
            .unwrap_or_else(|_| rel_path(&canon, mp));
        for dep in pkg
            .get("dependencies")
            .and_then(Value::as_array)
            .into_iter()
            .flatten()
        {
            let Some(real) = dep.get("name").and_then(Value::as_str) else {
                continue;
            };
            let is_intra_repo = dep
                .get("path")
                .and_then(Value::as_str)
                .map(Path::new)
                .is_some_and(|p| {
                    let p_canon = p.canonicalize().unwrap_or_else(|_| p.to_path_buf());
                    p_canon.starts_with(&canon) || p.starts_with(workspace_root)
                });
            if !is_intra_repo && !registered.contains(&(name.to_owned(), real.to_owned())) {
                push_v(
                    violations,
                    name,
                    "unregistered-external-dep",
                    format!(
                        "external dependency `{real}` of `{name}` is not registered in docs/design/DEPENDENCY-REGISTRY.md"
                    ),
                    &rel,
                    0,
                );
            }
        }
    }
    Ok(())
}

/// Validate synthetic or real `cargo metadata --format-version 1 --no-deps` JSON plus source scan.
pub fn lint_metadata_json(
    metadata_json: &str,
    workspace_root: &Path,
) -> Result<ArchLintReport, FormaError> {
    lint_metadata_json_inner(metadata_json, workspace_root, false)
}

fn lint_metadata_json_inner(
    metadata_json: &str,
    workspace_root: &Path,
    require_registry: bool,
) -> Result<ArchLintReport, FormaError> {
    let canon = workspace_root
        .canonicalize()
        .unwrap_or_else(|_| workspace_root.to_path_buf());
    let doc: Value = serde_json::from_str(metadata_json)
        .map_err(|e| err_op(format!("invalid metadata json: {e}")))?;
    let member_ids: BTreeSet<&str> = doc
        .get("workspace_members")
        .and_then(Value::as_array)
        .ok_or_else(|| err_op("metadata missing workspace_members"))?
        .iter()
        .filter_map(Value::as_str)
        .collect();
    let packages = doc
        .get("packages")
        .and_then(Value::as_array)
        .ok_or_else(|| err_op("metadata missing packages"))?;

    let mut violations = Vec::new();
    let mut graph: BTreeMap<String, BTreeSet<String>> = BTreeMap::new();
    let mut core_names = BTreeSet::new();
    let mut ws_names = BTreeSet::new();
    let mut outer_names: BTreeSet<String> = OUTER_MEMBERS.iter().map(|s| (*s).into()).collect();
    let mut ws_pkgs = Vec::new();
    for pkg in packages {
        let id = pkg.get("id").and_then(Value::as_str).unwrap_or_default();
        if !member_ids.contains(id) {
            continue;
        }
        let name = pkg.get("name").and_then(Value::as_str).unwrap_or_default();
        ws_names.insert(name.to_owned());
        let mp = Path::new(
            pkg.get("manifest_path")
                .and_then(Value::as_str)
                .unwrap_or_default(),
        );
        let rel = mp
            .strip_prefix(&canon)
            .or_else(|_| mp.strip_prefix(workspace_root))
            .map(|p| p.to_string_lossy().replace('\\', "/"))
            .unwrap_or_else(|_| rel_path(&canon, mp));
        if rel.starts_with("crates/") {
            core_names.insert(name.to_owned());
        } else if rel.starts_with("examples/")
            || rel.starts_with("packages/")
            || rel.starts_with("tests/")
            || rel.starts_with("bindings/")
        {
            outer_names.insert(name.to_owned());
        }
        ws_pkgs.push((name.to_owned(), rel, pkg));
    }

    let registry_path = canon.join("docs/design/DEPENDENCY-REGISTRY.md");
    let registered_deps = if registry_path.is_file() {
        let md = std::fs::read_to_string(&registry_path)
            .map_err(|e| err_op(format!("read {}: {e}", registry_path.display())))?;
        Some(parse_dependency_registry(&md))
    } else {
        if require_registry {
            push_v(
                &mut violations,
                "workspace",
                "missing-dependency-registry",
                "docs/design/DEPENDENCY-REGISTRY.md is missing".into(),
                "docs/design/DEPENDENCY-REGISTRY.md",
                0,
            );
        }
        None
    };

    let mut crates_checked = 0usize;
    for (name, rel, pkg) in &ws_pkgs {
        if let Some(ref registered) = registered_deps
            && (rel.starts_with("crates/")
                || rel.starts_with("bindings/")
                || rel.starts_with("examples/")
                || rel.starts_with("packages/")
                || rel.starts_with("tests/"))
        {
            for dep in pkg
                .get("dependencies")
                .and_then(Value::as_array)
                .into_iter()
                .flatten()
            {
                let Some(real) = dep.get("name").and_then(Value::as_str) else {
                    continue;
                };
                if !ws_names.contains(real)
                    && !registered.contains(&(name.clone(), real.to_owned()))
                {
                    push_v(
                        &mut violations,
                        name,
                        "unregistered-external-dep",
                        format!(
                            "external dependency `{real}` of `{name}` is not registered in docs/design/DEPENDENCY-REGISTRY.md"
                        ),
                        rel,
                        0,
                    );
                }
            }
        }
        if !rel.starts_with("crates/") {
            continue;
        }
        let Some(&(_, prod, dev)) = CRATE_RULES.iter().find(|r| r.0 == name.as_str()) else {
            push_v(
                &mut violations,
                name,
                "unregistered-crate",
                format!("crate `{name}` under crates/ is unregistered"),
                rel,
                0,
            );
            continue;
        };
        crates_checked += 1;
        let edges = graph.entry(name.clone()).or_default();
        for dep in pkg
            .get("dependencies")
            .and_then(Value::as_array)
            .into_iter()
            .flatten()
        {
            // SPEC-01-R2.2: always check real `dep.name`, never `dep.rename`.
            let Some(real) = dep.get("name").and_then(Value::as_str) else {
                continue;
            };
            let (allowed, sec) = match dep.get("kind").and_then(Value::as_str) {
                Some("dev") => (dev, "dev-dependencies"),
                Some("build") => ("", "build-dependencies"),
                None => (prod, "dependencies"),
                Some(other) => {
                    push_v(
                        &mut violations,
                        name,
                        "disallowed-dependencies",
                        format!("unknown dependency kind `{other}` for `{real}`"),
                        rel,
                        0,
                    );
                    continue;
                }
            };
            if outer_names.contains(real) {
                push_v(
                    &mut violations,
                    name,
                    "core-depends-on-outer",
                    format!("`{name}` depends on example/test `{real}` in [{sec}]"),
                    rel,
                    0,
                );
            } else if !allowed.split_whitespace().any(|a| a == real) {
                let alias = dep
                    .get("rename")
                    .and_then(Value::as_str)
                    .map(|r| format!(" (aliased as `{r}`)"))
                    .unwrap_or_default();
                push_v(
                    &mut violations,
                    name,
                    &format!("disallowed-{sec}"),
                    format!("`{real}`{alias} not allowed in `{name}` [{sec}]"),
                    rel,
                    0,
                );
            }
            if core_names.contains(real) {
                edges.insert(real.to_owned());
            }
        }
    }

    detect_cycles(&graph, &mut violations);
    for dir_name in [
        "crates", "examples", "tests", "bindings", "packages", "apps", "recipes",
    ] {
        let mut files = Vec::new();
        collect_rs_files(&canon.join(dir_name), &mut files);
        files.sort();
        for path in files {
            if let Ok(src) = std::fs::read_to_string(&path) {
                scan_rust_source(&rel_path(&canon, &path), &src, &mut violations);
            }
        }
    }
    let mut safety_violations = Vec::new();
    check_safety_comments(&canon, &mut safety_violations);
    for msg in safety_violations {
        let (file, line, detail) = parse_safety_violation(&msg);
        let crate_name = file.split('/').nth(1).unwrap_or("workspace");
        push_v(
            &mut violations,
            crate_name,
            "missing-safety-comment",
            detail.to_owned(),
            file,
            line,
        );
    }
    violations.sort_by(|a, b| {
        (&a.crate_name, &a.rule, &a.file, a.line, &a.detail).cmp(&(
            &b.crate_name,
            &b.rule,
            &b.file,
            b.line,
            &b.detail,
        ))
    });
    Ok(ArchLintReport {
        crates_checked,
        violations,
    })
}

fn detect_cycles(graph: &BTreeMap<String, BTreeSet<String>>, violations: &mut Vec<ArchViolation>) {
    let (mut state, mut stack, mut seen) = (BTreeMap::new(), Vec::new(), BTreeSet::new());
    for node in graph.keys() {
        if state.get(node.as_str()).copied().unwrap_or(0) == 0 {
            dfs_cycle(node, graph, &mut state, &mut stack, &mut seen, violations);
        }
    }
}

fn dfs_cycle<'a>(
    node: &'a str,
    graph: &'a BTreeMap<String, BTreeSet<String>>,
    state: &mut BTreeMap<&'a str, u8>,
    stack: &mut Vec<&'a str>,
    seen: &mut BTreeSet<String>,
    violations: &mut Vec<ArchViolation>,
) {
    state.insert(node, 1);
    stack.push(node);
    for next in graph.get(node).into_iter().flatten() {
        match state.get(next.as_str()).copied().unwrap_or(0) {
            0 => dfs_cycle(next, graph, state, stack, seen, violations),
            1 => {
                if let Some(pos) = stack.iter().position(|n| *n == next.as_str()) {
                    let mut cyc = stack[pos..].to_vec();
                    cyc.push(next);
                    let desc = cyc.join(" -> ");
                    if seen.insert(desc.clone()) {
                        push_v(
                            violations,
                            node,
                            "dependency-cycle",
                            format!("directed cycle: {desc}"),
                            &format!("crates/{node}/Cargo.toml"),
                            0,
                        );
                    }
                }
            }
            _ => {}
        }
    }
    stack.pop();
    state.insert(node, 2);
}

fn collect_rs_files(dir: &Path, out: &mut Vec<PathBuf>) {
    for entry in std::fs::read_dir(dir).into_iter().flatten().flatten() {
        let p = entry.path();
        if entry.file_name() == "target" || entry.file_name() == ".git" {
            continue;
        }
        if p.is_dir() {
            collect_rs_files(&p, out);
        } else if p.extension().and_then(|s| s.to_str()) == Some("rs") {
            out.push(p);
        }
    }
}

/// Exempt paths for `unsafe` (ADR-008/011/018: strictly isolated to `<os>/ffi.rs`, `gpu_window.rs`, `android-e2e`, and `forma-ohos-napi/src/capi.rs`).
fn is_unsafe_exempt(rel: &str) -> bool {
    (rel.starts_with("crates/forma-platform/src/") && rel.ends_with("/ffi.rs"))
        || rel == "crates/forma-render/src/gpu_window.rs"
        || rel.starts_with("examples/android-e2e/src/")
        || rel == "bindings/forma-ohos-napi/src/capi.rs"
}

fn is_ffi_raw_exempt(rel: &str) -> bool {
    (rel.starts_with("crates/forma-platform/src/") && rel.ends_with("/ffi.rs"))
        || rel.starts_with("examples/android-e2e/src/")
        || rel == "bindings/forma-ohos-napi/src/capi.rs"
}

/// Directories scanned for mandatory `// SAFETY:` annotations (`SPEC-V6-01-R5`).
const SAFETY_SCAN_DIRS: &[&str] = &["crates", "bindings", "packages", "examples"];

/// Maximum upward line lookback from an `unsafe` keyword line (inclusive: `[ln-4..=ln]`).
const SAFETY_LOOKBACK: usize = 4;

/// Minimum pattern length after `leak:` to block short generic prefixes (`lib`, `so`, `libc`).
const LSAN_MIN_PATTERN_LEN: usize = 5;

/// Marks 0-based line entries where `SAFETY:` appears at a word boundary inside `comment`
/// followed by non-empty justification text (after stripping nested trailing `*/`).
fn mark_safety_lines(comment: &str, start_line: usize, safety_lines: &mut [bool]) {
    const MARKER: &str = "SAFETY:";
    for (offset, raw_line) in comment.split('\n').enumerate() {
        let bytes = raw_line.as_bytes();
        let mut search_from = 0usize;
        while let Some(rel_pos) = raw_line[search_from..].find(MARKER) {
            let pos = search_from + rel_pos;
            let word_start =
                pos == 0 || !(bytes[pos - 1].is_ascii_alphanumeric() || bytes[pos - 1] == b'_');
            if word_start {
                let mut reason = raw_line[pos + MARKER.len()..].trim();
                while let Some(s) = reason.strip_suffix("*/") {
                    reason = s.trim();
                }
                if !reason.is_empty()
                    && let Some(slot) = safety_lines.get_mut(start_line + offset)
                {
                    *slot = true;
                }
            }
            search_from = pos + MARKER.len();
        }
    }
}

/// Scans `crates/`, `bindings/`, `packages/`, and `examples/` production Rust code (without
/// exempting `is_unsafe_exempt`) for `unsafe {`, multiline `unsafe\n{`, `unsafe /*...*/ {`,
/// `unsafe fn`, and `unsafe impl` missing a non-empty `SAFETY:` comment within 4 lines above.
fn check_safety_comments(root: &Path, violations: &mut Vec<String>) {
    for dir_name in SAFETY_SCAN_DIRS {
        let mut files = Vec::new();
        collect_rs_files(&root.join(dir_name), &mut files);
        files.sort();
        for path in files {
            if let Ok(src) = std::fs::read_to_string(&path) {
                scan_file_safety_comments(&rel_path(root, &path), &src, violations);
            }
        }
    }
}

/// Scans a single source file (skipping `#[cfg(test)]` items) for missing `// SAFETY:` comments.
fn scan_file_safety_comments(rel: &str, src: &str, violations: &mut Vec<String>) {
    let (stripped, safety_lines) = strip_comments_and_strings_with_safety(src);
    let mut in_test = Vec::new();
    let (mut pending_test, mut test_depth, mut depth) = (false, None::<usize>, 0usize);
    for line in stripped.split('\n') {
        let t = line.trim();
        if test_depth.is_none() && t.contains("#[cfg(test)]") {
            pending_test = true;
        }
        in_test.push(test_depth.is_some() || pending_test);
        let (opens, closes) = (line.matches('{').count(), line.matches('}').count());
        if pending_test && opens > 0 && test_depth.is_none() {
            test_depth = Some(depth);
            pending_test = false;
        }
        depth = depth.saturating_add(opens).saturating_sub(closes);
        if test_depth.is_some_and(|d| depth <= d) {
            test_depth = None;
        }
        if pending_test && t.ends_with(';') {
            pending_test = false;
        }
    }

    let b = stripped.as_bytes();
    let (mut i, mut line) = (0usize, 1usize);
    while i < b.len() {
        skip_ws(b, &mut i, &mut line);
        if i >= b.len() {
            break;
        }
        if b[i].is_ascii_alphabetic() || b[i] == b'_' {
            let (start, tok_line) = (i, line);
            let tok = read_ident(b, &mut i);
            let is_raw_ident = start >= 2 && b[start - 1] == b'#' && b[start - 2] == b'r';
            if !is_raw_ident && tok == b"unsafe" {
                let (mut j, mut j_line) = (i, line);
                skip_ws(b, &mut j, &mut j_line);
                let kind = if b.get(j) == Some(&b'{') {
                    Some("unsafe {")
                } else if b
                    .get(j)
                    .is_some_and(|c| c.is_ascii_alphabetic() || *c == b'_')
                {
                    match read_ident(b, &mut j) {
                        b"fn" => Some("unsafe fn"),
                        b"impl" => Some("unsafe impl"),
                        _ => None,
                    }
                } else {
                    None
                };
                if let Some(kind) = kind
                    && !in_test
                        .get(tok_line.saturating_sub(1))
                        .copied()
                        .unwrap_or(false)
                {
                    let idx = tok_line.saturating_sub(1);
                    let has_safety = (idx.saturating_sub(SAFETY_LOOKBACK)..=idx)
                        .any(|k| safety_lines.get(k).copied().unwrap_or(false));
                    if !has_safety {
                        violations.push(format!(
                            "{rel}:{tok_line}: missing // SAFETY: comment within {SAFETY_LOOKBACK} lines of `{kind}`"
                        ));
                    }
                }
            }
        } else {
            i += 1;
        }
    }
}

/// Parses `"{rel}:{line}: {detail}"` emitted by `check_safety_comments` without panicking.
fn parse_safety_violation(msg: &str) -> (&str, usize, &str) {
    let Some((prefix, detail)) = msg.split_once(": ") else {
        return ("", 0, msg);
    };
    let Some((file, line_str)) = prefix.rsplit_once(':') else {
        return (prefix, 0, detail);
    };
    let line = line_str.parse::<usize>().unwrap_or(0);
    (file, line, detail)
}

/// Rejects missing, empty, non-`leak:`, short, wildcard/regex, malformed, or crate-matching
/// rules inside `scripts/lsan-gpu.supp` (`SPEC-V6-01-R4`).
fn check_lsan_supp_breadth(path: &Path) -> Result<(), Vec<String>> {
    let content = std::fs::read_to_string(path)
        .map_err(|e| vec![format!("failed to read {}: {e}", path.display())])?;
    let mut errors = Vec::new();
    let mut rule_count = 0usize;
    for (idx, line) in content.lines().enumerate() {
        let t = line.trim();
        if t.is_empty() || t.starts_with('#') {
            continue;
        }
        rule_count += 1;
        let line_no = idx + 1;
        let Some(pat) = t.strip_prefix("leak:") else {
            errors.push(format!(
                "line {line_no}: rule `{t}` does not start with `leak:`"
            ));
            continue;
        };
        if let Err(reason) = is_valid_lsan_pattern(pat) {
            errors.push(format!("line {line_no}: {reason}"));
        }
    }
    if rule_count == 0 {
        errors.push(format!("{} has no leak rules", path.display()));
    }
    if errors.is_empty() {
        Ok(())
    } else {
        Err(errors)
    }
}

/// Validates a single pattern suffix after `leak:`.
fn is_valid_lsan_pattern(pat: &str) -> Result<(), String> {
    if pat.is_empty() {
        return Err("empty leak pattern".into());
    }
    if pat.len() < LSAN_MIN_PATTERN_LEN {
        return Err(format!(
            "pattern `{pat}` shorter than {LSAN_MIN_PATTERN_LEN} chars"
        ));
    }
    let lower = pat.to_ascii_lowercase();
    for forbidden in ["forma", "vello", "wgpu"] {
        if lower.contains(forbidden) {
            return Err(format!(
                "pattern `{pat}` matches forbidden crate prefix `{forbidden}`"
            ));
        }
    }
    let valid_chars = pat.split('.').all(|seg| {
        !seg.is_empty()
            && seg
                .bytes()
                .all(|b| b.is_ascii_alphanumeric() || b == b'_' || b == b'-')
    });
    if !valid_chars {
        return Err(format!(
            "pattern `{pat}` contains disallowed wildcard, regex, whitespace, or dot sequence"
        ));
    }
    Ok(())
}

struct PubItemState {
    kind: &'static str,
    start_line: usize,
    buf: String,
    brace_depth: usize,
    saw_brace: bool,
    flagged: bool,
}

/// Parse the Cargo dependency table (first table with `| crate |` header, ending at next `## `).
fn parse_dependency_registry(md: &str) -> BTreeSet<(String, String)> {
    let mut pairs = BTreeSet::new();
    let mut in_cargo_table = false;
    for line in md.lines() {
        let t = line.trim();
        if t.starts_with("## ") {
            if in_cargo_table {
                break;
            }
            continue;
        }
        if !t.starts_with('|') || !t.ends_with('|') {
            continue;
        }
        let cols: Vec<&str> = t.trim_matches('|').split('|').map(str::trim).collect();
        if cols.len() < 3 {
            continue;
        }
        if !in_cargo_table {
            if cols[0] == "crate" {
                in_cargo_table = true;
            }
            continue;
        }
        if cols
            .iter()
            .all(|c| !c.is_empty() && c.chars().all(|ch| matches!(ch, '-' | ':' | ' ')))
        {
            continue;
        }
        let deps = parse_dep_tokens(cols[0]);
        let hosts = parse_host_tokens(cols[1]);
        for host in &hosts {
            for dep in &deps {
                pairs.insert((host.clone(), dep.clone()));
            }
        }
    }
    pairs
}

fn parse_dep_tokens(col: &str) -> Vec<String> {
    let mut out = Vec::new();
    let mut rest = col;
    while let Some(open) = rest.find('`') {
        let after = &rest[open + 1..];
        let Some(close) = after.find('`') else {
            break;
        };
        let tok = after[..close].trim();
        if !tok.is_empty() {
            out.push(tok.to_owned());
        }
        rest = &after[close + 1..];
    }
    if out.is_empty() {
        for tok in col.split('/').map(str::trim) {
            if !tok.is_empty() {
                out.push(tok.to_owned());
            }
        }
    }
    out
}

fn parse_host_tokens(col: &str) -> Vec<String> {
    // Drop parenthesized path annotations like `(`bindings/forma-uniffi`)` before splitting on `/`.
    let mut cleaned = String::with_capacity(col.len());
    let mut paren_depth = 0usize;
    for ch in col.chars() {
        match ch {
            '(' => paren_depth += 1,
            ')' => paren_depth = paren_depth.saturating_sub(1),
            _ if paren_depth == 0 => cleaned.push(ch),
            _ => {}
        }
    }
    cleaned
        .replace('`', "")
        .split('/')
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(ToOwned::to_owned)
        .collect()
}

fn scan_rust_source(rel: &str, source: &str, violations: &mut Vec<ArchViolation>) {
    let crate_name = rel.split('/').nth(1).unwrap_or("workspace");
    let unsafe_ok = is_unsafe_exempt(rel);
    let ffi_raw_ok = is_ffi_raw_exempt(rel);
    let stripped = strip_comments_and_strings(source);
    if !unsafe_ok {
        scan_unsafe_tokens(&stripped, crate_name, rel, violations);
    }
    let (mut pending_test, mut test_depth, mut depth) = (false, None::<usize>, 0usize);
    let mut extern_depth: Option<usize> = None;
    let mut pub_fn: Option<(usize, String)> = None;
    let mut pub_item: Option<PubItemState> = None;

    for (idx, line) in stripped.lines().enumerate() {
        let (ln, t) = (idx + 1, line.trim());
        if test_depth.is_none() && t.contains("#[cfg(test)]") {
            pending_test = true;
        }
        let in_extern = extern_depth.is_some();
        if test_depth.is_none() {
            if rel.starts_with("crates/") && is_pub_ffi_mod(t) {
                push_v(
                    violations,
                    crate_name,
                    "pub-ffi-module",
                    "pub mod ffi exposes internal FFI module outside crate boundary".into(),
                    rel,
                    ln,
                );
            }
            if pub_fn.is_none() && is_pub_fn_start(t) {
                pub_fn = Some((ln, String::new()));
            }
            if let Some((start, ref mut buf)) = pub_fn {
                buf.push(' ');
                buf.push_str(t);
                if t.contains('{') || t.contains(';') {
                    let sig = buf.split('{').next().unwrap_or(buf.as_str());
                    if contains_raw_ptr(sig) {
                        let allowed = ffi_raw_ok && (in_extern || is_pub_fn_unsafe(sig));
                        if !allowed {
                            push_v(
                                violations,
                                crate_name,
                                "pub-raw-pointer",
                                if ffi_raw_ok {
                                    "non-unsafe pub fn exposes raw pointer inside FFI module".into()
                                } else {
                                    "pub fn exposes raw pointer outside FFI module".into()
                                },
                                rel,
                                start,
                            );
                        }
                    }
                    pub_fn = None;
                }
            } else if !ffi_raw_ok {
                if pub_item.is_none()
                    && let Some(kind) = pub_raw_item_kind(t)
                {
                    pub_item = Some(PubItemState {
                        kind,
                        start_line: ln,
                        buf: String::new(),
                        brace_depth: 0,
                        saw_brace: false,
                        flagged: false,
                    });
                }
                if let Some(ref mut item) = pub_item {
                    item.buf.push('\n');
                    item.buf.push_str(t);
                    if !item.flagged && raw_ptr_token(t) && contains_raw_ptr(&item.buf) {
                        item.flagged = true;
                        push_v(
                            violations,
                            crate_name,
                            "pub-raw-pointer",
                            format!("pub {} exposes raw pointer outside FFI module", item.kind),
                            rel,
                            item.start_line,
                        );
                    }
                    let mut ended = false;
                    for ch in t.chars() {
                        match ch {
                            '{' => {
                                item.brace_depth += 1;
                                item.saw_brace = true;
                            }
                            '}' => {
                                item.brace_depth = item.brace_depth.saturating_sub(1);
                                if matches!(item.kind, "struct" | "enum" | "union")
                                    && item.saw_brace
                                    && item.brace_depth == 0
                                {
                                    ended = true;
                                }
                            }
                            ';' if item.brace_depth == 0 => {
                                ended = true;
                            }
                            _ => {}
                        }
                    }
                    if ended {
                        pub_item = None;
                    }
                }
            }
        }
        let (opens, closes) = (line.matches('{').count(), line.matches('}').count());
        if ffi_raw_ok && extern_depth.is_none() && opens > 0 && is_extern_block_open(t) {
            extern_depth = Some(depth);
        }
        if pending_test && opens > 0 && test_depth.is_none() {
            test_depth = Some(depth);
            pending_test = false;
        }
        depth = depth.saturating_add(opens).saturating_sub(closes);
        if extern_depth.is_some_and(|d| depth <= d) {
            extern_depth = None;
        }
        if test_depth.is_some_and(|d| depth <= d) {
            test_depth = None;
        }
        if pending_test && t.ends_with(';') {
            pending_test = false;
        }
    }
}

fn skip_leading_attrs(mut s: &str) -> &str {
    loop {
        s = s.trim_start();
        let Some(after_hash) = s.strip_prefix('#') else {
            return s;
        };
        let after_hash = after_hash.trim_start();
        if !after_hash.starts_with('[') {
            return s;
        }
        let mut depth = 0usize;
        let mut end = None;
        for (idx, ch) in after_hash.char_indices() {
            match ch {
                '[' => depth += 1,
                ']' => {
                    depth -= 1;
                    if depth == 0 {
                        end = Some(idx + 1);
                        break;
                    }
                }
                _ => {}
            }
        }
        let Some(next) = end else {
            return s;
        };
        s = &after_hash[next..];
    }
}

fn strip_pub_vis(s: &str) -> Option<&str> {
    let rest = skip_leading_attrs(s).strip_prefix("pub")?;
    match rest.strip_prefix('(') {
        Some(inner) => inner.find(')').map(|end| &inner[end + 1..]),
        None => rest.starts_with(char::is_whitespace).then_some(rest),
    }
}

fn is_pub_ffi_mod(t: &str) -> bool {
    let Some(after_pub) = skip_leading_attrs(t).strip_prefix("pub") else {
        return false;
    };
    // Only flag unrestricted `pub mod ffi` / `pub mod r#ffi`, not `pub(crate) mod ffi`.
    if !after_pub.starts_with(char::is_whitespace) {
        return false;
    }
    let tokens: Vec<&str> = after_pub.split_whitespace().collect();
    if tokens.first() != Some(&"mod") {
        return false;
    }
    tokens.get(1).is_some_and(|raw| {
        let name = raw.strip_prefix("r#").unwrap_or(raw);
        name == "ffi" || name.starts_with("ffi;") || name.starts_with("ffi{")
    })
}

fn pub_raw_item_kind(t: &str) -> Option<&'static str> {
    let rest = strip_pub_vis(t)?;
    let mut tokens = rest.split_whitespace();
    match tokens.next()? {
        "struct" => Some("struct"),
        "enum" => Some("enum"),
        "union" => Some("union"),
        "type" => Some("type"),
        "static" => Some("static"),
        "const" => match tokens.next() {
            Some("fn" | "unsafe" | "async" | "extern") | None => None,
            Some(_) => Some("const"),
        },
        _ => None,
    }
}

fn strip_phantom_data(s: &str) -> String {
    let bytes = s.as_bytes();
    let needle = b"PhantomData";
    let mut out = String::with_capacity(s.len());
    let mut i = 0usize;
    while i < bytes.len() {
        let word_start = i == 0 || !(bytes[i - 1].is_ascii_alphanumeric() || bytes[i - 1] == b'_');
        if word_start && bytes[i..].starts_with(needle) {
            let mut j = i + needle.len();
            while j < bytes.len() && bytes[j].is_ascii_whitespace() {
                j += 1;
            }
            if bytes.get(j) == Some(&b'<') {
                // Skip `PhantomData<...>` markers (including `fn(...) -> ...`) so !Send/!Sync markers pass.
                let mut angle = 1usize;
                j += 1;
                while j < bytes.len() && angle > 0 {
                    match bytes[j] {
                        b'<' => angle += 1,
                        b'>' if bytes[j - 1] != b'-' => angle -= 1,
                        _ => {}
                    }
                    j += 1;
                }
                i = j;
                continue;
            }
        }
        let ch = s[i..].chars().next().unwrap_or(' ');
        out.push(ch);
        i += ch.len_utf8();
    }
    out
}

fn raw_ptr_token(s: &str) -> bool {
    for kw in ["*mut", "*const"] {
        let mut rest = s;
        while let Some(pos) = rest.find(kw) {
            let after = &rest[pos + kw.len()..];
            let next = after.bytes().next();
            if !next.is_some_and(|c| c.is_ascii_alphanumeric() || c == b'_') {
                return true;
            }
            rest = after;
        }
    }
    false
}

fn contains_raw_ptr(s: &str) -> bool {
    raw_ptr_token(&strip_phantom_data(s))
}

fn is_extern_block_open(t: &str) -> bool {
    let Some(before_brace) = t.strip_suffix('{') else {
        return false;
    };
    let tokens: Vec<&str> = before_brace.split_whitespace().collect();
    matches!(tokens.as_slice(), ["extern"] | ["unsafe", "extern"])
}

fn is_pub_fn_unsafe(sig: &str) -> bool {
    let Some(rest) = strip_pub_vis(sig) else {
        return false;
    };
    for tok in rest.split_whitespace() {
        match tok {
            "const" | "async" | "extern" => continue,
            "unsafe" => return true,
            "fn" => return false,
            _ => return false,
        }
    }
    false
}

fn is_pub_fn_start(t: &str) -> bool {
    let Some(rest) = strip_pub_vis(t) else {
        return false;
    };
    for tok in rest.split_whitespace() {
        match tok {
            "const" | "async" | "unsafe" | "extern" => continue,
            "fn" => return true,
            _ => return false,
        }
    }
    false
}

fn skip_ws(b: &[u8], i: &mut usize, line: &mut usize) {
    while *i < b.len() && b[*i].is_ascii_whitespace() {
        if b[*i] == b'\n' {
            *line += 1;
        }
        *i += 1;
    }
}

fn read_ident<'a>(b: &'a [u8], i: &mut usize) -> &'a [u8] {
    let start = *i;
    while *i < b.len() && (b[*i].is_ascii_alphanumeric() || b[*i] == b'_') {
        *i += 1;
    }
    &b[start..*i]
}

fn scan_unsafe_tokens(
    stripped: &str,
    crate_name: &str,
    rel: &str,
    violations: &mut Vec<ArchViolation>,
) {
    let b = stripped.as_bytes();
    let (mut i, mut line) = (0usize, 1usize);
    while i < b.len() {
        skip_ws(b, &mut i, &mut line);
        if i >= b.len() {
            break;
        }
        if b[i] == b'#' {
            let attr_line = line;
            let (mut j, mut j_line) = (i + 1, line);
            skip_ws(b, &mut j, &mut j_line);
            if b.get(j) == Some(&b'!') {
                j += 1;
                skip_ws(b, &mut j, &mut j_line);
            }
            if b.get(j) == Some(&b'[') {
                j += 1;
                let (mut bracket, mut has_allow_unsafe, mut has_unsafe_attr) =
                    (1usize, false, false);
                while j < b.len() && bracket > 0 {
                    if b[j] == b'\n' {
                        j_line += 1;
                        j += 1;
                    } else if b[j] == b'[' {
                        bracket += 1;
                        j += 1;
                    } else if b[j] == b']' {
                        bracket -= 1;
                        j += 1;
                    } else if b[j].is_ascii_alphabetic() || b[j] == b'_' {
                        let ident = read_ident(b, &mut j);
                        if matches!(ident, b"allow" | b"expect") {
                            let (mut k, mut k_line) = (j, j_line);
                            skip_ws(b, &mut k, &mut k_line);
                            if b.get(k) == Some(&b'(') {
                                k += 1;
                                let mut paren = 1usize;
                                while k < b.len() && paren > 0 {
                                    if b[k] == b'\n' {
                                        k_line += 1;
                                        k += 1;
                                    } else if b[k] == b'(' {
                                        paren += 1;
                                        k += 1;
                                    } else if b[k] == b')' {
                                        paren -= 1;
                                        k += 1;
                                    } else if b[k].is_ascii_alphabetic() || b[k] == b'_' {
                                        if read_ident(b, &mut k) == b"unsafe_code" {
                                            has_allow_unsafe = true;
                                        }
                                    } else {
                                        k += 1;
                                    }
                                }
                                j = k;
                                j_line = k_line;
                            }
                        } else if ident == b"unsafe" {
                            let (mut k, mut k_line) = (j, j_line);
                            skip_ws(b, &mut k, &mut k_line);
                            if b.get(k) == Some(&b'(') {
                                k += 1;
                                let mut paren = 1usize;
                                while k < b.len() && paren > 0 {
                                    if b[k] == b'\n' {
                                        k_line += 1;
                                        k += 1;
                                    } else if b[k] == b'(' {
                                        paren += 1;
                                        k += 1;
                                    } else if b[k] == b')' {
                                        paren -= 1;
                                        k += 1;
                                    } else if b[k].is_ascii_alphabetic() || b[k] == b'_' {
                                        if matches!(
                                            read_ident(b, &mut k),
                                            b"no_mangle" | b"export_name" | b"link_section"
                                        ) {
                                            has_unsafe_attr = true;
                                        }
                                    } else {
                                        k += 1;
                                    }
                                }
                                j = k;
                                j_line = k_line;
                            }
                        }
                    } else {
                        j += 1;
                    }
                }
                if has_allow_unsafe {
                    push_v(
                        violations,
                        crate_name,
                        "unsafe-forbidden",
                        "allow/expect(unsafe_code) outside ADR-008/ADR-011 exemption".into(),
                        rel,
                        attr_line,
                    );
                }
                if has_unsafe_attr {
                    push_v(
                        violations,
                        crate_name,
                        "unsafe-forbidden",
                        "#[unsafe(...)] attribute outside ADR-008/ADR-011 exemption".into(),
                        rel,
                        attr_line,
                    );
                }
                i = j;
                line = j_line;
                continue;
            }
        }
        if b[i].is_ascii_alphabetic() || b[i] == b'_' {
            let (start, tok_line) = (i, line);
            let tok = read_ident(b, &mut i);
            let is_raw_ident = start >= 2 && b[start - 1] == b'#' && b[start - 2] == b'r';
            if !is_raw_ident && tok == b"unsafe" {
                let (mut j, mut j_line) = (i, line);
                skip_ws(b, &mut j, &mut j_line);
                let is_unsafe = if b.get(j) == Some(&b'{') {
                    true
                } else if b
                    .get(j)
                    .is_some_and(|c| c.is_ascii_alphabetic() || *c == b'_')
                {
                    match read_ident(b, &mut j) {
                        b"fn" | b"impl" | b"trait" | b"extern" | b"mod" => true,
                        b"auto" => {
                            skip_ws(b, &mut j, &mut j_line);
                            b.get(j)
                                .is_some_and(|c| c.is_ascii_alphabetic() || *c == b'_')
                                && read_ident(b, &mut j) == b"trait"
                        }
                        _ => false,
                    }
                } else {
                    false
                };
                if is_unsafe {
                    push_v(
                        violations,
                        crate_name,
                        "unsafe-forbidden",
                        "unsafe block/fn/impl/trait/extern/mod outside ADR-008/ADR-011 exemption"
                            .into(),
                        rel,
                        tok_line,
                    );
                }
            }
        } else {
            i += 1;
        }
    }
}

fn raw_string_start(b: &[u8], i: usize) -> Option<(usize, usize)> {
    let is_ident = |ch: u8| ch.is_ascii_alphanumeric() || ch == b'_';
    if i > 0 && is_ident(b[i - 1]) {
        return None;
    }
    let mut j = if matches!(b[i], b'b' | b'c') && b.get(i + 1) == Some(&b'r') {
        i + 2
    } else if b[i] == b'r' {
        i + 1
    } else {
        return None;
    };
    let mut hashes = 0usize;
    while b.get(j) == Some(&b'#') {
        hashes += 1;
        j += 1;
    }
    (b.get(j) == Some(&b'"')).then_some((j + 1 - i, hashes))
}

fn strip_comments_and_strings(src: &str) -> String {
    strip_comments_and_strings_with_safety(src).0
}

/// Single-pass comment/string stripper that also flags 0-based lines containing a non-empty
/// `SAFETY:` directive inside a real `//` line comment or `/* ... */` block comment.
fn strip_comments_and_strings_with_safety(src: &str) -> (String, Vec<bool>) {
    let (b, mut out, mut i, mut blk) =
        (src.as_bytes(), String::with_capacity(src.len()), 0, 0usize);
    let mut safety_lines = vec![false; src.split('\n').count()];
    let (mut cur_line, mut blk_start, mut blk_start_line) = (0usize, 0usize, 0usize);
    let push_ws = |out: &mut String, ch: u8| out.push(if ch == b'\n' { '\n' } else { ' ' });
    let is_ident = |ch: u8| ch.is_ascii_alphanumeric() || ch == b'_';
    while i < b.len() {
        let next = b.get(i + 1).copied();
        if blk > 0 {
            if (b[i], next) == (b'/', Some(b'*')) {
                blk += 1;
                out.push_str("  ");
                i += 2;
            } else if (b[i], next) == (b'*', Some(b'/')) {
                blk -= 1;
                out.push_str("  ");
                i += 2;
                if blk == 0 {
                    mark_safety_lines(&src[blk_start..i], blk_start_line, &mut safety_lines);
                }
            } else {
                if b[i] == b'\n' {
                    cur_line += 1;
                }
                push_ws(&mut out, b[i]);
                i += 1;
            }
        } else if (b[i], next) == (b'/', Some(b'/')) {
            let start = i;
            while i < b.len() && b[i] != b'\n' {
                out.push(' ');
                i += 1;
            }
            mark_safety_lines(&src[start..i], cur_line, &mut safety_lines);
        } else if (b[i], next) == (b'/', Some(b'*')) {
            blk = 1;
            blk_start = i;
            blk_start_line = cur_line;
            out.push_str("  ");
            i += 2;
        } else if let Some((prefix_len, hashes)) = raw_string_start(b, i) {
            for _ in 0..prefix_len {
                out.push(' ');
            }
            i += prefix_len;
            while i < b.len() {
                let ch = b[i];
                let closes = ch == b'"'
                    && i.checked_add(1)
                        .and_then(|s| s.checked_add(hashes).and_then(|e| b.get(s..e)))
                        .is_some_and(|s| s.iter().all(|&c| c == b'#'));
                if closes {
                    for _ in 0..=hashes {
                        out.push(' ');
                    }
                    i += 1 + hashes;
                    break;
                }
                if ch == b'\n' {
                    cur_line += 1;
                }
                push_ws(&mut out, ch);
                i += 1;
            }
        } else if b[i] == b'"'
            || (matches!(b[i], b'b' | b'c')
                && next == Some(b'"')
                && !i
                    .checked_sub(1)
                    .and_then(|k| b.get(k))
                    .is_some_and(|&c| is_ident(c)))
        {
            let prefix_len = if b[i] == b'"' { 1 } else { 2 };
            for _ in 0..prefix_len {
                out.push(' ');
            }
            i += prefix_len;
            while i < b.len() {
                if b[i] == b'\\' && i + 1 < b.len() {
                    if b[i + 1] == b'\n' {
                        cur_line += 1;
                    }
                    out.push(' ');
                    push_ws(&mut out, b[i + 1]);
                    i += 2;
                    continue;
                }
                let ch = b[i];
                if ch == b'\n' {
                    cur_line += 1;
                }
                push_ws(&mut out, ch);
                i += 1;
                if ch == b'"' {
                    break;
                }
            }
        } else if b[i] == b'\''
            && (b.get(i + 2) == Some(&b'\'')
                || (b.get(i + 1) == Some(&b'\\') && b.get(i + 3) == Some(&b'\'')))
        {
            let n = if b.get(i + 1) == Some(&b'\\') { 4 } else { 3 };
            if let Some(slice) = b.get(i..i + n) {
                cur_line += slice.iter().filter(|&&c| c == b'\n').count();
            }
            out.push_str(&" ".repeat(n));
            i += n;
        } else {
            let ch = src[i..].chars().next().unwrap_or(' ');
            if ch == '\n' {
                cur_line += 1;
            }
            out.push(ch);
            i += ch.len_utf8();
        }
    }
    if blk > 0 {
        mark_safety_lines(&src[blk_start..i], blk_start_line, &mut safety_lines);
    }
    (out, safety_lines)
}

fn rel_path(root: &Path, path: &Path) -> String {
    path.strip_prefix(root)
        .unwrap_or(path)
        .to_string_lossy()
        .replace('\\', "/")
}

/// Render human-readable report text.
#[must_use]
pub fn render_text(report: &ArchLintReport) -> String {
    if report.violations.is_empty() {
        return format!(
            "arch-lint: clean ({} crates checked, 0 violations)\n",
            report.crates_checked
        );
    }
    let mut out = String::new();
    for v in &report.violations {
        let loc = if v.line > 0 {
            format!("{}:{}", v.file, v.line)
        } else {
            v.file.clone()
        };
        out.push_str(&format!(
            "- [{}] {} ({loc}): {}\n",
            v.rule, v.crate_name, v.detail
        ));
    }
    out.push_str(&format!(
        "arch-lint: {} violations ({} crates checked)\n",
        report.violations.len(),
        report.crates_checked
    ));
    out
}

/// Render structured JSON report (`SPEC-01-R2.6`).
pub fn render_json(report: &ArchLintReport) -> Result<String, FormaError> {
    serde_json::to_string_pretty(report).map_err(|e| err_op(format!("arch-lint json failed: {e}")))
}

#[cfg(test)]
#[allow(clippy::unwrap_used, clippy::expect_used)]
mod tests {
    use super::*;

    fn temp_dir(tag: &str) -> PathBuf {
        let dir =
            std::env::temp_dir().join(format!("forma-arch-lint-{tag}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        dir
    }

    #[test]
    fn clean_workspace_passes() {
        let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("../..");
        let report = run_arch_lint(&root).expect("arch-lint run");
        assert!(
            report.violations.is_empty(),
            "expected clean workspace, got: {:#?}",
            report.violations
        );
        assert_eq!(report.crates_checked, CRATE_RULES.len());
        assert!(render_text(&report).starts_with("arch-lint: clean"));
    }

    #[test]
    fn arch_lint_rejects_package_alias_and_dev_to_prod_leak() {
        let root = temp_dir("alias-dev");
        let meta = serde_json::json!({
            "workspace_members": ["id-kernel", "id-platform"],
            "packages": [
                {
                    "id": "id-kernel",
                    "name": "forma-kernel",
                    "manifest_path": root.join("crates/forma-kernel/Cargo.toml"),
                    "dependencies": [{ "name": "serde", "rename": "foo", "kind": null }]
                },
                {
                    "id": "id-platform",
                    "name": "forma-platform",
                    "manifest_path": root.join("crates/forma-platform/Cargo.toml"),
                    "dependencies": [{ "name": "forma-rust-dsl", "kind": null }]
                }
            ]
        });
        let report = lint_metadata_json(&meta.to_string(), &root).unwrap();
        assert!(
            report
                .violations
                .iter()
                .any(|v| v.crate_name == "forma-kernel"
                    && v.rule == "disallowed-dependencies"
                    && v.detail.contains("serde")
                    && v.detail.contains("foo"))
        );
        assert!(
            report
                .violations
                .iter()
                .any(|v| v.crate_name == "forma-platform"
                    && v.rule == "disallowed-dependencies"
                    && v.detail.contains("forma-rust-dsl"))
        );
        assert!(
            render_json(&report)
                .unwrap()
                .contains("\"crate\": \"forma-kernel\"")
        );
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn arch_lint_enforces_ffi_only_unsafe_and_raw_pointers() {
        let root = temp_dir("ffi-strict");
        let macos_dir = root.join("crates/forma-platform/src/macos");
        let web_dir = root.join("crates/forma-platform/src/web");
        std::fs::create_dir_all(&macos_dir).unwrap();
        std::fs::create_dir_all(&web_dir).unwrap();
        std::fs::write(
            macos_dir.join("surface.rs"),
            "pub fn bad() { unsafe { } }\n",
        )
        .unwrap();
        std::fs::write(web_dir.join("mod.rs"), "pub fn w() { unsafe { } }\n").unwrap();
        std::fs::write(
            macos_dir.join("ffi.rs"),
            concat!(
                "#![allow(unsafe_code)]\n",
                "pub unsafe fn ok_raw(p: *mut u8) -> usize { p as usize }\n",
                "unsafe extern \"C\" {\n",
                "    pub fn c_ok(p: *const u8);\n",
                "}\n",
                "pub fn bad_raw(p: *mut u8) -> usize { p as usize }\n",
                "pub(crate) fn bad_crate_raw(p: *const u8) -> usize { p as usize }\n",
            ),
        )
        .unwrap();
        let meta = serde_json::json!({ "workspace_members": [], "packages": [] });
        let report = lint_metadata_json(&meta.to_string(), &root).unwrap();
        let unsafe_files: Vec<&str> = report
            .violations
            .iter()
            .filter(|v| v.rule == "unsafe-forbidden")
            .map(|v| v.file.as_str())
            .collect();
        assert_eq!(
            unsafe_files,
            vec![
                "crates/forma-platform/src/macos/surface.rs",
                "crates/forma-platform/src/web/mod.rs",
            ]
        );
        let raw_lines: Vec<(&str, usize)> = report
            .violations
            .iter()
            .filter(|v| v.rule == "pub-raw-pointer")
            .map(|v| (v.file.as_str(), v.line))
            .collect();
        assert_eq!(
            raw_lines,
            vec![
                ("crates/forma-platform/src/macos/ffi.rs", 6),
                ("crates/forma-platform/src/macos/ffi.rs", 7),
            ]
        );
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn arch_lint_rejects_unregistered_crate_and_pub_raw_ptr() {
        let root = temp_dir("unreg-rawptr");
        let src_dir = root.join("crates/forma-kernel/src");
        std::fs::create_dir_all(&src_dir).unwrap();
        std::fs::write(
            src_dir.join("lib.rs"),
            "pub fn bad(p: *mut u8) -> usize { p as usize }\n",
        )
        .unwrap();
        let meta = serde_json::json!({
            "workspace_members": ["id-tmp"],
            "packages": [{ "id": "id-tmp", "name": "tmp-bad", "manifest_path": root.join("crates/tmp-bad/Cargo.toml"), "dependencies": [] }]
        });
        let report = lint_metadata_json(&meta.to_string(), &root).unwrap();
        assert!(
            report
                .violations
                .iter()
                .any(|v| v.crate_name == "tmp-bad" && v.rule == "unregistered-crate")
        );
        assert!(
            report
                .violations
                .iter()
                .any(|v| v.crate_name == "forma-kernel" && v.rule == "pub-raw-pointer")
        );
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn arch_lint_rejects_dependency_cycle_across_prod_and_dev() {
        let root = temp_dir("cycle");
        let meta = serde_json::json!({
            "workspace_members": ["id-ax", "id-dsl"],
            "packages": [
                { "id": "id-ax", "name": "forma-ax", "manifest_path": root.join("crates/forma-ax/Cargo.toml"), "dependencies": [{ "name": "forma-rust-dsl", "kind": "dev" }] },
                { "id": "id-dsl", "name": "forma-rust-dsl", "manifest_path": root.join("crates/forma-rust-dsl/Cargo.toml"), "dependencies": [{ "name": "forma-ax", "kind": "dev" }] }
            ]
        });
        let report = lint_metadata_json(&meta.to_string(), &root).unwrap();
        assert!(
            report
                .violations
                .iter()
                .any(|v| v.rule == "dependency-cycle")
        );
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn arch_lint_rejects_unsafe_outside_exemptions() {
        let root = temp_dir("unsafe");
        let src_dir = root.join("crates/forma-design/src");
        std::fs::create_dir_all(&src_dir).unwrap();
        std::fs::write(
            src_dir.join("lib.rs"),
            "// comment unsafe { }\n#[allow(unsafe_code)]\npub fn f() { unsafe { } }\n",
        )
        .unwrap();
        let meta = serde_json::json!({ "workspace_members": [], "packages": [] });
        let report = lint_metadata_json(&meta.to_string(), &root).unwrap();
        assert_eq!(
            report
                .violations
                .iter()
                .filter(|v| v.rule == "unsafe-forbidden")
                .count(),
            2,
            "{:#?}",
            report.violations
        );
        assert_eq!(
            report
                .violations
                .iter()
                .filter(|v| v.rule == "missing-safety-comment")
                .count(),
            1,
            "{:#?}",
            report.violations
        );
        assert_eq!(report.violations.len(), 3, "{:#?}", report.violations);
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn arch_lint_handles_raw_strings_multiline_unsafe_and_pub_variants() {
        let root = temp_dir("scanner-bypasses");
        let src_dir = root.join("crates/forma-design/src");
        std::fs::create_dir_all(&src_dir).unwrap();
        let src = concat!(
            "#[cfg(test)]\n",
            "mod t {\n",
            "    const S: &str = r#\"\\\"#;\n",
            "    const B: &[u8] = br#\"\\\"#;\n",
            "    const Q: &[u8] = b\"\\\"a\";\n",
            "}\n",
            "#[allow(\n",
            "    unsafe_code\n",
            ")]\n",
            "pub fn a() { unsafe\n{ } }\n",
            "pub fn b() { unsafe /* c */ { } }\n",
            "unsafe mod m {}\n",
            "pub extern \"C\" fn c_api(p: *mut u8) { let _ = p; }\n",
            "pub const unsafe fn cu(p: *const u8) -> usize { p as usize }\n",
            "pub async fn af(p: *mut u8) { let _ = p; }\n",
            "pub(crate) fn pc(p: *const u8) { let _ = p; }\n",
        );
        std::fs::write(src_dir.join("lib.rs"), src).unwrap();
        let meta = serde_json::json!({
            "workspace_members": ["id-design"],
            "packages": [{
                "id": "id-design",
                "name": "forma-design",
                "manifest_path": root.join("crates/forma-design/Cargo.toml"),
                "dependencies": [{ "name": "cc", "kind": "build" }]
            }]
        });
        let report = lint_metadata_json(&meta.to_string(), &root).unwrap();
        let rules: Vec<(&str, usize)> = report
            .violations
            .iter()
            .map(|v| (v.rule.as_str(), v.line))
            .collect();
        assert!(
            rules.contains(&("disallowed-build-dependencies", 0)),
            "{rules:?}"
        );
        assert_eq!(
            rules
                .iter()
                .filter(|(r, _)| *r == "unsafe-forbidden")
                .count(),
            5,
            "expected allow + 3 unsafe blocks/mod + pub const unsafe fn: {rules:?}"
        );
        assert_eq!(
            rules
                .iter()
                .filter(|(r, _)| *r == "pub-raw-pointer")
                .count(),
            4,
            "expected extern/const-unsafe/async/pub(crate) raw ptrs: {rules:?}"
        );
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn arch_lint_rejects_expect_unsafe_code() {
        let root = temp_dir("expect-unsafe");
        let src_dir = root.join("crates/forma-design/src");
        std::fs::create_dir_all(&src_dir).unwrap();
        std::fs::write(
            src_dir.join("lib.rs"),
            "#[expect(unsafe_code)]\npub fn f() {}\n",
        )
        .unwrap();
        let meta = serde_json::json!({ "workspace_members": [], "packages": [] });
        let report = lint_metadata_json(&meta.to_string(), &root).unwrap();
        assert_eq!(report.violations.len(), 1, "{:#?}", report.violations);
        assert_eq!(report.violations[0].rule, "unsafe-forbidden");
        assert!(
            report.violations[0]
                .detail
                .contains("allow/expect(unsafe_code)")
        );
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn arch_lint_rejects_pub_mod_ffi_under_crates() {
        let root = temp_dir("pub-mod-ffi");
        let plat_dir = root.join("crates/forma-platform/src/linux");
        std::fs::create_dir_all(&plat_dir).unwrap();
        std::fs::write(
            plat_dir.join("mod.rs"),
            concat!(
                "pub mod ffi;\n",
                "pub(crate) mod ffi;\n",
                "mod ffi;\n",
                "// pub mod ffi;\n",
            ),
        )
        .unwrap();
        let meta = serde_json::json!({ "workspace_members": [], "packages": [] });
        let report = lint_metadata_json(&meta.to_string(), &root).unwrap();
        let hits: Vec<(&str, usize)> = report
            .violations
            .iter()
            .filter(|v| v.rule == "pub-ffi-module")
            .map(|v| (v.file.as_str(), v.line))
            .collect();
        assert_eq!(hits, vec![("crates/forma-platform/src/linux/mod.rs", 1)]);
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn arch_lint_rejects_attr_prefixed_fn_and_pub_struct_raw_pointer() {
        let root = temp_dir("attr-struct-rawptr");
        let src_dir = root.join("crates/forma-design/src");
        std::fs::create_dir_all(&src_dir).unwrap();
        std::fs::write(
            src_dir.join("lib.rs"),
            concat!(
                "#[inline] pub fn bad(p: *mut u8) { let _ = p; }\n",
                "pub struct S {\n",
                "    pub p: *const u8,\n",
                "}\n",
                "pub type RawAlias = *const u8;\n",
                "pub static RAW_S: *const u8 = core::ptr::null();\n",
                "pub const RAW_C: *mut u8 = core::ptr::null_mut();\n",
            ),
        )
        .unwrap();
        let meta = serde_json::json!({ "workspace_members": [], "packages": [] });
        let report = lint_metadata_json(&meta.to_string(), &root).unwrap();
        let lines: Vec<usize> = report
            .violations
            .iter()
            .filter(|v| v.rule == "pub-raw-pointer")
            .map(|v| v.line)
            .collect();
        assert_eq!(lines, vec![1, 2, 5, 6, 7], "{:#?}", report.violations);
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn arch_lint_rejects_unregistered_external_dep_on_outer_package() {
        let root = temp_dir("dep-registry");
        let reg_dir = root.join("docs/design");
        std::fs::create_dir_all(&reg_dir).unwrap();
        std::fs::write(
            reg_dir.join("DEPENDENCY-REGISTRY.md"),
            concat!(
                "| crate | 宿主 crate | 理由 |\n",
                "| --- | --- | --- |\n",
                "| `uniffi` | forma-uniffi (`bindings/forma-uniffi`) | bindings |\n",
                "| `wgpu` / `vello` | forma-a / forma-b | gpu |\n",
                "## 平台构建期依赖(非 Cargo,不进依赖图)\n",
                "| 依赖 | 宿主 crate | 用途 |\n",
                "| --- | --- | --- |\n",
                "| `ndk-glue` | forma-uniffi | build |\n",
            ),
        )
        .unwrap();
        let meta = serde_json::json!({
            "workspace_members": ["id-uniffi", "id-kernel"],
            "packages": [
                {
                    "id": "id-kernel",
                    "name": "forma-kernel",
                    "manifest_path": root.join("crates/forma-kernel/Cargo.toml"),
                    "dependencies": []
                },
                {
                    "id": "id-uniffi",
                    "name": "forma-uniffi",
                    "manifest_path": root.join("bindings/forma-uniffi/Cargo.toml"),
                    "dependencies": [
                        { "name": "forma-kernel", "kind": null },
                        { "name": "uniffi", "kind": null },
                        { "name": "serde_json", "kind": null },
                        { "name": "ndk-glue", "kind": null }
                    ]
                }
            ]
        });
        let report = lint_metadata_json(&meta.to_string(), &root).unwrap();
        let unreg: Vec<(&str, &str)> = report
            .violations
            .iter()
            .filter(|v| v.rule == "unregistered-external-dep")
            .map(|v| (v.crate_name.as_str(), v.detail.as_str()))
            .collect();
        assert_eq!(unreg.len(), 2, "{:#?}", report.violations);
        assert!(unreg.iter().any(|(_, d)| d.contains("`serde_json`")));
        assert!(unreg.iter().any(|(_, d)| d.contains("`ndk-glue`")));
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn arch_lint_flags_pub_enum_raw_ptr_and_allows_phantom_data() {
        let root = temp_dir("enum-phantom");
        let src_dir = root.join("crates/forma-design/src");
        std::fs::create_dir_all(&src_dir).unwrap();
        std::fs::write(
            src_dir.join("lib.rs"),
            concat!(
                "pub enum E {\n",
                "    Raw(*mut u8),\n",
                "}\n",
                "pub union U { p: *const u8 }\n",
                "pub struct Marker(std::marker::PhantomData<*const ()>);\n",
                "pub struct MultiMarker(\n",
                "    core::marker::PhantomData<\n",
                "        *mut u8,\n",
                "    >,\n",
                ");\n",
            ),
        )
        .unwrap();
        let meta = serde_json::json!({ "workspace_members": [], "packages": [] });
        let report = lint_metadata_json(&meta.to_string(), &root).unwrap();
        let lines: Vec<usize> = report
            .violations
            .iter()
            .filter(|v| v.rule == "pub-raw-pointer")
            .map(|v| v.line)
            .collect();
        assert_eq!(lines, vec![1, 4], "{:#?}", report.violations);
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn arch_lint_rejects_raw_ident_pub_mod_ffi() {
        let root = temp_dir("pub-mod-r-ffi");
        let plat_dir = root.join("crates/forma-platform/src/linux");
        std::fs::create_dir_all(&plat_dir).unwrap();
        std::fs::write(
            plat_dir.join("mod.rs"),
            "pub mod r#ffi;\npub(crate) mod r#ffi;\n",
        )
        .unwrap();
        let meta = serde_json::json!({ "workspace_members": [], "packages": [] });
        let report = lint_metadata_json(&meta.to_string(), &root).unwrap();
        let hits: Vec<(&str, usize)> = report
            .violations
            .iter()
            .filter(|v| v.rule == "pub-ffi-module")
            .map(|v| (v.file.as_str(), v.line))
            .collect();
        assert_eq!(hits, vec![("crates/forma-platform/src/linux/mod.rs", 1)]);
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn arch_lint_flags_missing_dependency_registry_when_required() {
        let root = temp_dir("missing-registry");
        let meta = serde_json::json!({ "workspace_members": [], "packages": [] });
        let report = lint_metadata_json_inner(&meta.to_string(), &root, true).unwrap();
        assert_eq!(report.violations.len(), 1, "{:#?}", report.violations);
        assert_eq!(report.violations[0].rule, "missing-dependency-registry");
        assert_eq!(
            report.violations[0].file,
            "docs/design/DEPENDENCY-REGISTRY.md"
        );
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn arch_lint_checks_registry_and_unsafe_under_packages() {
        let root = temp_dir("packages-gates");
        let reg_dir = root.join("docs/design");
        let pkg_src = root.join("packages/forma-extra/src");
        std::fs::create_dir_all(&reg_dir).unwrap();
        std::fs::create_dir_all(&pkg_src).unwrap();
        std::fs::write(
            reg_dir.join("DEPENDENCY-REGISTRY.md"),
            concat!(
                "| crate | 宿主 crate | 理由 |\n",
                "| --- | --- | --- |\n",
                "| `allowed-dep` | forma-extra | ok |\n",
            ),
        )
        .unwrap();
        std::fs::write(pkg_src.join("lib.rs"), "pub fn bad() { unsafe { } }\n").unwrap();
        let meta = serde_json::json!({
            "workspace_members": ["id-extra"],
            "packages": [{
                "id": "id-extra",
                "name": "forma-extra",
                "manifest_path": root.join("packages/forma-extra/Cargo.toml"),
                "dependencies": [
                    { "name": "allowed-dep", "kind": null },
                    { "name": "rogue-dep", "kind": null }
                ]
            }]
        });
        let report = lint_metadata_json(&meta.to_string(), &root).unwrap();
        assert!(
            report.violations.iter().any(|v| {
                v.crate_name == "forma-extra"
                    && v.rule == "unregistered-external-dep"
                    && v.detail.contains("`rogue-dep`")
            }),
            "{:#?}",
            report.violations
        );
        assert!(
            report.violations.iter().any(|v| {
                v.file == "packages/forma-extra/src/lib.rs" && v.rule == "unsafe-forbidden"
            }),
            "{:#?}",
            report.violations
        );
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn arch_lint_scans_apps_recipes_and_detects_rust2024_unsafe_forms() {
        let root = temp_dir("apps-recipes-rust2024");
        let app_src = root.join("apps/demo/src");
        let recipe_src = root.join("recipes/demo");
        std::fs::create_dir_all(&app_src).unwrap();
        std::fs::create_dir_all(&recipe_src).unwrap();
        std::fs::write(
            app_src.join("lib.rs"),
            concat!(
                "#[unsafe(no_mangle)]\n",
                "pub extern \"C\" fn a() {}\n",
                "#[unsafe(export_name = \"b\")]\n",
                "pub fn b() {}\n",
                "#[cfg_attr(unix, unsafe(link_section = \".text\"))]\n",
                "pub fn c() {}\n",
                "pub unsafe auto trait Marker {}\n",
            ),
        )
        .unwrap();
        std::fs::write(recipe_src.join("view.rs"), "pub fn r() { unsafe { } }\n").unwrap();

        let meta = serde_json::json!({ "workspace_members": [], "packages": [] });
        let report = lint_metadata_json(&meta.to_string(), &root).unwrap();
        let app_unsafe: Vec<usize> = report
            .violations
            .iter()
            .filter(|v| v.file == "apps/demo/src/lib.rs" && v.rule == "unsafe-forbidden")
            .map(|v| v.line)
            .collect();
        assert_eq!(app_unsafe, vec![1, 3, 5, 7], "{:#?}", report.violations);
        assert!(
            report
                .violations
                .iter()
                .any(|v| v.file == "recipes/demo/view.rs" && v.rule == "unsafe-forbidden"),
            "{:#?}",
            report.violations
        );
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn arch_lint_checks_standalone_manifest_external_deps_and_allows_intra_repo_paths() {
        let root = temp_dir("standalone-manifest");
        let kernel_dir = root.join("crates/forma-kernel");
        std::fs::create_dir_all(&kernel_dir).unwrap();
        let outside_dir = temp_dir("outside-dep");
        let registered = parse_dependency_registry(
            "| crate | 宿主 crate | 理由 |\n| --- | --- | --- |\n| `serde_json` | forma-inspect (`apps/forma-inspect`) | json |\n",
        );
        let meta = serde_json::json!({
            "workspace_members": ["id-inspect"],
            "packages": [{
                "id": "id-inspect",
                "name": "forma-inspect",
                "manifest_path": root.join("apps/forma-inspect/Cargo.toml"),
                "dependencies": [
                    { "name": "forma-kernel", "path": kernel_dir },
                    { "name": "serde_json", "kind": null },
                    { "name": "evil-dep", "kind": null },
                    { "name": "outside-dep", "path": outside_dir }
                ]
            }]
        });
        let mut violations = Vec::new();
        lint_standalone_manifest_json(&meta.to_string(), &root, &registered, &mut violations)
            .unwrap();
        let unreg: Vec<&str> = violations
            .iter()
            .filter(|v| v.rule == "unregistered-external-dep")
            .map(|v| v.detail.as_str())
            .collect();
        assert_eq!(unreg.len(), 2, "{violations:#?}");
        assert!(unreg.iter().any(|d| d.contains("`evil-dep`")));
        assert!(unreg.iter().any(|d| d.contains("`outside-dep`")));
        let _ = std::fs::remove_dir_all(&root);
        let _ = std::fs::remove_dir_all(&outside_dir);
    }

    #[test]
    fn arch_lint_rejects_missing_safety_in_exempt_outer_host() {
        let root = temp_dir("safety-outer-host");
        let host_dir = root.join("examples/android-e2e/src");
        std::fs::create_dir_all(&host_dir).unwrap();
        let host = host_dir.join("host.rs");
        std::fs::write(
            &host,
            concat!(
                "unsafe extern \"C\" { fn ext(); }\n",
                "unsafe extern \"system\" fn jni() {}\n",
                "#[cfg(test)] mod t { fn f() { unsafe { } } }\n",
                "pub fn a() {\n",
                "    let _ = \"// SAFETY: fake\";\n",
                "    unsafe { }\n",
                "    unsafe\n",
                "    { }\n",
                "}\n",
                "unsafe fn helper() {}\n",
            ),
        )
        .unwrap();
        let mut violations = Vec::new();
        check_safety_comments(&root, &mut violations);
        assert_eq!(violations.len(), 3, "{violations:#?}");
        assert!(
            violations[0].starts_with("examples/android-e2e/src/host.rs:6:"),
            "{violations:#?}"
        );
        assert!(
            violations[1].starts_with("examples/android-e2e/src/host.rs:7:"),
            "{violations:#?}"
        );
        assert!(
            violations[2].starts_with("examples/android-e2e/src/host.rs:10:"),
            "{violations:#?}"
        );

        std::fs::write(
            &host,
            concat!(
                "pub fn ok() {\n",
                "    // SAFETY: valid invariant\n",
                "    unsafe { }\n",
                "    // SAFETY: ok at distance 4\n",
                "    let _x = 1;\n",
                "    let _y = 2;\n",
                "    let _z = 3;\n",
                "    unsafe /* c */ { }\n",
                "    /* outer /* SAFETY: nested ok */ */\n",
                "    unsafe\n",
                "    { }\n",
                "    let _ = \"a\\\nb\";\n",
                "    // SAFETY: ok after escaped newline at distance 4\n",
                "    let _p1 = 1;\n",
                "    let _p2 = 2;\n",
                "    let _p3 = 3;\n",
                "    unsafe { }\n",
                "}\n",
                "// SAFETY: caller guarantees invariants.\n",
                "unsafe fn helper() {}\n",
                "// SAFETY: trait contract verified.\n",
                "unsafe impl Send for S {}\n",
                "struct S;\n",
            ),
        )
        .unwrap();
        violations.clear();
        check_safety_comments(&root, &mut violations);
        assert!(violations.is_empty(), "{violations:#?}");

        std::fs::write(
            &host,
            concat!(
                "pub fn bad_cases() {\n",
                "    // SAFETY:   \n",
                "    unsafe { }\n",
                "    /* outer /* SAFETY: */ */\n",
                "    unsafe { }\n",
                "    // UNSAFETY: wrong prefix\n",
                "    unsafe { }\n",
                "    // SAFETY: too far above\n",
                "    let _pad1 = 1;\n",
                "    let _pad2 = 2;\n",
                "    let _pad3 = 3;\n",
                "    let _pad4 = 4;\n",
                "    unsafe { }\n",
                "}\n",
            ),
        )
        .unwrap();
        violations.clear();
        check_safety_comments(&root, &mut violations);
        assert_eq!(violations.len(), 4, "{violations:#?}");
        assert!(
            violations[0].starts_with("examples/android-e2e/src/host.rs:3:"),
            "{violations:#?}"
        );
        assert!(
            violations[1].starts_with("examples/android-e2e/src/host.rs:5:"),
            "{violations:#?}"
        );
        assert!(
            violations[2].starts_with("examples/android-e2e/src/host.rs:7:"),
            "{violations:#?}"
        );
        assert!(
            violations[3].starts_with("examples/android-e2e/src/host.rs:13:"),
            "{violations:#?}"
        );

        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn arch_lint_rejects_broad_lsan_supp_pattern() {
        let root = temp_dir("lsan-supp-breadth");
        let supp = root.join("lsan.supp");
        let bad_cases = [
            "leak:.+\n",
            "leak:*\n",
            "leak:lib.*\n",
            "leak:lib.+\n",
            "leak:lib?\n",
            "leak:forma_*\n",
            "leak:forma_render\n",
            "leak:vello*\n",
            "leak:vello_cpu\n",
            "leak:wgpu*\n",
            "leak:wgpu_hal\n",
            "leak:lib\n",
            "leak:\n",
            "leak:.so\n",
            "leak:lib..so\n",
            "leak:libdrm # inline comment\n",
            "called_from_lib:libvulkan.so\n",
            "# comments only\n\n",
            "",
        ];
        for body in bad_cases {
            std::fs::write(&supp, body).unwrap();
            assert!(
                check_lsan_supp_breadth(&supp).is_err(),
                "expected rejection for {body:?}"
            );
        }
        assert!(check_lsan_supp_breadth(&root.join("missing.supp")).is_err());

        std::fs::write(&supp, "leak:libvulkan.so\r\nleak:libdrm\r\n").unwrap();
        assert_eq!(check_lsan_supp_breadth(&supp), Ok(()));

        let repo_supp = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../scripts/lsan-gpu.supp");
        assert_eq!(check_lsan_supp_breadth(&repo_supp), Ok(()));

        let _ = std::fs::remove_dir_all(&root);
    }
}
