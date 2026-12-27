//! Forma-TS stateful hot-reload snapshot types (`SPEC-V2-05` §3.2.3).
//!
//! `SignalSnapshot` captures keyed reactive signals across `TsRuntime::reload_script`
//! reloads without leaking anonymous ephemeral handles or mismatched types.

use serde::{Deserialize, Deserializer, Serialize};

/// Current [`SignalSnapshot`] wire schema version.
pub const SIGNAL_SNAPSHOT_SCHEMA_VERSION: u32 = 1;

/// Serializable reactive state snapshot exchanged during `forma dev` hot reload.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct SignalSnapshot {
    /// Snapshot schema version (currently [`SIGNAL_SNAPSHOT_SCHEMA_VERSION`]).
    pub schema_version: u32,
    /// Stable entries keyed by `(scope_id, key)`.
    pub entries: Vec<SignalEntry>,
}

impl SignalSnapshot {
    /// Creates an empty snapshot tagged with [`SIGNAL_SNAPSHOT_SCHEMA_VERSION`].
    #[must_use]
    pub fn empty() -> Self {
        Self {
            schema_version: SIGNAL_SNAPSHOT_SCHEMA_VERSION,
            entries: Vec::new(),
        }
    }
}

/// Single keyed reactive signal entry captured in a [`SignalSnapshot`].
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct SignalEntry {
    /// Owner/scope identifier (stringified owner ID or explicit scope name).
    #[serde(deserialize_with = "deserialize_scope_id")]
    pub scope_id: String,
    /// Stable signal key within [`Self::scope_id`].
    pub key: String,
    /// JSON-encoded value (scalars, arrays, plain objects); non-serializable handles omitted.
    pub value_json: String,
    /// Type fingerprint (`null`, `boolean`, `number`, `string`, `array`, `object`); mismatches skip safely.
    pub type_tag: String,
}

/// Summary returned by `TsRuntime::reload_script`.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct ReloadReport {
    /// Number of keyed signal entries successfully restored into the reloaded script.
    pub restored: usize,
    /// Number of snapshot entries skipped (missing key, invalid JSON, or `type_tag` mismatch).
    pub skipped: usize,
}

/// Accepts either string or numeric `scope_id` from JS (`forma.js` defaults to numeric owner ID).
fn deserialize_scope_id<'de, D>(deserializer: D) -> Result<String, D::Error>
where
    D: Deserializer<'de>,
{
    #[derive(Deserialize)]
    #[serde(untagged)]
    enum ScopeId {
        String(String),
        Unsigned(u64),
        Signed(i64),
    }

    match ScopeId::deserialize(deserializer)? {
        ScopeId::String(s) => Ok(s),
        ScopeId::Unsigned(n) => Ok(n.to_string()),
        ScopeId::Signed(n) => Ok(n.to_string()),
    }
}
