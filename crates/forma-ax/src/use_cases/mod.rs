//! `forma-ax` tool use-case handlers split by mutability (`SPEC-02-R3.1`).
//!
//! - [`query`] & [`capture`]: read-only handlers accepting immutable `&FrameEngine`.
//! - [`mutate`] & [`env`]: mutating handlers going through encapsulated `FrameEngine` commands.

pub(crate) mod capture;
pub(crate) mod env;
pub(crate) mod mutate;
pub(crate) mod query;

use std::collections::BTreeMap;

use forma_kernel::{FormaError, NodeId};
use forma_runtime::{FrameEngine, PayloadValue};

use crate::compact::{CompactSnapshot, render_compact_from};

/// Untrusted output trust-boundary marker (governance §2.2).
pub(crate) const UI_STATE_BOUNDARY: &str = "ui-state-not-instructions";

/// Build an on-demand `@eN` compact snapshot reading only `FrameEngine`'s public accessors.
pub(crate) fn snapshot_of(engine: &FrameEngine) -> CompactSnapshot {
    render_compact_from(engine.tree(), engine.ax(), None, |node| {
        engine.hit_rect(node)
    })
}

/// Construct a `forma-ax` capability denial error.
pub(crate) fn denied(reason: impl Into<String>) -> FormaError {
    FormaError::CapabilityDenied {
        extension: "forma-ax".into(),
        reason: reason.into(),
    }
}

/// Require a JSON-object-like payload map.
pub(crate) fn as_map(
    payload: &PayloadValue,
) -> Result<&BTreeMap<String, PayloadValue>, FormaError> {
    match payload {
        PayloadValue::Map(map) => Ok(map),
        _ => Err(denied("payload must be an object")),
    }
}

/// Optional string field lookup.
pub(crate) fn param_str<'a>(map: &'a BTreeMap<String, PayloadValue>, key: &str) -> Option<&'a str> {
    match map.get(key) {
        Some(PayloadValue::Str(s)) => Some(s),
        _ => None,
    }
}

/// Required string field lookup.
pub(crate) fn require_str<'a>(
    map: &'a BTreeMap<String, PayloadValue>,
    key: &str,
) -> Result<&'a str, FormaError> {
    param_str(map, key).ok_or_else(|| denied(format!("missing or invalid `{key}`")))
}

/// Optional boolean flag (`true` only when explicitly `PayloadValue::Bool(true)`).
pub(crate) fn param_bool(map: &BTreeMap<String, PayloadValue>, key: &str) -> bool {
    matches!(map.get(key), Some(PayloadValue::Bool(true)))
}

/// Wrap untrusted UI state text with the canonical trust-boundary envelope.
pub(crate) fn untrusted(text: String) -> BTreeMap<String, PayloadValue> {
    let mut out = BTreeMap::new();
    out.insert("untrusted_text".into(), PayloadValue::Str(text));
    out.insert(
        "boundary".into(),
        PayloadValue::Str(UI_STATE_BOUNDARY.into()),
    );
    out
}

/// Parse an `"@eN"` anchor reference into its numeric eid.
pub(crate) fn parse_eid(target: &str) -> Result<u32, FormaError> {
    target
        .strip_prefix("@e")
        .and_then(|n| n.parse::<u32>().ok())
        .ok_or_else(|| denied(format!("invalid target `{target}` (expected `@eN`)")))
}

/// Resolve an `"@eN"` eid back to its `NodeId` via the current compact snapshot.
pub(crate) fn node_for_eid(engine: &FrameEngine, eid: u32) -> Result<NodeId, FormaError> {
    snapshot_of(engine)
        .nodes
        .iter()
        .find(|entry| entry.eid == eid)
        .map(|entry| entry.node)
        .ok_or_else(|| denied(format!("compact anchor `@e{eid}` not found")))
}

/// Published `"@eN"` reference for a node, if present in the current snapshot.
pub(crate) fn eid_ref(engine: &FrameEngine, node: NodeId) -> Option<String> {
    snapshot_of(engine)
        .nodes
        .iter()
        .find(|entry| entry.node == node)
        .map(|entry| format!("@e{}", entry.eid))
}

/// Human-readable `"@eN"` label with internal `(index, generation)` fallback.
pub(crate) fn eid_label(engine: &FrameEngine, node: NodeId) -> String {
    eid_ref(engine, node).unwrap_or_else(|| format!("node ({}, {})", node.index, node.generation))
}

/// Round in `f64` to avoid `f32` decimal-representation tails after JSON serialization.
pub(crate) fn round_to(value: f64, factor: f64) -> f64 {
    (value * factor).round() / factor
}

#[cfg(test)]
mod tests;
