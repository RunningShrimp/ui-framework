# Wave 11E: Live AX, Zero-Iframe A2UI 1.0, CLI, Recipes, Live Workbench & Living Docs Implementation Plan

> **For agentic workers:** REQUIRED SUB-SKILL: Use superpowers:subagent-driven-development (recommended) or superpowers:executing-plans to implement this plan task-by-task. Steps use checkbox (`- [ ]`) syntax for tracking.

**Goal:** Complete FormaUI v2 (`ADR-024`, Option C) by closing the L4 Live AX / zero-iframe A2UI 1.0 loop, promoting `forma-cli` to full `new`/`dev`/`add`/`test --matrix-dlp`/`attach`/`mcp` workflows without hardcoded `SceneKind` demos, extracting 6 ejectable Tier-3 `recipes/`, upgrading `examples/forma-workbench` to live `ComponentMeta` + `EI-01..08` overlays + Attach + `.forma/llms-cache/`, and syncing living documentation through the full dual-OS exit gate.

**Architecture:** All work lands strictly inside the locked 11 core crates (`ADR-018`) plus outer `recipes/` (non-crate directory) and `examples/forma-workbench`. Rather than duplicating modules already landed at `9acf57f` (`genui.rs`, `live.rs`, `project.rs`, `attach.rs`, `scaffold.rs`, `test_cmd.rs`, `meta.rs`, `CORE_WIDGET_META`), every task upgrades existing modules in place, backs `forma-ax` directly with `forma_kernel::command::CommandRegistry` + `HitlLedger::redeem` and `UiCommandV2`, and keeps `forma-cli` free of `forma-runtime-ts`/`forma-workbench` dependencies by driving hot reload and inspection over `AttachProtocol`.

**Tech Stack:** Rust 2024 edition (`rust-version = "1.92"`), `serde` / `serde_json` (existing deps only), zero-dep FIPS 180-4 SHA-256 (`forma_ax::journal`), zero-dep HTTP/SSE + Unix domain sockets (`#[cfg(unix)]`), `forma_runtime::ir_v2::UiCommandExecutorV2`, `forma_runtime::reactor::AsyncSignal`, `vello_cpu` (`CpuBackend`), Podman `docker.io/library/rust:1.99-trixie`.

**Spec:** `docs/sdd/v2/SPEC-V2-05-CLI-RECIPES-WORKBENCH-AND-LIVE-AX.md` (with `docs/adr/ADR-024-ERGONOMIC-V2-RADICAL-REDESIGN.md` and `docs/sdd/v2/IMPLEMENTATION-ROADMAP.md`)

## Global Constraints

- Core `crates/` strictly locked at **11** (`ADR-018`); **zero** `forma-runtime -> forma-design` edge; **zero** new external dependencies workspace-wide (`recipe.json` uses existing `serde`/`serde_json`; `forma dev` uses zero-dep 200 ms mtime polling).
- `no_std + alloc` preserved on `forma-kernel` and `forma-design`.
- Workspace `unsafe_code = deny` (`forma-ax` keeps `#![forbid(unsafe_code)]`), library code denies `unwrap`/`expect`, unified `forma_kernel::FormaError`, `missing_docs = warn`.
- Flat Rust API: **zero `<'a>` borrowed lifetimes** returned from public APIs (including `AuditLog::records_for`); `NodeId` is `Copy`; reactive handles remain `Clone` non-`Copy` (`ADR-013`).
- Frame-loop invariants unchanged: `MAX_REACTIVE_DEPTH=64`, `MAX_LAYOUT_PASSES=4`, `LAYOUT_HYSTERESIS_DP=4.0`, `MAX_COMPACT_NODES=150`, `MAX_COMPACT_TOKENS=2500`, P3-to-end-of-frame write guard, `"ui-state-not-instructions"` trust boundary.
- `AGENTS.md` budget gate: `test $(wc -m < AGENTS.md) -le 3000` (currently `2708` chars — `292` chars of headroom).
- Deterministic CLI exit codes: `EXIT_OK=0`, `EXIT_GATE=1`, `EXIT_USAGE=2`, `EXIT_IO=3`, `EXIT_AUTH=4`, `EXIT_BREAKER=5`, `EXIT_SECURITY=6`.

## Verified Baseline Discrepancies (`9acf57f` vs `SPEC-V2-05`)

These gaps between the spec draft and HEAD `9acf57f` govern the re-scoped tasks so zero landed work is duplicated:

1. **`forma-cli` command count**: `crates/forma-cli/src/lib.rs` (498 LOC; crate total 6,282 LOC) already registers **11** commands (`mcp`, `attach`, `inspect`, `audit`, `capture`, `bench`, `arch-lint`, `size-report`, `new`, `test`, `codegen-ir`), not 6. Adding `dev` and `add` yields **13** entries if top-level `forma attach` is kept for backwards compatibility with `crates/forma-cli/src/attach.rs` tests (vs 12 in `SPEC-V2-05`, which omitted top-level `attach`). Plan keeps `forma attach` as a thin client over `AttachTarget` (13 commands total) and documents the exact count.
2. **`crates/forma-ax/src/genui.rs` (713 LOC) already exists** (no separate `a2ui.rs`): it parses A2UI/AG-UI/`ui://`, validates `TrustCatalog`, and runs `HitlLedger`, but `materialize_node` (`genui.rs:425`) calls `FrameEngine` directly instead of `UiCommandV2`/`UiCommandExecutorV2`, `MAX_GENUI_NODES` is `128` (vs spec `150`), `genui.rs:487` silently falls back to `spec.id` instead of rejecting nameless interactive controls (`EI-08`), and it lacks `allowed_props`, `allowed_commands`, `A2uiHitlRule`, `default_submit` ban (`EI-07`), and `max_jsonl_line_bytes` (64 KiB). Plan upgrades `genui.rs` in place.
3. **`crates/forma-ax/src/live.rs` (332 LOC) already exists**: non-blocking loopback TCP `LiveAxBridge` with constant-time Bearer/Host/Origin checks and `poll_once`. Missing: `LiveAxConfig`, `#[cfg(unix)]` `0600` Unix socket, `SemanticsEvent`, `Reactor::create_async_signal` wakeup, `resources/subscribe`, and 30 Hz SSE `GET /events` (`http.rs:4-5` only builds `Connection: close` JSON replies).
4. **`crates/forma-ax/src/server.rs` (3,867 LOC)**: `#[cfg(test)]` starts at line **`283`** (not `249` as spec cited), totaling **3,585 lines / 81 `#[test]` functions**, with **49 lines** referencing `pub(crate)` helpers (`crate::use_cases::*` such as `UI_STATE_BOUNDARY`, `CaptureRequest`, `parse_rss_bytes`, plus `crate::governance::payload_to_json` at `governance.rs:352` / `server.rs:3464`). Plan splits public-API tests into `crates/forma-ax/tests/server_tests.rs` and private-helper unit tests (including `query_telemetry_stays_within_token_budget`) into `crates/forma-ax/src/use_cases/tests.rs` (zero deleted assertions).
5. **`crates/forma-ax/src/transport.rs` (1,257 LOC)**: `resources/list` and `resources/read` **already exist** for `forma://tree/compact`, `forma://telemetry`, `forma://audit/ergonomics`, and `ui_resources`. Missing: `forma://tree/diff`, `forma://commands`, `resources/subscribe` (`capabilities.resources.subscribe` is `false` at `transport.rs:497`), and `"boundary": "ui-state-not-instructions"` on `resources/read`.
6. **`UiActionRegistry` callers & `CommandRegistry` location**: `crates/forma-ax/src/actions.rs` is referenced by `crates/forma-ax/src/project.rs`, `crates/forma-cli/src/mcp_serve.rs:131`, and `crates/forma-rust-dsl/examples/agent_host_demo.rs:56`. `CommandRegistry` lives at `crates/forma-kernel/src/command.rs` and already implements `invoke_with_ledger` (HITL check before `enabled`, then `HitlLedger::redeem`). Plan backs `UiActionRegistry` with `CommandRegistry` + `HitlLedger` (zero duplicate registry) and adds `CommandRegistry`-native `project_*` helpers.
7. **Three duplicate `SignalSnapshot` definitions**: `crates/forma-runtime/src/attach.rs:9`, `crates/forma-runtime-ts/src/hot_reload.rs:13`, and `crates/forma-platform/src/macos/bridge.rs:42`. `TsRuntime::reload_script` / `snapshot_signals` / `restore_signals` already exist (`crates/forma-runtime-ts/src/bridge.rs:1002-1021`). Plan uses `hot_reload.rs`'s wire schema (`schema_version`, `scope_id`, `key`, `value_json`, `type_tag`) in `AttachProtocol` without adding a `forma-cli -> forma-runtime-ts` edge.
8. **`EI-07` & `EI-08` audit status**: `crates/forma-ax/src/audit.rs:247` still marks `EI-07` `EiState::Exempted`; `FrameEngine::gestures_missing_a11y_fallback()` (`crates/forma-runtime/src/engine.rs:2021`) already exists but is not yet invoked by `audit_with`.
9. **`FrameEngine` lacks `semantics_gen`**: `DirtyFlags::SEMANTICS` exists at `crates/forma-kernel/src/dirty.rs:21`, but `FrameEngine` does not expose a monotonic semantics generation counter. Plan tracks `semantics_gen: u64` inside `LiveAxBridge` from non-empty `CompactProjector` diffs (zero unnecessary `forma-runtime` churn).
10. **`StylePackage::delegate()` deferred from Wave 11C**: `crates/forma-design/src/style.rs:923` still returns `&dyn ControlStyleDelegate`; exactly 4 `impl StylePackage` sites exist (`dlp.rs:643`, `dlp.rs:1504`, `spec03_widgets.rs:235`, `examples/forma-workbench/src/addons.rs:733`).
11. **`IconId` has no string lookup & `"edit"` does not exist**: `crates/forma-design/src/icons.rs` exposes 25 `IconId::BUILTINS` variants and no `from_slug` method. `recipe.rs` provides `parse_icon_id(&str) -> Option<IconId>` over the 25 real builtins; starter `crud-table/recipe.json` uses `copy` instead of spec's nonexistent `"edit"`.
12. **`kits/` active imports & `CORE_WIDGET_META`**: `examples/forma-workbench/src/kits/` (10 files, 3,099 LOC) is actively imported by `preview_wave8{b,c,d}.rs` and `tests/spec04_workbench.rs:830`. `crates/forma-design/src/meta.rs` (142 LOC) and `CORE_WIDGET_META` (7 entries: `select`, `data-table`, `modal-dialog`, `tabs`, `accordion`, `card`, `auto-form` in `crates/forma-rust-dsl/src/widgets/mod.rs`) already landed. `examples/forma-workbench/src/addons.rs:470` has `ALL_PLATFORMS: [Platform; 8]` (7 native + `Web`); `main.rs` has no `--export-llms` flag yet.
13. **`scaffold.rs` & `test_cmd.rs` partial landings**: `scaffold.rs` (247 LOC) lacks `--template desktop|hmi|agent-tool`, `--with-ts`, `tokens.dtcg.json`, and `.forma/llms-cache/`. `test_cmd.rs` (186 LOC) still uses `SceneKind::{Demo, List}` and lacks `--matrix-dlp` / `--scale` / `--attach` / `--export-llms`.

## Review Focus

1. **Path traversal / symlink escape in `forma add <recipe>`**: `../escape`, absolute `src`/`dest`, or a symlinked target subdirectory pointing outside `target_root` must exit with `EXIT_SECURITY (6)` and write 0 files (tested in Task 9).
2. **Oversized or adversarial A2UI 1.0 payloads in `genui.rs`**: line `> 64 KiB`, `> 150` nodes, depth `> 16`, disallowed prop key, `<script`/`<iframe`/`javascript:`/`data:text/html`, unregistered command, `default_submit: true` on destructive action, or nameless `Button` must fail closed with `FormaError::CapabilityDenied` (`EI-07`/`EI-08`) and never fall back to `spec.id` (tested in Task 3).
3. **HTTP MCP & SSE security boundaries + cross-request persistence**: non-loopback `--http` exits `EXIT_USAGE (2)`; bad `Host`/`Origin` returns `403`; bad/missing Bearer returns `401`; sequential `POST` mutations persist in the same engine; `GET /events` coalesces bursts to ≤ 30 Hz; Unix socket permissions looser than `0600` are rejected (tested in Tasks 5 & 7).
4. **Faulty `forma dev` hot reload**: JS syntax error, missing root mount, or `type_tag` mismatch during signal restore must preserve the previous healthy frame/signals, report skipped counts, and keep the watcher running (tested in Task 9).
5. **Cross-platform / `wasm32` / `AGENTS.md` gates**: `#[cfg(unix)]` guards Unix socket code, `#[cfg(not(target_arch = "wasm32"))]` guards `forma-ax::overlay` in `forma-workbench`, `forma-platform` `wasm32` tree has 0 `rquickjs` and 0 `forma-runtime-ts`, and `AGENTS.md` stays `<= 3000` chars (tested in Tasks 5, 11, and 12).

---

## File Map

| Action | Path | Responsibility |
| --- | --- | --- |
| Modify | `crates/forma-ax/src/server.rs` | Keep production `AxServer` (~282 LOC); remove inline tests `283..=3867`; add `ui_resources` subscription set and optional `CommandRegistry` tool/resource projection |
| Create | `crates/forma-ax/tests/server_tests.rs` | Public-API integration tests moved from `server.rs` |
| Create | `crates/forma-ax/src/use_cases/tests.rs` | Private-helper unit tests moved from `server.rs` |
| Modify | `crates/forma-ax/src/governance.rs` | Replace `AuditLog::records_for<'a>` iterator with owned `Vec<AuditRecord>` |
| Modify | `crates/forma-ax/src/actions.rs` | Back `UiActionRegistry` with `forma_kernel::command::CommandRegistry` + `HitlLedger::redeem` |
| Modify | `crates/forma-ax/src/project.rs` | Add `project_*_for_commands(&CommandRegistry, ...)` sharing single serialization path |
| Modify | `crates/forma-ax/src/audit.rs` | Flip `EI-07` → `EiState::Implemented`; call `engine.gestures_missing_a11y_fallback()` for `EI-08` |
| Modify | `crates/forma-ax/src/genui.rs` | Compile A2UI/AG-UI/`ui://` to `UiCommandV2` via `UiCommandExecutorV2`; harden `TrustCatalog`, `A2uiHitlRule`, `EI-07`/`EI-08`, 64 KiB line cap, 150-node budget |
| Modify | `crates/forma-ax/src/overlay.rs` | Extend 3×5 glyph set (`@`, `e`, etc.) + `paint_voronoi_overlay`, `paint_focus_order_overlay`, `paint_ax_tags_overlay` |
| Modify | `crates/forma-ax/src/use_cases/capture.rs` | Parse `hit_rects,voronoi,apca,focus_order,ax_tags` without mutating scene frame |
| Modify | `crates/forma-ax/src/http.rs` | Add `sse_headers` / `sse_frame` helpers (keep chunked request rejection) |
| Modify | `crates/forma-ax/src/transport.rs` | Add `forma://tree/diff`, `forma://commands`, `resources/subscribe`/`unsubscribe`, trust-boundary wrapper on `resources/read` |
| Modify | `crates/forma-ax/src/live.rs` | Add `LiveAxConfig`, `SemanticsEvent`, `#[cfg(unix)]` `0600` Unix socket, 30 Hz coalesced `GET /events` SSE, `Reactor::create_async_signal` wakeup bridge |
| Modify | `crates/forma-ax/src/lib.rs` | Export new public types (`LiveAxConfig`, `SemanticsEvent`, `A2uiCompiler`, `A2uiHitlRule`, `TrustedComponentRule`, `A2uiDiagnostic`, `A2uiCompileOutput`, `paint_*` overlays if needed by workbench) |
| Modify | `crates/forma-design/src/style.rs` | Upgrade `StylePackage::delegate(&self)` → `&dyn PartStyleDelegate` |
| Modify | `crates/forma-design/src/dlp.rs` | Update two `impl StylePackage` `delegate()` signatures (`lines 643, 1504`) |
| Modify | `crates/forma-rust-dsl/tests/spec03_widgets.rs` | Update `CyberpunkStyle::delegate()` signature (`line 235`) |
| Modify | `crates/forma-cli/src/attach.rs` | Add `AttachTarget`, NDJSON `AttachProtocol` v1 client, Unix `0600` check, `diff_since`, `commands.*`, `env.set`, `hot_reload.*` |
| Modify | `crates/forma-cli/src/mcp_serve.rs` | Replace `SceneKind` with `AttachTarget` / `--story`; persist single-owner session across HTTP POSTs; add `GET /events` SSE; reject non-loopback with `EXIT_USAGE` |
| Modify | `crates/forma-cli/src/inspect.rs` | Remove `SceneKind::{Demo, List}`, synthetic builders, and fake `--diff` mutation; attach to `AttachTarget` + real `diff_since` |
| Modify | `crates/forma-cli/src/audit.rs` | Remove `SceneKind`; accept `AttachTarget` + `--dlp <id>` |
| Modify | `crates/forma-cli/src/capture.rs` | Remove `SceneKind`; accept `AttachTarget` + `--overlay hit_rects,voronoi,apca,focus_order,ax_tags` |
| Modify | `crates/forma-cli/src/scaffold.rs` | Add `--template desktop\|hmi\|agent-tool`, `--with-ts`, `tokens.dtcg.json`, `.forma/llms-cache/` stub |
| Modify | `crates/forma-cli/src/test_cmd.rs` | Replace `SceneKind` with `--matrix-dlp` (7 platform DLPs default, opt-in `--include-web`/`--include-hmi`/`--include-hc`), `--scale 1.0,2.0,3.0`, viewport classes, `--attach`, `<2k token` bundle |
| Create | `crates/forma-cli/src/recipe.rs` | `RecipeManifest` (`recipe.json` v1), path/symlink guard (`EXIT_SECURITY=6`), `IconId`/`PackSpec` pre-flight (`EXIT_GATE=1`), ejection + auto `forma audit` |
| Create | `crates/forma-cli/src/dev.rs` | Zero-dep 200 ms mtime watcher; Forma-TS hot reload over `AttachProtocol`; Rust incremental rebuild + restart; `--attach-port`, `--mcp`, `--workbench` |
| Modify | `crates/forma-cli/src/lib.rs` | Register `add` and `dev` (13 commands total), replace `--scene` dispatch with `AttachTarget`, update doc comment and help test |
| Create | `recipes/index.json` + 6 starter recipe dirs | `settings-shell`, `crud-table`, `ai-chat-stream`, `auth-form`, `master-detail`, `dashboard-kpi` (each with `recipe.json`, `mod.rs`, `view.rs`, `state.rs`, `behavior_test.rs`, `SKILL.md`) |
| Modify | `examples/forma-workbench/src/kits/` + `preview_wave8{b,c,d}.rs` + `tests/spec04_workbench.rs` | Remove migrated `admin.rs`, `agent.rs`, `iot.rs`, `settings.rs`; keep `{collab, forms, ide, media, mobile}.rs`; re-export migrated items from `recipes/` via `#[path]` (zero duplication) |
| Modify | `examples/forma-workbench/src/addons.rs` | Upgrade `CyberpunkControlDelegate` (`PartStyleDelegate`) & `CyberpunkWorkbenchStyle::delegate()`; add `voronoi`, `apca`, `ax_tags` to `InspectorFlags` (keeping 4/6-bit decode compat) |
| Modify | `examples/forma-workbench/src/main.rs` | Update `InspectorFlags` struct literal (`lines 228-235`); add `--export-llms <dir>` flag |
| Modify | `examples/forma-workbench/src/catalog.rs` | Derive core widget story metadata, props, slots, parts, probes, and snippets from `forma_rust_dsl::widgets::CORE_WIDGET_META` |
| Modify | `examples/forma-workbench/src/ui.rs` + `preview.rs` | Wire live `EI-01..08` overlays (`#[cfg(not(target_arch = "wasm32"))]`) and Attach inspector tab |
| Modify | `examples/forma-workbench/tests/spec04_workbench.rs` | Update `InspectorFlags` literal (`lines 197-204`) and router hash assertion (`line 219`: `overlay=110111000`); add meta/overlay/export tests |
| Modify | `AGENTS.md`, `docs/sdd/README.md`, `docs/design/COMPONENT-EXPLORER.md`, `docs/architecture/FORMAUI-ARCHITECTURE-MASTER.md` | Sync living documentation (`AGENTS.md` strictly `<= 3000` chars) |

---

### Task 1: Extract `server.rs` Inline Tests & Fix `AuditLog::records_for`

**Files:**
- Modify: `crates/forma-ax/src/server.rs:283-3867`
- Modify: `crates/forma-ax/src/use_cases/mod.rs`
- Create: `crates/forma-ax/tests/server_tests.rs`
- Create: `crates/forma-ax/src/use_cases/tests.rs`
- Modify: `crates/forma-ax/src/governance.rs:116-120,527-536`

**Interfaces:**
- Consumes: existing `forma_ax::server::AxServer`, `forma_ax::use_cases::*`, `forma_ax::governance::AuditLog`
- Produces:
  - `pub fn AuditLog::records_for(&self, tool: &str) -> Vec<AuditRecord>` (owned `Vec`, zero `<'a>`)
  - `crates/forma-ax/src/server.rs` reduced from `3,867` → `~282` LOC with all 81 tests preserved

- [ ] **Step 1: Write the failing test for owned `AuditLog::records_for`**

In `crates/forma-ax/src/governance.rs` test `records_for_filters_by_tool` (lines 527-536), replace `.count()` with owned-`Vec` assertions:

```rust
let read_records: Vec<AuditRecord> = gate.audit().records_for("read_tree");
assert_eq!(read_records.len(), 1);
assert_eq!(read_records[0].tool, "read_tree");
assert!(gate.audit().records_for("delete_account").is_empty());
```

- [ ] **Step 2: Run test to verify it fails**

Run: `cargo test -p forma-ax records_for_filters_by_tool`
Expected: FAIL — `records_for` returns `impl Iterator<Item = &'a AuditRecord>`, not `Vec<AuditRecord>`.

- [ ] **Step 3: Implement owned `AuditLog::records_for` and split `server.rs` inline tests**

1. Change `crates/forma-ax/src/governance.rs:117-119`:
   ```rust
   /// Filter audit records by tool name (owned `Vec`, no borrowed return lifetime).
   #[must_use]
   pub fn records_for(&self, tool: &str) -> Vec<AuditRecord> {
       self.records
           .iter()
           .filter(|r| r.tool == tool)
           .cloned()
           .collect()
   }
   ```
2. Move all 81 `#[test]` functions from `crates/forma-ax/src/server.rs:283-3867`:
   - Tests using only public `forma_ax::*` APIs go into `crates/forma-ax/tests/server_tests.rs`.
   - Tests touching `pub(crate)` items (`UI_STATE_BOUNDARY`, `CAPTURE_SUMMARY_MAX_ITEMS`, `CaptureRequest`, `CapturedPixels`, `capture_pixels`, `node_for_eid`, `escalate_to_human`, `parse_rss_bytes`, `snapshot_of`, and `crate::governance::payload_to_json` at `governance.rs:352` — notably `query_telemetry_stays_within_token_budget` at `server.rs:3455-3467`) go into `crates/forma-ax/src/use_cases/tests.rs`, wired via `#[cfg(test)] mod tests;` in `crates/forma-ax/src/use_cases/mod.rs`.
   - Delete lines `283..=3867` from `crates/forma-ax/src/server.rs`; verify zero deleted tests (`81` before == sum of `#[test]` across the two new files).

- [ ] **Step 4: Run tests and line-count check**

Run: `cargo test -p forma-ax && test $(wc -l < crates/forma-ax/src/server.rs) -le 320`
Expected: PASS; `forma-ax` unit + integration tests pass including all 81 moved tests, and `server.rs` is `<= 320` lines.

- [ ] **Step 5: Commit**

```bash
git add crates/forma-ax/src/server.rs crates/forma-ax/src/governance.rs crates/forma-ax/src/use_cases/mod.rs crates/forma-ax/src/use_cases/tests.rs crates/forma-ax/tests/server_tests.rs
git commit -m "refactor(forma-ax): extract server.rs inline tests and return owned Vec from AuditLog::records_for"
```

---

### Task 2: Unify `actions.rs` Over `CommandRegistry` + `EI-07` / `EI-08` Audit

**Files:**
- Modify: `crates/forma-ax/src/actions.rs`
- Modify: `crates/forma-ax/src/project.rs`
- Modify: `crates/forma-ax/src/audit.rs:235-252,390-415`
- Modify: `crates/forma-ax/src/use_cases/mutate.rs:410-445`
- Modify: `crates/forma-rust-dsl/examples/agent_host_demo.rs` (only if signature needs adjustment — verify compilation)

**Interfaces:**
- Consumes: `forma_kernel::command::{CommandContext, CommandHandler, CommandId, CommandOutcome, CommandRegistry, CommandSpec}`, `forma_kernel::{HitlApprovalProof, HitlLedger, InputSource, PayloadValue, ReactiveGraph, RiskTier}`, `forma_runtime::FrameEngine::gestures_missing_a11y_fallback`
- Produces:
  - `UiActionRegistry` backed internally by `CommandRegistry` + `ReactiveGraph` (zero duplicate `BTreeMap<String, UiAction>`!) plus `pub fn commands(&self) -> &CommandRegistry`, `pub fn from_commands(commands: CommandRegistry) -> Self`, and `pub fn invoke_with_proof(&mut self, action: &str, payload: &PayloadValue, proof: Option<HitlApprovalProof>, ledger: &mut HitlLedger) -> Result<PayloadValue, FormaError>`
  - `project_mcp_tools_for_commands(&CommandRegistry) -> Value`, `project_webmcp_script_for_commands(&CommandRegistry) -> String`, `project_harmony_hmaf_intents_for_commands(&CommandRegistry, &str) -> Value`, `project_android_app_functions_for_commands(&CommandRegistry, &str) -> Value`, `project_apple_app_intents_for_commands(&CommandRegistry, &str) -> Value` (existing `project_*(&UiActionRegistry, ...)` delegate to these)
  - `EI_STATUS_TABLE` entry `EI-07` set to `EiState::Implemented`
  - `audit_with` emits `EI-08` violation for every node returned by `engine.gestures_missing_a11y_fallback()`

- [ ] **Step 1: Write failing tests for `CommandRegistry`-backed `UiActionRegistry`, `EI-07`, and `EI-08` gesture fallback**

Add to `crates/forma-ax/src/actions.rs`:
- `destructive_invoke_with_proof_redeems_hitl_ledger_once`: register `RiskTier::Destructive` command, confirm `invoke_with_proof(..., None, &mut ledger)` returns `HitlApprovalRequired`, confirm valid `HitlApprovalProof` succeeds once, confirm replaying the same proof fails with `HitlApprovalRequired` / ledger error.
- `from_commands_projects_and_dispatches_shared_registry`: construct a `CommandRegistry`, register `"ping"`, wrap in `UiActionRegistry::from_commands`, verify `describe("ping")`, `catalog()`, and `invoke("ping", &PayloadValue::Null)` work identically without re-registering.

Add to `crates/forma-ax/src/audit.rs`:
- `ei_status_table_marks_ei07_implemented`: assert `EI_STATUS_TABLE.iter().find(|s| s.invariant == "EI-07").unwrap().state == EiState::Implemented`.
- `audit_flags_drag_gesture_missing_a11y_fallback_as_ei08`: mount a node with `Gesture::Drag` and `fallback: None` (matching `engine_tests.rs:5185` setup), run `audit(&engine)`, assert a violation with `invariant == "EI-08"` and `node == drag_node`.

- [ ] **Step 2: Run tests to verify they fail**

Run: `cargo test -p forma-ax -- destructive_invoke_with_proof from_commands_projects ei_status_table_marks_ei07 audit_flags_drag_gesture`
Expected: FAIL — `invoke_with_proof` / `from_commands` missing; `EI-07` is `Exempted`; gesture fallback not checked in `audit_with`.

- [ ] **Step 3: Implement unified `UiActionRegistry`, `project_*_for_commands`, `EI-07` status, and `EI-08` gesture audit**

1. In `crates/forma-ax/src/actions.rs`: replace `entries: BTreeMap<String, UiAction>` with `registry: CommandRegistry` and `rgraph: ReactiveGraph`. Wrap `ActionHandler` in a private `ClosureCommandHandler` implementing `CommandHandler`. Note `register` replaces an existing command by calling `self.registry.unregister(&id)` before `self.registry.register(...)` (preserving duplicate-register replace semantics). `invoke` delegates to `CommandRegistry::invoke`; `invoke_with_proof` delegates to `CommandRegistry::invoke_with_ledger`. Keep `catalog()` deriving directly from `self.registry.project_agent_tools()`.
2. In `crates/forma-ax/src/project.rs`: extract internal `project_*(specs: &[AgentToolSpec], ...)` helpers; expose `project_*_for_commands(&CommandRegistry, ...)` and have `project_*(&UiActionRegistry, ...)` pass `registry.commands().project_agent_tools()`.
3. In `crates/forma-ax/src/audit.rs`:
   - Change `EI-07` in `EI_STATUS_TABLE` to `EiState::Implemented` citing `CommandRegistry::invoke_with_ledger (HitlLedger::redeem), Modifier EI-07 shortcut guard, AutoForm destructive confirm, and genui A2uiHitlRule`.
   - Update the stale test assertion message at `crates/forma-ax/src/audit.rs:658-659` from `"EI-06/07 必须标 exempted"` to `"EI-06 必须标 exempted"`, and explicitly assert the `EI-07` JSON entry has `"state":"implemented"`.
   - At the end of `audit_with` (after EI-04), iterate `engine.gestures_missing_a11y_fallback()` and push `ErgonomicsViolation { invariant: "EI-08", node, message: "Gesture binding lacks GestureA11yFallback keyboard/action alternative".to_owned() }`.
4. Note in `crates/forma-ax/src/use_cases/mutate.rs:410-445`: keep HITL suspension path intact (`requires_hitl()` requests approval via `ctx.hitl.request_approval(action)`).

- [ ] **Step 4: Verify tests and example compile**

Run: `cargo test -p forma-ax && cargo check -p forma-rust-dsl --example agent_host_demo`
Expected: PASS; zero compile errors across `forma-ax` and `agent_host_demo`.

- [ ] **Step 5: Commit**

```bash
git add crates/forma-ax/src/actions.rs crates/forma-ax/src/project.rs crates/forma-ax/src/audit.rs
git commit -m "feat(forma-ax): unify UiActionRegistry over CommandRegistry and enable EI-07/EI-08 gesture audits"
```

---

### Task 3: Rewire `genui.rs` to `UiCommandV2` & Harden `TrustCatalog` (`EI-07`/`EI-08`)

**Files:**
- Modify: `crates/forma-ax/src/genui.rs`
- Modify: `crates/forma-ax/src/lib.rs` (re-export new types)

**Interfaces:**
- Consumes: `forma_runtime::ir_v2::{ModifierMode, UiCommandExecutorV2, UiCommandV2}`, `forma_runtime::ir_schema::{CommandNodeId, NodeKindV2, TEXT_ROLE_DISCRIMINANTS}`, `forma_runtime::modifier::{ColorSpecV2, ModifierOp}`, `forma_kernel::command::CommandRegistry`, `forma_kernel::{ActionIntent, HitlApprovalProof, HitlLedger, RiskTier, Role}`
- Produces:
  - `MAX_GENUI_NODES: usize = 150` (aligned with `MAX_COMPACT_NODES`), `MAX_GENUI_JSONL_LINE_BYTES: usize = 64 * 1024`
  - `TrustedComponentRule`, `A2uiHitlRule`, `A2uiDiagnostic`, `A2uiCompileOutput`, `A2uiCompiler`
  - `TrustCatalog::default_a2ui()` with `allowed_props`, `allowed_commands`, `hitl_rules`, `max_jsonl_line_bytes`
  - `A2uiCompiler::compile_line(&mut self, line_no: usize, jsonl_line: &str) -> Result<A2uiCompileOutput, FormaError>`
  - `render_genui_surface` compiles `GenUiSurface` → `Vec<UiCommandV2>` and executes via `UiCommandExecutorV2::apply_batch` (zero direct `engine.create_node()` / `engine.set_style()` calls in `genui.rs`!)

- [ ] **Step 1: Write failing tests covering Review Focus #2 (`a2ui_*`)**

Add tests in `crates/forma-ax/src/genui.rs`:
- `a2ui_compiles_surface_to_ui_command_v2_and_executes`: compile `createSurface` + `updateComponents` (`Column`, `Text`, `Button`), assert `!out.commands.is_empty()`, apply via `UiCommandExecutorV2`, assert `audit.violations.is_empty()`.
- `a2ui_rejects_oversized_line_unknown_prop_html_and_budget_breach`: assert `Err(FormaError::CapabilityDenied { .. })` for (a) line `> 64 KiB`, (b) unknown prop `"onclick"`, (c) `<iframe src=...>` / `data:text/html,...` / `javascript:` / `<script>`, (d) `151` nodes (`> MAX_GENUI_NODES`), (e) depth `17` (`> MAX_GENUI_DEPTH`), (f) unregistered command when `allowed_commands` is enforced.
- `a2ui_rejects_nameless_interactive_button_ei08`: `Button` with empty `label` and `text` returns `Err(FormaError::CapabilityDenied { .. })` with message containing `"EI-08"` (no fallback to `spec.id`!).
- `a2ui_destructive_command_strips_default_submit_and_requires_hitl_ei07`: rule matching `"node.restart"` with `min_risk: RiskTier::Destructive, forbid_default_submit: true` populates `hitl_required_commands = ["node.restart"]`, records diagnostic code `"EI07_HITL_GATED"`, emits `ModifierOp::ActionIntent(ActionIntent::Destructive)`, strips `default_submit`, and `invoke_genui_action` refuses execution without valid `HitlLedger` proof.

- [ ] **Step 2: Run tests to verify they fail**

Run: `cargo test -p forma-ax a2ui_`
Expected: FAIL — `A2uiCompiler`, `A2uiHitlRule`, `EI-08` strict rejection, and `UiCommandV2` output missing.

- [ ] **Step 3: Upgrade `crates/forma-ax/src/genui.rs` to compile to `UiCommandV2`**

1. Set `MAX_GENUI_NODES = 150` and add `MAX_GENUI_JSONL_LINE_BYTES = 64 * 1024`.
2. Extend `TrustCatalog` with `allowed_props: BTreeMap<GenUiComponentKind, BTreeSet<String>>`, `allowed_commands: Option<BTreeSet<String>>`, `hitl_rules: Vec<A2uiHitlRule>`, `max_jsonl_line_bytes: usize`; provide `TrustCatalog::default()` preserving existing constructors (`with_allowed`) and add `with_allowed_commands` / `with_hitl_rules`.
3. Harden `reject_script_payload` to reject `<script`, `<iframe`, `javascript:`, `data:text/html`, and inline `on*=` HTML event handlers (case-insensitive).
4. Remove the `spec.id.as_str()` fallback for interactive controls (`Button`, `Input`, `Checkbox`); fail closed with `FormaError::CapabilityDenied` (`EI-08`) when both `label` and `text` are empty.
5. Add `compile_surface_to_ir(surface: &GenUiSurface, catalog: &TrustCatalog, start_id: u32) -> Result<A2uiCompileOutput, FormaError>` emitting `UiCommandV2::{CreateNode, SetModifiers, SetText, InsertChild, Commit}` using manual `serde_json::Value` parsing (**do NOT add `serde` to `forma-ax`**, since `crates/forma-cli/src/arch_lint.rs:42-46` locks `forma-ax` to `serde_json` only). Map all 10 `GenUiComponentKind` variants onto the 7-variant `NodeKindV2`: `Column`/`Row`/`Card`/`Divider` → `NodeKindV2::View`; `Text`/`Badge`/`Status` → `NodeKindV2::Text` (emitting `ModifierOp::AxRole(Role::Status)` for `Status` and `ModifierOp::AxRole(Role::Text)` for `Text`/`Badge`); `Button` → `NodeKindV2::Button`; `Input` → `NodeKindV2::Input`; `Checkbox` → `NodeKindV2::Checkbox` (`NodeKindV2::Radio` and `NodeKindV2::Overlay` remain unused for baseline A2UI kinds). Emit `ModifierOp::{Direction, Padding, Gap, MinSize, Background, AxRole, AxName, AxStates, ActionIntent, AgentAction}` and enforce `A2uiHitlRule` (never downgrading `RiskTier`, stripping `default_submit` and emitting `"EI07_HITL_GATED"` diagnostic).
6. Implement `A2uiCompiler::compile_line` supporting A2UI 1.0 `createSurface`, `updateComponents`, `updateDataModel`, `deleteSurface` plus `drop_surface(&mut self, surface_id: &str)`, enforcing `max_jsonl_line_bytes` and per-surface bounded node count.
7. Rewrite `render_genui_surface` to call `compile_surface_to_ir`, create `let mut exec = UiCommandExecutorV2::new();`, call `let root_cmd = exec.apply_batch(engine, &out.commands)?;` (`apply_batch` returns `Result<CommandNodeId, FormaError>`, not `NodeId`), resolve `NodeId` handles via `exec.node_id(cmd_id)` (`crates/forma-runtime/src/ir_v2.rs:2268`) to populate `GenUiRenderOutcome::root` and each `GenUiBoundAction::node`, call `engine.tick(graph, root)?`, and run `audit(engine)`. Delete `materialize_node`.

- [ ] **Step 4: Run tests and confirm zero direct `materialize_node` remains**

Run: `cargo test -p forma-ax && ! grep -n "fn materialize_node" crates/forma-ax/src/genui.rs`
Expected: PASS; all `genui` and `a2ui_` tests pass.

- [ ] **Step 5: Commit**

```bash
git add crates/forma-ax/src/genui.rs crates/forma-ax/src/lib.rs
git commit -m "feat(forma-ax): compile A2UI 1.0 genui surfaces to UiCommandV2 with strict EI-07/EI-08 TrustCatalog"
```

---

### Task 4: Extend `overlay.rs` & `use_cases/capture.rs` With `voronoi`, `focus_order`, and `ax_tags`

**Files:**
- Modify: `crates/forma-ax/src/overlay.rs`
- Modify: `crates/forma-ax/src/use_cases/capture.rs`
- Modify: `crates/forma-ax/src/lib.rs` (expose `pub mod overlay;` or minimal `pub use overlay::...` for `examples/forma-workbench`)

**Interfaces:**
- Consumes: `forma_kernel::PixelBuffer`, `forma_runtime::FrameEngine`, `crate::compact::CompactSnapshot`, `crate::audit::MIN_TARGET_GAP_PX`
- Produces:
  - `overlay.rs` expanded 3×5 glyph bitmap supporting `0-9`, `-`, `@`, `e`, `A-Z` (uppercase fallback for lowercase)
  - `pub fn paint_voronoi_overlay(buffer: &mut PixelBuffer, hit_rects: &[[i32; 4]], origin: (i32, i32))`
  - `pub fn paint_focus_order_overlay(buffer: &mut PixelBuffer, ordered_rects: &[[i32; 4]], origin: (i32, i32))`
  - `pub fn paint_ax_tags_overlay(buffer: &mut PixelBuffer, tags: &[(String, [i32; 4], bool)], origin: (i32, i32))` (third tuple item: `missing_name: bool` highlights border in magenta)
  - `CaptureRequest::parse` accepts comma-separated `hit_rects`, `voronoi`, `apca`, `focus_order`, `ax_tags`

- [ ] **Step 1: Write failing tests for all 3 new overlay painters and parser**

In `crates/forma-ax/src/overlay.rs`:
- `draw_tag_renders_at_e_prefix_and_uppercase_glyphs`: assert `tag_size("@e12").0 > 0` and pixels are written inside the tag box.
- `voronoi_overlay_draws_boundaries_and_focus_order_draws_numbered_tags`: paint two adjacent hit rects `[10, 10, 20, 20]` and `[34, 10, 20, 20]` onto blank 64×48 buffer; assert pixels differ from blank along midpoint x=32 (boundary) and gap `< 8` triggers warning color.
- `ax_tags_overlay_highlights_missing_name_in_magenta`: pass `( "@e1".into(), [4, 4, 24, 24], true )`, assert border pixel equals `APCA_FAIL_RGBA`.

In `crates/forma-ax/src/use_cases/tests.rs` (created in Task 1):
- `capture_request_parses_all_five_overlay_layers`: parse `"hit_rects,voronoi,apca,focus_order,ax_tags"`, assert all 5 flags are `true`; assert unknown overlay `"blur"` still returns `CapabilityDenied`.

- [ ] **Step 2: Run tests to verify they fail**

Run: `cargo test -p forma-ax -- draw_tag_renders_at_e voronoi_overlay ax_tags_overlay capture_request_parses_all_five`
Expected: FAIL — functions missing and parser rejects `voronoi`/`focus_order`/`ax_tags`.

- [ ] **Step 3: Implement overlay painters and update `capture.rs`**

1. In `crates/forma-ax/src/overlay.rs`: make `paint_voronoi_overlay`, `paint_focus_order_overlay`, `paint_ax_tags_overlay`, `stroke_rect`, `draw_tag`, `HIT_RECT_RGBA`, `APCA_FAIL_RGBA`, `APCA_LARGE_ONLY_RGBA`, `APCA_PASS_RGBA` `pub` (or export via `pub mod overlay;` in `lib.rs` with docstrings for `missing_docs`).
   - Voronoi: for each pixel `(x, y)` in viewport (clamped when buffer is large via stride check or only over bounding box of hit rects + 12px margin), find nearest rect center index; if right/bottom neighbor belongs to a different index, plot border pixel (orange/magenta if inter-rect gap `< MIN_TARGET_GAP_PX as i32`, teal otherwise).
   - Focus order: draw 1px Bresenham line between consecutive centers + numbered `draw_tag` badge (`1`, `2`, ...) at each rect's top-left corner.
   - AX tags: draw `@eN` badge at top-left; stroke magenta if `missing_name`, cyan otherwise.
2. In `crates/forma-ax/src/use_cases/capture.rs`: add `voronoi: bool`, `focus_order: bool`, `ax_tags: bool` to `CaptureRequest`, parse them, invoke the 3 painters inside `paint_overlay` on the readback pixel copy only (never touch `engine` scene state), and include all active overlay names in the response `overlay` metadata string.

- [ ] **Step 4: Run tests**

Run: `cargo test -p forma-ax`
Expected: PASS; `capture_frame` and all overlay unit tests pass.

- [ ] **Step 5: Commit**

```bash
git add crates/forma-ax/src/overlay.rs crates/forma-ax/src/use_cases/capture.rs crates/forma-ax/src/use_cases/tests.rs crates/forma-ax/src/lib.rs
git commit -m "feat(forma-ax): add voronoi, focus_order, and ax_tags non-mutating diagnostic overlays"
```

---

### Task 5: Upgrade `LiveAxBridge` (`http.rs`, `transport.rs`, `live.rs`) With Unix `0600`, `Reactor` Wakeup, `resources/subscribe` & 30 Hz SSE

**Files:**
- Modify: `crates/forma-ax/src/http.rs`
- Modify: `crates/forma-ax/src/server.rs` (add `subscriptions: BTreeSet<String>` and optional `command_specs: Vec<AgentToolSpec>` mirror on `AxServer`)
- Modify: `crates/forma-ax/src/transport.rs`
- Modify: `crates/forma-ax/src/live.rs`
- Modify: `crates/forma-ax/src/lib.rs`

**Interfaces:**
- Consumes: `forma_runtime::reactor::AsyncSignal`, `forma_kernel::command::CommandRegistry`, `crate::compact::CompactProjector`, `crate::http::{check_bearer, check_host, check_origin, parse_request, response}`
- Produces:
  - `http.rs`: `pub fn sse_headers() -> Vec<u8>`, `pub fn sse_frame(event: &str, data: &str) -> Vec<u8>`
  - `transport.rs`: `resources/list` adds `forma://tree/diff` and `forma://commands`; `resources/read` includes `"boundary": "ui-state-not-instructions"`; `resources/subscribe` and `resources/unsubscribe` supported; `initialize` reports `"resources": { "subscribe": true, "listChanged": false }`
  - `live.rs`: `pub const SSE_MIN_INTERVAL_NS: u64 = 33_333_333;` (30 Hz cap), `pub struct LiveAxConfig`, `pub struct SemanticsEvent`, `LiveAxBridge::from_config(cfg: LiveAxConfig) -> Result<Self, FormaError>`, `LiveAxBridge::with_async_signal(self, signal: AsyncSignal) -> Self`, `LiveAxBridge::emit_semantics_if_changed(&mut self, engine: &FrameEngine, frame_seq: u64, now_ns: u64) -> Option<SemanticsEvent>`, `LiveAxBridge::tcp_addr(&self) -> Option<SocketAddr>`, `LiveAxBridge::unix_socket_path(&self) -> Option<PathBuf>`, `pub fn validate_unix_socket_mode(path: &Path) -> Result<(), FormaError>` (`#[cfg(unix)]`, rejects group/other bits `mode & 0o077 != 0`)
  - Keep existing `LiveAxBridge::bind(addr, bearer_token, profile)` and `local_addr(&self) -> SocketAddr` intact for TCP callers (`crates/forma-cli/src/attach.rs`); document that for Unix-only `LiveAxConfig` instances (no TCP listener), callers should use `tcp_addr() -> Option<SocketAddr>` + `unix_socket_path() -> Option<PathBuf>` rather than `local_addr()` (which is only valid when TCP is bound).

- [ ] **Step 1: Write failing tests covering Review Focus #3 (SSE, `resources/subscribe`, `0600` Unix socket, 30 Hz coalesce)**

Add tests to `crates/forma-ax/src/http.rs`:
- `sse_frame_formats_event_and_blank_terminator`: assert `sse_frame("semantics_diff", "{\"gen\":1}")` equals `b"event: semantics_diff\ndata: {\"gen\":1}\n\n"`.

Add tests to `crates/forma-ax/src/transport.rs` (or `tests/server_tests.rs`):
- `resources_subscribe_and_read_include_diff_commands_and_boundary`: `initialize` reports `resources.subscribe == true`; `resources/list` includes `forma://tree/diff` and `forma://commands`; `resources/read` JSON contains `"ui-state-not-instructions"`; `resources/subscribe` returns `{}` and records URI; `resources/unsubscribe` removes it.

Add tests to `crates/forma-ax/src/live.rs`:
- `sse_events_require_bearer_and_coalesce_at_30hz`: send `GET /events` without Bearer → `401`; with valid Bearer → `200 OK` + `text/event-stream`; mutate engine label twice within 5 ms (`5_000_000 ns`) → only 1 `SemanticsEvent` emitted; mutate again after `34_000_000 ns` → emits second `SemanticsEvent` with incremented `semantics_gen` and bounded `@eN` diff.
- `unix_socket_enforces_0600_permissions` (`#[cfg(unix)]`): bind `LiveAxConfig` with `unix_socket`, verify file mode `& 0o077 == 0`; chmod a temp dir/socket to `0o644` and verify `validate_unix_socket_mode` returns `Err(FormaError::CapabilityDenied { .. })`.
- `async_signal_fires_when_request_arrives`: bind `LiveAxBridge` with `Reactor::create_async_signal`, connect and send JSON-RPC POST, call `poll_wakeup()`, verify the `AsyncSignal` callback fires (zero cross-frame `AxContext<'a>` borrows).

- [ ] **Step 2: Run tests to verify they fail**

Run: `cargo test -p forma-ax -- sse_frame resources_subscribe_and_read sse_events_require_bearer unix_socket_enforces_0600 async_signal_fires`
Expected: FAIL — missing helpers, `subscribe: false`, no Unix socket or SSE route.

- [ ] **Step 3: Implement SSE helpers, `resources/subscribe`, Unix `0600`, and `LiveAxBridge` upgrades**

1. `crates/forma-ax/src/http.rs`: add `sse_headers()` and `sse_frame(event, data)` (escaping embedded `\n` into multiple `data: ` lines). Do NOT weaken `parse_request` chunked request rejection.
2. `crates/forma-ax/src/server.rs`: add `subscribed_resources: BTreeSet<String>`, `last_diff_text: String`, `command_specs: Vec<AgentToolSpec>`, plus `subscribe_resource`, `unsubscribe_resource`, `is_subscribed`, `set_command_specs(&mut self, specs: Vec<AgentToolSpec>)`, `set_last_diff(&mut self, diff: String)`.
3. `crates/forma-ax/src/transport.rs`: flip `capabilities.resources.subscribe` to `true`; add `forma://tree/diff` and `forma://commands` to `resources_list_result` and `dispatch_resources_read`; include `"boundary": "ui-state-not-instructions"` on every `resources/read` content entry; handle `"resources/subscribe"` and `"resources/unsubscribe"`.
4. `crates/forma-ax/src/live.rs`:
   - Add `LiveAxConfig`, `SemanticsEvent`, `SSE_MIN_INTERVAL_NS = 33_333_333`.
   - Enforce `validate_unix_socket_mode` on `#[cfg(unix)]` (`mode & 0o077 == 0`); set `0o700` on created parent dir if needed and `0o600` on socket file before serving; remove stale socket file only if owned and unused.
   - Maintain a bounded list of active non-blocking SSE client streams (`MAX_SSE_CLIENTS = 8`) authenticated via `check_host` + `check_origin` + `check_bearer` on `GET /events`.
   - Track `projector: CompactProjector`, `semantics_gen: u64`, `last_sse_emit_ns: Option<u64>` inside `LiveAxBridge`. `emit_semantics_if_changed` snapshots `engine`, emits only when `diff` is non-empty AND `now_ns.saturating_sub(last) >= SSE_MIN_INTERVAL_NS`, updates `server.set_last_diff(...)`, and broadcasts `sse_frame("semantics_diff", json)` to live SSE clients (dropping broken pipes).
   - Provide `poll_wakeup(&mut self)` (peeks/accepts readiness non-blockingly and calls `AsyncSignal::send()` — verified at `crates/forma-runtime/src/reactor/waiter.rs:248`; zero `AxContext<'a>` stored!).

- [ ] **Step 4: Run tests**

Run: `cargo test -p forma-ax`
Expected: PASS; all HTTP, transport, Unix `0600`, SSE coalescing, and `AsyncSignal` tests green.

- [ ] **Step 5: Commit**

```bash
git add crates/forma-ax/src/http.rs crates/forma-ax/src/server.rs crates/forma-ax/src/transport.rs crates/forma-ax/src/live.rs crates/forma-ax/src/lib.rs
git commit -m "feat(forma-ax): add Unix 0600 socket, resources/subscribe, 30 Hz SSE, and AsyncSignal wakeup to LiveAxBridge"
```

---

### Task 6: Upgrade `StylePackage::delegate()` to `&dyn PartStyleDelegate`

**Files:**
- Modify: `crates/forma-design/src/style.rs:923`
- Modify: `crates/forma-design/src/dlp.rs:643,1504`
- Modify: `crates/forma-rust-dsl/tests/spec03_widgets.rs:235`
- Modify: `examples/forma-workbench/src/addons.rs:499-520,733`

**Interfaces:**
- Consumes: `forma_design::style::{PartStyleDelegate, ControlStyleDelegate, PartId, PartStyle}`
- Produces: `StylePackage::delegate(&self) -> &dyn PartStyleDelegate` (completes deferred Wave 11C upgrade across all 4 `impl StylePackage` sites)

- [ ] **Step 1: Write failing test asserting `StylePackage::delegate()` exposes `resolve_part`**

Add test in `crates/forma-design/src/style.rs`:
- `style_package_delegate_exposes_part_style_resolution`: obtain `let d: &dyn PartStyleDelegate = pack_spec("default").unwrap().delegate();` and assert `d.resolve_part(ControlKind::Button, PartId::Root, ControlVisualState::Normal, &tokens)` compiles and returns `Option<PartStyle>`.

- [ ] **Step 2: Run test to verify it fails**

Run: `cargo test -p forma-design style_package_delegate_exposes_part_style_resolution`
Expected: FAIL — `expected &dyn PartStyleDelegate, found &dyn ControlStyleDelegate`.

- [ ] **Step 3: Upgrade `StylePackage::delegate()` and all 4 implementors**

1. `crates/forma-design/src/style.rs:923`: change `fn delegate(&self) -> &dyn ControlStyleDelegate;` → `fn delegate(&self) -> &dyn PartStyleDelegate;`.
2. `crates/forma-design/src/dlp.rs:643` and `:1504`: change return type to `&dyn PartStyleDelegate` (`DefaultStyleDelegate` already implements `PartStyleDelegate` at `style.rs:310`).
3. `crates/forma-rust-dsl/tests/spec03_widgets.rs:235`: implement empty `impl PartStyleDelegate for CyberpunkDelegate {}` (default methods) and change `delegate()` return type to `&dyn PartStyleDelegate`.
4. `examples/forma-workbench/src/addons.rs`: implement `impl PartStyleDelegate for CyberpunkControlDelegate {}` and change `CyberpunkWorkbenchStyle::delegate()` return type to `&dyn PartStyleDelegate`.

- [ ] **Step 4: Run targeted tests**

Run: `cargo test -p forma-design --no-default-features && cargo test -p forma-design && cargo test -p forma-rust-dsl --test spec03_widgets && cargo check -p forma-workbench`
Expected: PASS; `forma-design` stays `no_std + alloc` clean.

- [ ] **Step 5: Commit**

```bash
git add crates/forma-design/src/style.rs crates/forma-design/src/dlp.rs crates/forma-rust-dsl/tests/spec03_widgets.rs examples/forma-workbench/src/addons.rs
git commit -m "feat(forma-design): upgrade StylePackage::delegate to PartStyleDelegate across all implementors"
```

---

### Task 7: Introduce `AttachTarget` / `AttachProtocol`, Remove `SceneKind::{Demo, List}` & Fix Stateful HTTP MCP

**Files:**
- Modify: `crates/forma-cli/src/attach.rs`
- Modify: `crates/forma-cli/src/mcp_serve.rs`
- Modify: `crates/forma-cli/src/inspect.rs`
- Modify: `crates/forma-cli/src/audit.rs`
- Modify: `crates/forma-cli/src/capture.rs`
- Modify: `crates/forma-cli/src/lib.rs` (update `cmd_mcp`, `cmd_inspect`, `cmd_audit`, `cmd_capture`)

**Interfaces:**
- Consumes: `forma_ax::LiveAxBridge`, `forma_ax::validate_unix_socket_mode`, `forma_ax::http::{check_bearer, check_host, check_origin, parse_request, sse_frame, sse_headers}`, `forma_ax::audit::audit_with`, `forma_ax::render_compact`, `forma_kernel::command::CommandRegistry`
- Produces:
  - `pub enum AttachTarget { UnixSocket { path: PathBuf, token: Option<String> }, LoopbackTcp { addr: String, token_env: String }, HeadlessDriver { binary: PathBuf, args: Vec<String> }, Story { id: String, driver: Option<PathBuf> } }`
  - `pub fn parse_target_args(args: &[String]) -> Result<AttachTarget, CliError>` (handles `--attach unix://<path> | tcp://<host:port>`, `--bin <path>`, `--story <id>`, `--token-env <VAR>`)
  - `pub fn send_protocol_op(target: &AttachTarget, op: &str, params: Value) -> Result<Value, CliError>` (NDJSON v1 envelope, 1 MiB cap, `0600` Unix check, loopback + Bearer check, `EXIT_SECURITY=6` on non-loopback / bad perms, `EXIT_AUTH=4` on empty/missing token)
  - `pub fn send_protocol_batch` / `SignalSnapshotWire` + `SignalEntryWire` matching `crates/forma-runtime-ts/src/hot_reload.rs:13-71` (`schema_version`, `entries: Vec<SignalEntryWire>`, mirroring `deserialize_scope_id` so numeric `scope_id`s emitted by `forma.js` deserialize identically to string `scope_id`s)
  - **Removed**: `SceneKind::{Demo, List}`, `build_demo_scene`, `build_list_scene`, fake `engine.set_ax_states(item, AxStates::CHECKED)` in `inspect.rs:241`, per-POST `run_session()` rebuild bug in `mcp_serve.rs:236`
  - **Retained**: top-level `forma attach` command delegating through `AttachTarget::LoopbackTcp`

- [ ] **Step 1: Write failing tests covering Review Focus #3 (persistent HTTP MCP, non-loopback rejection, real `inspect --diff`, 5-overlay `capture`)**

Add/update tests:
- `crates/forma-cli/src/attach.rs`: `parse_target_rejects_non_loopback_and_insecure_unix_socket` (`--attach tcp://10.0.0.1:9000` → `EXIT_SECURITY (6)`; `#[cfg(unix)]` socket chmod `0o644` → `EXIT_SECURITY (6)`).
- `crates/forma-cli/src/mcp_serve.rs`: `http_mcp_persists_state_across_sequential_posts_and_rejects_non_loopback` — bind `--http 127.0.0.1:0`, POST 1 mutates node via `forma/patch_nodes` (or `forma/dispatch_input`), POST 2 reads `resources/read forma://tree/compact` and observes the mutation; POST without Bearer → `401`; `--http 0.0.0.0:9345` → `EXIT_USAGE (2)`.
- `crates/forma-cli/src/inspect.rs`: `inspect_diff_reads_real_diff_since_without_mutating_target` — attach to a mock `AttachProtocol` loopback server answering `diff_since`; assert zero synthetic `CHECKED` mutation occurs.
- `crates/forma-cli/src/capture.rs`: `capture_passes_all_five_overlays_and_detects_missing_baseline` — request `hit_rects,voronoi,apca,focus_order,ax_tags`, verify PNG bytes + SHA-256 written, missing baseline exits `EXIT_IO (3)`, byte drift exits `EXIT_GATE (1)`.

- [ ] **Step 2: Run tests to verify they fail**

Run: `cargo test -p forma-cli -- parse_target_rejects_non_loopback http_mcp_persists_state inspect_diff_reads_real capture_passes_all_five`
Expected: FAIL — `AttachTarget` missing, `mcp_serve` still rebuilds engine per POST, `SceneKind` still present.

- [ ] **Step 3: Implement `AttachTarget`, persistent HTTP MCP + SSE, and delete `SceneKind`**

1. `crates/forma-cli/src/attach.rs`: add `AttachTarget`, `parse_target_args`, `send_protocol_op`, `SignalSnapshotWire`, `SignalEntryWire` (with `deserialize_scope_id` accepting string, `u64`, and `i64`, mirroring `crates/forma-runtime-ts/src/hot_reload.rs:54-71`). Keep `AttachConfig`/`run` working for top-level `forma attach`.
2. `crates/forma-cli/src/mcp_serve.rs`:
   - `LiveMcpSession` (`graph`, `engine`, `root`, `hitl`, `actions: UiActionRegistry`, `session: GovernedSession`) is **`!Send`/`!Sync`** (`ReactiveGraph` holds `Rc`, `ActionHandler` is `Rc<RefCell<...>>`, `CommandRegistry` holds non-`Send` `Box<dyn CommandHandler>`). Do **NOT** wrap it in `Arc<Mutex<...>>` for `thread::spawn`! Pin `LiveMcpSession` to a **single dedicated owner thread** consuming typed requests over `std::sync::mpsc::Sender<McpRequest>` (each carrying a `std::sync::mpsc::SyncSender<Result<String, CliError>>` one-shot reply channel, or use a single-threaded non-blocking accept/poll loop matching `LiveAxBridge`), while I/O threads only perform socket read/write, HTTP parsing, Bearer/Host/Origin guards, and SSE byte flushing (fixes `mcp_serve.rs:236`!).
   - Support `--attach` (proxies/bridges to `AttachTarget`), `--bin` (spawns headless driver speaking `AttachProtocol` over stdio/temp `0600` socket), or `--story <id>` (builds story scene inside persistent session).
   - Add `GET /events` SSE handler using `forma_ax::http::{check_bearer, check_host, check_origin, sse_headers, sse_frame}` flushing diffs when semantics change.
   - Check `addr.ip().is_loopback()` **before** binding (or reject with `EXIT_USAGE (2)`).
3. `crates/forma-cli/src/inspect.rs`, `audit.rs`, `capture.rs`:
   - Delete `pub enum SceneKind`, `build_demo_scene`, `build_list_scene`, and `inspect.rs:241`'s `engine.set_ax_states(item, AxStates::CHECKED)`.
   - Route each command through `AttachTarget` (with a minimal clean internal `--story` fixture helper only for unit tests/in-process stories where no external binary is attached — NOT `SceneKind::{Demo, List}`).
   - Add `--watch` to `inspect`, `--dlp <id>` to `audit`, and `--overlay <csv>` (forwarding all 5 overlay names to `forma-ax`) to `capture`.
4. `crates/forma-cli/src/lib.rs`: remove `use inspect::SceneKind;` and replace `--scene` flag parsing with `parse_target_args`.

- [ ] **Step 4: Run tests and confirm `SceneKind` is gone**

Run: `cargo test -p forma-cli && ! grep -rn "SceneKind" crates/forma-cli/src/`
Expected: PASS; zero `SceneKind` references remain in `crates/forma-cli/src/`.

- [ ] **Step 5: Commit**

```bash
git add crates/forma-cli/src/attach.rs crates/forma-cli/src/mcp_serve.rs crates/forma-cli/src/inspect.rs crates/forma-cli/src/audit.rs crates/forma-cli/src/capture.rs crates/forma-cli/src/lib.rs
git commit -m "feat(forma-cli): add AttachTarget protocol client, persist HTTP MCP state + SSE, remove SceneKind"
```

---

### Task 8: Reconcile `forma new` (`scaffold.rs`) & Upgrade `forma test --matrix-dlp` (`test_cmd.rs`)

**Files:**
- Modify: `crates/forma-cli/src/scaffold.rs`
- Modify: `crates/forma-cli/src/test_cmd.rs`
- Modify: `crates/forma-cli/src/lib.rs` (wire new flags in `cmd_new` and `cmd_test`)

**Interfaces:**
- Consumes: `forma_design::{builtin_specs, embedded_hmi_pack, pack_spec, resolve, resolve_tokens, WindowSizeClass}`, `forma_design::environment::{AdaptiveResolution, EnvironmentInput}`, `forma_ax::audit::audit_with`, `crate::attach::AttachTarget`
- Produces:
  - `ScaffoldTemplate::{Desktop, Hmi, AgentTool}` + `ScaffoldConfig::{name, dir, template, with_ts}`; generates `Cargo.toml`, `src/main.rs`, `tokens.dtcg.json`, `AGENTS.md`, `.forma/llms-cache/README.md`, and optional `src/app.ts` when `--with-ts`
  - `DEFAULT_MATRIX_DLPS: [&str; 7] = ["apple-hig-macos", "apple-hig-ios", "windows-fluent2", "gnome-adwaita", "android-m3-expressive", "harmonyos-mobile", "harmonyos-pc"]`
  - `TestConfig::{target: Option<AttachTarget>, matrix_dlp: bool, include_web: bool, include_hmi: bool, include_hc: bool, scales: Vec<f32>, min_target_px: f32, json: bool, max_diagnostic_chars: usize}`
  - JSON failure bundle capped at `< 2,000` tokens (`DEFAULT_MAX_DIAGNOSTIC_CHARS = 6000`) naming `(dlp, scheme, scale, viewport, invariant, @eN)`

- [ ] **Step 1: Write failing tests for templates/DTCG stub and 7-DLP matrix sweep**

In `crates/forma-cli/src/scaffold.rs`:
- `scaffolds_desktop_hmi_and_agent_templates_with_dtcg_and_llms_stub`: test `--template desktop`, `--template hmi`, `--template agent-tool --with-ts`; verify `tokens.dtcg.json` parses via `forma_design::load_dtcg_json`, `.forma/llms-cache/README.md` exists, and `src/app.ts` is created only when `with_ts == true`.

In `crates/forma-cli/src/test_cmd.rs`:
- `matrix_dlp_sweeps_seven_platform_dlps_by_default_and_opt_in_extras`: assert default matrix yields `7 * 2 (light/dark) * scales.len() * 2 (compact/expanded)` runs using exact IDs in `DEFAULT_MATRIX_DLPS`; assert `include_web`/`include_hmi`/`include_hc` add `web-adaptive`, `embedded-hmi`, and `high-contrast` respectively.
- `matrix_dlp_json_failure_bundle_stays_within_budget_and_names_tuple`: verify JSON includes `dlp`, `scheme`, `scale`, `viewport`, `invariant`, `node` (`@eN`), and `chars <= DEFAULT_MAX_DIAGNOSTIC_CHARS`.

- [ ] **Step 2: Run tests to verify they fail**

Run: `cargo test -p forma-cli -- scaffolds_desktop_hmi matrix_dlp_sweeps matrix_dlp_json_failure`
Expected: FAIL — templates, `tokens.dtcg.json`, `--matrix-dlp`, and `DEFAULT_MATRIX_DLPS` missing.

- [ ] **Step 3: Implement `scaffold.rs` templates and `test_cmd.rs` matrix sweep**

1. `crates/forma-cli/src/scaffold.rs`: add `ScaffoldTemplate`, parse `--template <desktop|hmi|agent-tool>` and `--with-ts`, write valid DTCG 2025.10 `tokens.dtcg.json` (light + dark token sets for all required colors/radii/focus), `.forma/llms-cache/README.md`, and optional `src/app.ts` counter stub. Preserve `validate_app_name` and `ensure_empty_dir`.
2. `crates/forma-cli/src/test_cmd.rs`: remove `SceneKind`; support optional `AttachTarget` (calls `env.set` + `audit` over `AttachProtocol` when attached, or evaluates headless story harness otherwise). Implement `resolve_matrix_dlps(include_web, include_hmi, include_hc)` using `forma_design::pack_spec` / `embedded_hmi_pack` (fail explicitly on unknown DLP IDs — zero silent fallback!). Sweep `["light", "dark"] × scales × [("compact", 390.0, 844.0), ("expanded", 1024.0, 768.0)]`.

- [ ] **Step 4: Run tests**

Run: `cargo test -p forma-cli -- scaffold test_cmd`
Expected: PASS; DTCG template parses cleanly and matrix DLP sweep runs deterministically.

- [ ] **Step 5: Commit**

```bash
git add crates/forma-cli/src/scaffold.rs crates/forma-cli/src/test_cmd.rs crates/forma-cli/src/lib.rs
git commit -m "feat(forma-cli): add scaffold templates/DTCG stub and forma test --matrix-dlp"
```

---

### Task 9: Add `forma add <recipe>` (`recipe.rs`) & `forma dev` (`dev.rs`)

**Files:**
- Create: `crates/forma-cli/src/recipe.rs`
- Create: `crates/forma-cli/src/dev.rs`
- Modify: `crates/forma-cli/src/lib.rs` (register `add` and `dev`; total `COMMANDS.len() == 13`; update doc comment & `help_lists_all_commands_and_unknown_exits_two`)

**Interfaces:**
- Consumes: `serde` / `serde_json` (existing deps only), `forma_design::{IconId, IconRegistry, load_dtcg_json, pack_spec}`, `crate::attach::{AttachTarget, SignalSnapshotWire, send_protocol_op}`, `crate::audit`
- Produces:
  - `recipe.rs`: `RECIPE_SCHEMA_VERSION = 1`, `RecipeManifest`, `RecipeHeader`, `RecipeDeps`, `RecipeFile`, `RecipeFileKind`, `RecipeAuditConfig`, `RecipeInstallOptions { ..., audit_target: Option<AttachTarget>, verify_audit: bool }`, `RecipeInstallReport`, `parse_icon_id(&str) -> Option<IconId>` (covering all 25 `IconId::BUILTINS`), `install_recipe(opts: &RecipeInstallOptions) -> Result<RecipeInstallReport, CliError>`
  - `dev.rs`: `DevConfig { watch_dirs: Vec<PathBuf>, attach: Option<AttachTarget>, attach_port: Option<u16>, mcp: bool, workbench: bool, poll_interval_ms: u64, export_llms: Option<PathBuf> }`, `MtimeSnapshot`, `FileChange { path: PathBuf, kind: ChangeKind }` (`TsScript | Tokens | RustSource`), `poll_changes(prev: &mut MtimeSnapshot, dirs: &[PathBuf]) -> Vec<FileChange>`, `reload_ts_via_attach(target: &AttachTarget, script_path: &Path) -> Result<ReloadSummary, CliError>`
  - `COMMANDS` in `crates/forma-cli/src/lib.rs`: 13 entries (`mcp`, `attach`, `inspect`, `audit`, `capture`, `bench`, `arch-lint`, `size-report`, `new`, `dev`, `add`, `test`, `codegen-ir`)

- [ ] **Step 1: Write failing tests covering Review Focus #1 (path/symlink traversal, missing deps) & #4 (TS hot reload failure preservation)**

In `crates/forma-cli/src/recipe.rs`:
- `recipe_rejects_path_traversal_absolute_and_symlink_escape`: test `recipe_id = "../escape"`, `file.dest = "../outside.rs"`, `file.src = "/etc/passwd"`, and (`#[cfg(unix)]`) symlink inside `target_root/src/features` pointing to `/tmp/outside`; assert all return `EXIT_SECURITY (6)` and write **0** files.
- `recipe_missing_token_or_icon_exits_gate_without_writing`: recipe declaring `"color.nonexistent"` or icon `"nonexistent-icon"` returns `EXIT_GATE (1)` naming the exact missing key and writes 0 files.
- `recipe_install_copies_files_substitutes_slice_and_runs_audit`: valid temp recipe with `{{SLICE}}` placeholder (in `recipe.json` / `SKILL.md` / comments only — valid Rust syntax in `.rs` files!) installs into `src/features/orders/`, `tests/`, `.forma/llms-cache/recipes/<id>/SKILL.md`; `Cargo.toml` unchanged; collision without `--overwrite` exits `EXIT_IO (3)`; `--dry-run` writes 0 files; when `audit_target` is `None`, report records `audit_ran: false` with an explicit diagnostic note (never fabricating `audit_violations: 0`); when `audit_target` points to an explicit loopback `LiveAxBridge` test host, `verify_audit: true` calls `audit` over `AttachProtocol` and records `audit_ran: true, audit_violations: 0`.

In `crates/forma-cli/src/dev.rs`:
- `mtime_watcher_detects_ts_token_and_rust_changes_without_deps`: create temp `.ts`, `.dtcg.json`, and `.rs` files, take initial snapshot, modify each with bumped mtime, assert `poll_changes` classifies `TsScript`, `Tokens`, and `RustSource` accurately.
- `reload_ts_via_attach_keeps_healthy_frame_on_syntax_error_and_reports_skipped`: spin up a tiny in-process mock `AttachProtocol` loopback TCP server handling `hot_reload.snapshot_signals`, `hot_reload.reload`, and `hot_reload.restore_signals`; verify (a) valid reload sends snapshot and restores matching `(scope_id, key, type_tag)`, returns `restored: 1, skipped: 1` on mismatched `type_tag`; (b) error response from `hot_reload.reload` returns `ReloadSummary { kept_previous_frame: true, error: Some(...), .. }` without panicking or terminating the watcher.

- [ ] **Step 2: Run tests to verify they fail**

Run: `cargo test -p forma-cli -- recipe_ mtime_watcher reload_ts_via_attach`
Expected: FAIL — `recipe.rs` and `dev.rs` not yet created/registered.

- [ ] **Step 3: Implement `recipe.rs`, `dev.rs`, and wire `COMMANDS` in `lib.rs`**

1. `crates/forma-cli/src/recipe.rs`:
   - Canonicalize `target_root` and catalog dir; reject any `..`, `Component::RootDir`, `Component::Prefix`, or symlink resolving outside `target_root` with `EXIT_SECURITY (6)`.
   - Validate `schema_version == 1`. Validate `deps.icons` via `parse_icon_id` (25 `IconId::BUILTINS` kebab-case slugs); validate `deps.tokens` against `target_root/tokens.dtcg.json` (if present) or `forma_design::pack_spec("default")`; validate `deps.tier1_primitives` / `deps.tier2_widgets` against known allowlist. Missing deps → `EXIT_GATE (1)` with zero writes.
   - Replace `{{SLICE}}` only inside `recipe.json`, `SKILL.md`, and comments (never bare Rust tokens in `mod.rs`/`view.rs`/`state.rs`). For post-install audit when `verify_audit == true`: if `audit_target` is `Some(target)`, invoke `audit` over `AttachProtocol` and propagate violations as `EXIT_GATE (1)`; if `audit_target` is `None`, return `audit_ran: false` with an explicit note naming `--attach` (never run a hidden demo scene or report fake `audit_violations: 0`).
2. `crates/forma-cli/src/dev.rs`:
   - Zero-dep recursive mtime polling (`std::fs::metadata().modified()`, default `200 ms`).
   - `TsScript` / `Tokens` change → `hot_reload.snapshot_signals` → `hot_reload.reload` (keeps previous healthy frame on error and logs diagnostic, never exits loop).
   - `RustSource` change → incremental `cargo build` + controlled restart preserving `--attach-port` endpoint.
   - `--workbench` spawns outer `forma-workbench` binary (`cargo run -p forma-workbench -- ...`, never linking it into `forma-cli`).
3. `crates/forma-cli/src/lib.rs`: add `pub mod dev; pub mod recipe;`, register `add` and `dev` in `COMMANDS`, update top doc comment from `SPEC-01-R3` to `ADR-024` 13-command table (`SPEC-V2-05` 12 + retained `attach`), update `help_lists_all_commands_and_unknown_exits_two` to check all 13 commands.

- [ ] **Step 4: Run tests**

Run: `cargo test -p forma-cli && cargo run -q -p forma-cli -- --help`
Expected: PASS; help lists all 13 commands (`mcp serve`, `attach`, `inspect`, `audit`, `capture`, `bench`, `arch-lint`, `size-report`, `new`, `dev`, `add`, `test`, `codegen-ir`).

- [ ] **Step 5: Commit**

```bash
git add crates/forma-cli/src/recipe.rs crates/forma-cli/src/dev.rs crates/forma-cli/src/lib.rs
git commit -m "feat(forma-cli): add zero-new-dep forma add (recipe.json) and forma dev mtime/hot-reload watcher"
```

---

### Task 10: Migrate 4 Workbench Kits & Author 6 Starter Ejectable `recipes/`

**Files:**
- Create: `recipes/index.json`
- Create: `recipes/settings-shell/{recipe.json,mod.rs,view.rs,state.rs,behavior_test.rs,SKILL.md}` (migrated from `examples/forma-workbench/src/kits/settings.rs`)
- Create: `recipes/ai-chat-stream/{recipe.json,mod.rs,view.rs,state.rs,behavior_test.rs,SKILL.md}` (migrated from `kits/agent.rs`, includes `HitlApprovalCard` `EI-07`)
- Create: `recipes/dashboard-kpi/{recipe.json,mod.rs,view.rs,state.rs,behavior_test.rs,SKILL.md}` (migrated from `kits/admin.rs` + `kits/iot.rs`)
- Create: `recipes/crud-table/{recipe.json,mod.rs,view.rs,state.rs,behavior_test.rs,SKILL.md}` (new: `DataTable` + `FilterBar` + `Pagination` + HITL delete; uses real builtin icon `"copy"` rather than nonexistent `"edit"`)
- Create: `recipes/auth-form/{recipe.json,mod.rs,view.rs,state.rs,behavior_test.rs,SKILL.md}` (new: `FieldSchema` + `AutoForm` + password toggle + MFA/OTP)
- Create: `recipes/master-detail/{recipe.json,mod.rs,view.rs,state.rs,behavior_test.rs,SKILL.md}` (new: `SplitPane` collapsing to stack at `Compact`)
- Delete: `examples/forma-workbench/src/kits/{admin.rs,agent.rs,iot.rs,settings.rs}`
- Modify: `examples/forma-workbench/src/kits/mod.rs` (remove `pub mod {admin,agent,iot,settings}` and deleted files; keep `{collab, forms, ide, media, mobile}.rs`; mount migrated 4 recipes via private `#[path = "../../../../recipes/.../mod.rs"] mod ...;` plus explicit `pub use` re-exports so `preview_wave8{b,c,d}.rs` and `tests/spec04_workbench.rs:830` compile with zero duplicated code!)

**Interfaces:**
- Consumes: `forma_design::schema::{FieldSchema, FormSchema}`, `forma_rust_dsl::widgets::*`, `crates/forma-cli/src/recipe.rs` (`RecipeManifest`, `install_recipe`)
- Produces: 6 copyable zero-lock-in source recipes at repo root `recipes/` (NOT in root `Cargo.toml` workspace `members`), each passing `forma add <id> --registry recipes --dry-run --json` and `behavior_test.rs`

- [ ] **Step 1: Add failing CLI integration check verifying all 6 starter recipes exist and validate**

Add test `starter_recipes_catalog_validates_and_installs_cleanly` in `crates/forma-cli/src/recipe.rs`:
- Read `../../recipes/index.json` relative to `CARGO_MANIFEST_DIR`; assert exactly 6 entries: `settings-shell`, `crud-table`, `ai-chat-stream`, `auth-form`, `master-detail`, `dashboard-kpi`.
- For each entry, run `install_recipe` with `target_root = temp_dir`, `catalog_dir = Some(repo_root.join("recipes"))`, `audit_target = None`, `verify_audit = false`; assert `missing_tokens.is_empty()`, `missing_icons.is_empty()`, `!audit_ran`, and `Cargo.toml` is untouched.
- Verify the migrated `hitl_approval_card_blocks_agent_allows_human` test (`examples/forma-workbench/src/kits/agent.rs:701-702`) lives in `recipes/ai-chat-stream/behavior_test.rs` and is wired into `cargo test -p forma-workbench` so it keeps running automatically.

- [ ] **Step 2: Run test to verify it fails**

Run: `cargo test -p forma-cli starter_recipes_catalog_validates_and_installs_cleanly`
Expected: FAIL — `recipes/index.json` does not exist yet.

- [ ] **Step 3: Create `recipes/` catalog and migrate the 4 kits from `examples/forma-workbench/src/kits/`**

1. Create `recipes/index.json` listing all 6 starter recipes with `{ id, version, category, summary }`.
2. Ensure every `recipes/<id>/` module uses relative `pub mod view; pub mod state;` imports only (zero `crate::` references!), and restrict `{{SLICE}}` placeholders strictly to `recipe.json`, `SKILL.md`, and comments (never bare Rust tokens inside `mod.rs`/`view.rs`/`state.rs`) so files compile identically both when ejected into `src/features/<slice>/` and when mounted by `examples/forma-workbench/src/kits/mod.rs` via `#[path]`.
3. Every `recipe.json` specifies `schema_version: 1`, real `IconId::BUILTINS` names, real semantic token keys, valid `files` (`mod.rs`, `view.rs`, `state.rs`, `behavior_test.rs` → `tests/<slice>_behavior.rs`, `SKILL.md` → `.forma/llms-cache/recipes/<id>/SKILL.md`), and `audit.verify_dlps`. Move `hitl_approval_card_blocks_agent_allows_human` (`examples/forma-workbench/src/kits/agent.rs:701-702`) into `recipes/ai-chat-stream/behavior_test.rs` and include it under `#[cfg(test)]` in `recipes/ai-chat-stream/mod.rs` (or `spec04_workbench.rs`) so `cargo test -p forma-workbench` executes it.
4. Delete `examples/forma-workbench/src/kits/{admin,agent,iot,settings}.rs` and remove `pub mod admin; pub mod agent; pub mod iot; pub mod settings;` from `kits/mod.rs`; mount the 4 migrated recipes via private `#[path = "../../../../recipes/<id>/mod.rs"] mod <ident>;` blocks with explicit `pub use` re-exports of existing public types (`StatCard`, `HitlApprovalCard`, `SettingsRow`, `AlarmBanner`, etc.) so all existing `kits::*` imports keep compiling with zero duplicated code. Verify `crates/forma-cli/src/arch_lint.rs` passes cleanly and root `Cargo.toml` is untouched.

- [ ] **Step 4: Run tests across `forma-cli` and `forma-workbench`**

Run: `cargo test -p forma-cli starter_recipes_catalog_validates_and_installs_cleanly && cargo test -p forma-workbench && cargo run -q -p forma-cli -- arch-lint`
Expected: PASS; all 6 recipes validate/install cleanly, `forma-workbench` tests remain green (zero broken `kits::` imports), and `arch-lint` reports 0 violations.

- [ ] **Step 5: Commit**

```bash
git add recipes/ examples/forma-workbench/src/kits/ crates/forma-cli/src/recipe.rs
git commit -m "feat(recipes): migrate 4 workbench kits and add 6 ejectable Tier-3 starter recipes"
```

---

### Task 11: Upgrade `examples/forma-workbench` (Live `CORE_WIDGET_META`, `EI-01..08` Overlays, Attach Tab, `.forma/llms-cache/`)

**Files:**
- Modify: `examples/forma-workbench/src/addons.rs` (extend `InspectorFlags` with `voronoi`, `apca`, `ax_tags`; keep legacy 4-bit/6-bit `decode()` compatibility)
- Modify: `examples/forma-workbench/src/main.rs` (update `InspectorFlags` struct literal at `lines 228-235`; add `--export-llms <dir>` writing `llms-api.md` + `components/<id>/SKILL.md` from `CORE_WIDGET_META`)
- Modify: `examples/forma-workbench/src/catalog.rs` (derive core widget story entries, snippets, props/slots/parts/probes from `forma_rust_dsl::widgets::CORE_WIDGET_META`)
- Modify: `examples/forma-workbench/src/preview.rs` (render non-mutating post-frame `EI-01..08` overlays using `forma_ax::overlay` under `#[cfg(not(target_arch = "wasm32"))]`)
- Modify: `examples/forma-workbench/src/ui.rs` (expose overlay toggles + 300% font-scale preset + Attach inspector tab calling `AttachProtocol` loopback endpoint)
- Modify: `examples/forma-workbench/src/lib.rs` (re-export `export_llms_cache`)
- Modify: `examples/forma-workbench/tests/spec04_workbench.rs` (update `InspectorFlags` struct literal at `lines 197-204` and router hash assertion at `line 219` to `"overlay=110111000"`)

**Interfaces:**
- Consumes: `forma_rust_dsl::widgets::CORE_WIDGET_META`, `forma_design::meta::ComponentMeta`, `forma_ax::overlay::{paint_voronoi_overlay, paint_focus_order_overlay, paint_ax_tags_overlay}` (`#[cfg(not(target_arch = "wasm32"))]`), `forma_design::dlp::pack_spec`
- Produces:
  - `InspectorFlags::{bounds, hit_rects, focus_order, ax_roles, grid, safe_area, voronoi, apca, ax_tags}` (9-bit `encode()`; `decode()` accepts legacy 4-, 6-, and 9-bit strings)
  - `pub fn export_llms_cache(out_dir: &Path) -> Result<usize, FormaError>` (writes `<out_dir>/llms-api.md` and `<out_dir>/components/<id>/SKILL.md` for every entry in `CORE_WIDGET_META`; returns count `7` matching registered meta entries 1:1)
  - Workbench `--export-llms <dir>` CLI flag

- [ ] **Step 1: Write failing tests for `CORE_WIDGET_META` wiring, 9-bit `InspectorFlags`, and `--export-llms`**

Add to `examples/forma-workbench/tests/spec04_workbench.rs`:
- `inspector_flags_roundtrip_legacy_and_v2_overlays`: decode 4-bit `"1010"`, 6-bit `"101011"`, and 9-bit `"111111111"`; assert `voronoi`, `apca`, `ax_tags` default `false` for legacy encodings and roundtrip identically for 9-bit.
- `catalog_derives_core_widget_stories_from_component_meta`: for every `meta` in `forma_rust_dsl::widgets::CORE_WIDGET_META`, assert `DefaultCatalog::new()` exposes a matching story whose `source_snippet == meta.snippet` and whose knob names cover every `prop.name` in `meta.props`.
- `export_llms_cache_writes_api_and_per_component_skills`: call `export_llms_cache(&temp_dir)`, assert return value equals `CORE_WIDGET_META.len()` (`7`), verify `llms-api.md` contains all 7 IDs and roles, and verify `components/<id>/SKILL.md` exists and contains `meta.snippet` for each entry.

- [ ] **Step 2: Run tests to verify they fail**

Run: `cargo test -p forma-workbench -- inspector_flags_roundtrip catalog_derives_core_widget export_llms_cache_writes`
Expected: FAIL — `voronoi`/`apca`/`ax_tags` missing, `CORE_WIDGET_META` not wired into `catalog.rs`, `export_llms_cache` missing.

- [ ] **Step 3: Implement Live DX Workbench upgrades**

1. `examples/forma-workbench/src/addons.rs`: add `voronoi`, `apca`, `ax_tags` to `InspectorFlags`; update `encode()` (9 bits) and `decode()` (4/6/9-bit safe). Update the two existing struct literals at `examples/forma-workbench/src/main.rs:228-235` and `examples/forma-workbench/tests/spec04_workbench.rs:197-204` (`voronoi: false, apca: false, ax_tags: false` or `..InspectorFlags::default()`), and update `examples/forma-workbench/tests/spec04_workbench.rs:219` hash assertion from `"overlay=110111"` to exact `"overlay=110111000"`.
2. `examples/forma-workbench/src/catalog.rs`: build core widget story metadata (`source_snippet`, `knobs`, tags) directly from `CORE_WIDGET_META` via a small `entry_from_meta(meta: &ComponentMeta) -> UseCaseEntry` helper (eliminating duplicated snippets/knobs for those 7 core widgets).
3. `examples/forma-workbench/src/preview.rs`: gate overlay pixel pass with `#[cfg(not(target_arch = "wasm32"))]` calling `forma_ax::overlay::{paint_voronoi_overlay, paint_focus_order_overlay, paint_ax_tags_overlay}` on the readback `PixelBuffer` copy (never mutating the underlying scene frame).
4. `examples/forma-workbench/src/ui.rs`: add overlay toggle chips (`Voronoi`, `APCA`, `@eN`), `300%` text-scale quick preset alongside existing `0.8..3.0` clamp, and a lightweight `Attach` inspector tab storing `(endpoint, status, last_snapshot)` (`#[cfg(not(target_arch = "wasm32"))]`).
5. `examples/forma-workbench/src/lib.rs` & `main.rs`: implement `export_llms_cache(out_dir)` writing deterministic `llms-api.md` + `components/<id>/SKILL.md` directly from `CORE_WIDGET_META` (using `format!` only, zero new deps) and parse `--export-llms <dir>` in `main.rs`.

- [ ] **Step 4: Run workbench tests and verify `--export-llms` output**

Run: `cargo test -p forma-workbench && cargo run -q -p forma-workbench -- --export-llms /tmp/forma-llms-check && ls /tmp/forma-llms-check/components | wc -l && rm -rf /tmp/forma-llms-check`
Expected: PASS; `components` contains `7` directories matching `CORE_WIDGET_META.len()`.

- [ ] **Step 5: Commit**

```bash
git add examples/forma-workbench/src/ examples/forma-workbench/tests/spec04_workbench.rs
git commit -m "feat(workbench): wire CORE_WIDGET_META, live EI-01..08 overlays, Attach tab, and --export-llms"
```

---

### Task 12: Living Docs Sync & Full Final Exit Gate

**Files:**
- Modify: `AGENTS.md` (concise updates only — MUST stay `<= 3000` chars!)
- Modify: `docs/sdd/README.md`
- Modify: `docs/design/COMPONENT-EXPLORER.md`
- Modify: `docs/architecture/FORMAUI-ARCHITECTURE-MASTER.md`

**Interfaces:**
- Consumes: completed outputs and verified test/LOC metrics from Tasks 1–11
- Produces: synced living documentation and clean green full final exit gate across macOS + Podman Linux + `wasm32` + `gpu` + `no_std`

- [ ] **Step 1: Update living docs concisely**

1. `AGENTS.md`: reference `ADR-024` / `SDD v2` alongside `ADR-018` and mention `codegen-ir --check` + `forma add`/`dev`/`test --matrix-dlp` **only if** `wc -m < AGENTS.md` stays `<= 3000` (currently `2708` chars — trim redundant phrasing first if needed!).
2. `docs/sdd/README.md`: add `v2/` (`ADR-024`, `SPEC-V2-01..05`, `IMPLEMENTATION-ROADMAP.md`) status table linking completed Waves 11A–11E.
3. `docs/design/COMPONENT-EXPLORER.md`: document upgraded Live DX Workbench (`CORE_WIDGET_META`, 7 platform DLPs + extras, `300%` font scale, `EI-01..08` Voronoi/APCA/focus/`@eN` overlays, Attach tab, `--export-llms` `.forma/llms-cache/`, and outer `recipes/`).
4. `docs/architecture/FORMAUI-ARCHITECTURE-MASTER.md`: reflect v2 architecture completion (`UnifiedHostLoop`, `CommandRegistry`, `UiCommandV2`, `genui.rs` zero-iframe A2UI 1.0 → `UiCommandV2`, `EI-07` `Implemented`, 13-command `forma-cli`, `recipes/`).

- [ ] **Step 2: Run the complete Wave 11E final exit gate**

Run every command verbatim:

```bash
cargo build -p forma-kernel --no-default-features && \
cargo build -p forma-design --no-default-features && \
cargo check -p forma-render --features gpu && \
cargo build -p forma-platform --target wasm32-unknown-unknown && \
! (cargo tree -p forma-platform --target wasm32-unknown-unknown | grep -E "rquickjs|forma-runtime-ts") && \
cargo run -q -p forma-cli -- codegen-ir --check && \
cargo fmt --all --check && \
cargo clippy --workspace --all-targets --all-features -- -D warnings && \
cargo test --workspace && \
cargo run -q -p forma-cli -- arch-lint && \
test $(wc -m < AGENTS.md) -le 3000 && \
podman run --rm -e CARGO_BUILD_JOBS=1 -v "$PWD:/work" -w /work docker.io/library/rust:1.99-trixie cargo test --workspace -- --test-threads=2
```

Expected: ALL commands exit `0`; `wasm32` `cargo tree` emits zero `rquickjs` or `forma-runtime-ts`; `AGENTS.md` `<= 3000` chars; macOS and Podman Linux workspaces are 100% green.

- [ ] **Step 3: Commit**

```bash
git add AGENTS.md docs/sdd/README.md docs/design/COMPONENT-EXPLORER.md docs/architecture/FORMAUI-ARCHITECTURE-MASTER.md
git commit -m "docs: sync living architecture, SDD, workbench, and AGENTS docs for FormaUI v2 Wave 11E"
```

---

## Self-Review

1. **Spec coverage**:
   - `SPEC-V2-05-R1` (Ejectable recipes, `recipe.json`, path traversal `EXIT_SECURITY=6`, token/icon pre-flight `EXIT_GATE=1`, behavior test + `SKILL.md`, auto `forma audit`) → Tasks 9 & 10.
   - `SPEC-V2-05-R2` (Table-driven CLI, zero banned deps, exit codes `0..6`, `size-report` already landed, `new`/`dev`/`add`/`test --matrix-dlp`/`codegen-ir`) → Tasks 7, 8, 9 (and explicitly records 13 commands = 12 spec + retained `attach`).
   - `SPEC-V2-05-R3` (`AttachTarget`, remove `SceneKind::{Demo, List}`, fix HTTP MCP per-POST state bug, remove fake `inspect --diff`, loopback + Bearer + `0600` Unix guards) → Task 7.
   - `SPEC-V2-05-R4` (`forma dev` zero-dep mtime watcher, Forma-TS stateful hot reload preserving signals & healthy frame on error, Rust rebuild + restart) → Task 9.
   - `SPEC-V2-05-R5` (`CORE_WIDGET_META` → Workbench stories/knobs/docs/`.forma/llms-cache/`, 7 DLP × polarity × breakpoint × `300%` font scale × Voronoi/APCA/focus/`@eN` overlays + Attach tab) → Tasks 4, 6 (deferred `StylePackage::delegate()`), 11.
   - `SPEC-V2-05-R6` (`LiveAxBridge` + `CommandRegistry` single source + `AsyncSignal` + `resources/*` + `resources/subscribe` + 30 Hz SSE `GET /events`) → Tasks 2 & 5.
   - `SPEC-V2-05-R7` (Zero-iframe A2UI 1.0 → `UiCommandV2` via `genui.rs`, default-deny `TrustCatalog`, `A2uiHitlRule`, `EI-07` `Implemented`, `EI-08` nameless + gesture fallback) → Tasks 2 & 3.
   - `SPEC-V2-05-R8` (No `<'a>` on `AuditLog::records_for`, extract `server.rs` 3,585 inline tests, no `unsafe`/panics) → Task 1 + Task 12 gate.
   - Living docs sync (`AGENTS.md <= 3000`, `docs/sdd/README.md`, `COMPONENT-EXPLORER.md`, `FORMAUI-ARCHITECTURE-MASTER.md`) → Task 12.
2. **Step scan**: Every task specifies exact verified file paths, line numbers, existing vs new symbols, unambiguous test names/assertions, verification commands, and commit messages. No `TBD` or hand-waving placeholders; no bloated implementation transcripts.
3. **Type consistency**: `UiActionRegistry::from_commands`/`invoke_with_proof`, `project_*_for_commands`, `A2uiCompiler::compile_line`, `TrustedComponentRule`, `A2uiHitlRule`, `LiveAxConfig`, `SemanticsEvent`, `validate_unix_socket_mode`, `AttachTarget`, `RecipeManifest`, `parse_icon_id`, `InspectorFlags`, `export_llms_cache` match verbatim across producer and consumer tasks.
4. **Review Focus**: All 5 high-risk failure modes are pinned to explicit tests (Task 9 `#1` & `#4`, Task 3 `#2`, Tasks 5 & 7 `#3`, Tasks 5/11/12 `#5`).
5. **Proportion**: Concise architectural plan covering 12 atomic tasks (~400 lines) rather than transcribing code across ~4,000+ LOC of changes.
