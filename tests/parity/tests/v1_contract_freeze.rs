//! Golden `v1.0` public API & wire-protocol contract freeze tests (`ADR-025`, `SPEC-V3-05-R6`).
//!
//! Any unapproved breaking change to frozen `forma-kernel`, `forma-design`, `forma-ax`,
//! or `FUIC v2` / `FUEV v2` wire surfaces MUST fail these tests.

#![allow(clippy::unwrap_used, clippy::expect_used)]

use std::collections::BTreeMap;

use forma_ax::audit::{DEFAULT_MIN_TARGET_PX, EI_STATUS_TABLE, EiState, audit, audit_with};
use forma_ax::genui::{
    A2uiCompiler, DIAG_EI07_HITL_GATED, TOOL_GENUI_DESTRUCTIVE, TrustCatalog, genui_payload_digest,
    validate_a2ui_jsonl,
};
use forma_ax::{
    AgentActionDispatcher, AgentActionSpec, AxContext, AxServer, MAX_BATCH_PATCHES,
    MAX_COMPACT_NODES, MAX_COMPACT_TOKENS, TOOL_ADVANCE_CLOCK, TOOL_AUDIT_ERGONOMICS,
    TOOL_CAPTURE_FRAME, TOOL_DISPATCH_INPUT, TOOL_ESCALATE_TO_HUMAN, TOOL_INSPECT_NODE,
    TOOL_INSPECT_TREE, TOOL_INVOKE_AGENT_ACTION, TOOL_PATCH_NODES, TOOL_QUERY_TELEMETRY,
    TOOL_SET_ADAPTIVE_ENV, is_anchor,
};
use forma_design::{
    ComponentMeta, ControlSkinSpec, IconId, IconRegistry, PackSpec, TextRole, Theme, builtin_specs,
    embedded_hmi_pack, load_dtcg_json, pack_spec,
};
use forma_kernel::{
    ActionIntent, AdaptiveEnvironment, AxStates, COLOR_ROLE_COUNT, CheckpointId, ColorRole,
    DirtyFlags, FormaError, FramePhase, ImageBuffer, InputSource, InsertPos, LAYOUT_HYSTERESIS_DP,
    MAX_LAYOUT_PASSES, MAX_REACTIVE_DEPTH, NodeId, NodeStateKey, NodeTable, ReactiveGraph,
    RiskTier, Role, SurfaceRole,
};
use forma_runtime::ir_schema::{
    ALL_AX_STATES_MASK, AX_STATE_BITS, COLOR_ROLE_DISCRIMINANTS, FUEV_EVENT_TAGS,
    FUEV_FLAGS_DEFAULT, FUEV_HEADER_LEN, FUEV_MAGIC, FUEV_VERSION, FUIC_CMD_TAGS,
    FUIC_FLAGS_DEFAULT, FUIC_HEADER_LEN, FUIC_MAGIC, FUIC_VERSION, ICON_CUSTOM_TAG,
    ICON_ID_DISCRIMINANTS, LAYOUT_ALIGN_DISCRIMINANTS, LAYOUT_DIRECTION_DISCRIMINANTS,
    LAYOUT_JUSTIFY_DISCRIMINANTS, MODIFIER_OP_TAGS, NODE_KIND_DISCRIMINANTS, NodeKind,
    PART_ID_DISCRIMINANTS, ROLE_DISCRIMINANTS, TEXT_ROLE_DISCRIMINANTS,
};
use forma_runtime::{
    CommandNodeId, CommandRegistry, FrameEngine, HitlLedger, PayloadValue, Size, UiCommand,
    UiEvent, decode_batch, decode_events, encode_batch, encode_events,
};

struct NoopActions;

impl AgentActionDispatcher for NoopActions {
    fn describe(&self, _action: &str) -> Option<AgentActionSpec> {
        None
    }

    fn invoke(
        &mut self,
        _action: &str,
        _payload: &PayloadValue,
    ) -> Result<PayloadValue, FormaError> {
        Err(FormaError::CapabilityDenied {
            extension: "test".into(),
            reason: "noop".into(),
        })
    }
}

#[test]
fn v1_contract_freeze_forma_kernel_constants_and_dirty_flags() {
    assert_eq!(MAX_REACTIVE_DEPTH, 64);
    assert_eq!(MAX_LAYOUT_PASSES, 4);
    assert!((LAYOUT_HYSTERESIS_DP - 4.0).abs() < f32::EPSILON);

    assert_eq!(DirtyFlags::STYLE.bits(), 1 << 0);
    assert_eq!(DirtyFlags::LAYOUT.bits(), 1 << 1);
    assert_eq!(DirtyFlags::TEXT.bits(), 1 << 2);
    assert_eq!(DirtyFlags::PAINT.bits(), 1 << 3);
    assert_eq!(DirtyFlags::TRANSFORM_ONLY.bits(), 1 << 4);
    assert_eq!(DirtyFlags::SEMANTICS.bits(), 1 << 5);
    assert_eq!(DirtyFlags::SUBTREE_DIRTY.bits(), 1 << 6);
    assert_eq!(DirtyFlags::NODE_DIRTY_ALL.bits(), 0x003F);
    assert_eq!(DirtyFlags::UPDATE_FLAGS.bits(), 0x000F);

    let id = NodeId {
        index: 1,
        generation: 2,
    };
    let copied: NodeId = id;
    assert_eq!(id, copied);
}

#[test]
fn v1_contract_freeze_forma_kernel_color_roles_surface_roles_and_ax_states() {
    assert_eq!(COLOR_ROLE_COUNT, 13);
    let expected_color_roles = [
        (0, "Background", ColorRole::Background),
        (1, "Surface", ColorRole::Surface),
        (2, "Elevated", ColorRole::Elevated),
        (3, "Text", ColorRole::Text),
        (4, "TextMuted", ColorRole::TextMuted),
        (5, "Accent", ColorRole::Accent),
        (6, "OnAccent", ColorRole::OnAccent),
        (7, "Danger", ColorRole::Danger),
        (8, "Border", ColorRole::Border),
        (9, "FocusRing", ColorRole::FocusRing),
        (10, "Success", ColorRole::Success),
        (11, "Warning", ColorRole::Warning),
        (12, "Info", ColorRole::Info),
    ];
    for (idx, name, role) in expected_color_roles {
        assert_eq!(ColorRole::ALL[idx], role);
        assert_eq!(role.index(), idx);
        assert_eq!(role.name(), name);
    }

    assert_eq!(SurfaceRole::ALL.len(), 5);
    assert_eq!(ALL_AX_STATES_MASK, 0x3FFF);
    let flags = [
        AxStates::FOCUSED,
        AxStates::DISABLED,
        AxStates::CHECKED,
        AxStates::EXPANDED,
        AxStates::SELECTED,
        AxStates::REQUIRED,
        AxStates::READONLY,
        AxStates::MULTISELECTABLE,
        AxStates::INVALID,
        AxStates::BUSY,
        AxStates::PRESSED,
        AxStates::INDETERMINATE,
        AxStates::HAS_POPUP,
        AxStates::MODAL,
    ];
    let combined = flags.iter().fold(0u16, |acc, f| acc | f.bits());
    assert_eq!(combined, ALL_AX_STATES_MASK);
}

#[test]
fn v1_contract_freeze_forma_kernel_forma_error_variants() {
    // Exhaustive match: adding, removing, or changing any FormaError variant fails compilation.
    fn variant_tag(err: &FormaError) -> &'static str {
        match err {
            FormaError::StaleNode => "StaleNode",
            FormaError::Disposed => "Disposed",
            FormaError::NodeCycle => "NodeCycle",
            FormaError::ReactiveCycleDetected { .. } => "ReactiveCycleDetected",
            FormaError::ReactiveComputeFailed => "ReactiveComputeFailed",
            FormaError::GuardViolation(_) => "GuardViolation",
            FormaError::PhaseSkipped { .. } => "PhaseSkipped",
            FormaError::LayoutThrash { .. } => "LayoutThrash",
            FormaError::InsertIndexOutOfBounds { .. } => "InsertIndexOutOfBounds",
            FormaError::HitlApprovalRequired { .. } => "HitlApprovalRequired",
            FormaError::CapabilityDenied { .. } => "CapabilityDenied",
            FormaError::TransactionStale { .. } => "TransactionStale",
            FormaError::SyntheticInputBlocked { .. } => "SyntheticInputBlocked",
            FormaError::ListenerLimitReached { .. } => "ListenerLimitReached",
            FormaError::MissingAccessibleName { .. } => "MissingAccessibleName",
            FormaError::ApprovalQueueFull { .. } => "ApprovalQueueFull",
            FormaError::InvalidOperation { .. } => "InvalidOperation",
            FormaError::Platform { .. } => "Platform",
        }
    }

    let samples = [
        (FormaError::StaleNode, "StaleNode"),
        (FormaError::Disposed, "Disposed"),
        (FormaError::NodeCycle, "NodeCycle"),
        (
            FormaError::ReactiveCycleDetected { cycle: vec![0, 0] },
            "ReactiveCycleDetected",
        ),
        (FormaError::ReactiveComputeFailed, "ReactiveComputeFailed"),
        (
            FormaError::GuardViolation(FramePhase::LayoutTextCoPass),
            "GuardViolation",
        ),
        (
            FormaError::PhaseSkipped {
                expected: FramePhase::LayoutTextCoPass,
                got: FramePhase::IncrementalPaintScene,
            },
            "PhaseSkipped",
        ),
        (FormaError::LayoutThrash { passes: 4 }, "LayoutThrash"),
        (
            FormaError::InsertIndexOutOfBounds {
                index: 1,
                child_count: 0,
            },
            "InsertIndexOutOfBounds",
        ),
        (
            FormaError::HitlApprovalRequired { tool: "op".into() },
            "HitlApprovalRequired",
        ),
        (
            FormaError::CapabilityDenied {
                extension: "ax".into(),
                reason: "no".into(),
            },
            "CapabilityDenied",
        ),
        (
            FormaError::TransactionStale {
                checkpoint: CheckpointId(1),
            },
            "TransactionStale",
        ),
        (
            FormaError::SyntheticInputBlocked {
                node: NodeId {
                    index: 0,
                    generation: 1,
                },
            },
            "SyntheticInputBlocked",
        ),
        (
            FormaError::ListenerLimitReached { limit: 1 },
            "ListenerLimitReached",
        ),
        (
            FormaError::MissingAccessibleName {
                node: NodeId {
                    index: 0,
                    generation: 1,
                },
            },
            "MissingAccessibleName",
        ),
        (
            FormaError::ApprovalQueueFull { limit: 1 },
            "ApprovalQueueFull",
        ),
        (
            FormaError::InvalidOperation {
                reason: "bad".into(),
            },
            "InvalidOperation",
        ),
        (
            FormaError::Platform {
                code: 0x3003,
                message: "buffer too small".into(),
            },
            "Platform",
        ),
    ];
    assert_eq!(
        samples.len(),
        18,
        "must exercise all 18 FormaError variants"
    );
    for (err, tag) in samples {
        assert_eq!(variant_tag(&err), tag);
        assert!(!err.to_string().is_empty());
    }

    let mut table: NodeTable<u32> = NodeTable::new();
    let id = NodeId {
        index: 1,
        generation: 0,
    };
    let _state_key: NodeStateKey<u32> = NodeStateKey::new("v1.contract.state");
    table.insert(id, 42);
    assert_eq!(table.get(id), Some(&42));

    let img_a = ImageBuffer::new(1, 1, vec![255, 0, 0, 255]);
    let img_b = img_a.clone();
    assert_eq!(img_a.content_id, img_b.content_id);
    assert_eq!(img_a.rgba.as_ref(), &[255, 0, 0, 255]);

    // Companion L3 governance types relocated in Wave R4 remain constructible.
    let _registry = CommandRegistry::new();
    let _ledger = HitlLedger::new();
}

#[test]
fn v1_contract_freeze_forma_design_theme_packs_text_roles_and_icons() {
    let packs: Vec<PackSpec> = builtin_specs();
    let ids: Vec<&str> = packs.iter().map(|p| p.id.as_str()).collect();
    assert_eq!(
        ids,
        vec![
            "default",
            "cjk",
            "android-m3-expressive",
            "high-contrast",
            "apple-hig-macos",
            "apple-hig-ios",
            "windows-fluent2",
            "gnome-adwaita",
            "harmonyos-pc",
            "harmonyos-mobile",
            "web-adaptive",
        ]
    );
    let default_pack: Option<PackSpec> = pack_spec("default");
    assert_eq!(default_pack.expect("default spec").id, "default");
    assert!(pack_spec("unknown-pack").is_none());
    assert_eq!(embedded_hmi_pack().id, "embedded-hmi");

    // Exhaustive match pins all 7 TextRole variants.
    fn text_role_name(role: TextRole) -> &'static str {
        match role {
            TextRole::Display => "Display",
            TextRole::Headline => "Headline",
            TextRole::Title => "Title",
            TextRole::Body => "Body",
            TextRole::Label => "Label",
            TextRole::Caption => "Caption",
            TextRole::Mono => "Mono",
        }
    }
    let roles = [
        TextRole::Display,
        TextRole::Headline,
        TextRole::Title,
        TextRole::Body,
        TextRole::Label,
        TextRole::Caption,
        TextRole::Mono,
    ];
    for (idx, role) in roles.iter().enumerate() {
        assert_eq!(text_role_name(*role), TEXT_ROLE_DISCRIMINANTS[idx].1);
        assert_eq!(role.is_monospace(), *role == TextRole::Mono);
    }

    assert_eq!(IconId::BUILTINS.len(), 25);
    let registry = IconRegistry::with_builtins();
    for id in IconId::BUILTINS {
        assert!(registry.get(id).is_some(), "missing builtin icon {id:?}");
    }

    let dtcg = r##"{
        "id": "v1-contract-freeze",
        "color": {
            "accent": { "$type": "color", "$value": "#0066cc" },
            "surface": { "$type": "color", "$value": "#ffffff" },
            "text": { "$type": "color", "$value": "#111111" },
            "info": { "$type": "color", "$value": "#112233" }
        }
    }"##;
    let parsed = load_dtcg_json(dtcg).expect("minimal DTCG 2025.10 JSON must parse");
    assert_eq!(parsed.light_ext.info, [0x11, 0x22, 0x33, 255]);

    // Theme + ControlSkinSpec replaced DesignLanguagePack / DlpRegistry.
    let _theme: fn() -> Theme = Theme::default;
    let _skin_size = core::mem::size_of::<ControlSkinSpec>();
    let _meta_size = core::mem::size_of::<ComponentMeta>();
}

#[test]
fn v1_contract_freeze_forma_ax_eleven_tools_schemas_and_boundary_envelope() {
    let server = AxServer::new();
    let tools = server.tools();
    let actual: Vec<(&str, RiskTier)> = tools
        .iter()
        .map(|spec| (spec.name.as_str(), spec.risk_tier))
        .collect();
    assert_eq!(
        actual,
        vec![
            (TOOL_INSPECT_TREE, RiskTier::ReadOnly),
            (TOOL_INSPECT_NODE, RiskTier::ReadOnly),
            (TOOL_DISPATCH_INPUT, RiskTier::ReversibleMutation),
            (TOOL_INVOKE_AGENT_ACTION, RiskTier::Destructive),
            (TOOL_ESCALATE_TO_HUMAN, RiskTier::ReadOnly),
            (TOOL_ADVANCE_CLOCK, RiskTier::ReversibleMutation),
            (TOOL_QUERY_TELEMETRY, RiskTier::ReadOnly),
            (TOOL_CAPTURE_FRAME, RiskTier::ReadOnly),
            (TOOL_AUDIT_ERGONOMICS, RiskTier::ReadOnly),
            (TOOL_PATCH_NODES, RiskTier::ReversibleMutation),
            (TOOL_SET_ADAPTIVE_ENV, RiskTier::ReversibleMutation),
        ]
    );
    assert_eq!(TOOL_INSPECT_TREE, "forma/inspect_tree");
    assert_eq!(TOOL_INSPECT_NODE, "forma/inspect_node");
    assert_eq!(TOOL_DISPATCH_INPUT, "forma/dispatch_input");
    assert_eq!(TOOL_INVOKE_AGENT_ACTION, "forma/invoke_agent_action");
    assert_eq!(TOOL_ESCALATE_TO_HUMAN, "forma/escalate_to_human");
    assert_eq!(TOOL_ADVANCE_CLOCK, "forma/advance_clock");
    assert_eq!(TOOL_QUERY_TELEMETRY, "forma/query_telemetry");
    assert_eq!(TOOL_CAPTURE_FRAME, "forma/capture_frame");
    assert_eq!(TOOL_AUDIT_ERGONOMICS, "forma/audit_ergonomics");
    assert_eq!(TOOL_PATCH_NODES, "forma/patch_nodes");
    assert_eq!(TOOL_SET_ADAPTIVE_ENV, "forma/set_adaptive_env");

    // Required JSON schema keys remain pinned for mutating/targeted tools.
    for spec in &tools {
        assert!(
            spec.input_schema.contains("\"type\":\"object\""),
            "schema for {} must be an object",
            spec.name
        );
        let expected_req: Option<&str> = match spec.name.as_str() {
            TOOL_INSPECT_NODE => Some("\"required\":[\"target\"]"),
            TOOL_DISPATCH_INPUT => Some("\"required\":[\"kind\"]"),
            TOOL_INVOKE_AGENT_ACTION => Some("\"required\":[\"action\"]"),
            TOOL_ESCALATE_TO_HUMAN => Some("\"required\":[\"question\"]"),
            TOOL_PATCH_NODES => Some("\"required\":[\"patches\"]"),
            _ => None,
        };
        if let Some(req) = expected_req {
            assert!(
                spec.input_schema.contains(req),
                "schema for {} missing required contract {req}: {}",
                spec.name,
                spec.input_schema
            );
        }
    }

    assert_eq!(MAX_COMPACT_NODES, 150);
    assert_eq!(MAX_COMPACT_TOKENS, 2500);
    assert_eq!(MAX_BATCH_PATCHES, 64);
    assert!(is_anchor(Role::Button));
    assert!(!is_anchor(Role::Generic));

    // Confirm `"ui-state-not-instructions"` trust-boundary marker is emitted live.
    let graph = ReactiveGraph::new();
    let mut engine = FrameEngine::new(Size {
        width: 800.0,
        height: 600.0,
    });
    let root = engine.create_node();
    let mut hitl = HitlLedger::new();
    let mut actions = NoopActions;
    let mut ctx = AxContext {
        graph: &graph,
        engine: &mut engine,
        root,
        hitl: &mut hitl,
        actions: &mut actions,
    };
    let mut server = AxServer::new();
    let out = server
        .call(
            &mut ctx,
            TOOL_INSPECT_TREE,
            &PayloadValue::Map(BTreeMap::new()),
        )
        .expect("inspect_tree must succeed on empty root");
    let PayloadValue::Map(map) = out else {
        panic!("inspect_tree must return object map");
    };
    assert_eq!(
        map.get("boundary"),
        Some(&PayloadValue::Str("ui-state-not-instructions".into()))
    );

    // EI-05/06/07 coverage table & audit smoke.
    let statuses: Vec<(&str, EiState)> = EI_STATUS_TABLE
        .iter()
        .map(|s| (s.invariant, s.state))
        .collect();
    assert_eq!(
        statuses,
        vec![
            ("EI-05", EiState::Implemented),
            ("EI-06", EiState::Exempted),
            ("EI-07", EiState::Implemented),
        ]
    );
    let report = audit(&engine);
    assert!(report.ei_status.len() == 3);
}

#[test]
fn v1_contract_freeze_fuic_v2_and_fuev_v2_wire_magic_headers_and_opcodes() {
    assert_eq!(FUIC_MAGIC, b"FUIC");
    assert_eq!(FUIC_VERSION, 2);
    assert_eq!(FUIC_FLAGS_DEFAULT, 0);
    assert_eq!(FUIC_HEADER_LEN, 10);

    assert_eq!(FUEV_MAGIC, b"FUEV");
    assert_eq!(FUEV_VERSION, 2);
    assert_eq!(FUEV_FLAGS_DEFAULT, 0);
    assert_eq!(FUEV_HEADER_LEN, 10);

    assert_eq!(ICON_CUSTOM_TAG, 0xFFFF);
    assert_eq!(AX_STATE_BITS.len(), 14);
    assert_eq!(LAYOUT_DIRECTION_DISCRIMINANTS.len(), 2);
    assert_eq!(LAYOUT_ALIGN_DISCRIMINANTS.len(), 4);
    assert_eq!(LAYOUT_JUSTIFY_DISCRIMINANTS.len(), 5);
    assert_eq!(
        NODE_KIND_DISCRIMINANTS,
        &[
            (0, "View"),
            (1, "Text"),
            (2, "Button"),
            (3, "Input"),
            (4, "Checkbox"),
            (5, "Radio"),
            (6, "Overlay"),
        ]
    );
    assert_eq!(
        ROLE_DISCRIMINANTS,
        &[
            (0, "Generic"),
            (1, "Button"),
            (2, "TextInput"),
            (3, "Switch"),
            (4, "Checkbox"),
            (5, "Radio"),
            (6, "Link"),
            (7, "Slider"),
            (8, "Tab"),
            (9, "TabPanel"),
            (10, "Dialog"),
            (11, "Image"),
            (12, "Text"),
            (13, "Heading"),
            (14, "List"),
            (15, "ListItem"),
            (16, "Navigation"),
            (17, "ProgressBar"),
            (18, "Alert"),
            (19, "Menu"),
            (20, "MenuItem"),
            (21, "Tree"),
            (22, "Grid"),
            (23, "ComboBox"),
            (24, "Tooltip"),
            (25, "TabList"),
            (26, "Status"),
        ]
    );
    assert_eq!(COLOR_ROLE_DISCRIMINANTS.len(), 13);
    assert_eq!(TEXT_ROLE_DISCRIMINANTS.len(), 7);
    assert_eq!(
        PART_ID_DISCRIMINANTS,
        &[
            (0, "Root"),
            (1, "Header"),
            (2, "Title"),
            (3, "Subtitle"),
            (4, "Body"),
            (5, "Footer"),
            (6, "Leading"),
            (7, "Trailing"),
            (8, "Trigger"),
            (9, "Indicator"),
            (10, "CloseButton"),
            (11, "Popup"),
            (12, "Scrim"),
            (13, "Item"),
            (14, "ItemActive"),
            (15, "Empty"),
            (16, "Track"),
            (17, "BufferTrack"),
            (18, "FillTrack"),
            (19, "Thumb"),
            (20, "Handle"),
            (21, "Row"),
            (22, "RowSelected"),
            (23, "Cell"),
            (24, "HeaderCell"),
            (25, "Gutter"),
            (26, "TabList"),
            (27, "Tab"),
            (28, "TabPanel"),
            (29, "Chevron"),
            (30, "SearchInput"),
            (31, "Separator"),
        ]
    );
    assert_eq!(
        ICON_ID_DISCRIMINANTS,
        &[
            (0, "Check"),
            (1, "Minus"),
            (2, "Plus"),
            (3, "Close"),
            (4, "ChevronUp"),
            (5, "ChevronDown"),
            (6, "ChevronLeft"),
            (7, "ChevronRight"),
            (8, "ArrowUp"),
            (9, "ArrowDown"),
            (10, "Search"),
            (11, "MoreHorizontal"),
            (12, "MoreVertical"),
            (13, "Info"),
            (14, "Warning"),
            (15, "Error"),
            (16, "Success"),
            (17, "Calendar"),
            (18, "Folder"),
            (19, "FolderOpen"),
            (20, "File"),
            (21, "Copy"),
            (22, "Trash"),
            (23, "Settings"),
            (24, "Globe"),
        ]
    );

    assert_eq!(
        FUIC_CMD_TAGS,
        &[
            (0x01, "CreateNode"),
            (0x02, "SetModifiers"),
            (0x03, "SetText"),
            (0x04, "InsertChild"),
            (0x05, "RemoveSubtree"),
            (0x06, "OverlayOp"),
            (0x07, "DragOp"),
            (0x08, "SetEnv"),
            (0x09, "BindCommand"),
            (0x0A, "Commit"),
        ]
    );
    assert_eq!(
        FUEV_EVENT_TAGS,
        &[
            (0x01, "Command"),
            (0x02, "Callback"),
            (0x03, "Drag"),
            (0x04, "OverlayClosed"),
            (0x05, "KeyShortcut"),
        ]
    );
    assert_eq!(
        MODIFIER_OP_TAGS,
        &[
            (0x01, "Width"),
            (0x02, "Height"),
            (0x03, "MinSize"),
            (0x04, "MaxSize"),
            (0x05, "AspectRatio"),
            (0x06, "Padding"),
            (0x07, "Margin"),
            (0x08, "Gap"),
            (0x09, "Direction"),
            (0x0A, "Flex"),
            (0x0B, "Align"),
            (0x0C, "Scroll"),
            (0x0D, "ZIndex"),
            (0x0E, "ContentClamp"),
            (0x0F, "Grid"),
            (0x10, "Background"),
            (0x11, "Foreground"),
            (0x12, "Surface"),
            (0x13, "Border"),
            (0x14, "CornerRadius"),
            (0x15, "Shadow"),
            (0x16, "Opacity"),
            (0x17, "Clip"),
            (0x20, "WhenState"),
            (0x30, "Command"),
            (0x31, "BindCallback"),
            (0x32, "Drag"),
            (0x33, "Gesture"),
            (0x34, "Shortcut"),
            (0x35, "ActionIntent"),
            (0x36, "AgentAction"),
            (0x37, "Cursor"),
            (0x38, "HitSlop"),
            (0x40, "Transition"),
            (0x50, "AxRole"),
            (0x51, "AxName"),
            (0x52, "AxStates"),
            (0x53, "AxLive"),
            (0x54, "FocusOrder"),
            (0x55, "Focusable"),
            (0x56, "FocusTrap"),
            (0x60, "EnvOverride"),
            (0x70, "CustomPaint"),
        ]
    );

    // Golden byte header check for FUIC v2 batch & FUEV v2 event frame.
    let cmds = vec![
        UiCommand::CreateNode {
            id: CommandNodeId(1),
            kind: NodeKind::View,
            key: None,
        },
        UiCommand::Commit {
            root: CommandNodeId(1),
        },
    ];
    let cmd_bytes = encode_batch(&cmds).expect("encode_batch must succeed");
    assert_eq!(&cmd_bytes[..4], b"FUIC");
    assert_eq!(cmd_bytes[4], 2);
    assert_eq!(cmd_bytes[5], 0);
    assert_eq!(
        u32::from_le_bytes([cmd_bytes[6], cmd_bytes[7], cmd_bytes[8], cmd_bytes[9]]),
        2
    );
    assert_eq!(cmd_bytes[10], 0x01); // CreateNode
    assert_eq!(
        decode_batch(&cmd_bytes).expect("decode_batch round-trip"),
        cmds
    );

    let events = vec![UiEvent::OverlayClosed(CommandNodeId(1))];
    let evt_bytes = encode_events(&events).expect("encode_events must succeed");
    assert_eq!(&evt_bytes[..4], b"FUEV");
    assert_eq!(evt_bytes[4], 2);
    assert_eq!(evt_bytes[5], 0);
    assert_eq!(
        u32::from_le_bytes([evt_bytes[6], evt_bytes[7], evt_bytes[8], evt_bytes[9]]),
        1
    );
    assert_eq!(evt_bytes[10], 0x04); // OverlayClosed
    assert_eq!(
        decode_events(&evt_bytes).expect("decode_events round-trip"),
        events
    );
}

#[test]
fn v1_contract_freeze_hitl_bound_and_genui_a2ui_surface() {
    assert_eq!(TOOL_GENUI_DESTRUCTIVE, "forma/genui_destructive");
    assert_eq!(DIAG_EI07_HITL_GATED, "DIAG_EI07_HITL_GATED");

    // HitlLedger::confirm_bound + redeem_bound contract.
    let mut hitl = HitlLedger::new();
    let req_wrong = hitl
        .request_approval(TOOL_GENUI_DESTRUCTIVE)
        .expect("request approval");
    assert!(matches!(
        hitl.confirm_bound(
            req_wrong,
            InputSource::Agent,
            Some("delete".into()),
            Some("sha256:aaa".into()),
            Some(2_000),
        ),
        Err(FormaError::HitlApprovalRequired { .. })
    ));
    let wrong_proof = hitl
        .confirm_bound(
            req_wrong,
            InputSource::Human,
            Some("delete".into()),
            Some("sha256:aaa".into()),
            Some(2_000),
        )
        .expect("human confirm_bound");
    assert!(matches!(
        hitl.redeem_bound(
            &wrong_proof,
            TOOL_GENUI_DESTRUCTIVE,
            Some("delete"),
            Some("sha256:bbb"),
            1_000,
        ),
        Err(FormaError::HitlApprovalRequired { .. })
    ));
    // Failed digest check consumes the single-use proof.
    assert!(matches!(
        hitl.redeem_bound(
            &wrong_proof,
            TOOL_GENUI_DESTRUCTIVE,
            Some("delete"),
            Some("sha256:aaa"),
            1_000,
        ),
        Err(FormaError::HitlApprovalRequired { .. })
    ));

    let req_exp = hitl
        .request_approval(TOOL_GENUI_DESTRUCTIVE)
        .expect("request expiry approval");
    let exp_proof = hitl
        .confirm_bound(req_exp, InputSource::Human, None, None, Some(1_000))
        .expect("confirm expiry");
    assert!(matches!(
        hitl.redeem_bound(&exp_proof, TOOL_GENUI_DESTRUCTIVE, None, None, 1_000),
        Err(FormaError::HitlApprovalRequired { .. })
    ));

    // forma_ax::genui A2UI 1.0 TrustCatalog + payload-bound compilation contract.
    let catalog = TrustCatalog::default_a2ui();
    assert!(catalog.allows_component("Button"));
    assert!(!catalog.allows_component("Script"));
    assert!(!catalog.allows_prop("onclick"));
    assert!(catalog.allows_scheme("https"));
    assert!(!catalog.allows_scheme("javascript"));

    let safe_report = validate_a2ui_jsonl(r#"{"type":"Button","label":"Open docs"}"#);
    assert_eq!(safe_report.accepted_nodes, 1);
    assert!(safe_report.diagnostics.is_empty());

    let src = r#"{"type":"Button","label":"Purge workspace","destructive":true}"#;
    let other_src = r#"{"type":"Button","label":"Other action","destructive":true}"#;
    let report = validate_a2ui_jsonl(src);
    assert_eq!(
        report.accepted_nodes, 0,
        "destructive node must be blocked pending HITL in validate_a2ui_jsonl"
    );
    assert!(
        report
            .diagnostics
            .iter()
            .any(|d| d.contains(DIAG_EI07_HITL_GATED)),
        "expected DIAG_EI07_HITL_GATED in {:?}",
        report.diagnostics
    );

    let compiler = A2uiCompiler::new(catalog);
    assert!(matches!(
        compiler.compile_jsonl_at(src, &mut hitl, None, 1_000),
        Err(FormaError::HitlApprovalRequired { .. })
    ));

    let req_other = hitl
        .request_approval(TOOL_GENUI_DESTRUCTIVE)
        .expect("request wrong payload proof");
    let other_proof = hitl
        .confirm_bound(
            req_other,
            InputSource::Human,
            None,
            Some(genui_payload_digest(other_src)),
            Some(5_000),
        )
        .expect("confirm wrong payload proof");
    assert!(matches!(
        compiler.compile_jsonl_at(src, &mut hitl, Some(&other_proof), 1_000),
        Err(FormaError::HitlApprovalRequired { .. })
    ));

    let req_ok = hitl
        .request_approval(TOOL_GENUI_DESTRUCTIVE)
        .expect("request valid payload proof");
    let ok_proof = hitl
        .confirm_bound(
            req_ok,
            InputSource::Human,
            None,
            Some(genui_payload_digest(src)),
            Some(5_000),
        )
        .expect("confirm valid payload proof");
    let compiled = compiler
        .compile_jsonl_at(src, &mut hitl, Some(&ok_proof), 1_000)
        .expect("payload-bound A2UI compile must succeed");
    assert_eq!(compiled.node_count, 1);
    assert!(compiled.root.is_some());
    assert!(!compiled.commands.is_empty());
    // Single-use proof cannot be replayed.
    assert!(matches!(
        compiler.compile_jsonl_at(src, &mut hitl, Some(&ok_proof), 1_000),
        Err(FormaError::HitlApprovalRequired { .. })
    ));
}

#[test]
fn v1_contract_freeze_live_ei05_and_ei07_via_audit_with() {
    let mut engine = FrameEngine::new(Size {
        width: 480.0,
        height: 360.0,
    });
    let root = engine.create_node();
    let non_interactive = engine.create_node();
    let unregistered = engine.create_node();
    let unfocusable_intent = engine.create_node();
    let unfocusable_action = engine.create_node();
    let valid_btn = engine.create_node();

    for node in [
        non_interactive,
        unregistered,
        unfocusable_intent,
        unfocusable_action,
        valid_btn,
    ] {
        engine
            .insert_child(root, node, InsertPos::Append)
            .expect("insert child");
    }

    engine
        .register_ax(root, Role::Generic, "Root")
        .expect("register root");
    engine
        .register_ax(non_interactive, Role::Text, "Danger label")
        .expect("register text");
    engine
        .register_ax(unfocusable_intent, Role::Button, "Hidden delete")
        .expect("register unfocusable intent");
    engine
        .register_ax(unfocusable_action, Role::Button, "Hidden wipe")
        .expect("register unfocusable action");
    engine
        .register_ax(valid_btn, Role::Button, "Delete item")
        .expect("register valid button");

    let _ = engine.set_action_intent(non_interactive, Some(ActionIntent::Destructive));
    let _ = engine.set_action_intent(unregistered, Some(ActionIntent::Destructive));
    let _ = engine.set_action_intent(unfocusable_intent, Some(ActionIntent::Destructive));
    engine.set_focusable(unfocusable_intent, Some(false));
    engine.set_focusable(unfocusable_action, Some(false));
    engine.set_agent_actions(
        unfocusable_action,
        vec![(
            String::from("wipe"),
            String::from("Wipe data"),
            RiskTier::Destructive,
        )],
    );
    let _ = engine.set_action_intent(valid_btn, Some(ActionIntent::Destructive));

    let graph = ReactiveGraph::new();
    engine.tick(&graph, root).expect("initial tick");

    // EI-05: motion is allowed until reduced_motion is enabled, which clears and suppresses motion.
    engine.begin_scroll_fling(root, 400.0);
    assert!(engine.motion_active());
    assert!(
        audit_with(&engine, DEFAULT_MIN_TARGET_PX)
            .violations
            .iter()
            .all(|v| v.invariant != "EI-05")
    );
    engine
        .set_adaptive_environment(AdaptiveEnvironment {
            reduced_motion: true,
            ..engine.adaptive_environment()
        })
        .expect("enable reduced_motion");
    assert!(!engine.motion_active());
    engine.begin_scroll_fling(root, 400.0);
    engine.begin_enter_transition(valid_btn);
    assert!(!engine.motion_active());

    let report = audit_with(&engine, DEFAULT_MIN_TARGET_PX);
    assert!(
        report.violations.iter().all(|v| v.invariant != "EI-05"),
        "reduced_motion must suppress motion without EI-05 violation: {report:?}"
    );

    // EI-07: invalid destructive nodes must be flagged; valid focusable named button passes.
    for invalid in [
        non_interactive,
        unregistered,
        unfocusable_intent,
        unfocusable_action,
    ] {
        assert!(
            report
                .violations
                .iter()
                .any(|v| v.invariant == "EI-07" && v.node == invalid),
            "expected EI-07 violation for {invalid:?}: {report:?}"
        );
    }
    assert!(
        report
            .violations
            .iter()
            .all(|v| !(v.invariant == "EI-07" && v.node == valid_btn)),
        "valid destructive button must pass EI-07: {report:?}"
    );
}
