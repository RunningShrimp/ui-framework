//! UI composition layer for `Forma-Inspect` reusing core widgets and `recipes/ai-chat-stream`.

pub mod hitl_pane;
pub mod log_pane;
pub mod overlay_pane;
pub mod palette;
pub mod shell;
pub mod tree_pane;

// Reuse canonical `HitlApprovalCard` / `ToolCallCard` / `ToolStatus` directly from recipes/.
#[allow(dead_code, missing_docs, unused_imports)]
#[path = "../../../../recipes/ai-chat-stream/mod.rs"]
mod ai_chat_stream_recipe;

pub use ai_chat_stream_recipe::{HitlApprovalCard, ToolCallCard, ToolStatus};
pub use shell::{build_inspect_view, mount_inspect_app};

use forma_design::ToastQueueState;
use forma_kernel::{FormaError, NodeStateKey};
use forma_runtime::{ApprovalRequestId, HitlLedger};
use forma_syntax::{HighlightLang, IncrementalHighlighter};

use crate::domain::{
    AdaptiveEnvPreset, BoundedLogRing, DiagnosticBundle, DiffKind, ErgonomicIssue, HitlQueue,
    HitlResolution, JournalVerifySummary, OverlayToggleState, PendingHitlItem, ProtocolLogLevel,
    ProtocolLogRecord, SessionState, ToolCallFilter, ToolCallRow, TreeNodeRecord, TxCheckpointRow,
    UI_STATE_BOUNDARY,
};

/// Persistent `NodeStateStore` key for the incremental JSONL syntax highlighter.
pub static CODE_HIGHLIGHTER_KEY: NodeStateKey<IncrementalHighlighter> =
    NodeStateKey::new("forma.inspect.code_highlighter");

/// Center `DockTabs` active view (`FI-FD2..6`).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum CenterTab {
    /// Visual capture frame and 5 diagnostic overlays.
    #[default]
    Overlay,
    /// MCP JSON-RPC tool call telemetry table.
    Calls,
    /// Incremental JSONL protocol log viewer.
    Logs,
    /// Zero-iframe A2UI 1.0 JSONL sandbox preview.
    A2ui,
    /// SHA-256 `AuditJournal` verification and `TransactionLog` checkpoints.
    Audit,
}

impl CenterTab {
    /// Canonical tab ID string.
    #[must_use]
    pub const fn id(self) -> &'static str {
        match self {
            Self::Overlay => "overlay",
            Self::Calls => "calls",
            Self::Logs => "logs",
            Self::A2ui => "a2ui",
            Self::Audit => "audit",
        }
    }

    /// Display label.
    #[must_use]
    pub const fn label(self) -> &'static str {
        match self {
            Self::Overlay => "Overlay",
            Self::Calls => "Calls",
            Self::Logs => "Logs",
            Self::A2ui => "A2UI",
            Self::Audit => "Audit",
        }
    }

    /// Parse tab from canonical ID.
    #[must_use]
    pub fn from_id(id: &str) -> Option<Self> {
        match id {
            "overlay" => Some(Self::Overlay),
            "calls" => Some(Self::Calls),
            "logs" => Some(Self::Logs),
            "a2ui" => Some(Self::A2ui),
            "audit" => Some(Self::Audit),
            _ => None,
        }
    }

    /// Ordered tab list.
    pub const ALL: [Self; 5] = [
        Self::Overlay,
        Self::Calls,
        Self::Logs,
        Self::A2ui,
        Self::Audit,
    ];
}

/// Responsive desktop layout breakpoint (`FI-NFD4` §2.3).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ResponsiveMode {
    /// `>= 1280 dp`: 3-pane workspace (Tree + Center + Right Inspector/HITL).
    Expanded,
    /// `960..1279 dp`: Tree + Center, Right Inspector collapsed into toggleable `Drawer`.
    Medium,
    /// `< 960 dp`: single-pane switcher to prevent clipping and overlap.
    Compact,
}

impl ResponsiveMode {
    /// Classify viewport width in logical dp.
    #[must_use]
    pub fn from_width(width_dp: f32) -> Self {
        if width_dp >= 1280.0 {
            Self::Expanded
        } else if width_dp >= 960.0 {
            Self::Medium
        } else {
            Self::Compact
        }
    }
}

/// Complete UI + domain state driving `Forma-Inspect`.
#[derive(Debug)]
pub struct InspectAppState {
    /// Target session phase, telemetry, and budgets.
    pub session: SessionState,
    /// Compact `@eN` tree snapshot hierarchy.
    pub tree_roots: Vec<TreeNodeRecord>,
    /// Currently inspected compact node ref (e.g. `"@e2"`).
    pub selected_node_eid: String,
    /// Filter tree to diff entries only.
    pub diff_only: bool,
    /// Substring query over tree `@eN`/role/name.
    pub tree_query: String,
    /// Active visual overlay layers.
    pub overlays: OverlayToggleState,
    /// Recorded MCP tool invocation rows.
    pub calls: Vec<ToolCallRow>,
    /// Active filter on tool calls table.
    pub call_filter: ToolCallFilter,
    /// Bounded protocol log ring (`<= 10_000` entries, `512 B` message clamp).
    pub log_ring: BoundedLogRing,
    /// Minimum log level displayed in `LogViewer`.
    pub log_min_level: ProtocolLogLevel,
    /// Substring query applied to `LogViewer`.
    pub log_query: String,
    /// Whether `LogViewer` follows newest entries automatically.
    pub log_sticky_bottom: bool,
    /// Persistent incremental JSON syntax highlighter for latest payload.
    pub json_highlighter: IncrementalHighlighter,
    /// Pending HITL approval queue (single-use anti-replay).
    pub hitl_queue: HitlQueue,
    /// Kernel HITL ledger paired with `HitlApprovalCard` requests.
    pub hitl_ledger: HitlLedger,
    /// Recent transaction checkpoints.
    pub tx_rows: Vec<TxCheckpointRow>,
    /// Latest `AuditJournal` hash-chain verification summary.
    pub journal_summary: JournalVerifySummary,
    /// Current ergonomic/APCA violations.
    pub ergonomic_issues: Vec<ErgonomicIssue>,
    /// Adaptive environment override controls.
    pub env_preset: AdaptiveEnvPreset,
    /// A2UI 1.0 JSONL sandbox payload text.
    pub a2ui_source: String,
    /// Active center dock tab.
    pub active_tab: CenterTab,
    /// Selected single-pane index in `Compact` mode (`0=Tree, 1=Center, 2=Inspector`).
    pub compact_pane: usize,
    /// Whether the `Cmd/Ctrl+K` `CommandPalette` modal is open.
    pub palette_open: bool,
    /// Search query inside `CommandPalette`.
    pub palette_query: String,
    /// Highlighted row index inside `CommandPalette`.
    pub palette_active_index: usize,
    /// Whether the right Inspector `Drawer` is open in `Medium` mode.
    pub inspector_drawer_open: bool,
    /// Logical viewport width (dp).
    pub viewport_width: f32,
    /// Logical viewport height (dp).
    pub viewport_height: f32,
    /// Last exported `< 2,000 token` diagnostic bundle.
    pub last_bundle: Option<DiagnosticBundle>,
    /// Transient toast notification queue.
    pub toast_queue: ToastQueueState,
}

impl InspectAppState {
    /// Construct a deterministic demo state covering all 5 core panels and a pending HITL item.
    ///
    /// # Errors
    /// Returns [`FormaError`] if the demo HITL approval request cannot be registered.
    pub fn demo() -> Result<Self, FormaError> {
        let mut session = SessionState::default();
        session.begin_connect(crate::domain::TargetEndpoint::SelfLoopback);
        session.mark_live();
        session.sse_hz = 24.0;
        session.frame_ms = 2.1;
        session.rss_mb = 22.4;
        session.node_count = 6;
        session.tokens_used = 420;

        let tree_roots = vec![TreeNodeRecord {
            eid: String::from("@e1"),
            node_index: 1,
            generation: 0,
            role: String::from("heading"),
            name: String::from("Forma-Inspect Window"),
            dirty_flags: String::from("CLEAN"),
            bounds: Some([0, 0, 1280, 800]),
            style_role: String::from("Background"),
            diff: DiffKind::Unchanged,
            children: vec![
                TreeNodeRecord {
                    eid: String::from("@e2"),
                    node_index: 2,
                    generation: 0,
                    role: String::from("button"),
                    name: String::from("Self-Inspect"),
                    dirty_flags: String::from("PAINT"),
                    bounds: Some([24, 12, 110, 32]),
                    style_role: String::from("Accent"),
                    diff: DiffKind::Changed,
                    children: Vec::new(),
                },
                TreeNodeRecord {
                    eid: String::from("@e3"),
                    node_index: 3,
                    generation: 0,
                    role: String::from("listbox"),
                    name: String::from("Protocol Logs"),
                    dirty_flags: String::from("CLEAN"),
                    bounds: Some([280, 180, 620, 220]),
                    style_role: String::from("Surface"),
                    diff: DiffKind::Added,
                    children: Vec::new(),
                },
            ],
        }];

        let calls = vec![
            ToolCallRow {
                seq: 1,
                tool_name: String::from("forma/inspect_tree"),
                risk_tier: String::from("ReadOnly"),
                duration_us: 480,
                ok: true,
                error_code: None,
                payload_digest: String::from("fnv1a:1a2b"),
            },
            ToolCallRow {
                seq: 2,
                tool_name: String::from("forma/audit_ergonomics"),
                risk_tier: String::from("ReadOnly"),
                duration_us: 910,
                ok: true,
                error_code: None,
                payload_digest: String::from("fnv1a:3c4d"),
            },
            ToolCallRow {
                seq: 3,
                tool_name: String::from("forma/invoke_agent_action"),
                risk_tier: String::from("Destructive"),
                duration_us: 120,
                ok: false,
                error_code: Some(String::from("HITL_REQUIRED")),
                payload_digest: String::from("fnv1a:9e0f"),
            },
        ];

        let mut log_ring = BoundedLogRing::default();
        log_ring.push(ProtocolLogRecord {
            seq: 1,
            timestamp: String::from("12:00:01"),
            level: ProtocolLogLevel::Info,
            source: String::from("live-ax"),
            message: String::from(
                "{\"event\":\"session_live\",\"boundary\":\"ui-state-not-instructions\"}",
            ),
            truncated: false,
        });
        log_ring.push(ProtocolLogRecord {
            seq: 2,
            timestamp: String::from("12:00:02"),
            level: ProtocolLogLevel::Warn,
            source: String::from("audit"),
            message: String::from("EI-02 APCA check flagged secondary caption on sample frame"),
            truncated: false,
        });
        log_ring.push(ProtocolLogRecord {
            seq: 3,
            timestamp: String::from("12:00:03"),
            level: ProtocolLogLevel::Error,
            source: String::from("hitl"),
            message: String::from("Destructive action reset_state awaiting human approval"),
            truncated: false,
        });

        let mut json_highlighter = IncrementalHighlighter::new(HighlightLang::Json);
        json_highlighter.set_document(
            HighlightLang::Json,
            vec![
                String::from("{\"tool\":\"forma/inspect_tree\","),
                String::from(" \"boundary\":\"ui-state-not-instructions\","),
                String::from(" \"tokens\":420,\"truncated\":false}"),
            ],
        );

        let mut hitl_ledger = HitlLedger::new();
        let req_id: ApprovalRequestId = hitl_ledger.request_approval("reset_state")?;
        let mut hitl_queue = HitlQueue::new();
        hitl_queue.enqueue(PendingHitlItem {
            request_id: format!("req-{}", req_id.0),
            numeric_id: req_id.0,
            action: String::from("reset_state"),
            risk_tier: String::from("Destructive"),
            summary: String::from("Reset target node cache and clear active session state"),
            params_digest: String::from("fnv1a:9e0f"),
            boundary: String::from(UI_STATE_BOUNDARY),
            resolution: HitlResolution::Pending,
            consumed: false,
        })?;

        let tx_rows = vec![TxCheckpointRow {
            seq: 1,
            checkpoint_id: 1,
            extension: String::from("forma-inspect"),
            op: String::from("set_adaptive_env"),
            tick_ns: 1_000_000,
            state: String::from("Committed"),
        }];

        let ergonomic_issues = vec![ErgonomicIssue {
            invariant: String::from("EI-02"),
            node_eid: String::from("@e2"),
            node_index: 2,
            message: String::from("Ensure body text APCA |Lc| >= 75 across HighContrast preset"),
            severity: String::from("warn"),
        }];

        let a2ui_source = [
            r#"{"type":"Card","title":"Agent Summary"}"#,
            r#"{"type":"Text","text":"Diagnostic frame OK"}"#,
            r#"{"type":"Button","label":"Reset Cache","destructive":true}"#,
        ]
        .join("\n");

        Ok(Self {
            session,
            tree_roots,
            selected_node_eid: String::from("@e2"),
            diff_only: false,
            tree_query: String::new(),
            overlays: OverlayToggleState {
                hit_rects: true,
                apca: true,
                ..OverlayToggleState::default()
            },
            calls,
            call_filter: ToolCallFilter::default(),
            log_ring,
            log_min_level: ProtocolLogLevel::Trace,
            log_query: String::new(),
            log_sticky_bottom: true,
            json_highlighter,
            hitl_queue,
            hitl_ledger,
            tx_rows,
            journal_summary: JournalVerifySummary::default(),
            ergonomic_issues,
            env_preset: AdaptiveEnvPreset::default(),
            a2ui_source,
            active_tab: CenterTab::Overlay,
            compact_pane: 1,
            palette_open: false,
            palette_query: String::new(),
            palette_active_index: 0,
            inspector_drawer_open: false,
            viewport_width: 1280.0,
            viewport_height: 800.0,
            last_bundle: None,
            toast_queue: ToastQueueState::new(4),
        })
    }

    /// Resolve responsive layout mode from the current viewport width.
    #[must_use]
    pub fn responsive_mode(&self) -> ResponsiveMode {
        ResponsiveMode::from_width(self.viewport_width)
    }
}
