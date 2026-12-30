//! Forma-TS stateful hot-reload snapshot & RPC types (`SPEC-V2-05` §3.2.3, `SPEC-V4-05-R4`).
//!
//! `SignalSnapshot` captures keyed reactive signals across `TsRuntime::reload_script`
//! reloads without leaking anonymous ephemeral handles or mismatched types.
//! [`dispatch_dev_reload_rpc`] validates and executes `dev/reload_script` payloads
//! without coupling `forma-runtime-ts` to any IPC transport.

use std::time::Instant;

use serde::{Deserialize, Deserializer, Serialize};
use serde_json::Value;

/// Current [`SignalSnapshot`] wire schema version.
pub const SIGNAL_SNAPSHOT_SCHEMA_VERSION: u32 = 1;
/// JSON-RPC 2.0 method name for stateful hot reload (`SPEC-V4-05-R4`).
pub const METHOD_DEV_RELOAD_SCRIPT: &str = "dev/reload_script";
/// Maximum inline JS/TS bundle size accepted per reload (512 KiB).
///
/// Sized together with [`MAX_RELOAD_DTCG_BYTES`] so JSON-escaped envelopes fit inside the
/// 1 MiB HTTP body ceiling enforced by `forma-ax`.
pub const MAX_RELOAD_BUNDLE_BYTES: usize = 512 * 1024;
/// Maximum inline DTCG 2025.10 JSON override accepted per reload (128 KiB).
pub const MAX_RELOAD_DTCG_BYTES: usize = 128 * 1024;
/// Maximum display-only path label length accepted in [`DevReloadParams::path`].
pub const MAX_RELOAD_PATH_LABEL_CHARS: usize = 1024;

const TS_JS_ONLY_HINT: &str = " (hint: production TsRuntime executes JS only; strip TypeScript types first or use type-free JS)";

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

/// Request payload for `dev/reload_script` (`SPEC-V4-05` §3.4).
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct DevReloadParams {
    /// Inline JS (or JS-compatible `.ts`) bundle evaluated inside a fresh QuickJS context.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub bundle: Option<String>,
    /// Inline W3C DTCG 2025.10 JSON override applied to the host [`forma_design::Theme`].
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub dtcg_json: Option<String>,
    /// Display-only source path label (never opened from disk by the host).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub path: Option<String>,
}

/// Structured diagnostic returned when a candidate reload is rejected without restarting.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct DevReloadError {
    /// Failure stage: one of `"syntax"`, `"eval"`, `"mount"`, `"tokens"`, `"tick"`, `"internal"`.
    pub stage: String,
    /// Human-readable error message.
    pub message: String,
    /// JS stack trace (note: `+1` wrapper line offset applies when user script spans multiple lines).
    pub stack: String,
}

/// Structured JSON-RPC result returned by `dev/reload_script`.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct DevReloadOutcome {
    /// Whether the candidate reload committed cleanly.
    pub ok: bool,
    /// OS process ID of the host (preserved across reloads and errors).
    pub pid: u32,
    /// Total reload wall-clock duration in milliseconds.
    pub elapsed_ms: u64,
    /// Number of keyed signal entries restored from the previous runtime context.
    pub restored: usize,
    /// Number of keyed signal entries skipped during restoration.
    pub skipped: usize,
    /// Whether a DTCG JSON override was committed on this reload.
    pub tokens_applied: bool,
    /// Structured error detail when [`Self::ok`] is `false`.
    pub error: Option<DevReloadError>,
}

fn path_is_ts_source(path: Option<&str>) -> bool {
    let Some(raw) = path else {
        return false;
    };
    let label: String = raw.chars().take(MAX_RELOAD_PATH_LABEL_CHARS).collect();
    let lower = label.to_ascii_lowercase();
    lower.ends_with(".ts") || lower.ends_with(".tsx")
}

/// Validate `params`, execute atomic script and/or DTCG reload against `runtime`, and return
/// a flat JSON result object (or `(jsonrpc_code, message)` for protocol/validation errors).
///
/// Never reads [`DevReloadParams::path`] from disk; it is used solely to append a JS-only
/// diagnostic hint on `.ts`/`.tsx` syntax errors.
pub fn dispatch_dev_reload_rpc(
    runtime: &mut crate::TsRuntime,
    params: &Value,
) -> Result<Value, (i64, String)> {
    let parsed: DevReloadParams = serde_json::from_value(params.clone())
        .map_err(|err| (-32602, format!("invalid dev/reload_script params: {err}")))?;
    if parsed.bundle.is_none() && parsed.dtcg_json.is_none() {
        return Err((
            -32602,
            "dev/reload_script requires at least one of `bundle` or `dtcg_json`".to_owned(),
        ));
    }
    if let Some(ref bundle) = parsed.bundle
        && bundle.len() > MAX_RELOAD_BUNDLE_BYTES
    {
        return Err((
            -32602,
            format!("bundle exceeds {MAX_RELOAD_BUNDLE_BYTES} byte limit"),
        ));
    }
    if let Some(ref dtcg) = parsed.dtcg_json
        && dtcg.len() > MAX_RELOAD_DTCG_BYTES
    {
        return Err((
            -32602,
            format!("dtcg_json exceeds {MAX_RELOAD_DTCG_BYTES} byte limit"),
        ));
    }

    let started = Instant::now();
    let pid = std::process::id();
    let (restored, skipped, tokens_applied, error) =
        match (parsed.bundle.as_deref(), parsed.dtcg_json.as_deref()) {
            (Some(bundle), None) => match runtime.reload_script_detailed(bundle) {
                Ok(report) => (report.restored, report.skipped, false, None),
                Err(err) => (0, 0, false, Some(err)),
            },
            (None, Some(dtcg)) => match runtime.reload_dtcg_json(dtcg) {
                Ok(()) => (0, 0, true, None),
                Err(err) => (0, 0, false, Some(err)),
            },
            (Some(bundle), Some(dtcg)) => {
                match runtime.reload_script_and_dtcg_detailed(bundle, dtcg) {
                    Ok(report) => (report.restored, report.skipped, true, None),
                    Err(err) => (0, 0, false, Some(err)),
                }
            }
            (None, None) => {
                return Err((
                    -32602,
                    "dev/reload_script requires at least one of `bundle` or `dtcg_json`".to_owned(),
                ));
            }
        };

    let error = error.map(|mut err| {
        if err.stage == "syntax" && path_is_ts_source(parsed.path.as_deref()) {
            err.message.push_str(TS_JS_ONLY_HINT);
        }
        err
    });
    let elapsed_ms = u64::try_from(started.elapsed().as_millis()).unwrap_or(u64::MAX);
    let outcome = DevReloadOutcome {
        ok: error.is_none(),
        pid,
        elapsed_ms,
        restored,
        skipped,
        tokens_applied,
        error,
    };
    serde_json::to_value(outcome)
        .map_err(|err| (-32603, format!("serialize DevReloadOutcome: {err}")))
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
