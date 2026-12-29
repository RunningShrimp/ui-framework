//! Pure Rust domain layer for `Forma-Inspect` (zero UI, zero OS/network I/O).

pub mod audit_verify;
pub mod bundle;
pub mod hitl_queue;
pub mod log_ring;
pub mod session;
pub mod tree_diff;

pub use audit_verify::{GENESIS_HASH, JournalVerifySummary, verify_journal_jsonl};
pub use bundle::{
    DiagnosticBundle, DiagnosticBundleInput, MAX_BUNDLE_TOKENS, MAX_CLIPBOARD_BYTES,
    build_diagnostic_bundle, guard_clipboard_size,
};
pub use hitl_queue::{HitlQueue, HitlResolution, PendingHitlItem, TxCheckpointRow};
pub use log_ring::{
    BoundedLogRing, MAX_LOG_ENTRY_BYTES, MAX_LOG_RING_CAPACITY, ProtocolLogLevel,
    ProtocolLogRecord, ToolCallFilter, ToolCallRow, filter_tool_calls,
};
pub use session::{
    BACKOFF_BASE_MS, BACKOFF_MAX_MS, MAX_PROTOCOL_LINE_BYTES, MAX_RECENT_TARGETS, SessionPhase,
    SessionState, TargetEndpoint, UI_STATE_BOUNDARY, next_backoff_ms, validate_loopback_addr,
};
pub use tree_diff::{
    AdaptiveEnvPreset, DiffKind, ErgonomicIssue, MAX_COMPACT_NODES, MAX_COMPACT_TOKENS,
    OverlayToggleState, TreeNodeRecord, apply_diff_markers, estimate_tokens, flatten_tree,
    parse_compact_lines, wrap_untrusted_state,
};
