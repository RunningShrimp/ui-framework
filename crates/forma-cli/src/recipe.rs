//! `forma add <recipe>`: ejectable Tier-3 recipe installer (`SPEC-V2-05-R1`, `ADR-024`).
//!
//! Uses only existing `serde` / `serde_json` dependencies (`recipe.json` v1).
//! Enforces strict path/symlink traversal guards (`EXIT_SECURITY = 6`), pre-flight
//! token/icon/catalog validation (`EXIT_GATE = 1`), and explicit `AttachTarget`
//! post-install audit verification (never fakes `audit_violations: 0` or runs a hidden demo scene).

use std::collections::BTreeSet;
use std::fs::{self, OpenOptions};
use std::io::Write;
use std::path::{Component, Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::{SystemTime, UNIX_EPOCH};

use clap::{Args, Parser};
use forma_design::{IconId, load_dtcg_json, pack_spec};
use serde::{Deserialize, Serialize};
use serde_json::Value;

use crate::attach::{self, AttachTarget};
use crate::audit::{self, AuditConfig};
use crate::{CliError, EXIT_GATE, EXIT_IO, EXIT_OK, EXIT_SECURITY};

/// CLI arguments for `forma add` (`clap` derive).
#[derive(Args, Clone, Debug, PartialEq, Eq)]
pub struct AddArgs {
    /// Recipe identifier inside the catalog directory.
    pub recipe_id: String,
    /// Override `recipe.default_slice`.
    #[arg(long = "slice", value_name = "NAME")]
    pub slice: Option<String>,
    /// Explicit recipes catalog directory.
    #[arg(long = "registry", value_name = "DIR")]
    pub registry: Option<PathBuf>,
    /// Target application root directory.
    #[arg(long = "target", default_value = ".", value_name = "DIR")]
    pub target: PathBuf,
    /// Validate and report planned writes without modifying disk.
    #[arg(long = "dry-run")]
    pub dry_run: bool,
    /// Allow overwriting existing destination files.
    #[arg(long = "overwrite")]
    pub overwrite: bool,
    /// Skip post-install ergonomics audit.
    #[arg(long = "no-verify")]
    pub no_verify: bool,
    /// Emit structured JSON output.
    #[arg(long = "json")]
    pub json: bool,
    /// Attach over `unix://<path>` or loopback `tcp://<host:port>`.
    #[arg(long = "attach", value_name = "URI")]
    pub attach: Option<String>,
    /// Headless driver executable path.
    #[arg(long = "bin", value_name = "PATH")]
    pub bin: Option<PathBuf>,
    /// Environment variable holding the Bearer token.
    #[arg(long = "token-env", value_name = "VAR")]
    pub token_env: Option<String>,
    /// Additional argument passed to `--bin` (repeatable).
    #[arg(long = "arg", value_name = "VAL")]
    pub arg: Vec<String>,
}

/// Current supported `recipe.json` schema version.
pub const RECIPE_SCHEMA_VERSION: u32 = 1;

/// Parsed `recipe.json` manifest (owned types only, zero `<'a>` lifetimes).
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct RecipeManifest {
    /// Manifest schema version (must equal [`RECIPE_SCHEMA_VERSION`]).
    pub schema_version: u32,
    /// Recipe identity and display metadata.
    pub recipe: RecipeHeader,
    /// Required Tier-1 primitives, Tier-2 widgets, icons, tokens, and commands.
    pub deps: RecipeDeps,
    /// Files copied into the target application on install.
    pub files: Vec<RecipeFile>,
    /// Post-install ergonomics/APCA audit settings.
    #[serde(default)]
    pub audit: RecipeAuditConfig,
}

/// Header block inside [`RecipeManifest`].
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct RecipeHeader {
    /// Unique recipe identifier (kebab-case).
    pub id: String,
    /// Semantic version string.
    pub version: String,
    /// Catalog category (e.g. `shell`, `data`, `forms`, `ai`).
    pub category: String,
    /// One-line summary of what the recipe provides.
    pub summary: String,
    /// Default destination module name under `src/features/<slice>/`.
    pub default_slice: String,
    /// Compatible frontends (e.g. `["rust", "ts"]`).
    pub frontends: Vec<String>,
}

/// Dependency declarations checked before any file is written.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct RecipeDeps {
    /// Required Tier-1 semantic primitive names.
    #[serde(default)]
    pub tier1_primitives: Vec<String>,
    /// Required Tier-2 widget names.
    #[serde(default)]
    pub tier2_widgets: Vec<String>,
    /// Required builtin icon slugs (`IconId::BUILTINS`).
    #[serde(default)]
    pub icons: Vec<String>,
    /// Required semantic/DTCG token keys.
    #[serde(default)]
    pub tokens: Vec<String>,
    /// Optional command IDs registered by the recipe.
    #[serde(default)]
    pub commands: Vec<String>,
    /// Optional command IDs requiring HITL confirmation (`EI-07`).
    #[serde(default)]
    pub requires_hitl: Vec<String>,
}

/// Single file mapping declared in [`RecipeManifest`].
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct RecipeFile {
    /// Relative source path inside the recipe directory.
    pub src: String,
    /// Relative destination path inside the target app root.
    pub dest: String,
    /// File classification controlling `{{SLICE}}` substitution rules.
    pub kind: RecipeFileKind,
}

/// Kind of file emitted by a recipe.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum RecipeFileKind {
    /// Rust or TS feature source module.
    Source,
    /// Integration/behavior test file.
    Test,
    /// Agent/developer `SKILL.md` guide cached under `.forma/llms-cache/`.
    Skill,
    /// Static asset or manifest file.
    Asset,
}

/// Post-install audit configuration inside [`RecipeManifest`].
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct RecipeAuditConfig {
    /// EI-01 minimum hit target floor in logical px.
    pub min_target_px: f32,
    /// DLP IDs to audit against when a live host target is provided.
    pub verify_dlps: Vec<String>,
}

impl Default for RecipeAuditConfig {
    fn default() -> Self {
        Self {
            min_target_px: 24.0,
            verify_dlps: vec!["default".into()],
        }
    }
}

/// Installation request for `forma add <recipe>`.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct RecipeInstallOptions {
    /// Recipe identifier inside the catalog directory.
    pub recipe_id: String,
    /// Target application root directory.
    pub target_root: PathBuf,
    /// Optional override for `recipe.default_slice`.
    pub slice_override: Option<String>,
    /// Optional explicit recipes catalog root (`--registry <dir>`).
    pub catalog_dir: Option<PathBuf>,
    /// Validate and report planned writes without modifying disk.
    pub dry_run: bool,
    /// Allow overwriting existing destination files.
    pub overwrite: bool,
    /// Run post-install `forma audit` when `audit_target` is provided.
    pub verify_audit: bool,
    /// Explicit live app target for post-install `audit` over MCP JSON-RPC 2.0.
    pub audit_target: Option<AttachTarget>,
    /// Emit structured JSON output.
    pub json: bool,
}

/// Structured result emitted by `forma add <recipe>`.
#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub struct RecipeInstallReport {
    /// Installed recipe identifier.
    pub recipe_id: String,
    /// Installed recipe version.
    pub version: String,
    /// Destination feature slice path (relative to `target_root`).
    pub slice_path: String,
    /// Relative destination paths written (or planned in `--dry-run`).
    pub written_files: Vec<String>,
    /// Missing token keys detected during pre-flight (empty on success).
    pub missing_tokens: Vec<String>,
    /// Missing icon slugs detected during pre-flight (empty on success).
    pub missing_icons: Vec<String>,
    /// `true` only when `audit` actually ran against an explicit `audit_target`.
    pub audit_ran: bool,
    /// Violation count reported by `audit` (`0` is meaningful only when `audit_ran` is `true`).
    pub audit_violations: usize,
    /// Explicit diagnostic notes (e.g. why audit was skipped or dry-run status).
    pub notes: Vec<String>,
}

/// Known Tier-1 semantic primitive names (`forma_design::PrimitiveKind::ALL`).
const KNOWN_TIER1_PRIMITIVES: &[&str] = &[
    "AppScaffold",
    "SplitNavigation",
    "DestinationSet",
    "CommandSurface",
    "ModalPresentation",
    "AnchoredOverlay",
    "TransientFeedback",
    "ActionTrigger",
    "ActionBar",
    "SplitAction",
    "SelectionControl",
    "SegmentedSelection",
    "TextField",
    "RichEditor",
    "CollectionView",
    "Surface",
];

/// Known Tier-2 widget names accepted by recipe pre-flight validation.
const KNOWN_TIER2_WIDGETS: &[&str] = &[
    "Accordion",
    "Alert",
    "AutoForm",
    "Avatar",
    "Badge",
    "Breadcrumb",
    "Button",
    "Card",
    "Chart",
    "Checkbox",
    "Chip",
    "CodeBlock",
    "Combobox",
    "DataTable",
    "DatePicker",
    "Divider",
    "Drawer",
    "EmptyState",
    "FilterBar",
    "Form",
    "HitlApprovalCard",
    "IconButton",
    "KpiCard",
    "List",
    "LogViewer",
    "Menu",
    "ModalDialog",
    "NumberInput",
    "Pagination",
    "Popover",
    "Progress",
    "Radio",
    "SearchInput",
    "Select",
    "Sheet",
    "Sidebar",
    "Skeleton",
    "Slider",
    "Snackbar",
    "Sparkline",
    "Spinner",
    "SplitPane",
    "StatCard",
    "StatusBar",
    "Stepper",
    "Switch",
    "Tabs",
    "Tag",
    "TextArea",
    "TextInput",
    "Toast",
    "Toolbar",
    "Tooltip",
    "TreeView",
];

/// Map a kebab-case builtin icon slug to [`IconId`] (covers all 25 [`IconId::BUILTINS`]).
#[must_use]
pub fn parse_icon_id(slug: &str) -> Option<IconId> {
    match slug {
        "check" => Some(IconId::Check),
        "minus" => Some(IconId::Minus),
        "plus" => Some(IconId::Plus),
        "close" => Some(IconId::Close),
        "chevron-up" => Some(IconId::ChevronUp),
        "chevron-down" => Some(IconId::ChevronDown),
        "chevron-left" => Some(IconId::ChevronLeft),
        "chevron-right" => Some(IconId::ChevronRight),
        "arrow-up" => Some(IconId::ArrowUp),
        "arrow-down" => Some(IconId::ArrowDown),
        "search" => Some(IconId::Search),
        "more-horizontal" => Some(IconId::MoreHorizontal),
        "more-vertical" => Some(IconId::MoreVertical),
        "info" => Some(IconId::Info),
        "warning" => Some(IconId::Warning),
        "error" => Some(IconId::Error),
        "success" => Some(IconId::Success),
        "calendar" => Some(IconId::Calendar),
        "folder" => Some(IconId::Folder),
        "folder-open" => Some(IconId::FolderOpen),
        "file" => Some(IconId::File),
        "copy" => Some(IconId::Copy),
        "trash" => Some(IconId::Trash),
        "settings" => Some(IconId::Settings),
        "globe" => Some(IconId::Globe),
        _ => None,
    }
}

/// Validate a single identifier segment (`recipe_id` or `slice`), rejecting traversal with `EXIT_SECURITY (6)`.
fn validate_identifier(raw: &str, label: &str) -> Result<(), CliError> {
    if raw.is_empty() {
        return Err(CliError::new(
            EXIT_SECURITY,
            format!("{label} must not be empty"),
        ));
    }
    if raw.contains('\0')
        || raw.contains('/')
        || raw.contains('\\')
        || raw.contains("..")
        || raw.contains(':')
    {
        return Err(CliError::new(
            EXIT_SECURITY,
            format!("{label} `{raw}` contains forbidden path characters"),
        ));
    }
    let valid_chars = raw
        .bytes()
        .all(|b| b.is_ascii_alphanumeric() || b == b'-' || b == b'_');
    if !valid_chars || raw.starts_with('-') || raw.starts_with('.') {
        return Err(CliError::new(
            EXIT_SECURITY,
            format!("{label} `{raw}` contains invalid identifier characters"),
        ));
    }
    Ok(())
}

/// Validate a relative path string, rejecting absolute paths, drive prefixes, backslashes, null bytes, and `..`.
fn validate_rel_path(raw: &str, label: &str) -> Result<PathBuf, CliError> {
    if raw.is_empty() {
        return Err(CliError::new(
            EXIT_SECURITY,
            format!("{label} must not be empty"),
        ));
    }
    if raw.contains('\0') {
        return Err(CliError::new(
            EXIT_SECURITY,
            format!("{label} `{raw}` contains null byte"),
        ));
    }
    if raw.contains('\\') || raw.starts_with('/') {
        return Err(CliError::new(
            EXIT_SECURITY,
            format!("{label} `{raw}` must be a relative POSIX path"),
        ));
    }
    // Reject Windows drive prefixes (e.g. `C:foo` or `C:/foo`) on all platforms.
    let bytes = raw.as_bytes();
    if bytes.len() >= 2 && bytes[0].is_ascii_alphabetic() && bytes[1] == b':' {
        return Err(CliError::new(
            EXIT_SECURITY,
            format!("{label} `{raw}` must not contain a drive prefix"),
        ));
    }

    let mut clean = PathBuf::new();
    for comp in Path::new(raw).components() {
        match comp {
            Component::Normal(seg) => clean.push(seg),
            Component::CurDir => {}
            Component::ParentDir | Component::RootDir | Component::Prefix(_) => {
                return Err(CliError::new(
                    EXIT_SECURITY,
                    format!("{label} `{raw}` escapes allowed root"),
                ));
            }
        }
    }
    if clean.as_os_str().is_empty() {
        return Err(CliError::new(
            EXIT_SECURITY,
            format!("{label} `{raw}` resolves to empty path"),
        ));
    }
    Ok(clean)
}

/// Check every existing ancestor and the target itself via `symlink_metadata` + `canonicalize`,
/// guaranteeing containment inside `root_canon`.
fn ensure_contained(root_canon: &Path, rel: &Path, label: &str) -> Result<PathBuf, CliError> {
    let mut current = root_canon.to_path_buf();
    for comp in rel.components() {
        let Component::Normal(seg) = comp else {
            return Err(CliError::new(
                EXIT_SECURITY,
                format!("{label} `{}` contains non-normal component", rel.display()),
            ));
        };
        current.push(seg);
        match fs::symlink_metadata(&current) {
            Ok(meta) => {
                let is_symlink = meta.file_type().is_symlink();
                let resolved = fs::canonicalize(&current).map_err(|err| {
                    // Fail closed on dangling symlinks: target containment cannot be verified.
                    let code = if is_symlink { EXIT_SECURITY } else { EXIT_IO };
                    CliError::new(
                        code,
                        format!("{label} `{}` cannot be resolved: {err}", current.display()),
                    )
                })?;
                if !resolved.starts_with(root_canon) {
                    return Err(CliError::new(
                        EXIT_SECURITY,
                        format!(
                            "{label} `{}` resolves outside root `{}` (symlink escape blocked)",
                            current.display(),
                            root_canon.display()
                        ),
                    ));
                }
            }
            Err(err) if err.kind() == std::io::ErrorKind::NotFound => {
                // Remaining segments do not exist yet; ancestors up to here are verified contained.
            }
            Err(err) => {
                return Err(CliError::new(
                    EXIT_IO,
                    format!("inspect {label} `{}`: {err}", current.display()),
                ));
            }
        }
    }
    Ok(current)
}

fn known_token_keys(target_root: &Path) -> Result<BTreeSet<String>, CliError> {
    let mut keys = BTreeSet::new();

    // Ensure the default built-in PackSpec is loaded as the semantic token baseline.
    let _default_pack = pack_spec("default").ok_or_else(|| {
        CliError::new(EXIT_IO, "missing built-in default PackSpec in forma-design")
    })?;

    for key in [
        "color.background",
        "color.bg",
        "color.surface",
        "color.elevated",
        "color.surface-elevated",
        "color.surface_container",
        "color.surface-container",
        "color.text",
        "color.foreground",
        "color.text_muted",
        "color.text-muted",
        "color.accent",
        "color.primary",
        "color.on_accent",
        "color.on-accent",
        "color.danger",
        "color.error",
        "color.warning",
        "color.success",
        "color.info",
        "color.border",
        "color.outline",
        "color.focus_ring",
        "color.focus-ring",
        "color.scrim",
        "color.shadow",
        "spacing.xs",
        "spacing.sm",
        "spacing.md",
        "spacing.lg",
        "radius.sm",
        "radius.md",
        "radius.lg",
        "radius.default",
        "corner_radius",
        "typography.display",
        "typography.headline",
        "typography.title",
        "typography.body",
        "typography.label",
        "typography.caption",
        "typography.mono",
        "typography.line_height_pct",
        "shadow.none",
        "shadow.sm",
        "shadow.md",
        "shadow.lg",
        "shadow.xl",
        "focus.style",
        "anatomy.button_order",
    ] {
        keys.insert(key.to_owned());
    }

    // Load project-local DTCG overrides/extensions when `tokens.dtcg.json` is present.
    let dtcg_path = ensure_contained(
        target_root,
        Path::new("tokens.dtcg.json"),
        "tokens.dtcg.json",
    )?;
    if fs::symlink_metadata(&dtcg_path).is_ok() {
        let raw = fs::read_to_string(&dtcg_path).map_err(|err| {
            CliError::new(EXIT_IO, format!("read `{}`: {err}", dtcg_path.display()))
        })?;
        // Validate DTCG grammar using `forma_design::load_dtcg_json`.
        let _spec = load_dtcg_json(&raw).map_err(|err| {
            CliError::new(
                EXIT_GATE,
                format!("invalid `{}`: {err}", dtcg_path.display()),
            )
        })?;
        if let Ok(Value::Object(map)) = serde_json::from_str::<Value>(&raw) {
            flatten_dtcg_keys(&map, "", &mut keys);
        }
    }

    Ok(keys)
}

fn flatten_dtcg_keys(
    obj: &serde_json::Map<String, Value>,
    prefix: &str,
    out: &mut BTreeSet<String>,
) {
    for (k, v) in obj {
        if k.starts_with('$') {
            continue;
        }
        let path = if prefix.is_empty() {
            k.clone()
        } else {
            format!("{prefix}.{k}")
        };
        if let Value::Object(child) = v {
            if child.contains_key("$value") {
                out.insert(path);
            } else {
                flatten_dtcg_keys(child, &path, out);
            }
        }
    }
}

fn normalize_catalog_token(raw: &str) -> String {
    raw.chars()
        .filter(|c| c.is_ascii_alphanumeric())
        .map(|c| c.to_ascii_lowercase())
        .collect()
}

fn check_deps(
    manifest: &RecipeManifest,
    target_root: &Path,
) -> Result<(Vec<String>, Vec<String>), CliError> {
    let available_tokens = known_token_keys(target_root)?;
    let missing_tokens: Vec<String> = manifest
        .deps
        .tokens
        .iter()
        .filter(|key| !available_tokens.contains(key.as_str()))
        .cloned()
        .collect();

    let missing_icons: Vec<String> = manifest
        .deps
        .icons
        .iter()
        .filter(|slug| parse_icon_id(slug).is_none())
        .cloned()
        .collect();

    let tier1_set: BTreeSet<String> = KNOWN_TIER1_PRIMITIVES
        .iter()
        .map(|name| normalize_catalog_token(name))
        .collect();
    let missing_primitives: Vec<String> = manifest
        .deps
        .tier1_primitives
        .iter()
        .filter(|name| !tier1_set.contains(&normalize_catalog_token(name)))
        .cloned()
        .collect();

    let tier2_set: BTreeSet<String> = KNOWN_TIER2_WIDGETS
        .iter()
        .map(|name| normalize_catalog_token(name))
        .collect();
    let missing_widgets: Vec<String> = manifest
        .deps
        .tier2_widgets
        .iter()
        .filter(|name| !tier2_set.contains(&normalize_catalog_token(name)))
        .cloned()
        .collect();

    let mut problems = Vec::new();
    if !missing_tokens.is_empty() {
        problems.push(format!("missing tokens: {}", missing_tokens.join(", ")));
    }
    if !missing_icons.is_empty() {
        problems.push(format!("missing icons: {}", missing_icons.join(", ")));
    }
    if !missing_primitives.is_empty() {
        problems.push(format!(
            "missing tier1 primitives: {}",
            missing_primitives.join(", ")
        ));
    }
    if !missing_widgets.is_empty() {
        problems.push(format!(
            "missing tier2 widgets: {}",
            missing_widgets.join(", ")
        ));
    }

    if !problems.is_empty() {
        return Err(CliError::new(
            EXIT_GATE,
            format!(
                "recipe `{}` pre-flight dependency check failed: {}",
                manifest.recipe.id,
                problems.join("; ")
            ),
        ));
    }

    Ok((missing_tokens, missing_icons))
}

/// Replace `{{SLICE}}` placeholders in `SKILL.md`, JSON manifests, Markdown docs, and Rust
/// line/block comments; for `RecipeFileKind::Test` files, also rewrite `{{CRATE}}`, `{{SLICE}}`,
/// and `use super::` into `<crate_ident>::features::<slice>::` so ejected `tests/<slice>_behavior.rs`
/// compiles standalone without `super::`.
fn substitute_slice_safely(
    content: &str,
    kind: RecipeFileKind,
    path: &Path,
    slice: &str,
    target_crate: &str,
) -> String {
    let ext = path.extension().and_then(|e| e.to_str()).unwrap_or("");
    if kind == RecipeFileKind::Skill
        || ext.eq_ignore_ascii_case("json")
        || ext.eq_ignore_ascii_case("md")
    {
        return content.replace("{{SLICE}}", slice);
    }
    if !ext.eq_ignore_ascii_case("rs") {
        return content.to_owned();
    }
    let test_crate = (kind == RecipeFileKind::Test).then_some(target_crate);
    substitute_rust_placeholders(content, slice, test_crate)
}

fn detect_target_crate_ident(target_canon: &Path) -> String {
    let Ok(cargo_path) = ensure_contained(target_canon, Path::new("Cargo.toml"), "Cargo.toml")
    else {
        return "app".to_owned();
    };
    let Ok(raw) = fs::read_to_string(&cargo_path) else {
        return "app".to_owned();
    };
    let mut in_package = false;
    for line in raw.lines() {
        let trimmed = line.trim();
        if trimmed.starts_with('[') {
            in_package = trimmed == "[package]";
            continue;
        }
        if !in_package {
            continue;
        }
        let Some((key, val)) = trimmed.split_once('=') else {
            continue;
        };
        if key.trim() != "name" {
            continue;
        }
        let cleaned = val.trim().trim_matches('"').trim_matches('\'');
        let ident = sanitize_rust_slice(cleaned);
        let valid = !ident.is_empty()
            && ident
                .bytes()
                .next()
                .is_some_and(|b| b.is_ascii_alphabetic() || b == b'_')
            && ident
                .bytes()
                .all(|b| b.is_ascii_alphanumeric() || b == b'_');
        if valid {
            return ident;
        }
    }
    "app".to_owned()
}

fn is_ident_byte(b: u8) -> bool {
    b.is_ascii_alphanumeric() || b == b'_'
}

fn try_raw_string_prefix(bytes: &[u8], i: usize) -> Option<(usize, usize)> {
    // Reject `ident_r"..."` or `ident_br"..."` so trailing identifiers are not misread.
    if i > 0 && is_ident_byte(bytes[i - 1]) {
        return None;
    }
    let mut j = i;
    if bytes.get(j) == Some(&b'b') {
        j += 1;
    }
    if bytes.get(j) != Some(&b'r') {
        return None;
    }
    j += 1;
    let mut hashes = 0usize;
    while bytes.get(j) == Some(&b'#') {
        hashes += 1;
        j += 1;
    }
    if bytes.get(j) == Some(&b'"') {
        Some((j + 1 - i, hashes))
    } else {
        None
    }
}

fn substitute_rust_placeholders(content: &str, slice: &str, test_crate: Option<&str>) -> String {
    let bytes = content.as_bytes();
    let len = bytes.len();
    let mut out = String::with_capacity(len);
    let mut i = 0usize;
    let mut in_path_attr = false;
    let use_super = b"use super::";
    let super_replacement = test_crate.map(|c| format!("use {c}::features::{slice}::"));
    let replace_comment = |segment: &str| {
        let s = segment.replace("{{SLICE}}", slice);
        match test_crate {
            Some(c) => s.replace("{{CRATE}}", c),
            None => s,
        }
    };

    while i < len {
        // Line comment: `// ...` until newline or EOF.
        if bytes[i] == b'/' && bytes.get(i + 1) == Some(&b'/') {
            let start = i;
            i += 2;
            while i < len && bytes[i] != b'\n' {
                i += 1;
            }
            if i < len && bytes[i] == b'\n' {
                i += 1;
            }
            out.push_str(&replace_comment(&content[start..i]));
            continue;
        }

        // Nested block comment: `/* /* ... */ ... */`.
        if bytes[i] == b'/' && bytes.get(i + 1) == Some(&b'*') {
            let start = i;
            let mut depth = 1usize;
            i += 2;
            while i < len && depth > 0 {
                if bytes[i] == b'/' && bytes.get(i + 1) == Some(&b'*') {
                    depth += 1;
                    i += 2;
                } else if bytes[i] == b'*' && bytes.get(i + 1) == Some(&b'/') {
                    depth -= 1;
                    i += 2;
                } else {
                    i += 1;
                }
            }
            out.push_str(&replace_comment(&content[start..i]));
            continue;
        }

        // Raw string literal (`r"..."`, `r#"..."#`, `br#"..."#`).
        if let Some((prefix_len, hashes)) = try_raw_string_prefix(bytes, i) {
            let start = i;
            i += prefix_len;
            while i < len {
                if bytes[i] == b'"'
                    && i + hashes < len
                    && bytes[i + 1..=i + hashes].iter().all(|&b| b == b'#')
                {
                    i += 1 + hashes;
                    break;
                }
                i += 1;
            }
            let lit = &content[start..i];
            if test_crate.is_some() && in_path_attr {
                out.push_str(&lit.replace("{{SLICE}}", slice));
            } else {
                out.push_str(lit);
            }
            continue;
        }

        // Normal string literal (`"..."` or `b"..."`) with backslash escapes.
        if bytes[i] == b'"'
            || (bytes[i] == b'b'
                && bytes.get(i + 1) == Some(&b'"')
                && (i == 0 || !is_ident_byte(bytes[i - 1])))
        {
            let start = i;
            i += if bytes[i] == b'b' { 2 } else { 1 };
            while i < len {
                if bytes[i] == b'\\' && i + 1 < len {
                    i += 2;
                    continue;
                }
                if bytes[i] == b'"' {
                    i += 1;
                    break;
                }
                i += 1;
            }
            let lit = &content[start..i];
            if test_crate.is_some() && in_path_attr {
                let rewritten = lit.replace("{{SLICE}}", slice);
                // Re-point in-repo `#[path = "mod.rs"]` to the ejected slice module under `tests/`.
                if rewritten == "\"mod.rs\"" {
                    out.push_str(&format!("\"../src/features/{slice}/mod.rs\""));
                } else {
                    out.push_str(&rewritten);
                }
            } else {
                out.push_str(lit);
            }
            continue;
        }

        // Char literal (`'"'`, `'\''`, `'/'`), leaving lifetime tokens (`'static`) intact.
        if bytes[i] == b'\'' {
            let start = i;
            if bytes.get(i + 1) == Some(&b'\\') {
                let mut j = i + 2;
                while j < len && bytes[j] != b'\'' && bytes[j] != b'\n' && j - i <= 12 {
                    j += 1;
                }
                if j < len && bytes[j] == b'\'' {
                    i = j + 1;
                    out.push_str(&content[start..i]);
                    continue;
                }
            } else if let Some(ch) = content[i + 1..].chars().next() {
                let after = i + 1 + ch.len_utf8();
                if bytes.get(after) == Some(&b'\'') {
                    i = after + 1;
                    out.push_str(&content[start..i]);
                    continue;
                }
            }
            out.push('\'');
            i += 1;
            continue;
        }

        if let (Some(c), Some(repl)) = (test_crate, super_replacement.as_deref()) {
            if bytes[i..].starts_with(b"#[path") {
                in_path_attr = true;
            } else if in_path_attr && bytes[i] == b']' {
                in_path_attr = false;
            }
            let at_word_start = i == 0 || !is_ident_byte(bytes[i - 1]);
            if at_word_start && bytes[i..].starts_with(use_super) {
                out.push_str(repl);
                i += use_super.len();
                continue;
            }
            if bytes[i..].starts_with(b"{{SLICE}}") {
                out.push_str(slice);
                i += b"{{SLICE}}".len();
                continue;
            }
            if bytes[i..].starts_with(b"{{CRATE}}") {
                out.push_str(c);
                i += b"{{CRATE}}".len();
                continue;
            }
        }

        // Emit one UTF-8 character verbatim.
        if let Some(ch) = content[i..].chars().next() {
            out.push(ch);
            i += ch.len_utf8();
        } else {
            break;
        }
    }

    out
}

fn resolve_catalog_dir(
    opts: &RecipeInstallOptions,
    target_canon: &Path,
) -> Result<PathBuf, CliError> {
    if let Some(dir) = &opts.catalog_dir {
        return fs::canonicalize(dir).map_err(|err| {
            CliError::new(
                EXIT_IO,
                format!("resolve recipes catalog `{}`: {err}", dir.display()),
            )
        });
    }
    let local = ensure_contained(target_canon, Path::new("recipes"), "local recipes catalog")?;
    if fs::symlink_metadata(&local).is_ok() && local.is_dir() {
        return fs::canonicalize(local).map_err(|err| {
            CliError::new(EXIT_IO, format!("resolve local recipes catalog: {err}"))
        });
    }
    let cwd_recipes = PathBuf::from("recipes");
    if cwd_recipes.is_dir() {
        return fs::canonicalize(cwd_recipes)
            .map_err(|err| CliError::new(EXIT_IO, format!("resolve recipes catalog: {err}")));
    }
    Err(CliError::new(
        EXIT_IO,
        "recipes catalog not found (pass --registry <dir>)",
    ))
}

fn sanitize_rust_slice(raw: &str) -> String {
    raw.replace('-', "_")
}

static NEXT_ATOMIC_WRITE_SEQ: AtomicU64 = AtomicU64::new(1);

fn write_atomic_no_symlink(
    target_canon: &Path,
    dest_path: &Path,
    content: &str,
    overwrite: bool,
) -> Result<(), CliError> {
    let parent = dest_path.parent().ok_or_else(|| {
        CliError::new(
            EXIT_SECURITY,
            format!(
                "destination `{}` has no parent directory",
                dest_path.display()
            ),
        )
    })?;
    fs::create_dir_all(parent).map_err(|err| {
        CliError::new(
            EXIT_IO,
            format!("create parent directory `{}`: {err}", parent.display()),
        )
    })?;
    // Re-verify parent containment right before creating the file to close symlink races.
    let parent_canon = fs::canonicalize(parent).map_err(|err| {
        CliError::new(
            EXIT_IO,
            format!("resolve parent directory `{}`: {err}", parent.display()),
        )
    })?;
    if !parent_canon.starts_with(target_canon) {
        return Err(CliError::new(
            EXIT_SECURITY,
            format!(
                "destination parent `{}` escapes target root `{}`",
                parent.display(),
                target_canon.display()
            ),
        ));
    }
    if let Ok(meta) = fs::symlink_metadata(dest_path) {
        if meta.file_type().is_symlink() {
            return Err(CliError::new(
                EXIT_SECURITY,
                format!(
                    "refusing to overwrite symlink destination `{}`",
                    dest_path.display()
                ),
            ));
        }
        if meta.is_dir() {
            return Err(CliError::new(
                EXIT_IO,
                format!(
                    "destination `{}` is a directory and cannot be overwritten",
                    dest_path.display()
                ),
            ));
        }
        if !overwrite {
            return Err(CliError::new(
                EXIT_IO,
                format!(
                    "destination `{}` already exists (pass --overwrite to replace)",
                    dest_path.display()
                ),
            ));
        }
    }

    if !overwrite {
        let mut file = OpenOptions::new()
            .write(true)
            .create_new(true)
            .open(dest_path)
            .map_err(|err| {
                CliError::new(
                    EXIT_IO,
                    format!("create recipe file `{}`: {err}", dest_path.display()),
                )
            })?;
        file.write_all(content.as_bytes()).map_err(|err| {
            CliError::new(
                EXIT_IO,
                format!("write recipe file `{}`: {err}", dest_path.display()),
            )
        })?;
        return Ok(());
    }

    // Write to a fresh temp file in the same parent dir and atomically rename: POSIX rename(2)
    // replaces the directory entry without following a symlink swapped into `dest_path`.
    let seq = NEXT_ATOMIC_WRITE_SEQ.fetch_add(1, Ordering::Relaxed);
    let nanos = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0, |d| d.as_nanos());
    let tmp_path = parent_canon.join(format!(".forma-tmp-{}-{seq}-{nanos}", std::process::id()));
    let mut tmp = OpenOptions::new()
        .write(true)
        .create_new(true)
        .open(&tmp_path)
        .map_err(|err| {
            CliError::new(
                EXIT_IO,
                format!("create temp file `{}`: {err}", tmp_path.display()),
            )
        })?;
    if let Err(err) = tmp.write_all(content.as_bytes()).and_then(|()| tmp.flush()) {
        drop(tmp);
        let _ = fs::remove_file(&tmp_path);
        return Err(CliError::new(
            EXIT_IO,
            format!("write temp file `{}`: {err}", tmp_path.display()),
        ));
    }
    drop(tmp);
    // Final symlink check right before rename; rename itself still never follows `dest_path`.
    if let Ok(meta) = fs::symlink_metadata(dest_path)
        && meta.file_type().is_symlink()
    {
        let _ = fs::remove_file(&tmp_path);
        return Err(CliError::new(
            EXIT_SECURITY,
            format!(
                "refusing to overwrite symlink destination `{}`",
                dest_path.display()
            ),
        ));
    }
    let file_name = dest_path.file_name().ok_or_else(|| {
        let _ = fs::remove_file(&tmp_path);
        CliError::new(
            EXIT_SECURITY,
            format!("destination `{}` has no file name", dest_path.display()),
        )
    })?;
    let final_dest = parent_canon.join(file_name);
    if let Err(err) = fs::rename(&tmp_path, &final_dest) {
        let _ = fs::remove_file(&tmp_path);
        return Err(CliError::new(
            EXIT_IO,
            format!("replace recipe file `{}`: {err}", final_dest.display()),
        ));
    }
    Ok(())
}

/// Install a validated `recipe.json` v1 recipe into `opts.target_root`.
pub fn install_recipe(opts: &RecipeInstallOptions) -> Result<RecipeInstallReport, CliError> {
    validate_identifier(&opts.recipe_id, "recipe_id")?;

    let target_canon = fs::canonicalize(&opts.target_root).map_err(|err| {
        CliError::new(
            EXIT_IO,
            format!(
                "resolve target root `{}`: {err}",
                opts.target_root.display()
            ),
        )
    })?;
    let catalog_canon = resolve_catalog_dir(opts, &target_canon)?;

    let recipe_rel = Path::new(&opts.recipe_id);
    let recipe_dir = ensure_contained(&catalog_canon, recipe_rel, "recipe directory")?;
    let manifest_rel = validate_rel_path("recipe.json", "manifest")?;
    let manifest_path = ensure_contained(&recipe_dir, &manifest_rel, "recipe manifest")?;

    let raw_manifest = fs::read_to_string(&manifest_path).map_err(|err| {
        CliError::new(
            EXIT_IO,
            format!("read recipe manifest `{}`: {err}", manifest_path.display()),
        )
    })?;
    let manifest: RecipeManifest = serde_json::from_str(&raw_manifest).map_err(|err| {
        CliError::new(
            EXIT_GATE,
            format!("invalid recipe.json `{}`: {err}", manifest_path.display()),
        )
    })?;

    if manifest.schema_version != RECIPE_SCHEMA_VERSION {
        return Err(CliError::new(
            EXIT_GATE,
            format!(
                "unsupported recipe schema_version {} (expected {RECIPE_SCHEMA_VERSION})",
                manifest.schema_version
            ),
        ));
    }
    validate_identifier(&manifest.recipe.id, "manifest recipe.id")?;
    if manifest.recipe.id != opts.recipe_id {
        return Err(CliError::new(
            EXIT_SECURITY,
            format!(
                "manifest recipe.id `{}` does not match requested `{}`",
                manifest.recipe.id, opts.recipe_id
            ),
        ));
    }

    let raw_slice = opts
        .slice_override
        .as_deref()
        .unwrap_or(&manifest.recipe.default_slice);
    validate_identifier(raw_slice, "slice")?;
    let slice = sanitize_rust_slice(raw_slice);
    let target_crate = detect_target_crate_ident(&target_canon);

    let (missing_tokens, missing_icons) = check_deps(&manifest, &target_canon)?;

    // Pre-validate audit configuration and target before touching disk.
    let audit_dlps: Vec<Option<String>> = if manifest.audit.verify_dlps.is_empty() {
        vec![None]
    } else {
        manifest
            .audit
            .verify_dlps
            .iter()
            .map(|id| Some(id.clone()))
            .collect()
    };
    if opts.verify_audit
        && matches!(
            &opts.audit_target,
            Some(AttachTarget::Story { driver: None, .. })
        )
    {
        return Err(CliError::usage(
            "recipe audit requires a live --attach <unix://|tcp://> or --bin <path> target",
        ));
    }
    for dlp in &audit_dlps {
        let probe_cfg = AuditConfig {
            target: opts
                .audit_target
                .clone()
                .unwrap_or_else(|| AttachTarget::Story {
                    id: crate::inspect::DEFAULT_STORY.to_owned(),
                    driver: None,
                }),
            items: 4,
            min_target_px: manifest.audit.min_target_px,
            dlp: dlp.clone(),
            json: false,
        };
        audit::validate(&probe_cfg).map_err(|msg| CliError::new(EXIT_GATE, msg))?;
    }

    let recipe_dir_canon = fs::canonicalize(&recipe_dir).map_err(|err| {
        CliError::new(
            EXIT_IO,
            format!("resolve recipe dir `{}`: {err}", recipe_dir.display()),
        )
    })?;

    // Validate all source/dest paths, reject duplicates, pre-read/transform sources,
    // and check destination collisions/directory clashes before writing any byte.
    let mut seen_dests: BTreeSet<PathBuf> = BTreeSet::new();
    let mut planned: Vec<(PathBuf, String)> = Vec::with_capacity(manifest.files.len());
    let mut written_files = Vec::with_capacity(manifest.files.len());

    for file in &manifest.files {
        let src_rel = validate_rel_path(&file.src, "file.src")?;
        let src_path = ensure_contained(&recipe_dir_canon, &src_rel, "file.src")?;
        let src_canon = fs::canonicalize(&src_path).map_err(|err| {
            CliError::new(
                EXIT_IO,
                format!("resolve source file `{}`: {err}", src_path.display()),
            )
        })?;
        if !src_canon.starts_with(&recipe_dir_canon) {
            return Err(CliError::new(
                EXIT_SECURITY,
                format!("file.src `{}` escapes recipe directory", file.src),
            ));
        }

        let substituted_dest = file.dest.replace("{{SLICE}}", &slice);
        let dest_rel = validate_rel_path(&substituted_dest, "file.dest")?;
        if !seen_dests.insert(dest_rel.clone()) {
            return Err(CliError::new(
                EXIT_GATE,
                format!(
                    "duplicate destination `{}` in recipe `{}`",
                    dest_rel.display(),
                    manifest.recipe.id
                ),
            ));
        }
        let dest_path = ensure_contained(&target_canon, &dest_rel, "file.dest")?;

        if let Ok(meta) = fs::symlink_metadata(&dest_path) {
            if meta.file_type().is_symlink() {
                return Err(CliError::new(
                    EXIT_SECURITY,
                    format!(
                        "refusing to overwrite symlink destination `{}`",
                        dest_rel.display()
                    ),
                ));
            }
            if meta.is_dir() {
                return Err(CliError::new(
                    EXIT_IO,
                    format!(
                        "destination `{}` is a directory and cannot be overwritten",
                        dest_rel.display()
                    ),
                ));
            }
            if !opts.overwrite {
                return Err(CliError::new(
                    EXIT_IO,
                    format!(
                        "destination `{}` already exists (pass --overwrite to replace)",
                        dest_rel.display()
                    ),
                ));
            }
        }

        let content = fs::read_to_string(&src_canon).map_err(|err| {
            CliError::new(
                EXIT_IO,
                format!("read recipe file `{}`: {err}", src_canon.display()),
            )
        })?;
        let transformed =
            substitute_slice_safely(&content, file.kind, &src_canon, &slice, &target_crate);

        written_files.push(dest_rel.display().to_string());
        planned.push((dest_path, transformed));
    }

    let slice_path = format!("src/features/{slice}");
    let mut notes = Vec::new();

    if opts.dry_run {
        notes.push("dry-run: 0 files written; audit skipped".to_owned());
        return Ok(RecipeInstallReport {
            recipe_id: manifest.recipe.id,
            version: manifest.recipe.version,
            slice_path,
            written_files,
            missing_tokens,
            missing_icons,
            audit_ran: false,
            audit_violations: 0,
            notes,
        });
    }

    for (dest_path, transformed) in &planned {
        write_atomic_no_symlink(&target_canon, dest_path, transformed, opts.overwrite)?;
    }

    let mut audit_ran = false;
    let mut audit_violations = 0usize;

    if !opts.verify_audit {
        notes.push("audit skipped (--no-verify)".to_owned());
    } else if let Some(target) = &opts.audit_target {
        let mut details = Vec::new();
        for dlp in audit_dlps {
            let cfg = AuditConfig {
                target: target.clone(),
                items: 4,
                min_target_px: manifest.audit.min_target_px,
                dlp,
                json: false,
            };
            let outcome = audit::run_audit(&cfg)?;
            audit_violations = audit_violations.saturating_add(outcome.violations);
            if outcome.violations > 0 {
                details.push(outcome.text);
            }
        }
        audit_ran = true;
        if audit_violations > 0 {
            return Err(CliError::new(
                EXIT_GATE,
                format!(
                    "recipe `{}` installed but audit failed with {audit_violations} violations:\n{}",
                    manifest.recipe.id,
                    details.join("\n")
                ),
            ));
        }
    } else {
        notes.push(
            "audit not run: pass --attach <unix://|tcp://> or --bin <path> to verify against a live host"
                .to_owned(),
        );
    }

    Ok(RecipeInstallReport {
        recipe_id: manifest.recipe.id,
        version: manifest.recipe.version,
        slice_path,
        written_files,
        missing_tokens,
        missing_icons,
        audit_ran,
        audit_violations,
        notes,
    })
}

/// Convert parsed [`AddArgs`] into [`RecipeInstallOptions`].
pub fn options_from_args(parsed: AddArgs) -> Result<RecipeInstallOptions, CliError> {
    let target_args = attach::TargetArgs {
        attach: parsed.attach,
        bin: parsed.bin,
        story: None,
        token_env: parsed.token_env,
        arg: parsed.arg,
    };
    let audit_target = attach::resolve_optional_target(&target_args)?;
    Ok(RecipeInstallOptions {
        recipe_id: parsed.recipe_id,
        target_root: parsed.target,
        slice_override: parsed.slice,
        catalog_dir: parsed.registry,
        dry_run: parsed.dry_run,
        overwrite: parsed.overwrite,
        verify_audit: !parsed.no_verify,
        audit_target,
        json: parsed.json,
    })
}

/// Parse CLI arguments for `forma add <recipe> [options]` via `clap`.
pub fn parse_args(args: &[String]) -> Result<RecipeInstallOptions, CliError> {
    #[derive(Parser)]
    #[command(no_binary_name = true)]
    struct Wrapper {
        #[command(flatten)]
        args: AddArgs,
    }

    if args.is_empty() {
        return Err(CliError::usage(
            "usage: forma add <recipe> [--slice <name>] [--registry <dir>] [--target <dir>] [--dry-run] [--overwrite] [--no-verify] [--attach <uri> | --bin <path>] [--token-env <VAR>] [--json]",
        ));
    }
    let parsed = Wrapper::try_parse_from(args)
        .map_err(|err| CliError::usage(err.to_string().trim_end().to_owned()))?;
    options_from_args(parsed.args)
}

/// Execute `forma add` and format stdout output.
pub fn run_add(opts: &RecipeInstallOptions) -> Result<(String, i32), CliError> {
    let report = install_recipe(opts)?;
    let text = if opts.json {
        let encoded = serde_json::to_string_pretty(&report)
            .map_err(|err| CliError::new(EXIT_IO, format!("serialize recipe report: {err}")))?;
        format!("{encoded}\n")
    } else {
        let mut out = format!(
            "added {} v{} -> {} ({} files)\n",
            report.recipe_id,
            report.version,
            report.slice_path,
            report.written_files.len()
        );
        for file in &report.written_files {
            out.push_str(&format!("  + {file}\n"));
        }
        if report.audit_ran {
            out.push_str(&format!(
                "audit: clean ({} violations)\n",
                report.audit_violations
            ));
        } else {
            out.push_str("audit: not run\n");
        }
        for note in &report.notes {
            out.push_str(&format!("note: {note}\n"));
        }
        out
    };
    Ok((text, EXIT_OK))
}

#[cfg(test)]
#[allow(clippy::unwrap_used, clippy::expect_used)]
mod tests {
    use super::*;
    #[cfg(unix)]
    use std::io::Write;
    use std::sync::atomic::{AtomicUsize, Ordering};
    use std::time::{SystemTime, UNIX_EPOCH};

    #[cfg(unix)]
    use forma_ax::audit::audit_with;

    static NEXT_TEMP_ID: AtomicUsize = AtomicUsize::new(1);

    fn temp_dir(prefix: &str) -> PathBuf {
        let id = NEXT_TEMP_ID.fetch_add(1, Ordering::Relaxed);
        let nanos = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap()
            .as_nanos();
        let dir = std::env::temp_dir().join(format!("forma-recipe-{prefix}-{id}-{nanos}"));
        fs::create_dir_all(&dir).unwrap();
        dir
    }

    fn write_file(path: &Path, content: &str) {
        if let Some(parent) = path.parent() {
            fs::create_dir_all(parent).unwrap();
        }
        fs::write(path, content).unwrap();
    }

    fn write_basic_recipe(catalog: &Path, id: &str, manifest: &RecipeManifest) {
        let dir = catalog.join(id);
        fs::create_dir_all(&dir).unwrap();
        write_file(
            &dir.join("recipe.json"),
            &serde_json::to_string_pretty(manifest).unwrap(),
        );
        write_file(
            &dir.join("mod.rs"),
            "// Feature module {{SLICE}}\npub mod view;\npub mod state;\n",
        );
        write_file(
            &dir.join("view.rs"),
            "//! View for {{SLICE}}\npub fn label() -> &'static str { \"ok\" }\n",
        );
        write_file(
            &dir.join("state.rs"),
            "// State for {{SLICE}}\n#[derive(Default)]\npub struct SliceState;\n",
        );
        write_file(
            &dir.join("behavior_test.rs"),
            "// Behavior test for {{SLICE}}\n#[test]\nfn smoke() { assert!(true); }\n",
        );
        write_file(
            &dir.join("SKILL.md"),
            "# {{SLICE}} Recipe\n\nInstalled from recipe catalog.\n",
        );
    }

    fn valid_manifest(id: &str) -> RecipeManifest {
        RecipeManifest {
            schema_version: RECIPE_SCHEMA_VERSION,
            recipe: RecipeHeader {
                id: id.into(),
                version: "1.0.0".into(),
                category: "data".into(),
                summary: "Sample table slice".into(),
                default_slice: "items".into(),
                frontends: vec!["rust".into()],
            },
            deps: RecipeDeps {
                tier1_primitives: vec!["CollectionView".into(), "ActionBar".into()],
                tier2_widgets: vec!["DataTable".into(), "FilterBar".into()],
                icons: vec!["copy".into(), "search".into()],
                tokens: vec![
                    "color.surface".into(),
                    "color.text".into(),
                    "spacing.md".into(),
                ],
                commands: vec![],
                requires_hitl: vec![],
            },
            files: vec![
                RecipeFile {
                    src: "mod.rs".into(),
                    dest: "src/features/{{SLICE}}/mod.rs".into(),
                    kind: RecipeFileKind::Source,
                },
                RecipeFile {
                    src: "view.rs".into(),
                    dest: "src/features/{{SLICE}}/view.rs".into(),
                    kind: RecipeFileKind::Source,
                },
                RecipeFile {
                    src: "state.rs".into(),
                    dest: "src/features/{{SLICE}}/state.rs".into(),
                    kind: RecipeFileKind::Source,
                },
                RecipeFile {
                    src: "behavior_test.rs".into(),
                    dest: "tests/{{SLICE}}_behavior.rs".into(),
                    kind: RecipeFileKind::Test,
                },
                RecipeFile {
                    src: "SKILL.md".into(),
                    dest: ".forma/llms-cache/recipes/crud-sample/SKILL.md".into(),
                    kind: RecipeFileKind::Skill,
                },
            ],
            audit: RecipeAuditConfig {
                min_target_px: 24.0,
                verify_dlps: vec!["default".into()],
            },
        }
    }

    #[test]
    fn parse_icon_id_covers_all_25_builtins() {
        let slugs = [
            "check",
            "minus",
            "plus",
            "close",
            "chevron-up",
            "chevron-down",
            "chevron-left",
            "chevron-right",
            "arrow-up",
            "arrow-down",
            "search",
            "more-horizontal",
            "more-vertical",
            "info",
            "warning",
            "error",
            "success",
            "calendar",
            "folder",
            "folder-open",
            "file",
            "copy",
            "trash",
            "settings",
            "globe",
        ];
        assert_eq!(slugs.len(), IconId::BUILTINS.len());
        let mut seen = BTreeSet::new();
        for slug in slugs {
            let id = parse_icon_id(slug).unwrap_or_else(|| panic!("missing icon `{slug}`"));
            assert!(IconId::BUILTINS.contains(&id));
            assert!(seen.insert(id));
        }
        assert_eq!(seen.len(), 25);
        assert!(parse_icon_id("nonexistent-icon").is_none());
    }

    #[test]
    fn recipe_rejects_path_traversal_absolute_and_symlink_escape() {
        let catalog = temp_dir("sec-cat");
        let target = temp_dir("sec-tgt");
        let outside = temp_dir("sec-out");

        // 1. recipe_id = "../escape"
        let err = install_recipe(&RecipeInstallOptions {
            recipe_id: "../escape".into(),
            target_root: target.clone(),
            slice_override: None,
            catalog_dir: Some(catalog.clone()),
            dry_run: false,
            overwrite: false,
            verify_audit: false,
            audit_target: None,
            json: false,
        })
        .unwrap_err();
        assert_eq!(err.code, EXIT_SECURITY, "{}", err.message);

        // 2. file.dest = "../outside.rs"
        let mut bad_dest = valid_manifest("bad-dest");
        bad_dest.files[0].dest = "../outside.rs".into();
        write_basic_recipe(&catalog, "bad-dest", &bad_dest);
        let err = install_recipe(&RecipeInstallOptions {
            recipe_id: "bad-dest".into(),
            target_root: target.clone(),
            slice_override: None,
            catalog_dir: Some(catalog.clone()),
            dry_run: false,
            overwrite: false,
            verify_audit: false,
            audit_target: None,
            json: false,
        })
        .unwrap_err();
        assert_eq!(err.code, EXIT_SECURITY, "{}", err.message);

        // 3. file.src = "/etc/passwd"
        let mut bad_src = valid_manifest("bad-src");
        bad_src.files[0].src = "/etc/passwd".into();
        write_basic_recipe(&catalog, "bad-src", &bad_src);
        let err = install_recipe(&RecipeInstallOptions {
            recipe_id: "bad-src".into(),
            target_root: target.clone(),
            slice_override: None,
            catalog_dir: Some(catalog.clone()),
            dry_run: false,
            overwrite: false,
            verify_audit: false,
            audit_target: None,
            json: false,
        })
        .unwrap_err();
        assert_eq!(err.code, EXIT_SECURITY, "{}", err.message);

        // 4. Symlink inside target_root/src/features pointing outside target_root.
        #[cfg(unix)]
        {
            let good = valid_manifest("sym-check");
            write_basic_recipe(&catalog, "sym-check", &good);
            let features_dir = target.join("src").join("features");
            fs::create_dir_all(&features_dir).unwrap();
            let link_path = features_dir.join("items");
            std::os::unix::fs::symlink(&outside, &link_path).unwrap();

            let err = install_recipe(&RecipeInstallOptions {
                recipe_id: "sym-check".into(),
                target_root: target.clone(),
                slice_override: None,
                catalog_dir: Some(catalog.clone()),
                dry_run: false,
                overwrite: false,
                verify_audit: false,
                audit_target: None,
                json: false,
            })
            .unwrap_err();
            assert_eq!(err.code, EXIT_SECURITY, "{}", err.message);
            assert_eq!(fs::read_dir(&outside).unwrap().count(), 0);
        }

        // Assert zero files were created in outside or target/tests.
        assert!(!target.join("tests").exists());

        let _ = fs::remove_dir_all(catalog);
        let _ = fs::remove_dir_all(target);
        let _ = fs::remove_dir_all(outside);
    }

    #[test]
    fn recipe_missing_token_or_icon_exits_gate_without_writing() {
        let catalog = temp_dir("gate-cat");
        let target = temp_dir("gate-tgt");

        let mut missing_tok = valid_manifest("missing-tok");
        missing_tok.deps.tokens.push("color.nonexistent".into());
        write_basic_recipe(&catalog, "missing-tok", &missing_tok);

        let err = install_recipe(&RecipeInstallOptions {
            recipe_id: "missing-tok".into(),
            target_root: target.clone(),
            slice_override: None,
            catalog_dir: Some(catalog.clone()),
            dry_run: false,
            overwrite: false,
            verify_audit: false,
            audit_target: None,
            json: false,
        })
        .unwrap_err();
        assert_eq!(err.code, EXIT_GATE, "{}", err.message);
        assert!(err.message.contains("color.nonexistent"), "{}", err.message);
        assert_eq!(fs::read_dir(&target).unwrap().count(), 0);

        let mut missing_icon = valid_manifest("missing-icon");
        missing_icon.deps.icons.push("nonexistent-icon".into());
        write_basic_recipe(&catalog, "missing-icon", &missing_icon);

        let err = install_recipe(&RecipeInstallOptions {
            recipe_id: "missing-icon".into(),
            target_root: target.clone(),
            slice_override: None,
            catalog_dir: Some(catalog.clone()),
            dry_run: false,
            overwrite: false,
            verify_audit: false,
            audit_target: None,
            json: false,
        })
        .unwrap_err();
        assert_eq!(err.code, EXIT_GATE, "{}", err.message);
        assert!(err.message.contains("nonexistent-icon"), "{}", err.message);
        assert_eq!(fs::read_dir(&target).unwrap().count(), 0);

        let _ = fs::remove_dir_all(catalog);
        let _ = fs::remove_dir_all(target);
    }

    #[test]
    fn recipe_install_copies_files_substitutes_slice_and_runs_audit() {
        let catalog = temp_dir("ok-cat");
        let target = temp_dir("ok-tgt");
        let manifest = valid_manifest("crud-sample");
        write_basic_recipe(&catalog, "crud-sample", &manifest);

        let cargo_original = "[package]\nname = \"demo\"\nversion = \"0.1.0\"\n";
        write_file(&target.join("Cargo.toml"), cargo_original);

        // 1. Dry run writes zero files.
        let dry_report = install_recipe(&RecipeInstallOptions {
            recipe_id: "crud-sample".into(),
            target_root: target.clone(),
            slice_override: Some("orders".into()),
            catalog_dir: Some(catalog.clone()),
            dry_run: true,
            overwrite: false,
            verify_audit: true,
            audit_target: None,
            json: false,
        })
        .unwrap();
        assert!(!dry_report.audit_ran);
        assert!(!target.join("src").exists());

        // 2. Install without audit_target reports audit_ran: false explicitly.
        let no_audit_report = install_recipe(&RecipeInstallOptions {
            recipe_id: "crud-sample".into(),
            target_root: target.clone(),
            slice_override: Some("orders".into()),
            catalog_dir: Some(catalog.clone()),
            dry_run: false,
            overwrite: false,
            verify_audit: true,
            audit_target: None,
            json: false,
        })
        .unwrap();
        assert!(!no_audit_report.audit_ran);
        assert!(
            no_audit_report.notes.iter().any(|n| n.contains("--attach")),
            "{:?}",
            no_audit_report.notes
        );
        assert_eq!(no_audit_report.slice_path, "src/features/orders");
        assert!(target.join("src/features/orders/mod.rs").exists());
        assert!(target.join("tests/orders_behavior.rs").exists());
        assert!(
            target
                .join(".forma/llms-cache/recipes/crud-sample/SKILL.md")
                .exists()
        );
        assert_eq!(
            fs::read_to_string(target.join("Cargo.toml")).unwrap(),
            cargo_original
        );
        let mod_rs = fs::read_to_string(target.join("src/features/orders/mod.rs")).unwrap();
        assert!(mod_rs.contains("Feature module orders"), "{mod_rs}");
        let skill_md =
            fs::read_to_string(target.join(".forma/llms-cache/recipes/crud-sample/SKILL.md"))
                .unwrap();
        assert!(skill_md.contains("# orders Recipe"), "{skill_md}");

        // 3. Collision without --overwrite exits EXIT_IO (3).
        let collision_err = install_recipe(&RecipeInstallOptions {
            recipe_id: "crud-sample".into(),
            target_root: target.clone(),
            slice_override: Some("orders".into()),
            catalog_dir: Some(catalog.clone()),
            dry_run: false,
            overwrite: false,
            verify_audit: false,
            audit_target: None,
            json: false,
        })
        .unwrap_err();
        assert_eq!(collision_err.code, EXIT_IO, "{}", collision_err.message);

        // 4. With --overwrite and an explicit 0600 Unix HTTP/1.1 MCP host running real audit_with.
        #[cfg(unix)]
        {
            use std::io::Read;
            use std::os::unix::fs::PermissionsExt;
            use std::os::unix::net::UnixListener;

            let sock_path = PathBuf::from(format!("/tmp/fc-recipe-{}.sock", std::process::id()));
            let _ = fs::remove_file(&sock_path);
            let listener = UnixListener::bind(&sock_path).unwrap();
            fs::set_permissions(&sock_path, fs::Permissions::from_mode(0o600)).unwrap();
            let server = std::thread::spawn(move || {
                for idx in 0..2 {
                    let (mut stream, _) = listener.accept().unwrap();
                    let mut buf = Vec::new();
                    let mut chunk = [0u8; 1024];
                    let req = loop {
                        let n = stream.read(&mut chunk).unwrap();
                        assert!(n > 0, "unexpected EOF on HTTP request {idx}");
                        buf.extend_from_slice(&chunk[..n]);
                        if let Some((parsed, _)) = forma_ax::http::parse_request(&buf).unwrap() {
                            break parsed;
                        }
                    };
                    assert_eq!(req.method, "POST");
                    assert_eq!(req.path, "/mcp");
                    let rpc: Value = serde_json::from_slice(&req.body).unwrap();
                    assert_eq!(rpc["jsonrpc"], "2.0");
                    let result = if idx == 0 {
                        assert_eq!(rpc["method"], "initialize");
                        serde_json::json!({ "protocolVersion": "2025-03-26" })
                    } else {
                        assert_eq!(rpc["method"], "tools/call");
                        assert_eq!(rpc["params"]["name"], forma_ax::TOOL_AUDIT_ERGONOMICS);
                        let min_px = rpc["params"]["arguments"]["min_target_px"]
                            .as_f64()
                            .unwrap_or(24.0) as f32;
                        let (engine, _root) =
                            crate::inspect::build_story(crate::inspect::DEFAULT_STORY, 4).unwrap();
                        let report = audit_with(&engine, min_px);
                        let envelope = serde_json::json!({
                            "checked": report.checked,
                            "violations": report.violations_json(),
                            "boundary": crate::attach::UI_STATE_BOUNDARY,
                        })
                        .to_string();
                        serde_json::json!({
                            "content": [{ "type": "text", "text": envelope }],
                            "isError": false,
                        })
                    };
                    let reply = serde_json::json!({
                        "jsonrpc": "2.0",
                        "id": rpc["id"],
                        "result": result,
                    });
                    let resp = forma_ax::http::response("200 OK", reply.to_string().as_bytes());
                    stream.write_all(&resp).unwrap();
                    stream.flush().unwrap();
                }
            });

            let audited_report = install_recipe(&RecipeInstallOptions {
                recipe_id: "crud-sample".into(),
                target_root: target.clone(),
                slice_override: Some("orders".into()),
                catalog_dir: Some(catalog.clone()),
                dry_run: false,
                overwrite: true,
                verify_audit: true,
                audit_target: Some(AttachTarget::UnixSocket {
                    path: sock_path.clone(),
                    token: None,
                }),
                json: false,
            })
            .unwrap();
            server.join().unwrap();
            let _ = fs::remove_file(&sock_path);
            assert!(audited_report.audit_ran);
            assert_eq!(audited_report.audit_violations, 0);
        }

        let _ = fs::remove_dir_all(catalog);
        let _ = fs::remove_dir_all(target);
    }

    #[test]
    fn substitute_slice_never_rewrites_bare_rust_tokens() {
        let src = [
            "pub mod {{SLICE}};",
            "// comment {{SLICE}}",
            "/* block {{SLICE}} */",
            "let x = \"{{SLICE}}\"; // trail {{SLICE}}",
            "let url = \"https://example.com/{{SLICE}}\";",
            "let esc = \"a\\\"//{{SLICE}}\";",
            "let raw = r#\"/* {{SLICE}} */ // {{SLICE}}\"#;",
            "let braw = br##\"x \"# {{SLICE}} // no\"##;",
            "let ch = '\"'; // after char {{SLICE}}",
            "let tricky = 1; // note /* {{SLICE}}",
            "let next_line = \"{{SLICE}}\";",
            "/* outer /* inner {{SLICE}} */ still {{SLICE}} */ let after = \"{{SLICE}}\"; /* tail {{SLICE}} */",
        ]
        .join("\n");
        let out = substitute_slice_safely(
            &src,
            RecipeFileKind::Source,
            Path::new("mod.rs"),
            "orders",
            "demo_app",
        );
        assert!(out.contains("pub mod {{SLICE}};"), "{out}");
        assert!(out.contains("// comment orders"), "{out}");
        assert!(out.contains("/* block orders */"), "{out}");
        assert!(
            out.contains("let x = \"{{SLICE}}\"; // trail orders"),
            "{out}"
        );
        assert!(
            out.contains("let url = \"https://example.com/{{SLICE}}\";"),
            "{out}"
        );
        assert!(out.contains("let esc = \"a\\\"//{{SLICE}}\";"), "{out}");
        assert!(
            out.contains("let raw = r#\"/* {{SLICE}} */ // {{SLICE}}\"#;"),
            "{out}"
        );
        assert!(
            out.contains("let braw = br##\"x \"# {{SLICE}} // no\"##;"),
            "{out}"
        );
        assert!(out.contains("let ch = '\"'; // after char orders"), "{out}");
        assert!(out.contains("// note /* orders"), "{out}");
        assert!(out.contains("let next_line = \"{{SLICE}}\";"), "{out}");
        assert!(
            out.contains(
                "/* outer /* inner orders */ still orders */ let after = \"{{SLICE}}\"; /* tail orders */"
            ),
            "{out}"
        );
    }

    #[cfg(unix)]
    #[test]
    fn recipe_rejects_symlinked_dtcg_and_local_recipes_escape() {
        let catalog = temp_dir("dtcg-cat");
        let target = temp_dir("dtcg-tgt");
        let outside = temp_dir("dtcg-out");

        let manifest = valid_manifest("dtcg-safe");
        write_basic_recipe(&catalog, "dtcg-safe", &manifest);
        write_file(
            &outside.join("tokens.dtcg.json"),
            "{\"$id\":\"evil\",\"color\":{\"surface\":{\"$value\":\"#ffffff\"}}}",
        );
        std::os::unix::fs::symlink(
            outside.join("tokens.dtcg.json"),
            target.join("tokens.dtcg.json"),
        )
        .unwrap();

        let err = install_recipe(&RecipeInstallOptions {
            recipe_id: "dtcg-safe".into(),
            target_root: target.clone(),
            slice_override: None,
            catalog_dir: Some(catalog.clone()),
            dry_run: false,
            overwrite: false,
            verify_audit: false,
            audit_target: None,
            json: false,
        })
        .unwrap_err();
        assert_eq!(err.code, EXIT_SECURITY, "{}", err.message);
        assert!(!target.join("src").exists());

        // Implicit local `target_root/recipes` symlink escaping `target_root`.
        let target2 = temp_dir("local-cat-tgt");
        std::os::unix::fs::symlink(&catalog, target2.join("recipes")).unwrap();
        let err = install_recipe(&RecipeInstallOptions {
            recipe_id: "dtcg-safe".into(),
            target_root: target2.clone(),
            slice_override: None,
            catalog_dir: None,
            dry_run: false,
            overwrite: false,
            verify_audit: false,
            audit_target: None,
            json: false,
        })
        .unwrap_err();
        assert_eq!(err.code, EXIT_SECURITY, "{}", err.message);
        assert!(!target2.join("src").exists());

        let _ = fs::remove_dir_all(catalog);
        let _ = fs::remove_dir_all(target);
        let _ = fs::remove_dir_all(target2);
        let _ = fs::remove_dir_all(outside);
    }

    #[test]
    fn recipe_preflight_writes_zero_files_on_bad_audit_dup_dest_missing_src_or_story() {
        let catalog = temp_dir("atomic-cat");
        let target = temp_dir("atomic-tgt");

        // 1. Invalid `manifest.audit` (negative min_target_px).
        let mut bad_audit = valid_manifest("bad-audit");
        bad_audit.audit.min_target_px = -1.0;
        write_basic_recipe(&catalog, "bad-audit", &bad_audit);
        let err = install_recipe(&RecipeInstallOptions {
            recipe_id: "bad-audit".into(),
            target_root: target.clone(),
            slice_override: None,
            catalog_dir: Some(catalog.clone()),
            dry_run: false,
            overwrite: false,
            verify_audit: true,
            audit_target: None,
            json: false,
        })
        .unwrap_err();
        assert_eq!(err.code, EXIT_GATE, "{}", err.message);
        assert_eq!(fs::read_dir(&target).unwrap().count(), 0);

        // 2. Duplicate `file.dest`.
        let mut dup_dest = valid_manifest("dup-dest");
        dup_dest.files[1].dest = dup_dest.files[0].dest.clone();
        write_basic_recipe(&catalog, "dup-dest", &dup_dest);
        let err = install_recipe(&RecipeInstallOptions {
            recipe_id: "dup-dest".into(),
            target_root: target.clone(),
            slice_override: None,
            catalog_dir: Some(catalog.clone()),
            dry_run: false,
            overwrite: true,
            verify_audit: false,
            audit_target: None,
            json: false,
        })
        .unwrap_err();
        assert_eq!(err.code, EXIT_GATE, "{}", err.message);
        assert_eq!(fs::read_dir(&target).unwrap().count(), 0);

        // 3. Missing second `file.src` (first file must NOT be written).
        let mut missing_src = valid_manifest("missing-src");
        missing_src.files[1].src = "does_not_exist.rs".into();
        write_basic_recipe(&catalog, "missing-src", &missing_src);
        let err = install_recipe(&RecipeInstallOptions {
            recipe_id: "missing-src".into(),
            target_root: target.clone(),
            slice_override: None,
            catalog_dir: Some(catalog.clone()),
            dry_run: false,
            overwrite: false,
            verify_audit: false,
            audit_target: None,
            json: false,
        })
        .unwrap_err();
        assert_eq!(err.code, EXIT_IO, "{}", err.message);
        assert_eq!(fs::read_dir(&target).unwrap().count(), 0);

        // 4. `AttachTarget::Story { driver: None }` rejected before writing.
        let good = valid_manifest("story-reject");
        write_basic_recipe(&catalog, "story-reject", &good);
        let err = install_recipe(&RecipeInstallOptions {
            recipe_id: "story-reject".into(),
            target_root: target.clone(),
            slice_override: None,
            catalog_dir: Some(catalog.clone()),
            dry_run: false,
            overwrite: false,
            verify_audit: true,
            audit_target: Some(AttachTarget::Story {
                id: "default".into(),
                driver: None,
            }),
            json: false,
        })
        .unwrap_err();
        assert_eq!(err.code, crate::EXIT_USAGE, "{}", err.message);
        assert_eq!(fs::read_dir(&target).unwrap().count(), 0);

        let _ = fs::remove_dir_all(catalog);
        let _ = fs::remove_dir_all(target);
    }

    #[test]
    fn starter_recipes_catalog_validates_and_installs_cleanly() {
        let manifest_dir = PathBuf::from(env!("CARGO_MANIFEST_DIR"));
        let repo_root = manifest_dir.join("../..");
        let recipes_dir = repo_root.join("recipes");
        let index_path = recipes_dir.join("index.json");

        let raw_index = fs::read_to_string(&index_path).unwrap_or_else(|err| {
            panic!("failed to read `{}`: {err}", index_path.display());
        });
        let index: Value = serde_json::from_str(&raw_index).expect("valid recipes/index.json");
        let entries = index
            .as_array()
            .expect("recipes/index.json must be a JSON array");
        let expected_ids: BTreeSet<&str> = [
            "settings-shell",
            "crud-table",
            "ai-chat-stream",
            "auth-form",
            "master-detail",
            "dashboard-kpi",
            "charts",
            "markdown",
        ]
        .into_iter()
        .collect();
        let actual_ids: BTreeSet<&str> = entries
            .iter()
            .map(|entry| {
                entry["id"]
                    .as_str()
                    .expect("each index entry must have string id")
            })
            .collect();
        assert_eq!(entries.len(), 8, "expected exactly 8 starter recipes");
        assert_eq!(actual_ids, expected_ids);

        let cargo_original = "[package]\nname = \"sample-app\"\nversion = \"0.1.0\"\n";

        for id in &expected_ids {
            let target = temp_dir(&format!("starter-{id}"));
            write_file(&target.join("Cargo.toml"), cargo_original);

            let report = install_recipe(&RecipeInstallOptions {
                recipe_id: (*id).to_owned(),
                target_root: target.clone(),
                slice_override: None,
                catalog_dir: Some(recipes_dir.clone()),
                dry_run: false,
                overwrite: false,
                verify_audit: false,
                audit_target: None,
                json: false,
            })
            .unwrap_or_else(|err| panic!("recipe `{id}` failed to install: {}", err.message));

            assert!(
                report.missing_tokens.is_empty(),
                "recipe `{id}` missing tokens"
            );
            assert!(
                report.missing_icons.is_empty(),
                "recipe `{id}` missing icons"
            );
            assert!(
                !report.audit_ran,
                "recipe `{id}` should not run audit when disabled"
            );
            assert_eq!(
                fs::read_to_string(target.join("Cargo.toml")).unwrap(),
                cargo_original,
                "recipe `{id}` must leave Cargo.toml untouched"
            );

            // Verify dry-run succeeds too and zero `crate::` references exist in recipe Rust files.
            let dry_target = temp_dir(&format!("starter-dry-{id}"));
            let dry_report = install_recipe(&RecipeInstallOptions {
                recipe_id: (*id).to_owned(),
                target_root: dry_target.clone(),
                slice_override: None,
                catalog_dir: Some(recipes_dir.clone()),
                dry_run: true,
                overwrite: false,
                verify_audit: false,
                audit_target: None,
                json: true,
            })
            .unwrap_or_else(|err| panic!("recipe `{id}` dry-run failed: {}", err.message));
            assert!(!dry_report.audit_ran);
            let _ = fs::remove_dir_all(dry_target);

            let recipe_folder = recipes_dir.join(id);
            for rs in ["mod.rs", "view.rs", "state.rs", "behavior_test.rs"] {
                let path = recipe_folder.join(rs);
                let src = fs::read_to_string(&path)
                    .unwrap_or_else(|err| panic!("missing `{}`: {err}", path.display()));
                assert!(
                    !src.contains("crate::"),
                    "`{}` must not contain `crate::` references",
                    path.display()
                );
            }

            let _ = fs::remove_dir_all(target);
        }

        // Verify the migrated HITL test lives in `recipes/ai-chat-stream/behavior_test.rs`
        // and is wired into `forma-workbench`'s `kits/mod.rs` under `#[cfg(test)]`.
        let behavior_src = fs::read_to_string(recipes_dir.join("ai-chat-stream/behavior_test.rs"))
            .expect("recipes/ai-chat-stream/behavior_test.rs");
        assert!(
            behavior_src.contains("fn hitl_approval_card_blocks_agent_allows_human()"),
            "hitl_approval_card_blocks_agent_allows_human must live in recipes/ai-chat-stream/behavior_test.rs"
        );
        let kits_mod =
            fs::read_to_string(repo_root.join("examples/forma-workbench/src/kits/mod.rs"))
                .expect("examples/forma-workbench/src/kits/mod.rs");
        assert!(
            kits_mod.contains("recipes/ai-chat-stream/behavior_test.rs"),
            "kits/mod.rs must wire recipes/ai-chat-stream/behavior_test.rs under #[cfg(test)]"
        );
    }

    #[test]
    fn substitute_test_rewrites_super_and_slice_for_standalone_ejection() {
        let src = concat!(
            "//! Test for {{SLICE}}\n",
            "#[path = \"../src/features/{{SLICE}}/mod.rs\"]\n",
            "use super::state::ItemState;\n",
            "use {{CRATE}}::features::{{SLICE}}::View;\n",
            "let msg = \"use super::literal {{SLICE}}\";\n",
        );
        let out = substitute_slice_safely(
            src,
            RecipeFileKind::Test,
            Path::new("behavior_test.rs"),
            "billing",
            "my_app",
        );
        assert!(out.contains("//! Test for billing"), "{out}");
        assert!(
            out.contains("#[path = \"../src/features/billing/mod.rs\"]"),
            "{out}"
        );
        assert!(
            out.contains("use my_app::features::billing::state::ItemState;"),
            "{out}"
        );
        assert!(
            out.contains("use my_app::features::billing::View;"),
            "{out}"
        );
        assert!(
            out.contains("let msg = \"use super::literal {{SLICE}}\";"),
            "{out}"
        );

        let target = temp_dir("crate-name");
        write_file(
            &target.join("Cargo.toml"),
            "[package]\nname = \"my-demo-app\"\nversion = \"0.1.0\"\n",
        );
        let target_canon = fs::canonicalize(&target).unwrap();
        assert_eq!(detect_target_crate_ident(&target_canon), "my_demo_app");
        let _ = fs::remove_dir_all(target);
    }

    #[test]
    fn substitute_test_rewrites_local_mod_rs_path_for_ejection() {
        let src = concat!(
            "#[path = \"mod.rs\"]\n",
            "mod recipe;\n",
            "let literal = \"mod.rs\";\n",
        );
        let test_out = substitute_slice_safely(
            src,
            RecipeFileKind::Test,
            Path::new("behavior_test.rs"),
            "auth_form",
            "my_app",
        );
        assert!(
            test_out.contains("#[path = \"../src/features/auth_form/mod.rs\"]"),
            "{test_out}"
        );
        assert!(test_out.contains("let literal = \"mod.rs\";"), "{test_out}");

        let src_out = substitute_slice_safely(
            src,
            RecipeFileKind::Source,
            Path::new("mod.rs"),
            "auth_form",
            "my_app",
        );
        assert!(src_out.contains("#[path = \"mod.rs\"]"), "{src_out}");

        // End-to-end ejection of real `recipes/auth-form` with `--slice auth-form`.
        let repo_root = PathBuf::from(env!("CARGO_MANIFEST_DIR"))
            .join("../..")
            .canonicalize()
            .expect("repo root");
        let target = temp_dir("eject-auth-form");
        let report = install_recipe(&RecipeInstallOptions {
            recipe_id: "auth-form".into(),
            target_root: target.clone(),
            slice_override: Some("auth-form".into()),
            catalog_dir: Some(repo_root.join("recipes")),
            dry_run: false,
            overwrite: false,
            verify_audit: false,
            audit_target: None,
            json: false,
        })
        .expect("eject auth-form");
        assert!(
            report
                .written_files
                .iter()
                .any(|p| p == "src/features/auth_form/mod.rs")
        );
        assert!(target.join("src/features/auth_form/mod.rs").exists());
        let ejected_test = fs::read_to_string(target.join("tests/auth_form_behavior.rs"))
            .expect("ejected tests/auth_form_behavior.rs");
        assert!(
            ejected_test.contains("#[path = \"../src/features/auth_form/mod.rs\"]"),
            "{ejected_test}"
        );
        assert!(
            !ejected_test.contains("\n#[path = \"mod.rs\"]"),
            "{ejected_test}"
        );
        let _ = fs::remove_dir_all(target);
    }

    #[cfg(unix)]
    #[test]
    fn overwrite_rejects_symlink_destination_without_modifying_target() {
        let catalog = temp_dir("sym-ow-cat");
        let target = temp_dir("sym-ow-tgt");
        let manifest = valid_manifest("sym-ow");
        write_basic_recipe(&catalog, "sym-ow", &manifest);

        let secret = target.join("secret.rs");
        write_file(&secret, "ORIGINAL_SECRET");
        let dest_dir = target.join("src/features/items");
        fs::create_dir_all(&dest_dir).unwrap();
        std::os::unix::fs::symlink(&secret, dest_dir.join("mod.rs")).unwrap();

        let err = install_recipe(&RecipeInstallOptions {
            recipe_id: "sym-ow".into(),
            target_root: target.clone(),
            slice_override: None,
            catalog_dir: Some(catalog.clone()),
            dry_run: false,
            overwrite: true,
            verify_audit: false,
            audit_target: None,
            json: false,
        })
        .unwrap_err();
        assert_eq!(err.code, EXIT_SECURITY, "{}", err.message);
        assert_eq!(fs::read_to_string(&secret).unwrap(), "ORIGINAL_SECRET");

        let _ = fs::remove_dir_all(catalog);
        let _ = fs::remove_dir_all(target);
    }
}
