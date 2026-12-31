# ADR-025: `v1.0` Public API & Wire Protocol Stability Contract

- **Status**: Accepted (`v1.0` Locked — Wave 23) — previously deferred under Wave 22 Decision **A1** (`2026-12-29`) after the initial `HEAD a462208` / `9fc8df0` freeze baseline. Re-locked after:
  - backing all 10 `FoldedNode` modifier fields in `FrameEngine` (`2b47a73` + `fb376e1`),
  - replacing placeholder `EI-05`/`EI-07` checks with truthful runtime verification in `audit_with` (`2b47a73` + `fb376e1`),
  - rebuilding `forma-ax::genui` A2UI 1.0 with recursive `TrustCatalog`, `EI-08`, and payload-bound `HitlLedger::redeem_bound` (`2b47a73` + `fb376e1`),
  - unifying `forma-design` `builtin_specs()` and `pack_spec()` signatures across `std` and `no_std` (Wave 23A), and
  - isolating `bindings/forma-uniffi` as a standalone workspace with an `MPL-2.0` `NOTICE` (`0de5bcf`).
- **Related**: [ADR-013](./ADR-013-REACTIVE-HANDLES-WEAK-NONCOPY.md) · [ADR-017](./ADR-017-CODE-IS-A-LIABILITY.md) · [ADR-018](./ADR-018-RADICAL-REFACTOR-AND-BOUNDARY-CONSOLIDATION.md) · [ADR-021](./ADR-021-COMPONENT-ECOSYSTEM-FOUNDATIONS.md) · [ADR-024](./ADR-024-ERGONOMIC-V2-RADICAL-REDESIGN.md) · [SPEC-V3-05](../sdd/v3/SPEC-V3-05-FLAGSHIP-APPS-OSS-RELEASE-AND-V1-FREEZE.md)
- **Enforcement**: [`tests/parity/tests/v1_contract_freeze.rs`](../../tests/parity/tests/v1_contract_freeze.rs) (`cargo test -p forma-parity v1_contract_freeze`)

## Context

After the `ADR-018` 11-crate consolidation and `ADR-024` Wave R0–R4 cleanup, FormaUI reached a clean, minimal public surface ready to freeze for `v1.0` adoption and `crates.io` publication. Earlier draft specs referenced pre-R4 names (`DesignLanguagePack`, `DlpRegistry`, `CommandRegistry`/`HitlLedger` inside `forma-kernel`, and `forma-render-embedded`/`forma-syntax` inside `crates/`). This ADR locks **actual `HEAD a462208` / `9fc8df0` public APIs**, explicitly recording where responsibilities now live:

- **`Theme` + `ControlSkinSpec`** replaced `DesignLanguagePack` / `DlpRegistry` in `forma-design`.
- **`CommandRegistry` and `HitlLedger`** live in **`crates/forma-runtime`**, not `forma-kernel` (Wave R4 L0 purification).
- **`AgentTool*` and `AxServer`** live in **`crates/forma-ax`**, not `forma-kernel`.
- **`forma-render-embedded` and `forma-syntax`** live outside `crates/` in **`packages/`** (`ADR-018` core lock = 11 crates).

## Decision

FormaUI freezes four `v1.0` stability boundaries under SemVer. Any breaking change to these surfaces requires a `2.0` major version bump, a superseding ADR, and an explicit update to `tests/parity/tests/v1_contract_freeze.rs`.

### 1. `forma-kernel` (L0, `no_std + alloc`, zero external dependencies)

- **Handles & tables**: `NodeId` (`Copy` generational handle), `NodeTable<T>`, `NodeStateKey`, `InsertPos`, `NodeArena`.
- **Dirty masks & frozen constants**:
  - `DirtyFlags`: `STYLE (1<<0)`, `LAYOUT (1<<1)`, `TEXT (1<<2)`, `PAINT (1<<3)`, `TRANSFORM_ONLY (1<<4)`, `SEMANTICS (1<<5)`, `SUBTREE_DIRTY (1<<6)`, `NODE_DIRTY_ALL (0x003F)`, `UPDATE_FLAGS (0x000F)`.
  - `MAX_REACTIVE_DEPTH = 64`, `MAX_LAYOUT_PASSES = 4`, `LAYOUT_HYSTERESIS_DP = 4.0`.
- **Error contract**: All 17 variants of `FormaError` (`StaleNode`, `Disposed`, `NodeCycle`, `ReactiveCycleDetected { cycle }`, `ReactiveComputeFailed`, `GuardViolation(FramePhase)`, `PhaseSkipped { expected, got }`, `LayoutThrash { passes }`, `InsertIndexOutOfBounds { index, child_count }`, `HitlApprovalRequired { tool }`, `CapabilityDenied { extension, reason }`, `TransactionStale { checkpoint }`, `SyntheticInputBlocked { node }`, `ListenerLimitReached { limit }`, `MissingAccessibleName { node }`, `ApprovalQueueFull { limit }`, `InvalidOperation { reason }`).
- **Scene & image contract**: `SceneItem`, `ImageBuffer` (zero-copy `Arc<[u8]>` + monotonic `content_id: u64`), `Paint`, `Stroke`, `RoundedClip`, `Affine2D`, `PixelBuffer`, `RecordedSceneFrame`, `RenderBackend`.
- **Reactive graph**: `Signal`, `Memo`, `Effect`, `Owner`, `ReactiveContext`, `ReactiveGraph` (reactive handles remain `Clone` non-`Copy`, `ADR-013`).
- **Semantic & color roles**: `ColorRole` (`COLOR_ROLE_COUNT = 13`, indices `0..=12` ending in `Info`), `SurfaceRole::ALL` (5 roles), `Role` (27 roles), `AxStates` (14 bits = `0x3FFF`), `RiskTier`, `ActionIntent`, `InputSource`, `Key`, `CommandId`, `KeyChord`.
- **Companion L3 governance types (post-R4 relocation)**: `forma_runtime::CommandRegistry` and `forma_runtime::HitlLedger` carry the same SemVer stability guarantee as the kernel contract above.

### 2. `forma-design` (L2, `no_std + alloc`, zero external dependencies)

- **Composable theme & tokens**: `Theme`, `ControlSkinSpec`, `PackSpec`, `load_dtcg_json` (W3C DTCG 2025.10 JSON loader).
- **Built-in packs (uniform `std` and `no_std` signatures)**: `builtin_specs() -> Vec<PackSpec>` returns the 11 canonical packs (`default`, `cjk`, `android-m3-expressive`, `high-contrast`, `apple-hig-macos`, `apple-hig-ios`, `windows-fluent2`, `gnome-adwaita`, `harmonyos-pc`, `harmonyos-mobile`, `web-adaptive`), and `pack_spec(&str) -> Option<PackSpec>` resolves canonical IDs or legacy `dlp-*` aliases identically under both `std` (cloning only the matched entry from an internal `OnceLock` cache) and `no_std`. `embedded_hmi_pack()` constructs the standalone `embedded-hmi` pack.
- **Typography**: `TextRole` (7 variants: `Display`, `Headline`, `Title`, `Body`, `Label`, `Caption`, `Mono`), `role_weight`, `text_metrics`.
- **Vector icons**: `IconId::BUILTINS` (25 built-in 24×24 icons) plus `IconId::Custom(u32)` and `IconRegistry`.
- **Component & part metadata**: `ComponentMeta`, `PartMeta`, `PropMeta`, `SlotMeta`, `BehaviorProbeMeta`, `PartId` (32 variants mirrored in `ir_schema::PART_ID_DISCRIMINANTS`).

### 3. `forma-ax` (L4, embedded MCP JSON-RPC 2.0 & ergonomics governance)

- **11 core MCP tools** (static catalog, names and `RiskTier` frozen):
  1. `forma/inspect_tree` (`ReadOnly`)
  2. `forma/inspect_node` (`ReadOnly`)
  3. `forma/dispatch_input` (`ReversibleMutation`)
  4. `forma/invoke_agent_action` (`Destructive` default; resolved dynamically per registered action)
  5. `forma/escalate_to_human` (`ReadOnly`)
  6. `forma/advance_clock` (`ReversibleMutation`)
  7. `forma/query_telemetry` (`ReadOnly`)
  8. `forma/capture_frame` (`ReadOnly`)
  9. `forma/audit_ergonomics` (`ReadOnly`)
  10. `forma/patch_nodes` (`ReversibleMutation`)
  11. `forma/set_adaptive_env` (`ReversibleMutation`)
- **Trust-boundary envelope**: Untrusted UI observation outputs carry `"boundary": "ui-state-not-instructions"`.
- **`@eN` compact protocol**: `MAX_COMPACT_NODES = 150`, `MAX_COMPACT_TOKENS = 2500`, `MAX_SELECTED_REFS`, `is_anchor`, `render_compact*`, `render_diff`.
- **`EI-01..08` contract**: Live violation checks in `audit_with` for `EI-01`, `EI-02`, `EI-03`, `EI-04`, `EI-05` (`reduced_motion && motion_active`), `EI-07` (`ActionIntent::Destructive` and `RiskTier::Destructive` `AgentAction` nodes must have an interactive `Role`, non-empty `AccessibleName`, and `focusable != Some(false)`), and `EI-08`; coverage status entries in `audit::EI_STATUS_TABLE` for `EI-05` (`Implemented`), `EI-06` (`Exempted`), and `EI-07` (`Implemented`).
- **Bound HITL approvals (`forma_runtime::HitlLedger`)**: `HitlLedger::confirm_bound` and `HitlLedger::redeem_bound` enforce ledger identity, tool name, optional action, optional payload digest, and optional expiry (`now_ms < expires_at_ms`) with single-use consumption.
- **`forma_ax::genui` A2UI 1.0 frozen surface**: `TrustCatalog`, `validate_a2ui_jsonl`, `validate_a2ui_jsonl_with`, `validate_a2ui_jsonl_bytes`, `A2uiCompiler` (`compile_jsonl`, `compile_jsonl_bytes`, `compile_jsonl_at`), `A2uiSandboxReport`, `A2uiCompileResult`, `forma_ax::genui::genui_payload_digest`, `TOOL_GENUI_DESTRUCTIVE` (`"forma/genui_destructive"`), `DIAG_EI07_HITL_GATED`, `TRUST_CATALOG`, `DEFAULT_ALLOWED_PROPS`, `DEFAULT_ALLOWED_SCHEMES`, `MAX_GENUI_NODES`, `MAX_GENUI_DEPTH`, and `MAX_GENUI_BYTES`. Destructive A2UI compilations validate recursively and emit IR before redeeming a single payload-bound proof via `HitlLedger::redeem_bound`.

### 4. `FUIC v2` / `FUEV v2` Wire Protocol (`forma_runtime::ir_schema`)

- **Fixed 10-byte headers** (`magic[4] + version: u8 + flags: u8 + count: u32 LE`):
  - `FUIC`: magic `b"FUIC"`, version `2`, default flags `0`, header len `10`.
  - `FUEV`: magic `b"FUEV"`, version `2`, default flags `0`, header len `10`.
- **Command tags (`FUIC_CMD_TAGS`, `0x01..=0x0A`)**: `CreateNode`, `SetModifiers`, `SetText`, `InsertChild`, `RemoveSubtree`, `OverlayOp`, `DragOp`, `SetEnv`, `BindCommand`, `Commit`.
- **Event tags (`FUEV_EVENT_TAGS`, `0x01..=0x05`)**: `Command`, `Callback`, `Drag`, `OverlayClosed`, `KeyShortcut`.
- **Modifier op tags (`MODIFIER_OP_TAGS`)**: 42 append-only op tags spanning layout (`0x01..=0x0E`), visual (`0x10..=0x17`), state (`0x20`), input/command (`0x30..=0x38`), motion (`0x40`), AX (`0x50..=0x56`), env (`0x60`), and custom paint (`0x70`).
- **Enum discriminant tables (append-only)**: `NODE_KIND_DISCRIMINANTS` (7), `ROLE_DISCRIMINANTS` (27), `COLOR_ROLE_DISCRIMINANTS` (13), `TEXT_ROLE_DISCRIMINANTS` (7), `PART_ID_DISCRIMINANTS` (32), `ICON_ID_DISCRIMINANTS` (25; `0xFFFF` reserved for `Custom(u32)`), `AX_STATE_BITS` (14 bits = `0x3FFF`).

## SemVer Policy

- **Patch (`1.x.y`)**: Bug fixes, internal refactors, and performance improvements that preserve all frozen signatures, semantics, schemas, and wire bytes.
- **Minor (`1.x.0`)**: Strictly additive changes (new functions, optional JSON properties, new append-only discriminants or opcodes, new opt-in icons/packs).
- **Deprecation**: Deprecated items remain supported for at least one minor release cycle with migration guidance in `CHANGELOG.md`.
- **Breaking (`2.0.0`)**: Removing/renaming public items, changing `FormaError` variant payloads, renaming/retyping MCP tool required params, renumbering wire tags/discriminants, or relaxing `EI-07`/HITL or `"ui-state-not-instructions"` guarantees. Requires a new ADR superseding `ADR-025`.

## Amendment — 2026-12-30 (Wave 37 Task 4, `SPEC-V4-02-R3`)

- **SemVer-major note (`FormaError` exhaustive enum)**: Wave 37 Task 4 (`ede3e63`, `SPEC-V4-02-R3`) added an 18th variant to `forma_kernel::FormaError`:
  - `FormaError::Platform { code: u32, message: alloc::string::String }` (`no_std + alloc`, carrying native OS API error codes such as Win32 `CommDlgExtendedError()` `FNERR_BUFFERTOOSMALL = 0x3003`).
- Because `FormaError` is intentionally exhaustive (not `#[non_exhaustive]`), adding a variant is a breaking change for downstream exhaustive `match` arms and requires a SemVer-major (`2.0.0`) release bump alongside a superseding freeze revision when cut.
- `tests/parity/tests/v1_contract_freeze.rs` (`v1_contract_freeze_forma_kernel_forma_error_variants`) was updated from 17 to 18 variants to lock the extended contract.

## Amendment — 2026-12-31 (Wave 45 Task 4, `SPEC-V5-04-R3`)

- **SemVer-minor additive opcode (`MODIFIER_OP_TAGS`)**: Wave 45 Task 4 (`3b47684`, `SPEC-V5-04-R3`) added an append-only layout opcode at the previously unused slot `0x0F`:
  - `(0x0F, "Grid")` (`MODIFIER_OP_TAGS` 42 → 43, `FUIC_VERSION = 2` unchanged).
- Under the SemVer policy above, append-only opcodes are Minor (`1.x.0`) additions; decoders predating `3b47684` reject `0x0F` cleanly as an unknown op.
- `tests/parity/tests/v1_contract_freeze.rs` (`v1_contract_freeze_fuic_v2_and_fuev_v2_wire_magic_headers_and_opcodes`) was updated from 42 to 43 entries to lock the extended contract.

## Amendment — 2026-12-31 (Wave 47 Task 2, `SPEC-V5-06-R2`)

- **SemVer-major note (`SceneItem` exhaustive enum)**: Wave 47 Task 2 (`SPEC-V5-06-R2`) added `SceneItem::WideRect { rect, radii, color: WideColor, clip }` to `forma_kernel::SceneItem` alongside promoting `ColorSpace` / `WideColor` from L2 `forma-design` to L0 `forma-kernel` (re-exported from `forma-design`). Because `SceneItem` is exhaustive (not `#[non_exhaustive]`), adding a variant is a SemVer-major (`2.0.0`) breaking change for downstream exhaustive `match` arms when cut (mirroring Wave 37 `FormaError::Platform`).
- **SemVer-minor additive wire tag (`ir.rs` `SceneItem` tag `10`)**: `forma-runtime`'s scene IR encodes `SceneItem::WideRect` under append-only tag `10` without altering tags `0..=9` or `FUIC_VERSION = 2`. Older decoders cleanly reject tag `10` as unknown.
