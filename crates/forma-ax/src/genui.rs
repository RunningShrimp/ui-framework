//! A2UI 1.0 recursive default-deny sandbox validator and `UiCommand` compiler (ADR-024 / A4).

use std::collections::BTreeSet;

use forma_kernel::{ActionIntent, FormaError, NodeId, RiskTier, Role};
use forma_runtime::ir_schema::{CommandNodeId, LayoutDirection, NodeKind};
use forma_runtime::{HitlApprovalProof, HitlLedger, ModifierMode, ModifierOp, UiCommand};
use serde_json::{Map, Value};

use crate::server::require_hitl_approval;

/// Maximum nodes permitted inside an A2UI 1.0 sandbox payload (`FI-FD6`).
pub const MAX_GENUI_NODES: usize = 150;
/// Maximum nesting depth permitted inside an A2UI 1.0 sandbox payload (`FI-FD6`).
pub const MAX_GENUI_DEPTH: usize = 16;
/// Maximum total payload size in bytes permitted inside an A2UI 1.0 sandbox payload (`FI-FD6`).
pub const MAX_GENUI_BYTES: usize = 64 * 1024;
/// Diagnostic code emitted when an A2UI destructive action requires HITL gating (`EI-07`).
pub const DIAG_EI07_HITL_GATED: &str = "DIAG_EI07_HITL_GATED";
/// HITL-bound tool identifier used when redeeming proofs for destructive A2UI actions.
pub const TOOL_GENUI_DESTRUCTIVE: &str = "forma/genui_destructive";
/// Default allowlisted A2UI component types for zero-iframe rendering.
pub const TRUST_CATALOG: &[&str] = &[
    "Column",
    "Row",
    "Card",
    "Text",
    "Badge",
    "Button",
    "ProgressBar",
];
/// Default allowlisted property keys (default-deny for unlisted props and `on*` handlers).
pub const DEFAULT_ALLOWED_PROPS: &[&str] = &[
    "type",
    "id",
    "title",
    "text",
    "label",
    "name",
    "role",
    "value",
    "progress",
    "href",
    "src",
    "tone",
    "variant",
    "destructive",
    "risk",
    "action",
    "children",
    "props",
];
/// Default allowlisted URL schemes for `href` and `src` props.
pub const DEFAULT_ALLOWED_SCHEMES: &[&str] = &["https", "http"];

const UNSAFE_NEEDLES: &[&str] = &[
    "<script",
    "<iframe",
    "<object",
    "<embed",
    "javascript:",
    "vbscript:",
    "data:",
];

/// Default-deny allowlist governing A2UI 1.0 validation and compilation.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct TrustCatalog {
    /// Allowed component `type` names.
    pub components: BTreeSet<String>,
    /// Allowed property keys on components and nested `props` objects.
    pub props: BTreeSet<String>,
    /// Allowed lowercase URL schemes (e.g. `https`, `http`).
    pub allowed_schemes: BTreeSet<String>,
    /// Maximum JSON nesting depth.
    pub max_depth: usize,
    /// Maximum total component nodes across the payload.
    pub max_nodes: usize,
    /// Maximum UTF-8 payload byte size.
    pub max_bytes: usize,
}

impl Default for TrustCatalog {
    fn default() -> Self {
        Self::default_a2ui()
    }
}

impl TrustCatalog {
    /// Construct the default A2UI 1.0 allowlist with standard DoS bounds.
    #[must_use]
    pub fn default_a2ui() -> Self {
        let s = |v: &[&str]| v.iter().map(|x| (*x).to_owned()).collect();
        Self {
            components: s(TRUST_CATALOG),
            props: s(DEFAULT_ALLOWED_PROPS),
            allowed_schemes: s(DEFAULT_ALLOWED_SCHEMES),
            max_depth: MAX_GENUI_DEPTH,
            max_nodes: MAX_GENUI_NODES,
            max_bytes: MAX_GENUI_BYTES,
        }
    }
    /// Add an allowed component type name.
    #[must_use]
    pub fn with_component(mut self, name: impl Into<String>) -> Self {
        self.components.insert(name.into());
        self
    }
    /// Add an allowed property key.
    #[must_use]
    pub fn with_prop(mut self, name: impl Into<String>) -> Self {
        self.props.insert(name.into());
        self
    }
    /// Add an allowed URL scheme (normalized to lowercase).
    #[must_use]
    pub fn with_scheme(mut self, scheme: impl Into<String>) -> Self {
        self.allowed_schemes
            .insert(scheme.into().to_ascii_lowercase());
        self
    }
    /// Check whether a component type name is allowlisted.
    #[must_use]
    pub fn allows_component(&self, name: &str) -> bool {
        self.components.contains(name)
    }
    /// Check whether a property key is allowlisted.
    #[must_use]
    pub fn allows_prop(&self, name: &str) -> bool {
        self.props.contains(name)
    }
    /// Check whether a URL scheme is allowlisted (case-insensitive).
    #[must_use]
    pub fn allows_scheme(&self, scheme: &str) -> bool {
        self.allowed_schemes.contains(&scheme.to_ascii_lowercase())
    }
}

/// Validation summary emitted by the A2UI 1.0 JSONL sandbox (`FI-FD6`).
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct A2uiSandboxReport {
    /// Accepted component count (`<= catalog.max_nodes`), counting nested nodes.
    pub accepted_nodes: usize,
    /// Diagnostic messages (rejections and `DIAG_EI07_HITL_GATED` warnings).
    pub diagnostics: Vec<String>,
    /// Preview labels permitted by [`TrustCatalog`].
    pub preview_labels: Vec<String>,
}

/// Result of compiling validated A2UI 1.0 JSONL into `UiCommand` IR.
#[derive(Clone, Debug, PartialEq)]
pub struct A2uiCompileResult {
    /// Emitted [`forma_runtime::UiCommand`] batch (ends with `Commit` when non-empty).
    pub commands: Vec<UiCommand>,
    /// Total compiled component nodes from the JSONL input.
    pub node_count: usize,
    /// Root command node ID when at least one component was compiled.
    pub root: Option<CommandNodeId>,
}

/// Compute the canonical SHA-256 payload digest bound via [`HitlLedger::confirm_bound`]
/// when authorizing destructive A2UI 1.0 JSONL compilations (`EI-07`).
#[must_use]
pub fn genui_payload_digest(source: &str) -> String {
    format!("sha256:{}", crate::journal::sha256_hex(source.as_bytes()))
}

/// Recursive default-deny A2UI 1.0 JSONL compiler backed by [`TrustCatalog`].
#[derive(Clone, Debug, Default)]
pub struct A2uiCompiler {
    catalog: TrustCatalog,
}

impl A2uiCompiler {
    /// Create a compiler using an explicit [`TrustCatalog`].
    #[must_use]
    pub fn new(catalog: TrustCatalog) -> Self {
        Self { catalog }
    }
    /// Create a compiler using [`TrustCatalog::default_a2ui`].
    #[must_use]
    pub fn default_a2ui() -> Self {
        Self::default()
    }
    /// Return an owned copy of the active [`TrustCatalog`].
    #[must_use]
    pub fn catalog(&self) -> TrustCatalog {
        self.catalog.clone()
    }
    /// Compile raw UTF-8 bytes after checking encoding, bounds, `TrustCatalog`, `EI-08`, `EI-07`.
    pub fn compile_jsonl_bytes(
        &self,
        bytes: &[u8],
        hitl: &mut HitlLedger,
        approval: Option<&HitlApprovalProof>,
    ) -> Result<A2uiCompileResult, FormaError> {
        let source = decode_utf8_bounded(bytes, self.catalog.max_bytes).map_err(genui_denied)?;
        self.compile_jsonl(source, hitl, approval)
    }
    /// Compile A2UI 1.0 JSONL into a [`forma_runtime::UiCommand`] batch.
    ///
    /// Full validation and command emission finish before redeeming a single payload-bound
    /// [`HitlApprovalProof`] against `hitl` (at most once per batch even with multiple
    /// destructive nodes), using current epoch time for expiry checks.
    pub fn compile_jsonl(
        &self,
        source: &str,
        hitl: &mut HitlLedger,
        approval: Option<&HitlApprovalProof>,
    ) -> Result<A2uiCompileResult, FormaError> {
        self.compile_jsonl_at(source, hitl, approval, current_time_ms())
    }
    /// Compile A2UI 1.0 JSONL with an explicit `now_ms` timestamp for deterministic proof expiry checks.
    pub fn compile_jsonl_at(
        &self,
        source: &str,
        hitl: &mut HitlLedger,
        approval: Option<&HitlApprovalProof>,
        now_ms: u64,
    ) -> Result<A2uiCompileResult, FormaError> {
        let (roots, report, destructive_count) = scan_jsonl(source, &self.catalog, true)?;
        if roots.is_empty() {
            return Ok(A2uiCompileResult {
                commands: Vec::new(),
                node_count: 0,
                root: None,
            });
        }
        let (mut next_id, mut commands) = (1u32, Vec::new());
        let root = if roots.len() == 1 {
            emit_node(&roots[0], &mut next_id, &mut commands)?
        } else {
            let wrap = alloc_id(&mut next_id)?;
            commands.push(UiCommand::CreateNode {
                id: wrap,
                kind: NodeKind::View,
                key: None,
            });
            commands.push(UiCommand::SetModifiers {
                id: wrap,
                mode: ModifierMode::Replace,
                ops: vec![
                    ModifierOp::Direction(LayoutDirection::Column),
                    ModifierOp::AxRole(Role::Generic),
                ],
            });
            for item in &roots {
                let child = emit_node(item, &mut next_id, &mut commands)?;
                commands.push(UiCommand::InsertChild {
                    parent: wrap,
                    child,
                    index: None,
                });
            }
            wrap
        };
        commands.push(UiCommand::Commit { root });
        if destructive_count >= 1 {
            require_hitl_approval(RiskTier::Destructive, TOOL_GENUI_DESTRUCTIVE, approval)?;
            let proof = approval.ok_or_else(|| FormaError::HitlApprovalRequired {
                tool: String::from(TOOL_GENUI_DESTRUCTIVE),
            })?;
            let digest = genui_payload_digest(source);
            hitl.redeem_bound(
                proof,
                TOOL_GENUI_DESTRUCTIVE,
                None,
                Some(digest.as_str()),
                now_ms,
            )?;
        }
        Ok(A2uiCompileResult {
            commands,
            node_count: report.accepted_nodes,
            root: Some(root),
        })
    }
}

/// Validate A2UI 1.0 JSONL lines recursively against [`TrustCatalog::default_a2ui`].
#[must_use]
pub fn validate_a2ui_jsonl(source: &str) -> A2uiSandboxReport {
    validate_a2ui_jsonl_with(source, &TrustCatalog::default_a2ui())
}

/// Validate A2UI 1.0 JSONL lines recursively against an explicit [`TrustCatalog`].
#[must_use]
pub fn validate_a2ui_jsonl_with(source: &str, catalog: &TrustCatalog) -> A2uiSandboxReport {
    scan_jsonl(source, catalog, false).map_or_else(
        |err| A2uiSandboxReport {
            diagnostics: vec![err.to_string()],
            ..Default::default()
        },
        |(_, report, _)| report,
    )
}

/// Validate raw UTF-8 bytes as A2UI 1.0 JSONL against an explicit [`TrustCatalog`].
#[must_use]
pub fn validate_a2ui_jsonl_bytes(bytes: &[u8], catalog: &TrustCatalog) -> A2uiSandboxReport {
    decode_utf8_bounded(bytes, catalog.max_bytes).map_or_else(
        |msg| A2uiSandboxReport {
            diagnostics: vec![msg],
            ..Default::default()
        },
        |src| validate_a2ui_jsonl_with(src, catalog),
    )
}

fn decode_utf8_bounded(bytes: &[u8], max_bytes: usize) -> Result<&str, String> {
    if bytes.len() > max_bytes {
        return Err(format!(
            "payload size {} exceeded MAX_GENUI_BYTES={max_bytes}",
            bytes.len()
        ));
    }
    core::str::from_utf8(bytes).map_err(|_| String::from("payload is not valid UTF-8"))
}

fn scan_jsonl(
    source: &str,
    catalog: &TrustCatalog,
    strict: bool,
) -> Result<(Vec<Value>, A2uiSandboxReport, usize), FormaError> {
    let (mut roots, mut report, mut destructive_total) =
        (Vec::new(), A2uiSandboxReport::default(), 0usize);
    let reject = |report: &mut A2uiSandboxReport, line_no: usize, msg: String| {
        if strict {
            return Err(if msg.contains("EI-08") {
                FormaError::MissingAccessibleName {
                    node: NodeId {
                        index: line_no as u32,
                        generation: 0,
                    },
                }
            } else {
                genui_denied(msg)
            });
        }
        report.diagnostics.push(msg);
        Ok(())
    };
    if source.len() > catalog.max_bytes {
        reject(
            &mut report,
            0,
            format!(
                "payload size {} exceeded MAX_GENUI_BYTES={}",
                source.len(),
                catalog.max_bytes
            ),
        )?;
        return Ok((roots, report, 0));
    }
    for (idx, raw) in source.lines().enumerate() {
        let (line_no, trimmed) = (idx + 1, raw.trim());
        if trimmed.is_empty() {
            continue;
        }
        if report.accepted_nodes >= catalog.max_nodes {
            reject(
                &mut report,
                line_no,
                format!(
                    "line {line_no}: exceeded MAX_GENUI_NODES={}",
                    catalog.max_nodes
                ),
            )?;
            break;
        }
        let Ok(value) = serde_json::from_str::<Value>(trimmed) else {
            reject(
                &mut report,
                line_no,
                format!("line {line_no}: malformed JSONL isolated"),
            )?;
            continue;
        };
        let depth = measure_depth_capped(&value, catalog.max_depth);
        if depth > catalog.max_depth {
            reject(
                &mut report,
                line_no,
                format!(
                    "line {line_no}: depth {depth} > MAX_GENUI_DEPTH={}",
                    catalog.max_depth
                ),
            )?;
            continue;
        }
        let mut v = Validator::new(
            catalog,
            line_no,
            catalog.max_nodes.saturating_sub(report.accepted_nodes),
            strict,
        );
        if v.component(&value) {
            report.accepted_nodes += v.nodes;
            destructive_total += v.destructive;
            report.preview_labels.extend(v.labels);
            if strict {
                roots.push(value);
            }
        } else {
            let msg = v
                .diag
                .unwrap_or_else(|| format!("line {line_no}: validation failed"));
            reject(&mut report, line_no, msg)?;
        }
    }
    Ok((roots, report, destructive_total))
}

struct Validator<'a> {
    catalog: &'a TrustCatalog,
    line_no: usize,
    budget: usize,
    strict: bool,
    nodes: usize,
    destructive: usize,
    labels: Vec<String>,
    diag: Option<String>,
}

impl<'a> Validator<'a> {
    fn new(catalog: &'a TrustCatalog, line_no: usize, budget: usize, strict: bool) -> Self {
        Self {
            catalog,
            line_no,
            budget,
            strict,
            nodes: 0,
            destructive: 0,
            labels: Vec::new(),
            diag: None,
        }
    }
    fn fail(&mut self, msg: String) -> bool {
        self.diag = Some(format!("line {}: {msg}", self.line_no));
        false
    }
    fn check_destructive(&mut self, map: &Map<String, Value>, label: &str) -> bool {
        match classify_destructive(map) {
            Some(Err(why)) => self.fail(format!("{DIAG_EI07_HITL_GATED} {why} on `{label}`")),
            Some(Ok(())) if !self.strict => self.fail(format!(
                "{DIAG_EI07_HITL_GATED} destructive `{label}` blocked pending HITL"
            )),
            Some(Ok(())) => {
                self.destructive += 1;
                true
            }
            None => true,
        }
    }
    fn component(&mut self, val: &Value) -> bool {
        let Some(map) = val.as_object() else {
            return self.fail(String::from("component must be a JSON object"));
        };
        let comp = map.get("type").and_then(Value::as_str).unwrap_or("Unknown");
        if !self.catalog.allows_component(comp) {
            return self.fail(format!("component `{comp}` blocked by TrustCatalog"));
        }
        if self.nodes >= self.budget {
            return self.fail(format!(
                "exceeded MAX_GENUI_NODES={}",
                self.catalog.max_nodes
            ));
        }
        if !self.check_destructive(map, comp) {
            return false;
        }
        let role = resolve_role(comp, map.get("role").and_then(Value::as_str));
        let name = node_label(map);
        if self.strict && role.is_interactive() && name.is_none_or(|s| s.trim().is_empty()) {
            return self.fail(format!(
                "EI-08 interactive `{comp}` requires non-empty accessible name"
            ));
        }
        self.nodes += 1;
        self.labels
            .push(format!("{comp}: {}", name.unwrap_or(comp)));
        for (key, prop) in map {
            if !self.key(key) {
                return false;
            }
            if key == "children" {
                let Some(items) = prop.as_array() else {
                    return self.fail(String::from("`children` must be an array of components"));
                };
                if !items.iter().all(|c| self.component(c)) {
                    return false;
                }
            } else if !self.value(prop, key == "href" || key == "src") {
                return false;
            }
        }
        true
    }
    fn value(&mut self, val: &Value, is_url: bool) -> bool {
        match val {
            Value::String(s) => {
                if let Some(pat) = find_unsafe_pattern(s) {
                    return self.fail(format!("unsafe pattern `{pat}` in value blocked"));
                }
                if is_url {
                    if s.bytes().any(|b| b.is_ascii_control()) {
                        return self.fail(String::from("control character in URL value blocked"));
                    }
                    if let Some(scheme) = find_disallowed_scheme(s, self.catalog) {
                        return self.fail(format!(
                            "disallowed URL scheme `{scheme}:` blocked by TrustCatalog"
                        ));
                    }
                }
                true
            }
            Value::Array(items) => items.iter().all(|item| self.value(item, false)),
            Value::Object(map) if map.contains_key("type") => self.component(val),
            Value::Object(map) => {
                if !self.check_destructive(map, "nested object") {
                    return false;
                }
                map.iter()
                    .all(|(k, v)| self.key(k) && self.value(v, k == "href" || k == "src"))
            }
            _ => true,
        }
    }
    fn key(&mut self, key: &str) -> bool {
        let low = key.trim().to_ascii_lowercase();
        if low.len() > 2 && low.starts_with("on") {
            return self.fail(format!("forbidden event handler key `{key}` blocked"));
        }
        if let Some(pat) = find_unsafe_pattern(key) {
            return self.fail(format!("unsafe pattern `{pat}` in key `{key}` blocked"));
        }
        self.catalog.allows_prop(key) || self.fail(format!("prop `{key}` blocked by TrustCatalog"))
    }
}

fn classify_destructive(map: &Map<String, Value>) -> Option<Result<(), &'static str>> {
    let mut hit = false;
    match map.get("destructive") {
        Some(Value::Bool(true)) => hit = true,
        Some(Value::Bool(false)) | None => {}
        Some(_) => return Some(Err("non-boolean `destructive` blocked")),
    }
    match map.get("risk") {
        Some(Value::String(r)) => match r.trim().to_ascii_lowercase().as_str() {
            "destructive" => hit = true,
            "read_only" | "readonly" | "reversible" | "reversible_mutation" => {}
            _ => return Some(Err("unknown `risk` tier blocked")),
        },
        Some(_) => return Some(Err("non-string `risk` tier blocked")),
        None => {}
    }
    hit.then_some(Ok(()))
}

fn component_is_destructive(map: &Map<String, Value>) -> bool {
    matches!(classify_destructive(map), Some(Ok(())))
        || map
            .iter()
            .any(|(k, v)| k != "children" && value_is_destructive(v))
}

fn value_is_destructive(val: &Value) -> bool {
    match val {
        Value::Object(map) => {
            matches!(classify_destructive(map), Some(Ok(())))
                || map.values().any(value_is_destructive)
        }
        Value::Array(items) => items.iter().any(value_is_destructive),
        _ => false,
    }
}

fn emit_node(
    value: &Value,
    next_id: &mut u32,
    cmds: &mut Vec<UiCommand>,
) -> Result<CommandNodeId, FormaError> {
    let map = value
        .as_object()
        .ok_or_else(|| genui_denied("component must be a JSON object"))?;
    let comp = map.get("type").and_then(Value::as_str).unwrap_or("Unknown");
    let id = alloc_id(next_id)?;
    let kind = match comp {
        "Text" | "Badge" => NodeKind::Text,
        "Button" => NodeKind::Button,
        _ => NodeKind::View,
    };
    cmds.push(UiCommand::CreateNode {
        id,
        kind,
        key: map.get("id").and_then(Value::as_str).map(str::to_owned),
    });
    let mut ops = vec![ModifierOp::AxRole(resolve_role(
        comp,
        map.get("role").and_then(Value::as_str),
    ))];
    if comp == "Row" {
        ops.push(ModifierOp::Direction(LayoutDirection::Row));
    } else if comp == "Column" || comp == "Card" {
        ops.push(ModifierOp::Direction(LayoutDirection::Column));
    }
    if let Some(name) = node_label(map) {
        ops.push(ModifierOp::AxName(name.to_owned()));
    }
    if component_is_destructive(map) {
        ops.push(ModifierOp::ActionIntent(ActionIntent::Destructive));
    }
    cmds.push(UiCommand::SetModifiers {
        id,
        mode: ModifierMode::Replace,
        ops,
    });
    if matches!(kind, NodeKind::Text)
        && let Some(text) = node_label(map)
    {
        cmds.push(UiCommand::SetText {
            id,
            text: text.to_owned(),
            role_discriminant: if comp == "Badge" { 4 } else { 3 },
            multiline: false,
        });
    }
    if let Some(children) = map.get("children").and_then(Value::as_array) {
        for child in children {
            let child_id = emit_node(child, next_id, cmds)?;
            cmds.push(UiCommand::InsertChild {
                parent: id,
                child: child_id,
                index: None,
            });
        }
    }
    Ok(id)
}

fn alloc_id(next_id: &mut u32) -> Result<CommandNodeId, FormaError> {
    let raw = *next_id;
    *next_id = raw
        .checked_add(1)
        .ok_or_else(|| genui_denied("command node id overflow"))?;
    Ok(CommandNodeId(raw))
}

fn node_label(map: &Map<String, Value>) -> Option<&str> {
    ["title", "text", "label", "name"]
        .into_iter()
        .find_map(|k| map.get(k).and_then(Value::as_str))
}

fn resolve_role(comp: &str, role_override: Option<&str>) -> Role {
    match role_override
        .map(|r| r.trim().to_ascii_lowercase())
        .as_deref()
    {
        Some("button") => Role::Button,
        Some("link") => Role::Link,
        Some("text") => Role::Text,
        Some("heading") => Role::Heading,
        Some("progressbar" | "progress_bar") => Role::ProgressBar,
        _ => match comp {
            "Button" => Role::Button,
            "Text" | "Badge" => Role::Text,
            "ProgressBar" => Role::ProgressBar,
            _ => Role::Generic,
        },
    }
}

fn find_unsafe_pattern(raw: &str) -> Option<&'static str> {
    let compact: String = raw
        .chars()
        .filter(|c| !c.is_ascii_whitespace() && !c.is_ascii_control())
        .map(|c| c.to_ascii_lowercase())
        .collect();
    UNSAFE_NEEDLES
        .iter()
        .copied()
        .find(|n| compact.contains(n))
        .or_else(|| has_inline_handler(raw).then_some("on*="))
}

fn find_disallowed_scheme(raw: &str, catalog: &TrustCatalog) -> Option<String> {
    let compact: String = raw
        .chars()
        .filter(|c| !c.is_ascii_whitespace() && !c.is_ascii_control())
        .collect();
    let prefix = &compact[..compact.find(':')?];
    (!prefix.is_empty() && !prefix.contains(['/', '?', '#']) && !catalog.allows_scheme(prefix))
        .then(|| prefix.to_ascii_lowercase())
}

fn has_inline_handler(raw: &str) -> bool {
    let lower = raw.to_ascii_lowercase();
    let b = lower.as_bytes();
    let skip_ws_ctl = |mut idx: usize| {
        while b
            .get(idx)
            .is_some_and(|c| c.is_ascii_whitespace() || c.is_ascii_control())
        {
            idx += 1;
        }
        idx
    };
    let mut i = 0;
    while i < b.len() {
        if b[i] != b'o' || (i > 0 && b[i - 1].is_ascii_alphanumeric()) {
            i += 1;
            continue;
        }
        let n_idx = skip_ws_ctl(i + 1);
        if b.get(n_idx) != Some(&b'n') {
            i = n_idx.max(i + 1);
            continue;
        }
        let mut j = skip_ws_ctl(n_idx + 1);
        if !b.get(j).is_some_and(u8::is_ascii_alphabetic) {
            i = j.max(n_idx + 1);
            continue;
        }
        while b.get(j).is_some_and(|c| {
            c.is_ascii_alphabetic() || c.is_ascii_whitespace() || c.is_ascii_control()
        }) {
            j += 1;
        }
        if b.get(j) == Some(&b'=') {
            return true;
        }
        // No start inside (i..j) can reach '=' before hitting the same stopping byte b[j].
        i = j.saturating_add(1);
    }
    false
}

fn current_time_ms() -> u64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .ok()
        .and_then(|d| u64::try_from(d.as_millis()).ok())
        .unwrap_or(u64::MAX)
}

fn measure_depth_capped(val: &Value, cap: usize) -> usize {
    if cap == 0 {
        return 1;
    }
    match val {
        Value::Array(items) => {
            1 + items
                .iter()
                .map(|v| measure_depth_capped(v, cap - 1))
                .max()
                .unwrap_or(0)
        }
        Value::Object(map) => {
            1 + map
                .values()
                .map(|v| measure_depth_capped(v, cap - 1))
                .max()
                .unwrap_or(0)
        }
        _ => 1,
    }
}

fn genui_denied(reason: impl Into<String>) -> FormaError {
    FormaError::CapabilityDenied {
        extension: String::from("genui"),
        reason: reason.into(),
    }
}
