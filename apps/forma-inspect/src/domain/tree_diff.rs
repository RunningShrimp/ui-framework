//! Compact `@eN` tree snapshot parsing, diff tagging, overlays, and EI issues (`FI-FD2`).

use serde_json::json;

use crate::domain::session::UI_STATE_BOUNDARY;

/// Maximum nodes retained in a compact snapshot (matches `forma_ax::MAX_COMPACT_NODES`).
pub const MAX_COMPACT_NODES: usize = 150;
/// Maximum estimated tokens in a compact snapshot (matches `forma_ax::MAX_COMPACT_TOKENS`).
pub const MAX_COMPACT_TOKENS: usize = 2_500;
/// Deterministic token estimate ratio (4 chars per token, matching `forma_ax::compact`).
pub const CHARS_PER_TOKEN: usize = 4;

/// Relative diff status between consecutive semantic snapshots.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum DiffKind {
    /// Node unchanged since previous snapshot.
    #[default]
    Unchanged,
    /// Newly added node.
    Added,
    /// Existing node whose role, name, or bounds changed.
    Changed,
    /// Node removed since previous snapshot.
    Removed,
}

impl DiffKind {
    /// Short marker prefix rendered inside tree labels.
    #[must_use]
    pub const fn badge(self) -> &'static str {
        match self {
            Self::Unchanged => "",
            Self::Added => "+ ",
            Self::Changed => "~ ",
            Self::Removed => "- ",
        }
    }
}

/// Inspected semantic tree node record (`FI-FD2`).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct TreeNodeRecord {
    /// Compact short reference (e.g. `"@e1"`).
    pub eid: String,
    /// Kernel node index.
    pub node_index: u32,
    /// Kernel node generation.
    pub generation: u32,
    /// Semantic role label.
    pub role: String,
    /// Accessible name.
    pub name: String,
    /// Human-readable `DirtyFlags` summary.
    pub dirty_flags: String,
    /// Optional layout hit rect `[x, y, w, h]`.
    pub bounds: Option<[i32; 4]>,
    /// Semantic style role name.
    pub style_role: String,
    /// Relative diff classification.
    pub diff: DiffKind,
    /// Nested child records.
    pub children: Vec<TreeNodeRecord>,
}

/// Toggle state for the 5 diagnostic visual overlays (`FI-FD2`).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct OverlayToggleState {
    /// Interactive target bounding boxes.
    pub hit_rects: bool,
    /// Voronoi spacing partitions.
    pub voronoi: bool,
    /// APCA Lc contrast heat tags.
    pub apca: bool,
    /// Keyboard focus traversal order.
    pub focus_order: bool,
    /// `@eN` accessibility tags.
    pub ax_tags: bool,
}

impl OverlayToggleState {
    /// Count how many overlay layers are currently enabled.
    #[must_use]
    pub const fn enabled_count(&self) -> usize {
        self.hit_rects as usize
            + self.voronoi as usize
            + self.apca as usize
            + self.focus_order as usize
            + self.ax_tags as usize
    }

    /// Toggle an overlay layer by canonical key name.
    pub fn toggle(&mut self, key: &str) -> bool {
        match key {
            "hit_rects" => {
                self.hit_rects = !self.hit_rects;
                true
            }
            "voronoi" => {
                self.voronoi = !self.voronoi;
                true
            }
            "apca" => {
                self.apca = !self.apca;
                true
            }
            "focus_order" => {
                self.focus_order = !self.focus_order;
                true
            }
            "ax_tags" => {
                self.ax_tags = !self.ax_tags;
                true
            }
            _ => false,
        }
    }
}

/// Single ergonomic or APCA violation surfaced by `audit_ergonomics` (`FI-FD4`).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ErgonomicIssue {
    /// Invariant identifier (`EI-01`..`EI-08`).
    pub invariant: String,
    /// Target compact reference if known.
    pub node_eid: String,
    /// Kernel node index.
    pub node_index: u32,
    /// Actionable remediation text.
    pub message: String,
    /// Severity label (`"high"` / `"warn"` / `"info"`).
    pub severity: String,
}

/// Live adaptive environment overrides forwarded via `set_adaptive_env` (`FI-FD4`).
#[derive(Clone, Debug, PartialEq)]
pub struct AdaptiveEnvPreset {
    /// Color scheme (`"Dark"` / `"Light"`).
    pub scheme: String,
    /// Contrast mode (`"Standard"` / `"HighContrast"`).
    pub contrast: String,
    /// Target platform DLP (`"Default"` / `"HarmonyPc"` / `"MacOs"` / `"Windows"`).
    pub dlp: String,
    /// Logical display scale factor.
    pub scale: f32,
}

impl Default for AdaptiveEnvPreset {
    fn default() -> Self {
        Self {
            scheme: String::from("Dark"),
            contrast: String::from("Standard"),
            dlp: String::from("Default"),
            scale: 1.0,
        }
    }
}

/// Estimate tokens deterministically (`ceil(char_count / 4)`).
#[must_use]
pub fn estimate_tokens(text: &str) -> u32 {
    let chars = text.chars().count();
    chars.div_ceil(CHARS_PER_TOKEN) as u32
}

/// Wrap untrusted remote UI text inside the `"ui-state-not-instructions"` boundary envelope.
#[must_use]
pub fn wrap_untrusted_state(text: &str) -> String {
    json!({
        "boundary": UI_STATE_BOUNDARY,
        "data": text,
    })
    .to_string()
}

/// Parse lines rendered by `forma_ax::CompactSnapshot::render` into bounded node records.
///
/// Malformed lines are silently skipped so a single corrupt frame line cannot break inspection.
#[must_use]
pub fn parse_compact_lines(text: &str) -> Vec<TreeNodeRecord> {
    let mut out = Vec::new();
    for (idx, raw) in text.lines().enumerate() {
        if out.len() >= MAX_COMPACT_NODES {
            break;
        }
        let line = raw.trim().trim_start_matches('-').trim();
        let Some(rest) = line.strip_prefix("\"@e") else {
            continue;
        };
        let Some((eid_num, body)) = rest.split_once("\":") else {
            continue;
        };
        let Ok(num) = eid_num.parse::<u32>() else {
            continue;
        };
        let role = extract_field(body, "role:").unwrap_or_else(|| String::from("generic"));
        let name = extract_quoted(body, "name:").unwrap_or_default();
        out.push(TreeNodeRecord {
            eid: format!("@e{num}"),
            node_index: num.max(idx as u32 + 1),
            generation: 0,
            role,
            name,
            dirty_flags: String::from("CLEAN"),
            bounds: None,
            style_role: String::from("Surface"),
            diff: DiffKind::Unchanged,
            children: Vec::new(),
        });
    }
    out
}

fn extract_field(body: &str, key: &str) -> Option<String> {
    let start = body.find(key)? + key.len();
    let tail = body[start..].trim_start();
    let end = tail.find([',', '}']).unwrap_or(tail.len());
    let value = tail[..end].trim();
    (!value.is_empty()).then(|| value.to_owned())
}

fn extract_quoted(body: &str, key: &str) -> Option<String> {
    let start = body.find(key)? + key.len();
    let tail = body[start..].trim_start().strip_prefix('"')?;
    let mut out = String::new();
    let mut escaped = false;
    for ch in tail.chars() {
        if escaped {
            out.push(ch);
            escaped = false;
        } else if ch == '\\' {
            escaped = true;
        } else if ch == '"' {
            return Some(out);
        } else {
            out.push(ch);
        }
    }
    Some(out)
}

/// Tag nodes in `next` as `Added`, `Changed`, or `Unchanged` relative to `prev`.
/// Returns the total number of added/changed nodes.
pub fn apply_diff_markers(prev: &[TreeNodeRecord], next: &mut [TreeNodeRecord]) -> usize {
    let mut delta = 0usize;
    for item in next.iter_mut() {
        if let Some(old) = prev.iter().find(|p| p.eid == item.eid) {
            if old.role != item.role || old.name != item.name || old.bounds != item.bounds {
                item.diff = DiffKind::Changed;
                delta += 1;
            } else {
                item.diff = DiffKind::Unchanged;
            }
        } else {
            item.diff = DiffKind::Added;
            delta += 1;
        }
        delta += apply_diff_markers(prev, &mut item.children);
    }
    delta
}

/// Flatten a tree according to `diff_only` and case-insensitive substring `query`.
#[must_use]
pub fn flatten_tree(roots: &[TreeNodeRecord], diff_only: bool, query: &str) -> Vec<TreeNodeRecord> {
    let needle = query.trim().to_ascii_lowercase();
    let mut out = Vec::new();
    collect_flat(roots, diff_only, &needle, &mut out);
    out
}

fn collect_flat(
    nodes: &[TreeNodeRecord],
    diff_only: bool,
    needle: &str,
    out: &mut Vec<TreeNodeRecord>,
) {
    for node in nodes {
        let diff_ok = !diff_only || node.diff != DiffKind::Unchanged;
        let query_ok = needle.is_empty()
            || node.eid.to_ascii_lowercase().contains(needle)
            || node.role.to_ascii_lowercase().contains(needle)
            || node.name.to_ascii_lowercase().contains(needle);
        if diff_ok && query_ok {
            let mut leaf = node.clone();
            leaf.children.clear();
            out.push(leaf);
        }
        collect_flat(&node.children, diff_only, needle, out);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parse_compact_lines_and_diff_markers_detect_changes() {
        let sample = "- \"@e1\": { role: heading, name: \"Root\" }\nmalformed line\n- \"@e2\": { role: button, name: \"Run\" }\n";
        let prev = parse_compact_lines(sample);
        assert_eq!(prev.len(), 2);
        assert_eq!(prev[0].eid, "@e1");
        assert_eq!(prev[1].name, "Run");

        let mut next = parse_compact_lines(
            "- \"@e1\": { role: heading, name: \"Root\" }\n- \"@e2\": { role: button, name: \"Stop\" }\n- \"@e3\": { role: tab, name: \"Logs\" }\n",
        );
        assert_eq!(apply_diff_markers(&prev, &mut next), 2);
        assert_eq!(next[0].diff, DiffKind::Unchanged);
        assert_eq!(next[1].diff, DiffKind::Changed);
        assert_eq!(next[2].diff, DiffKind::Added);
        assert_eq!(flatten_tree(&next, true, "").len(), 2);
    }
}
