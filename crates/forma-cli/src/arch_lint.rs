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
    ("forma-text", "forma-kernel parley ttf-parser", ""),
    (
        "forma-render",
        "forma-kernel png pollster vello vello_cpu wgpu",
        "",
    ),
    ("forma-design", "forma-kernel", ""),
    (
        "forma-runtime",
        "forma-kernel forma-layout forma-text",
        "forma-render",
    ),
    (
        "forma-platform",
        "forma-kernel forma-layout forma-render forma-runtime js-sys objc2 objc2-app-kit objc2-core-foundation objc2-foundation objc2-quartz-core wasm-bindgen web-sys windows-sys",
        "",
    ),
    (
        "forma-rust-dsl",
        "forma-design forma-kernel forma-layout forma-runtime",
        "forma-ax forma-render",
    ),
    (
        "forma-runtime-ts",
        "forma-design forma-kernel forma-layout forma-render forma-runtime rquickjs serde serde_json",
        "forma-platform oxc_allocator oxc_codegen oxc_parser oxc_semantic oxc_span oxc_transformer",
    ),
    (
        "forma-ax",
        "forma-design forma-kernel forma-layout forma-render forma-runtime forma-text serde_json",
        "",
    ),
    (
        "forma-cli",
        "forma-ax forma-design forma-kernel forma-layout forma-render forma-runtime forma-rust-dsl serde serde_json",
        "",
    ),
];

/// Registered non-core workspace packages under `examples/*`, `tests/*`, and `bindings/*`.
const OUTER_MEMBERS: &[&str] = &[
    "forma-android-e2e",
    "forma-acceptance-app",
    "forma-embedded-demo",
    "forma-shell-web-demo",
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

/// Run `cargo metadata --format-version 1 --no-deps` and validate the workspace.
pub fn run_arch_lint(workspace_root: &Path) -> Result<ArchLintReport, FormaError> {
    let out = Command::new("cargo")
        .args([
            "metadata",
            "--format-version",
            "1",
            "--no-deps",
            "--manifest-path",
        ])
        .arg(workspace_root.join("Cargo.toml"))
        .output()
        .map_err(|e| err_op(format!("cargo metadata failed: {e}")))?;
    if !out.status.success() {
        return Err(err_op(format!(
            "cargo metadata failed: {}",
            String::from_utf8_lossy(&out.stderr).trim()
        )));
    }
    let json =
        String::from_utf8(out.stdout).map_err(|e| err_op(format!("metadata not utf-8: {e}")))?;
    lint_metadata_json(&json, workspace_root)
}

/// Validate synthetic or real `cargo metadata --format-version 1 --no-deps` JSON plus source scan.
pub fn lint_metadata_json(
    metadata_json: &str,
    workspace_root: &Path,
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
    let mut outer_names: BTreeSet<String> = OUTER_MEMBERS.iter().map(|s| (*s).into()).collect();
    let mut ws_pkgs = Vec::new();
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
        if rel.starts_with("crates/") {
            core_names.insert(name.to_owned());
        } else if rel.starts_with("examples/")
            || rel.starts_with("tests/")
            || rel.starts_with("bindings/")
        {
            outer_names.insert(name.to_owned());
        }
        ws_pkgs.push((name.to_owned(), rel, pkg));
    }

    let mut crates_checked = 0usize;
    for (name, rel, pkg) in &ws_pkgs {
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
    for dir_name in ["crates", "examples", "tests", "bindings"] {
        let mut files = Vec::new();
        collect_rs_files(&canon.join(dir_name), &mut files);
        files.sort();
        for path in files {
            if let Ok(src) = std::fs::read_to_string(&path) {
                scan_rust_source(&rel_path(&canon, &path), &src, &mut violations);
            }
        }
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

/// Exempt paths for `unsafe` (ADR-008/011/018: strictly isolated to `<os>/ffi.rs`, `gpu_window.rs`, and `android-e2e`).
fn is_unsafe_exempt(rel: &str) -> bool {
    (rel.starts_with("crates/forma-platform/src/") && rel.ends_with("/ffi.rs"))
        || rel == "crates/forma-render/src/gpu_window.rs"
        || rel.starts_with("examples/android-e2e/src/")
}

fn is_ffi_raw_exempt(rel: &str) -> bool {
    (rel.starts_with("crates/forma-platform/src/") && rel.ends_with("/ffi.rs"))
        || rel.starts_with("examples/android-e2e/src/")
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

    for (idx, line) in stripped.lines().enumerate() {
        let (ln, t) = (idx + 1, line.trim());
        if test_depth.is_none() && t.contains("#[cfg(test)]") {
            pending_test = true;
        }
        let in_extern = extern_depth.is_some();
        if test_depth.is_none() {
            if pub_fn.is_none() && is_pub_fn_start(t) {
                pub_fn = Some((ln, String::new()));
            }
            if let Some((start, ref mut buf)) = pub_fn {
                buf.push(' ');
                buf.push_str(t);
                if t.contains('{') || t.contains(';') {
                    let sig = buf.split('{').next().unwrap_or(buf.as_str());
                    if sig.contains("*mut") || sig.contains("*const") {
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

fn is_extern_block_open(t: &str) -> bool {
    let Some(before_brace) = t.strip_suffix('{') else {
        return false;
    };
    let tokens: Vec<&str> = before_brace.split_whitespace().collect();
    matches!(tokens.as_slice(), ["extern"] | ["unsafe", "extern"])
}

fn is_pub_fn_unsafe(sig: &str) -> bool {
    let Some(rest) = sig.trim().strip_prefix("pub") else {
        return false;
    };
    let rest = match rest.strip_prefix('(') {
        Some(inner) => match inner.find(')') {
            Some(end) => &inner[end + 1..],
            None => return false,
        },
        None => rest,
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
    let Some(rest) = t.strip_prefix("pub") else {
        return false;
    };
    let rest = match rest.strip_prefix('(') {
        Some(inner) => match inner.find(')') {
            Some(end) => &inner[end + 1..],
            None => return false,
        },
        None => {
            if !rest.starts_with(char::is_whitespace) {
                return false;
            }
            rest
        }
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
                let (mut bracket, mut has_allow_unsafe) = (1usize, false);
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
                        if read_ident(b, &mut j) == b"allow" {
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
                        "allow(unsafe_code) outside ADR-008/ADR-011 exemption".into(),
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
                    matches!(
                        read_ident(b, &mut j),
                        b"fn" | b"impl" | b"trait" | b"extern" | b"mod"
                    )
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
    let (b, mut out, mut i, mut blk) =
        (src.as_bytes(), String::with_capacity(src.len()), 0, 0usize);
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
            } else {
                push_ws(&mut out, b[i]);
                i += 1;
            }
        } else if (b[i], next) == (b'/', Some(b'/')) {
            while i < b.len() && b[i] != b'\n' {
                out.push(' ');
                i += 1;
            }
        } else if (b[i], next) == (b'/', Some(b'*')) {
            blk = 1;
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
                    out.push(' ');
                    push_ws(&mut out, b[i + 1]);
                    i += 2;
                    continue;
                }
                let ch = b[i];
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
            out.push_str(&" ".repeat(n));
            i += n;
        } else {
            let ch = src[i..].chars().next().unwrap_or(' ');
            out.push(ch);
            i += ch.len_utf8();
        }
    }
    out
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
        assert_eq!(report.violations.len(), 2, "{:#?}", report.violations);
        assert!(
            report
                .violations
                .iter()
                .all(|v| v.rule == "unsafe-forbidden")
        );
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
}
