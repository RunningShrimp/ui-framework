# SPEC-V2-05: CLI, Ejectable Recipes, Live Workbench & Live AX (v2)

> **Status**: Draft (Aggressive Breaking Refactor — DX v2 Redesign)  
> **Baseline**: `HEAD` `00dd255` + uncommitted Wave 10 (`ADR-023`, read-only reference in main repo)  
> **Strategic Anchor**: Double/Triple-Anchor — AI-operable desktop/developer tools, permissive Rust embedded/edge HMI, and HarmonyOS NEXT differentiation (`docs/research/FUTURE-DIRECTION-AND-ROADMAP.md` §7)  
> **Crate Ownership**: `forma-cli` (L4), `forma-ax` (L4), `forma-design` (L2, metadata/schema types only), `forma-runtime` (L3, `AttachHost` seam & `UiCommandV2` sink only), `examples/forma-workbench` (outer), `recipes/` (new outer directory, NOT a core crate)  
> **Layer Check**: Strictly preserves `ADR-018` L0–L4 DAG & 11 core crates; zero new core crates; zero circular dependencies; `forma-kernel` & `forma-design` remain zero-external-dep `no_std + alloc`  
> **Companion Specs**: Consumes `SPEC-V2-01` (`UnifiedHostLoop`, `CommandRegistry`), `SPEC-V2-02` (`UiCommandV2`), `SPEC-V2-03` (`Slot`/`PartId`, `IconRegistry`, DTCG 2025.10 tokens, `ComponentMeta` hookup), `SPEC-V2-04` (`FieldSchema`)  
> **Related ADRs**: `ADR-006` (MCP), `ADR-008`/`ADR-011` (FFI/GPU unsafe boundary), `ADR-013` (reactive handles), `ADR-017` (Code is a Liability), `ADR-018` (11 core crates & L0–L4 DAG), `ADR-019` (UniFFI), `ADR-021` (Tier 1–3 component ecosystem), `ADR-022` (embedded HMI), `ADR-023` (Wave 10 Reactor/Compute/Highlight)

---

## 1. Grounded Current-State Audit

All claims below were verified directly against the worktree at `.forma/worktrees/dx-v2-redesign` (and main repo read-only for Wave 10 `size_report.rs`).

### 1.1 `crates/forma-cli` (`2,826` LOC in worktree; `+392` LOC Wave 10 `size_report.rs` = `3,218` LOC)

| File | LOC | Key Symbols | Verified Structural Gaps |
| --- | ---: | --- | --- |
| `crates/forma-cli/src/lib.rs` | 368 | `COMMANDS`, `CliError`, `EXIT_OK..EXIT_SECURITY` (`0..6`), `run_with_status` | Hardcoded 6-command table (`mcp`, `inspect`, `audit`, `capture`, `bench`, `arch-lint`); doc comment still cites `SPEC-01-R3`; zero developer workflow commands (`new`, `dev`, `add`, `test`). |
| `crates/forma-cli/src/main.rs` | 23 | `main` | Thin wrapper mapping `run_with_status` onto `ExitCode` `0..6`. Keep as-is. |
| `crates/forma-cli/src/inspect.rs` | 322 | `SceneKind::{Demo, List}`, `VIEWPORT_W=320.0`, `VIEWPORT_H=240.0`, `build_demo_scene`, `build_list_scene`, `run_inspect` | Hardcoded to 2 synthetic scenes (`demo`, `list`). No way to attach to a running user app or load a recipe/story. `--diff` fabricates a mutation by calling `engine.set_ax_states(item, AxStates::CHECKED)` (`inspect.rs:241`). |
| `crates/forma-cli/src/mcp_serve.rs` | 384 | `McpTransportKind::{Stdio, Http}`, `McpServeConfig`, `run_stdio`, `run_http`, `serve_one` | Binds only `SceneKind::{Demo, List}` (`mcp_serve.rs:116-119`). **Critical state bug**: `serve_one` (`mcp_serve.rs:236`) calls `run_session` on every HTTP `POST`, creating and dropping a fresh `ReactiveGraph::new()` and `FrameEngine::new()` per request—HTTP MCP sessions cannot retain mutations, checkpoints, or snapshots across calls. |
| `crates/forma-cli/src/audit.rs` | 128 | `AuditConfig`, `AuditOutcome`, `run_audit` | Hardcoded to `build_and_tick(config.scene, config.items)` (`audit.rs:56`). No DLP matrix sweep, no live-app attach target, no recipe post-install verification entrypoint. |
| `crates/forma-cli/src/capture.rs` | 250 | `CapturedFrame`, `render`, `run_capture`, `check_baseline`, `ssim` | Hardcoded to `SceneKind` + `CpuBackend` (`320×240`). Strong deterministic SHA-256 + SSIM diagnostic foundation—keep core logic, swap scene source for `AttachTarget`. |
| `crates/forma-cli/src/bench.rs` | 310 | `BenchConfig`, `BenchRun`, `BenchReport`, `run_bench`, `MIN_RUNS=3` | Benchmarks `forma_rust_dsl::CollectionView` honestly across `>=3` runs with all samples + RSS + artifact size. Keep intact. |
| `crates/forma-cli/src/arch_lint.rs` | 1,041 | `CRATE_RULES`, `OUTER_MEMBERS`, `run_arch_lint`, `lint_metadata_json` | `cargo metadata`-backed ADR-018 gate with `unsafe` and raw-pointer checks. Keep intact; register `recipes` tooling rules if any workspace example tests recipes. |
| Main repo `crates/forma-cli/src/size_report.rs` | 392 | `BUDGET_MCU_BYTES`, `BUDGET_MINIMAL_DESKTOP_BYTES`, `BUDGET_FULL_WORKBENCH_BYTES`, `SizeReport`, `run_size_report` | Implemented in uncommitted Wave 10; **not yet wired** into worktree `crates/forma-cli/src/lib.rs` `COMMANDS`. Promote directly into v2 CLI table. |

### 1.2 `crates/forma-ax` (`11,513` LOC in `src/`, including `~3,585` lines of inline tests in `server.rs`)

| File | LOC | Key Symbols | Verified Structural Gaps |
| --- | ---: | --- | --- |
| `crates/forma-ax/src/lib.rs` | 145 | `AxContext<'a>`, `AgentActionDispatcher`, `AgentActionSpec`, `TOOL_*` (11 constants) | Tool surface is isolated from `AppRunner`/`WindowSession` (`FUTURE-DIRECTION-AND-ROADMAP.md` §1.2). No `A2UI` / `TrustCatalog` integration. |
| `crates/forma-ax/src/server.rs` | 3,833 | `AxServer`, `GovernedCall`, `tools()`, `call()`, `call_governed()` | Inline `#[cfg(test)]` starts at line `249` (`~3,585` LOC bloat inside production file). Static catalog holds 11 tools; zero binding to `CommandRegistry`. |
| `crates/forma-ax/src/transport.rs` | 1,091 | `AxTransport`, `StdioTransport`, `MemoryTransport`, `GovernedSession`, `SessionProfile`, `dispatch_json_rpc` | Only handles `initialize`, `ping`, `tools/list`, `tools/call` (`transport.rs:212-227`). Missing MCP 2025+ `resources/list`, `resources/read`, `resources/subscribe`, `prompts/*`, and live SSE push notifications on `DirtyFlags::SEMANTICS`. |
| `crates/forma-ax/src/http.rs` | 293 | `HttpRequest`, `parse_request`, `check_bearer`, `check_host`, `check_origin` | Clean zero-dep loopback guard (constant-time Bearer XOR, loopback Host/Origin). Rejects `Transfer-Encoding: chunked` and keep-alive (`http.rs:4-5`), blocking SSE live diff streams until extended with a dedicated streaming response writer. |
| `crates/forma-ax/src/compact.rs` | 1,302 | `MAX_COMPACT_NODES=150`, `MAX_COMPACT_TOKENS=2500`, `CompactEntry`, `CompactProjector`, `CompactSnapshot`, `CompactDiff` | Solid bounded `@eN` projector; reuse directly for live-app snapshots and SSE diffs. |
| `crates/forma-ax/src/governance.rs` | 536 | `GovernanceGate`, `AuditLog`, `AuditRecord`, `AuditVerdict`, `ToolOutcome` | **Flat Rust API violation**: `AuditLog::records_for<'a>(&'a self, tool: &'a str) -> impl Iterator<Item = &'a AuditRecord>` (`governance.rs:118`) returns a borrowed-lifetime iterator. Replace with owned `Vec<AuditRecord>`. |
| `crates/forma-ax/src/journal.rs` | 623 | `AuditJournal`, `sha256`, `sha256_hex`, `SEGMENT_MAX_BYTES`, `RETENTION_SEGMENTS` | Zero-dep FIPS 180-4 SHA-256 chained JSONL audit log. Keep intact and reuse for `AttachProtocol` + `A2uiCompiler` audits. |
| `crates/forma-ax/src/audit.rs` | 753 | `ErgonomicsReport`, `EiStatus`, `EI_STATUS_TABLE`, `audit_with`, `text_contrast`, `apca_lc` | `EI_STATUS_TABLE` (`audit.rs:235-251`) leaves `EI-06` and `EI-07` as `EiState::Exempted`. In v2, `EI-07` becomes `Implemented` for destructive actions & A2UI mutations gated by `HitlLedger`. |
| `crates/forma-ax/src/overlay.rs` | 333 | `HIT_RECT_RGBA`, `APCA_*_RGBA`, `stroke_rect`, `draw_tag`, `sampled_background` | CPU pixel-copy annotation only (`overlay.rs:5`). Missing **Voronoi hit-target map**, **focus traversal order arrows/indices**, and **`@eN` tag overlay** (currently only draws digits `0-9` and `-` in 3×5 glyph bitmap at `overlay.rs:76-92`). |
| `crates/forma-ax/src/use_cases/capture.rs` | 364 | `CaptureRequest`, `capture_frame` | `overlay` flag parser (`capture.rs:42-51`) accepts only `hit_rects` and `apca`. Must accept `voronoi`, `focus_order`, and `ax_tags` (all `EI-01..08` inspector layers). |
| `crates/forma-ax/src/actions.rs` | 249 | `UiActionRegistry`, `ActionHandler` | String-keyed action map separate from v2 `CommandRegistry`. In v2, `CommandRegistry` becomes the single source of truth; `UiActionRegistry` adapts or is replaced by `CommandRegistry` projection. |
| `crates/forma-ax/src/transaction.rs` | 279 | `TransactionLog`, `TransactionHandle`, `TxState` | Bounded rollback checkpoints (max 256). Keep intact. |

### 1.3 Workbench & Tier-3 Kits (`examples/forma-workbench` — `8,688` LOC core + `10` kit files)

- `docs/design/COMPONENT-EXPLORER.md` (`49` lines) describes only the initial preview slice (no component metadata contract, no recipes, no EI overlay inspector, no `llms-cache` pipeline).
- `examples/forma-workbench/Cargo.toml` pulls `forma-design`, `forma-kernel`, `forma-layout`, `forma-platform`, `forma-render`, `forma-runtime`, `forma-rust-dsl`, optional `forma-runtime-ts`, `forma-text`, `serde_json`, and non-wasm `forma-ax`.
- `examples/forma-workbench/src/addons.rs` (`1,207` LOC) already has `ALL_PLATFORMS` (`addons.rs:470-479`), `SUNSET_DTCG_JSON`, and `InspectorFlags` (`addons.rs:82-95`: `bounds`, `hit_rects`, `focus_order`, `ax_roles`, `grid`, `safe_area`), **but lacks** Voronoi hit-target regions, APCA Lc heatmaps, `@eN` short tags, live-app attach mode, and `300%` font-scale matrix verification.
- `examples/forma-workbench/src/catalog.rs` (`1,054` LOC) hand-codes `25` `UseCaseEntry` items with manually duplicated `source_snippet: String` and `KnobSpec` vectors—completely disconnected from component definitions and `.forma/llms-cache/`.
- `examples/forma-workbench/src/kits/` (`10` files: `admin`, `agent`, `collab`, `forms`, `ide`, `iot`, `media`, `mobile`, `settings`, `mod.rs`) lives trapped inside `examples/forma-workbench` as Rust-only modules; users cannot eject/copy them into their own repo via CLI with tests, token checks, and `SKILL.md` snippets.

---

## 2. Breaking Changes & Deletions Table

| Removed / Replaced Item | Location | Replacement in v2 | Justification (`ADR-017` / Invariant) |
| --- | --- | --- | --- |
| `SceneKind::{Demo, List}` & `build_demo_scene` / `build_list_scene` | `crates/forma-cli/src/inspect.rs`, `mcp_serve.rs`, `audit.rs`, `capture.rs` | `AttachTarget` (`--attach <unix\|tcp>`, `--bin <path>`, or `--story <id>`) | Hardcoded synthetic demos mask real app bugs and block adoption; real developer & CI workflows target actual apps or registered stories. |
| Ephemeral per-POST `run_session()` in HTTP MCP | `crates/forma-cli/src/mcp_serve.rs:236` | Persistent `AttachBridge` / single-owner `LiveMcpServer` bound to `UnifiedHostLoop` | Fixes broken stateful HTTP MCP sessions; eliminates redundant `ReactiveGraph` + `FrameEngine` creation per request. |
| Hand-coded `AuditLog::records_for<'a>` returning borrowed iterator | `crates/forma-ax/src/governance.rs:118` | `pub fn records_for(&self, tool: &str) -> Vec<AuditRecord>` | Removes Flat Rust API violation (no `<'a>` iterators on public APIs). |
| Separate `UiActionRegistry` parallel to `CommandRegistry` | `crates/forma-ax/src/actions.rs` | Thin adapter projecting `SPEC-V2-01` `CommandRegistry` (no duplicate registry) | Single source of truth for UI buttons, keyboard shortcuts, CLI, and MCP tools (eliminates dual registration drift). |
| Inline `3,585`-line `#[cfg(test)]` block inside production module | `crates/forma-ax/src/server.rs:249-3833` | Move tests to `crates/forma-ax/tests/server_tests.rs` | Restores readability and shrinks production file from `3,833` → `~250` LOC without losing a single assertion. |
| Duplicated `UseCaseEntry` manual snippets & `knobs` | `examples/forma-workbench/src/catalog.rs` | Generated/registered `ComponentMeta` stories | Eliminates drift between real widget capabilities, Workbench UI, docs, and `.forma/llms-cache/`. |
| Trapped `examples/forma-workbench/src/kits/*.rs` as internal showcase-only modules | `examples/forma-workbench/src/kits/` | Ejectable `recipes/<id>/` catalog + `forma add <recipe>` | Turns showcase patterns into zero-lock-in owned user code outside the 11 core crates (`ADR-021` Tier 3). |
| Hardcoded `forma-cli` doc claiming "6-command CLI" | `crates/forma-cli/src/lib.rs:1` | Unified 12-command table (`arch-lint`, `size-report`, `bench`, `mcp`, `inspect`, `audit`, `capture`, `new`, `dev`, `add`, `test`, `codegen-ir`) | Table-driven promotion to one-stop DX CLI while keeping binary lean (zero heavy deps like `syn`, `tokio`, or headless browsers). |
| Synthetic `forma inspect --diff` mutation | `crates/forma-cli/src/inspect.rs:241` | Real live diff from `AttachTarget` subscription (`--diff` watches/polls two real snapshots) | Stops faking state transitions inside a read-only inspection command. |

---

## 3. Core Architecture & Exact Contracts

### 3.1 Open Code / Ejectable Recipes (`forma add <recipe>`)

Following shadcn/ui's open-code ownership philosophy crossed with `ADR-021` Tier 3: **zero runtime dependency on any `forma-recipes` crate**. Recipes live in a top-level `recipes/` directory (outside `crates/` and NOT in `Cargo.toml` workspace core members) and are copied verbatim into the user's repository as owned source under `src/features/<slice>/` (defaulting to `<slice> = recipe.id`).

#### 3.1.1 Directory Layout (Starter Tier-3 Catalog)

```text
recipes/
├── index.json                    # Zero-new-dep catalog manifest (id, version, category, summary)
├── settings-shell/               # Migrated & upgraded from workbench kits/settings.rs
│   ├── recipe.json
│   ├── mod.rs
│   ├── view.rs
│   ├── state.rs
│   ├── behavior_test.rs
│   └── SKILL.md
├── crud-table/                   # Sortable/filterable DataTable + pagination + bulk actions + delete HITL
├── ai-chat-stream/               # Migrated from kits/agent.rs (streaming bubbles, tool cards, HitlApprovalCard)
├── auth-form/                    # Schema-driven form (FieldSchema), validation, password toggle, MFA/OTP
├── master-detail/                # SplitPane responsive list-detail (collapses to stack at Compact width)
└── dashboard-kpi/                # Migrated from kits/admin.rs + iot.rs (StatCard, Sparkline, AlarmBanner)
```

> **Note**: Existing `examples/forma-workbench/src/kits/{collab,forms,ide,media,mobile}.rs` remain optional future recipes added in Wave 2+ without expanding any core crate.

#### 3.1.2 `recipe.json` Manifest Schema

```toml
schema_version = 1

[recipe]
id = "crud-table"
version = "0.2.0"
category = "data"                 # shell | data | ai | auth | layout | analytics
summary = "Filterable CRUD table with pagination, inline edit, and HITL destructive delete."
default_slice = "crud_table"      # Target directory: <app>/src/features/<slice>/
frontends = ["rust"]              # ["rust"] | ["rust", "ts"]

[deps]
tier1_primitives = ["CollectionView", "ActionBar", "ModalPresentation", "TransientFeedback"]
tier2_widgets = ["DataTable", "FilterBar", "Pagination", "SearchInput", "ModalDialog"]
icons = ["search", "plus", "edit", "trash", "chevron-left", "chevron-right", "check"]
tokens = [
  "color.background",
  "color.surface",
  "color.text",
  "color.text_muted",
  "color.accent",
  "color.danger",
  "color.border",
  "color.focus_ring",
  "space.sm",
  "space.md",
  "radius.md",
]
commands = ["record.create", "record.update", "record.delete"]
requires_hitl = ["record.delete"]

[[files]]
src = "mod.rs"
dest = "mod.rs"
kind = "source"                   # source | test | skill | asset

[[files]]
src = "view.rs"
dest = "view.rs"
kind = "source"

[[files]]
src = "state.rs"
dest = "state.rs"
kind = "source"

[[files]]
src = "behavior_test.rs"
dest = "tests/crud_table_behavior.rs"
kind = "test"

[[files]]
src = "SKILL.md"
dest = ".forma/llms-cache/recipes/crud-table/SKILL.md"
kind = "skill"

[audit]
min_target_px = 24.0
verify_dlps = ["apple-hig-macos", "windows-fluent2", "gnome-adwaita", "embedded-hmi"]
```

#### 3.1.3 Rust Schema Types (`crates/forma-cli/src/recipe.rs`)

```rust
//! Ejectable Tier-3 recipe manifest & installer (`SPEC-V2-05-R1`).
//! Owned solely by `forma-cli` (L4); zero runtime dependency in user binaries.

use serde::{Deserialize, Serialize};
use std::path::PathBuf;

/// Current supported `recipe.json` schema version.
pub const RECIPE_SCHEMA_VERSION: u32 = 1;

/// Parsed `recipe.json` manifest (owned types only, zero `<'a>` lifetimes).
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct RecipeManifest {
    pub schema_version: u32,
    pub recipe: RecipeHeader,
    pub deps: RecipeDeps,
    pub files: Vec<RecipeFile>,
    #[serde(default)]
    pub audit: RecipeAuditConfig,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct RecipeHeader {
    pub id: String,
    pub version: String,
    pub category: String,
    pub summary: String,
    pub default_slice: String,
    pub frontends: Vec<String>,
}

#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct RecipeDeps {
    pub tier1_primitives: Vec<String>,
    pub tier2_widgets: Vec<String>,
    pub icons: Vec<String>,
    pub tokens: Vec<String>,
    pub commands: Vec<String>,
    pub requires_hitl: Vec<String>,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct RecipeFile {
    pub src: String,
    pub dest: String,
    pub kind: RecipeFileKind,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum RecipeFileKind {
    Source,
    Test,
    Skill,
    Asset,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct RecipeAuditConfig {
    pub min_target_px: f32,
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
    pub recipe_id: String,
    pub target_root: PathBuf,
    /// Overrides `recipe.default_slice` (`src/features/<slice>/`).
    pub slice_override: Option<String>,
    /// Optional explicit recipes catalog root (defaults to bundled or `--registry <dir>`).
    pub catalog_dir: Option<PathBuf>,
    pub dry_run: bool,
    pub overwrite: bool,
    /// When `false`, skips post-install `forma audit` (flagged in JSON output).
    pub verify_audit: bool,
    pub json: bool,
}

/// Structured result emitted by `forma add <recipe> --json`.
#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub struct RecipeInstallReport {
    pub recipe_id: String,
    pub version: String,
    pub slice_path: String,
    pub written_files: Vec<String>,
    pub missing_tokens: Vec<String>,
    pub missing_icons: Vec<String>,
    pub audit_ran: bool,
    pub audit_violations: usize,
}
```

#### 3.1.4 Install Pipeline (`forma add <recipe>`)

1. **Resolve**: Locate `<catalog>/<recipe>/recipe.json` (local `--registry <dir>` or embedded/repo `recipes/`). Verify `schema_version == 1`. Reject path traversal (`..` or absolute paths) in `src`/`dest` with `EXIT_SECURITY (6)`.
2. **Pre-flight Dependency Check**:
   - Validate all `deps.tokens` against the app's active `PackSpec` / DTCG file (missing tokens → `EXIT_GATE (1)` with exact token keys).
   - Validate all `deps.icons` against `SPEC-V2-03` `IconRegistry` (missing icons → `EXIT_GATE (1)` with exact icon IDs).
   - Validate all `deps.tier1_primitives` & `deps.tier2_widgets` exist in the app's declared catalog.
3. **Eject Clean Owned Source**: Copy files into `src/features/<slice>/` (plus test file into `tests/` and `SKILL.md` into `.forma/llms-cache/recipes/<id>/SKILL.md`). Never modify existing files unless `--overwrite` is explicitly passed (collision → `EXIT_IO (3)`). Replace `{{SLICE}}` placeholder with sanitized Rust module name.
4. **Post-Install Verification**: Automatically invoke `forma audit` against the recipe's verification driver / DLP set (unless `--no-verify` is explicitly requested). If `EI-01..08` or APCA violations > 0, return `EXIT_GATE (1)` while printing the exact offending `@eN` nodes and remediation hints.

> **Zero New Dependencies**: `forma-cli` reuses existing `serde` + `serde_json` (`crates/forma-cli/Cargo.toml:18-19`), so `recipe.json` / `index.json` is the canonical machine manifest with zero new external dependencies. An optional `recipe.toml` alias may be added only if `toml` is formally registered in `docs/design/DEPENDENCY-REGISTRY.md`.

---

### 3.2 Breaking `forma-cli` Promotion (12 Table-Driven Commands)

`forma-cli` keeps its lean table-driven dispatcher (`CommandSpec`) and deterministic exit codes `0..6` (`EXIT_OK=0`, `EXIT_GATE=1`, `EXIT_USAGE=2`, `EXIT_IO=3`, `EXIT_AUTH=4`, `EXIT_BREAKER=5`, `EXIT_SECURITY=6`).

#### 3.2.1 Unified Command Matrix

| Command | Status in v2 | Synopsis & Key Flags | Exit Codes |
| --- | --- | --- | --- |
| `forma new <name>` | **New** | Scaffold minimal FormaUI app (`--template desktop\|hmi\|agent-tool`, `--with-ts`, `--dir <path>`) with `src/main.rs`, `tokens.dtcg.json`, `Cargo.toml`, `.forma/llms-cache/` stub, and passing `forma audit` test. | `0, 2, 3` |
| `forma dev` | **New** | Watch workspace sources and run dev loop: **Forma-TS stateful hot reload** (snapshots `ReactiveGraph` signal values by `(scope_id, key)`, reloads JS/FUIC bundle, restores compatible signal values, `<80 ms` target) + **Rust watch rebuild** (incremental `cargo build` + auto-restart preserving `AttachProtocol` endpoint + optional window geometry). Supports `--attach-port <port>`, `--mcp`, `--workbench`. | `0, 1, 2, 3, 5` |
| `forma add <recipe>` | **New** | Eject Tier-3 recipe into `src/features/<slice>/`, check token/icon deps, install behavior test + `SKILL.md`, run `forma audit`. Flags: `--slice <name>`, `--registry <dir>`, `--dry-run`, `--overwrite`, `--no-verify`, `--json`. | `0, 1, 2, 3, 6` |
| `forma test` | **New** | Headless app verification runner. **`--matrix-dlp`** sweeps all 7 platform DLPs (plus optional `--include-hmi`, `--include-hc`) × `{light, dark}` × `--scale 1.0,2.0,3.0` × viewport classes (`compact`, `expanded`), running `EI-01..08` + APCA + optional snapshot check; emits compact `<2k token` failure bundle on `--json`. | `0, 1, 2, 3, 5` |
| `forma mcp serve` | **Promoted** | Live MCP server (`--transport stdio\|http`, `--profile readonly\|sandbox`, `--http <loopback>`, `--token-env <VAR>`, `--audit-dir <dir>`). **Replaces `--scene`** with `--attach <endpoint>` or `--bin <path>` or `--story <id>`. Adds SSE endpoint `GET /events` when `--transport http`. | `0, 2, 3, 4, 5, 6` |
| `forma inspect` | **Promoted** | Live `@eN` compact semantic snapshot (`--attach <endpoint>` \| `--bin <path>` \| `--story <id>`, `--max-nodes <=150`, `--diff`, `--watch`, `--json`). | `0, 2, 3, 4, 5` |
| `forma audit` | **Promoted** | Live `EI-01..08` & APCA Lc audit (`--attach <endpoint>` \| `--bin <path>` \| `--story <id>`, `--min-target-px <f32>`, `--dlp <id>`, `--json`). | `0, 1, 2, 3, 4, 5` |
| `forma capture` | **Promoted** | Deterministic `vello_cpu` offscreen capture & SHA-256/SSIM baseline check (`--attach <endpoint>` \| `--bin <path>` \| `--story <id>`, `--baseline <dir>`, `--check`, `--overlay hit_rects,voronoi,apca,focus_order,ax_tags`). | `0, 1, 2, 3, 4, 5` |
| `forma bench` | **Kept** | Unchanged honest `CollectionView` benchmark (`--runs >=3`, `--items`, `--frames`, `--gpu`, `--json`). | `0, 1, 2` |
| `forma arch-lint` | **Kept** | Unchanged `cargo metadata` ADR-018 dependency/cycle/`unsafe` gate (`--repo`, `--json`). | `0, 1, 2, 3` |
| `forma size-report` | **Promoted** | Promoted from Wave 10 main repo (`size_report.rs`): binary & embedded font budgets (`--path <bin>`, `--repo`, `--json`). | `0, 1, 2, 3` |
| `forma codegen-ir` | **New** | Generate & drift-check `packages/forma-ts/src/generated_ir.js` + `types/generated_ir.d.ts` from `forma-runtime::ir_schema` (`--check`). | `0, 1, 2, 3` |

> **CLI Help & Discovery**: `forma --help` prints all 12 commands cleanly from the single `COMMANDS: &[CommandSpec]` slice. `forma workbench` is intentionally NOT a separate heavy core dep; `forma dev --workbench` invokes the outer `examples/forma-workbench` binary so `forma-cli` never depends on `forma-workbench` or `forma-runtime-ts`.

#### 3.2.2 Live-App Attach Protocol (`AttachProtocol`)

Replaces `SceneKind::{Demo, List}` across `mcp serve`, `inspect`, `audit`, `capture`, and `test`.

**Target Resolution (`AttachTarget`)**:
```rust
//! Target resolver replacing `SceneKind::{Demo, List}` (`SPEC-V2-05-R3`).

use std::path::PathBuf;

/// Explicit target for `mcp serve`, `inspect`, `audit`, `capture`, and `test`.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum AttachTarget {
    /// Attach to a running app over a Unix domain socket (macOS/Linux; `0600` perms).
    UnixSocket {
        path: PathBuf,
        token: Option<String>,
    },
    /// Attach to a running app over loopback TCP (`127.0.0.1` / `[::1]` only) with Bearer auth.
    LoopbackTcp {
        addr: String,
        token_env: String,
    },
    /// Spawn a headless user binary speaking `AttachProtocol` over stdio/temp socket.
    HeadlessDriver {
        binary: PathBuf,
        args: Vec<String>,
    },
    /// Select a registered story ID inside an attached/driven Workbench host.
    Story {
        id: String,
        driver: Option<PathBuf>,
    },
}
```

**Wire Protocol (`AttachProtocol` v1 — NDJSON over Unix socket / loopback TCP / stdio)**:
- Transport security:
  - Unix socket MUST reside in a user-owned directory with mode `0600` (checked on connect/bind).
  - TCP MUST bind strictly to `is_loopback()` (`127.0.0.1` or `[::1]`) and require constant-time Bearer token matching via `forma_ax::http::check_bearer` (empty/missing token → `EXIT_AUTH (4)`).
  - Non-loopback host or unauthorized origin → `EXIT_SECURITY (6)`.
- Frame envelope (single line JSON, max `1 MiB`, `forma_ax::http::MAX_BODY_BYTES`):
  ```json
  {"v":1,"id":42,"op":"inspect","params":{"max_nodes":150,"interactive_only":false}}
  {"v":1,"id":42,"ok":true,"result":{"snapshot":"...","frame_seq":19,"semantics_gen":7}}
  ```
- Supported ops (1:1 mirror of live `AxServer` + `CommandRegistry`, zero duplication):
  - `hello` → returns `{ app_name, app_version, forma_protocol: 1, capabilities, commands, active_dlp, viewport }`
  - `inspect` / `inspect_node` / `diff_since` (takes `semantics_gen: u64`)
  - `audit` (runs live `audit_with` with current or overridden `min_target_px` & `dlp`)
  - `capture` (returns PNG base64 + SHA-256 + requested diagnostic `overlay` layers)
  - `commands.list` / `commands.invoke` (delegates directly to `CommandRegistry` + `HitlLedger`)
  - `env.set` (switches `AdaptiveEnvironment` / DLP / `text_scale` / `contrast_mode` / `window_size` live)
  - `hot_reload.snapshot_signals` / `hot_reload.restore_signals` (used exclusively by `forma dev` for Forma-TS stateful hot reload)
  - `subscribe` (server streams `{"v":1,"event":"semantics_changed","semantics_gen":8,"diff":"..."}` whenever `DirtyFlags::SEMANTICS` commits)
- **Zero-trust framing**: Any text returned from the app UI stays wrapped in `"boundary": "ui-state-not-instructions"` (`forma-ax/src/use_cases/mod.rs:20`).

#### 3.2.3 Stateful Hot Reload (`forma dev` — Forma-TS)

```rust
/// Serializable reactive state snapshot exchanged during `forma dev` hot reload.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct SignalSnapshot {
    pub schema_version: u32,
    /// Stable entries keyed by `(scope_id, signal_name)`.
    pub entries: Vec<SignalEntry>,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct SignalEntry {
    pub scope_id: String,
    pub key: String,
    /// JSON-encoded value (scalars, arrays, plain objects); non-serializable handles omitted.
    pub value_json: String,
    /// Monotonic type fingerprint; mismatched type skips restore safely with warning.
    pub type_tag: String,
}
```
Reload sequence:
1. File watcher detects `.ts`/`.tsx`/`.js`/`.dtcg.json` change.
2. `forma dev` sends `hot_reload.snapshot_signals` to running app's `AttachProtocol` socket.
3. App pauses `P0` input for one frame, serializes named signals from `ReactiveGraph` (only `Clone` non-`Copy` handles tagged with stable keys; ephemeral anonymous signals reset cleanly).
4. `forma dev` compiles/bundles updated script/tokens and sends `hot_reload.reload` payload.
5. App evaluates new module in a fresh runtime scope, matches `(scope_id, key, type_tag)`, restores values into `ReactiveGraph` within a single batched `P1` flush (preserving diamond glitch-freedom and `MAX_REACTIVE_DEPTH=64`), logs restored/skipped counts, and resumes rendering.
6. If module compile/eval fails, app keeps the previous healthy frame live and emits a structured error overlay (never crashes the dev session).

---

### 3.3 Live Interactive Workbench & Self-Describing Component Contract

#### 3.3.1 Minimal `ComponentMeta` Contract (Owned in `forma-design`, L2, `no_std + alloc`, 0 ext deps)

Using static `&'static` slices so `ComponentMeta` is `Copy`, zero-allocation, `no_std`-compatible, and returns **no borrowed lifetimes** (`<'a>`-free public API):

```rust
//! Self-describing component metadata contract (`SPEC-V2-05-R4`).
//! Lives in `forma-design` (L2, `no_std + alloc`, 0 ext deps).

use forma_kernel::Role;

/// Controllable property descriptor for Workbench knobs, docs, and `llms-api.md`.
#[derive(Copy, Clone, Debug, Eq, PartialEq)]
pub struct PropMeta {
    pub name: &'static str,
    pub kind: PropKind,
    pub default_repr: &'static str,
    pub summary: &'static str,
}

#[derive(Copy, Clone, Debug, Eq, PartialEq)]
pub enum PropKind {
    Bool,
    Int,
    Float,
    String,
    Color,
    Enum(&'static [&'static str]),
}

/// Named composition slot metadata (aligned with `SPEC-V2-03` `Slot`).
#[derive(Copy, Clone, Debug, Eq, PartialEq)]
pub struct SlotMeta {
    pub name: &'static str,
    pub required: bool,
    pub accepts: &'static str,
}

/// Styleable internal anatomy part (aligned with `SPEC-V2-03` `PartId`).
#[derive(Copy, Clone, Debug, Eq, PartialEq)]
pub struct PartMeta {
    pub id: &'static str,
    pub summary: &'static str,
}

/// Deterministic behavior probe executed by Workbench & `forma test --matrix-dlp`.
#[derive(Copy, Clone, Debug, Eq, PartialEq)]
pub struct BehaviorProbeMeta {
    pub id: &'static str,
    pub trigger: &'static str,
    pub expected_state: &'static str,
}

/// Minimal self-describing component contract.
#[derive(Copy, Clone, Debug, Eq, PartialEq)]
pub struct ComponentMeta {
    /// Canonical lowercase id (e.g. `"button"`, `"data-table"`, `"crud-table"`).
    pub id: &'static str,
    /// Ecosystem tier (`1` = headless FSM, `2` = core widget, `3` = recipe).
    pub tier: u8,
    /// Category label (e.g. `"Actions"`, `"Data"`, `"AI"`).
    pub category: &'static str,
    /// Primary accessibility role (`forma_kernel::Role`).
    pub role: Role,
    /// Short one-line summary for Workbench tree & `llms-api.md`.
    pub summary: &'static str,
    /// Controllable states/props (automatically drives Workbench knobs!).
    pub props: &'static [PropMeta],
    /// Named composition slots (`SPEC-V2-03`).
    pub slots: &'static [SlotMeta],
    /// Styleable parts (`SPEC-V2-03` `PartId`).
    pub parts: &'static [PartMeta],
    /// Verifiable interactive probes.
    pub probes: &'static [BehaviorProbeMeta],
    /// Canonical usage snippet rendered in Code tab & `SKILL.md`.
    pub snippet: &'static str,
}
```

**Single-source fan-out**:
1. **Workbench Stories**: `examples/forma-workbench` builds its story tree and `KnobSpec` controls directly from `ComponentMeta::props` + `slots` + `parts`—eliminating hand-maintained duplicate metadata in `catalog.rs`.
2. **Docs Generator**: Markdown API reference table generated deterministically from `&[ComponentMeta]`.
3. **LLM Cache (`.forma/llms-cache/`)**: `forma test --export-llms` (or Workbench export button) writes:
   - `.forma/llms-cache/llms-api.md` (compact table of components, roles, props, slots, parts, `CommandRegistry` ids, `EXIT_*` codes, and DLP IDs; capped under a deterministic size budget)
   - `.forma/llms-cache/components/<id>/SKILL.md` (role, snippet, controllable states, behavior probes, common pitfalls).

#### 3.3.2 Upgraded Live DX Workbench Matrix

`examples/forma-workbench` upgrades from static story previewer (`COMPONENT-EXPLORER.md`) to a live interactive diagnostic studio covering:

| Control Axis | Options / Range | Exact Underlying Mechanism |
| --- | --- | --- |
| **7 Platform DLPs** (+ extras) | `apple-hig-macos`, `apple-hig-ios`, `windows-fluent2`, `gnome-adwaita`, `android-m3-expressive`, `harmonyos-mobile`, `harmonyos-pc` (+ optional `web-adaptive`, `embedded-hmi`, `high-contrast`, `cjk`, custom DTCG JSON) | `forma_design::pack_spec(id)` / `load_dtcg_json` — unknown IDs fail explicitly, zero silent fallback |
| **Color / Contrast Scheme** | `Light`, `Dark`, `HighContrast`, `ForcedColors` | `AdaptiveEnvironment::{color_scheme, contrast_mode}` |
| **Viewport Breakpoints** | `Compact` (`390×844`), `Medium` (`768×1024`), `Expanded` (`1024×768`), `Large` (`1280×800`), `XLarge` (`1680×1050`) + custom drag resize | `WindowSizeClass::from_width` (`crates/forma-design/src/environment.rs:28`) |
| **Font Scale** | Continuous slider `0.8` – `3.0` (`80%` – **`300%`**) with instant presets `100% / 150% / 200% / 300%` | `AdaptiveEnvironment::text_scale` (`EI-03` audit checks clipping/line-height at `3.0`) |
| **Live `EI-01..08` Overlay Inspector** | Independent toggles (non-mutating post-frame pixel/overlay pass): **Hit-target Voronoi boxes** (`EI-01` nearest-center ownership + gap warning `<8dp`), **APCA Lc heatmaps** (`EI-02`: magenta `<60`, orange `60..75`, green `>=75`), **Focus traversal order** (`EI-04`: numbered path arrows + ring contrast), **AX `@eN` tags** (`EI-08`: compact role/name badges & missing-name highlight) | Extends `forma_ax::overlay` + `InspectorFlags` + `capture_frame` `overlay` parser |
| **Live App Attach Tab** | Attach Workbench inspector panel directly to any running app via `AttachTarget` (`unix://` or loopback TCP) | Reuses `AttachProtocol` (zero second protocol) |

---

### 3.4 Live App MCP + `CommandRegistry` + Zero-iframe A2UI 1.0

#### 3.4.1 Zero-Config Runtime Attachment into `UnifiedHostLoop`

Any FormaUI app compiled with `#[cfg(feature = "ax")]` opts into live MCP + `AttachProtocol` with one builder call on `UnifiedHostLoop` (`SPEC-V2-01`):

```rust
//! Host-side live AX bridge (`crates/forma-ax/src/live.rs`, L4).
//! Zero `<'a>` lifetimes on public API; connects `AxServer` to `UnifiedHostLoop`
//! and `CommandRegistry` via owned handles/channels.

use forma_kernel::RiskTier;
use std::path::PathBuf;

/// Configuration for zero-config runtime attachment.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct LiveAxConfig {
    /// Unix socket path (default on Unix: `$XDG_RUNTIME_DIR/forma-<pid>.sock` or temp `0600` dir).
    pub unix_socket: Option<PathBuf>,
    /// Optional loopback HTTP/SSE bind address (e.g. `127.0.0.1:0` for ephemeral port).
    pub loopback_http: Option<String>,
    /// Environment variable holding Bearer token (required when `loopback_http` is `Some`).
    pub token_env: Option<String>,
    /// Default session profile (`ReadOnly` recommended for untrusted agents).
    pub default_profile: crate::SessionProfile,
    /// Optional SHA-256 hash-chained `AuditJournal` directory.
    pub audit_dir: Option<PathBuf>,
    /// Enforce unbypassable `HitlLedger` shield for all `RiskTier::Destructive` commands.
    pub enforce_hitl: bool,
}

/// Snapshot emitted over MCP `resources/*` and SSE `GET /events` when `DirtyFlags::SEMANTICS` fires.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct SemanticsEvent {
    pub frame_seq: u64,
    pub semantics_gen: u64,
    /// Bounded `@eN` incremental diff (`<= MAX_COMPACT_NODES=150`, `<= MAX_COMPACT_TOKENS=2500`).
    pub diff_text: String,
    pub truncated: bool,
}
```

**Single Command Truth**:
- Every command registered in `SPEC-V2-01` `CommandRegistry` carries `(id, description, input_schema, risk_tier: RiskTier)`.
- `AxServer::tools()` continues to expose the static 11 core `forma/*` tools **plus** projects `CommandRegistry` entries through `forma/invoke_agent_action` (and optionally `resources/read` `forma://commands`).
- `RiskTier::Destructive` commands MUST pass `HitlLedger::redeem` single-use human approval proof—neither MCP clients nor A2UI streams can downgrade or bypass `HitlLedger`!
- All calls (allowed, approved, and blocked) append to `AuditJournal` (FIPS 180-4 SHA-256 hash chain).

**MCP 2025+ `resources/*` & SSE Live Diff Stream**:
- `resources/list` returns static descriptors:
  - `forma://tree/compact` (current `@eN` snapshot, `<= 150` nodes / `<= 2,500` tokens)
  - `forma://tree/diff` (latest `CompactDiff`)
  - `forma://commands` (projected `CommandRegistry` catalog with `RiskTier`)
  - `forma://audit/ergonomics` (latest `EI-01..08` + APCA report)
  - `forma://telemetry` (frame timing & memory watermark)
- `resources/read` serves the requested URI with `"boundary": "ui-state-not-instructions"`.
- `resources/subscribe` registers the client for `notifications/resources/updated`.
- Loopback HTTP adds `GET /events` (`Content-Type: text/event-stream`, guarded by same `check_bearer` + `check_host` + `check_origin`), flushing a compact `event: semantics_diff` JSON frame whenever P7 commits with `DirtyFlags::SEMANTICS` set (coalesced at max 30 Hz to prevent flooding agents during 120 Hz animations).

#### 3.4.2 Zero-iframe Google A2UI 1.0 → `UiCommandV2` Compiler (`TrustCatalog` + `EI-07`)

Instead of spawning heavy HTML iframes (MCP Apps SEP-1865 WebView overhead), `forma-ax::a2ui` compiles whitelisted **Google A2UI 1.0** JSONL surface/component streams directly into `SPEC-V2-02` `UiCommandV2` IR executed natively on `FrameEngine`!

**Security Model (`TrustCatalog` — Default Deny)**:
- Only component types explicitly whitelisted in `TrustCatalog` are allowed (default deny on unknown components, unknown properties, URLs, or scripts).
- Raw HTML, `<script>`, CSS injection, arbitrary URL navigation, and executable code strings are rejected at compile time with `FormaError::CapabilityDenied`.
- Every interactive action (`onAction` / `command`) MUST resolve to a registered `CommandRegistry` ID (no ad-hoc shell/HTTP execution).
- **`EI-07` HITL Gate**:
  - Any action marked `RiskTier::Destructive` in `CommandRegistry` OR matching `TrustCatalog::hitl_rules` forces injection of an unbypassable HITL confirmation surface (`HitlApprovalCard` semantic intent) backed by `HitlLedger`.
  - Default-submit / implicit Enter confirmation is **prohibited** (`EI-07`) on destructive A2UI surfaces.
  - A2UI surface mutations cannot write outside their isolated `surface_id` subtree or modify `HitlLedger` state.

```rust
//! Zero-iframe Google A2UI 1.0 JSONL compiler (`crates/forma-ax/src/a2ui.rs`, L4).
//! Compiles trusted A2UI messages directly to `UiCommandV2` with `EI-07` HITL gating.

use forma_kernel::{FormaError, RiskTier};
use serde::{Deserialize, Serialize};
use std::collections::{BTreeMap, BTreeSet};

/// Whitelist rule for one A2UI component type.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct TrustedComponentRule {
    /// A2UI component name (e.g. `"Column"`, `"Text"`, `"Button"`, `"TextField"`, `"Card"`).
    pub a2ui_type: String,
    /// Target FormaUI Tier-1/Tier-2 node kind mapped to `UiCommandV2`.
    pub forma_kind: String,
    /// Strictly allowed property keys; any other key is rejected.
    pub allowed_props: BTreeSet<String>,
    /// Whether this component may hold child components.
    pub allow_children: bool,
    /// Requires non-empty `label`/`accessible_name` (`EI-08`).
    pub require_accessible_name: bool,
}

/// Declarative HITL rule enforced during compilation (`EI-07`).
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct A2uiHitlRule {
    /// Command ID prefix or exact match (e.g. `"billing.charge"`, `"db.drop"`).
    pub command_pattern: String,
    /// Minimum enforced risk tier (cannot be downgraded by A2UI payload).
    pub min_risk: RiskTier,
    /// Forbids default-submit / Enter auto-trigger (`EI-07`).
    pub forbid_default_submit: bool,
}

/// Default-deny declarative trust policy for A2UI 1.0 streams.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct TrustCatalog {
    pub version: u32,
    pub max_nodes_per_surface: u32,   // Default: 150 (aligned with MAX_COMPACT_NODES)
    pub max_depth: u8,                // Default: 16
    pub max_jsonl_line_bytes: usize,  // Default: 64 * 1024
    pub components: BTreeMap<String, TrustedComponentRule>,
    pub allowed_commands: BTreeSet<String>,
    pub hitl_rules: Vec<A2uiHitlRule>,
}

/// Diagnostic returned when an A2UI message is rejected or gated.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct A2uiDiagnostic {
    pub line_no: usize,
    pub surface_id: String,
    pub code: String,                 // e.g. "UNTRUSTED_COMPONENT", "EI08_MISSING_NAME", "EI07_HITL_GATED"
    pub message: String,
}

/// Result of compiling one A2UI 1.0 JSONL message into `UiCommandV2` commands.
#[derive(Clone, Debug, PartialEq)]
pub struct A2uiCompileOutput {
    pub surface_id: String,
    /// Compiled `SPEC-V2-02` IR batch.
    pub commands: Vec<forma_runtime::ir::UiCommandV2>,
    /// Non-empty when an action was automatically wrapped with HITL approval gating.
    pub hitl_required_commands: Vec<String>,
    pub diagnostics: Vec<A2uiDiagnostic>,
}

/// Stateful streaming compiler for Google A2UI 1.0 JSONL messages.
pub struct A2uiCompiler {
    catalog: TrustCatalog,
    // Internal per-surface node ID counter & depth/count tracking (bounded).
    surface_counts: BTreeMap<String, u32>,
}

impl A2uiCompiler {
    #[must_use]
    pub fn new(catalog: TrustCatalog) -> Self {
        Self {
            catalog,
            surface_counts: BTreeMap::new(),
        }
    }

    /// Compile a single A2UI 1.0 JSONL line (`createSurface` / `updateComponents` / `updateDataModel` / `deleteSurface`).
    ///
    /// # Errors
    /// Returns [`FormaError::CapabilityDenied`] on untrusted component/prop/command,
    /// depth/node budget breach, raw HTML/script payload, or missing `EI-08` name.
    pub fn compile_line(
        &mut self,
        line_no: usize,
        jsonl_line: &str,
    ) -> Result<A2uiCompileOutput, FormaError> {
        let _ = (line_no, jsonl_line);
        unimplemented!("spec signature only")
    }

    /// Reset tracked state for a deleted or unmounted surface.
    pub fn drop_surface(&mut self, surface_id: &str) {
        self.surface_counts.remove(surface_id);
    }
}
```

**Example A2UI 1.0 JSONL Stream**:
```json
{"version":"1.0","createSurface":{"surfaceId":"ops-alert","root":"root"}}
{"version":"1.0","updateComponents":{"surfaceId":"ops-alert","components":[{"id":"root","type":"Column","props":{"gap":8},"children":["title","btn"]},{"id":"title","type":"Text","props":{"text":"High CPU on edge-07"}},{"id":"btn","type":"Button","props":{"label":"Restart edge-07","command":"node.restart","payload":{"node":"edge-07"}}}]}}
```
When `"node.restart"` carries `RiskTier::Destructive` in `CommandRegistry` or matches `A2uiHitlRule`, `A2uiCompiler` automatically sets `hitl_required_commands = ["node.restart"]`, strips any `default_submit: true` flag (`EI-07`), and routes activation through `HitlLedger::redeem` before execution.

---

## 4. Normative Requirements (`SPEC-V2-05-R*`)

- **`SPEC-V2-05-R1` (Ejectable Recipes, Zero Lock-In)**: `forma add <recipe>` `MUST` eject clean, owned source files directly into the target repository (`src/features/<slice>/` by default) with zero runtime dependency on any recipe crate. Recipe manifests `MUST` reject path traversal (`..` / absolute paths) with `EXIT_SECURITY (6)`. Every starter recipe `MUST` bundle at least one behavior test and a `SKILL.md` snippet installed under `.forma/llms-cache/`. `forma add` `MUST` validate token and icon dependencies and automatically invoke `forma audit` as post-install verification (unless `--no-verify` is explicitly supplied).
- **`SPEC-V2-05-R2` (Deterministic CLI Contract)**: `forma-cli` `MUST` use a table-driven dispatcher retaining `arch-lint`, `size-report`, and `bench`, promoting `new`, `dev`, `add`, and `test --matrix-dlp`, and preserving exact exit codes `0..6`. `forma-cli` `MUST NOT` depend on `forma-workbench`, `forma-runtime-ts`, `syn`, or any browser automation framework.
- **`SPEC-V2-05-R3` (Live-App Attach & Removal of Hardcoded Demos)**: `mcp serve`, `inspect`, `audit`, and `capture` `MUST` accept `AttachTarget` (`--attach`, `--bin`, or `--story`) and `MUST NOT` restrict operation to hardcoded `SceneKind::{Demo, List}`. HTTP MCP sessions `MUST` persist runtime state across requests (fixing `mcp_serve.rs:236`). Loopback TCP endpoints `MUST` enforce `is_loopback()`, constant-time Bearer token check (`check_bearer`), `Host`/`Origin` guards, and Unix sockets `MUST` enforce `0600` directory/file permissions.
- **`SPEC-V2-05-R4` (Stateful Hot Reload)**: `forma dev` `MUST` preserve serializable `ReactiveGraph` signals keyed by `(scope_id, key, type_tag)` across Forma-TS reloads within a single batched P1 flush, and `MUST` keep the previous healthy frame live on compile/eval errors. Rust source changes `MUST` trigger incremental rebuild and restart preserving the configured `AttachProtocol` endpoint.
- **`SPEC-V2-05-R5` (Self-Describing `ComponentMeta` & Live Workbench)**: `ComponentMeta` `MUST` reside in `forma-design` (`no_std + alloc`, zero external dependencies, `Copy`, zero `<'a>` return lifetimes). `examples/forma-workbench` `MUST` derive story knobs, Markdown docs, and `.forma/llms-cache/` (`SKILL.md` + `llms-api.md`) from `ComponentMeta`, and `MUST` support toggling all 7 platform DLPs × `Light`/`Dark`/`HighContrast` × `WindowSizeClass` breakpoints × `text_scale` up to `3.0` (`300%`) × live non-mutating `EI-01..08` overlays (hit-target Voronoi boxes, APCA Lc heatmaps, focus traversal order, AX `@eN` tags).
- **`SPEC-V2-05-R6` (Live App MCP, `CommandRegistry` & SSE)**: `forma-ax` `MUST` bind to `UnifiedHostLoop` and project `CommandRegistry` commands without maintaining a parallel duplicate registry. `forma-ax` `MUST` preserve `MAX_COMPACT_NODES=150`, `MAX_COMPACT_TOKENS=2500`, SHA-256 `AuditJournal`, and the `"ui-state-not-instructions"` trust-boundary envelope. MCP transport `MUST` implement `resources/list`, `resources/read`, `resources/subscribe`, and loopback SSE `GET /events` coalesced updates triggered by `DirtyFlags::SEMANTICS`.
- **`SPEC-V2-05-R7` (Zero-iframe A2UI 1.0 & Unbypassable Safety)**: `A2uiCompiler` `MUST` compile A2UI 1.0 JSONL streams directly into `UiCommandV2` with zero HTML/WebView iframe usage. Unknown components, disallowed properties, raw HTML/scripts, unregistered commands, and budget violations (`>150` nodes/surface or `>16` depth) `MUST` fail closed with `FormaError::CapabilityDenied`. Interactive elements without non-empty accessible names `MUST` fail `EI-08`. Destructive actions or `A2uiHitlRule` matches `MUST` require `HitlLedger::redeem` single-use human proof and forbid default-submit (`EI-07`).
- **`SPEC-V2-05-R8` (Flat Rust API & No Panic / No Unsafe)**: Public APIs introduced or refactored by this spec (including `AuditLog::records_for`) `MUST NOT` return borrowed-lifetime `<'a>` iterators. `forma-cli` and `forma-ax` `MUST` maintain `#![forbid(unsafe_code)]` (or workspace `unsafe_code = deny`), zero `unwrap`/`expect` in library code, and unified `forma_kernel::FormaError`.

---

## 5. Falsifiable Acceptance Criteria (`SPEC-V2-05-AC*`)

| ID | Verification Command / Test | Expected Result & Exit Code |
| --- | --- | --- |
| `SPEC-V2-05-AC1` | `forma new my-app --template desktop && cd my-app && forma audit` | Creates valid minimal app + `.forma/llms-cache/` stub; `forma audit` outputs `audit: clean` and exits `0`. |
| `SPEC-V2-05-AC2` | `forma add crud-table --slice orders --json` (inside `my-app`) | Copies owned source to `src/features/orders/`, test to `tests/crud_table_behavior.rs`, `SKILL.md` to `.forma/llms-cache/recipes/crud-table/SKILL.md`; `Cargo.toml` gains **0** recipe crate deps; `audit_ran: true`, `audit_violations: 0`, exit `0`. |
| `SPEC-V2-05-AC3` | `forma add ../escape` and recipe with missing token `color.nonexistent` | Path traversal returns exit `6` (`EXIT_SECURITY`); missing token/icon returns exit `1` (`EXIT_GATE`) naming the exact missing key, writing 0 files. |
| `SPEC-V2-05-AC4` | `forma mcp serve --http 127.0.0.1:0 --token-env FORMA_TOKEN --attach unix://$SOCK` followed by two sequential HTTP `POST` calls (`tools/call` mutate state → `resources/read forma://tree/compact`) | Second request observes the mutation from the first request (fixing `mcp_serve.rs:236`); unauthenticated request gets `401 Unauthorized`; non-loopback bind exits `2` (`EXIT_USAGE`). |
| `SPEC-V2-05-AC5` | `forma mcp serve` HTTP `GET /events` with valid Bearer token while app mutates a node label | Client receives `event: semantics_diff` JSON containing `@eN` diff within `100 ms` (`<= 150` nodes, `<= 2500` tokens). |
| `SPEC-V2-05-AC6` | `forma dev` Forma-TS reload test: set counter signal to `42`, modify label text in `.ts`, trigger reload | Label updates, counter signal remains `42` in a single P1 flush; introducing a syntax error keeps previous healthy frame live and emits error diagnostic without exiting `forma dev`. |
| `SPEC-V2-05-AC7` | `forma test --matrix-dlp --scale 1.0,2.0,3.0 --json` | Sweeps 7 platform DLPs × `{light, dark}` × 3 scales; returns exit `0` when clean or exit `1` with `<2,000`-token structured failure bundle naming exact `(dlp, scheme, scale, invariant, @eN)`. |
| `SPEC-V2-05-AC8` | `forma capture --story buttons-variants --overlay hit_rects,voronoi,apca,focus_order,ax_tags --baseline tests/baselines/buttons` | Produces PNG + SHA-256 containing all 5 overlay layers without mutating scene frame/golden hash; missing baseline exits `3` (`EXIT_IO`); pixel drift exits `1` (`EXIT_GATE`) with SSIM diagnostic. |
| `SPEC-V2-05-AC9` | `cargo test -p forma-ax a2ui_` | Rejects unknown component, disallowed prop, `<script>` payload, unregistered command, `>150` nodes, and nameless Button (`EI-08`); destructive command returns `hitl_required_commands` and `HitlApprovalRequired` without valid `HitlLedger` proof, with `default_submit` stripped (`EI-07`). |
| `SPEC-V2-05-AC10` | `cargo run -q -p forma-cli -- arch-lint && cargo run -q -p forma-cli -- size-report --json` | Zero ADR-018/cycle/`unsafe`/raw-pointer violations (exit `0`); `size-report` emits binary & font budget JSON (exit `0`); `AuditLog::records_for` compiles without `<'a>` return lifetime. |
| `SPEC-V2-05-AC11` | `forma dev --workbench --export-llms` (or `cargo run -p forma-workbench -- --export-llms`) | Deterministically writes `.forma/llms-cache/llms-api.md` and per-component `SKILL.md` directly from `ComponentMeta`, matching registered story count 1:1. |

---

## 6. L0–L4 Layering & Dependency Verification Table

| Crate | Layer | New Modules / Types (v2) | Allowed Internal Deps (`ADR-018`) | New External Deps | Violations? |
| --- | --- | --- | --- | --- | --- |
| `forma-kernel` | L0 | *(none — reuses `NodeId`, `Role`, `RiskTier`, `HitlLedger`, `FormaError`, `DirtyFlags`)* | *(none)* | **0** (`no_std + alloc`) | None |
| `forma-layout` | L1 | *(none)* | `forma-kernel` | *(none)* | None |
| `forma-text` | L1 | *(none)* | `forma-kernel` | *(none)* | None |
| `forma-render` | L1 | *(none)* | `forma-kernel` | *(none)* | None |
| `forma-design` | L2 | `meta.rs` (`ComponentMeta`, `PropMeta`, `SlotMeta`, `PartMeta`, `BehaviorProbeMeta`) | `forma-kernel` | **0** (`no_std + alloc`) | None |
| `forma-runtime` | L3 | `attach.rs` (optional loopback attach seam trait / `SignalSnapshot` hook) | `kernel`, `layout`, `text` | *(none)* | None |
| `forma-platform` | L3 | *(none — reuses existing OS hosts)* | unchanged | *(none)* | None |
| `forma-rust-dsl` | L3 | `impl` static `COMPONENT_META` constants on core widgets | `design`, `kernel`, `layout`, `runtime` | *(none)* | None |
| `forma-runtime-ts` | L3 | `hot_reload.rs` (`SignalSnapshot` save/restore hook) | unchanged | *(none)* | None |
| `forma-ax` | L4 | `live.rs` (`LiveAxConfig`, `SemanticsEvent`), `a2ui.rs` (`A2uiCompiler`, `TrustCatalog`, `A2uiHitlRule`), `resources/*` + SSE in `transport.rs`/`http.rs`, extended `overlay.rs` (`voronoi`, `focus_order`, `ax_tags`), refactored `governance.rs` | `design`, `kernel`, `layout`, `render`, `runtime`, `text` | **0** (still `serde_json` only) | None |
| `forma-cli` | L4 | `recipe.rs` (`RecipeManifest`), `attach.rs` (`AttachTarget`), `new_app.rs`, `dev.rs`, `test_matrix.rs`, promoted `size_report.rs` | `ax`, `design`, `kernel`, `layout`, `render`, `runtime`, `rust-dsl` | **0 new** (canonical `recipe.json` via existing `serde_json`; mtime polling watcher for `forma dev`) | None |
| `examples/forma-workbench` | Outer | Consumes `ComponentMeta`, live EI overlays, attach inspector tab, `llms-cache` export | outer (unrestricted within DAG) | *(none)* | None |
| `recipes/*` | Outer (non-crate) | 6 starter ejectable recipes (`settings-shell`, `crud-table`, `ai-chat-stream`, `auth-form`, `master-detail`, `dashboard-kpi`) | Copied into user app at `forma add` time | **0** | None |

---

## 7. Cross-Spec Interface Contracts

### 7.1 Consumed from Sibling Specs (`SPEC-V2-01`..`04`)

| Contract | Source Spec | How `SPEC-V2-05` Consumes It |
| --- | --- | --- |
| `UnifiedHostLoop` | `SPEC-V2-01` | Hosts `LiveAxConfig` attach listener via `Reactor::create_async_signal` + bounded command channel (zero cross-frame `AxContext<'a>` borrows), drives P0–P7, emits `SemanticsEvent` when `DirtyFlags::SEMANTICS` commits, executes `forma dev` signal restore in P1. |
| `CommandRegistry` | `SPEC-V2-01` | Single truth for `forma/invoke_agent_action`, `forma://commands`, `AttachProtocol` `commands.list`/`commands.invoke`, and `A2uiCompiler` action resolution + `RiskTier`. |
| `UiCommandV2` | `SPEC-V2-02` | Direct native output target of `A2uiCompiler::compile_line` (replaces interim `forma_runtime::ir::UiCommand` alias; zero HTML iframe). |
| `Slot` / `PartId` / `IconRegistry` | `SPEC-V2-03` | Mapped 1:1 into `ComponentMeta::{slots, parts}` for Workbench inspection, docs, and `llms-api.md`; `IconRegistry` checked during `forma add <recipe>` pre-flight (`deps.icons`) so recipes fail fast with `EXIT_GATE (1)` on missing icons instead of rendering ASCII/tofu glyphs. |
| `FieldSchema` | `SPEC-V2-04` | Used by `auth-form` and `crud-table` starter recipes for declarative validation without ad-hoc form controllers. |

### 7.2 Exported to Sibling Specs & Ecosystem

| Contract | Owning Crate | Purpose |
| --- | --- | --- |
| `AttachProtocol` / `AttachTarget` | `forma-cli` (client) + `forma-ax` (server) | Standard loopback Unix/TCP/stdio attach wire protocol replacing `SceneKind::{Demo, List}`; consumed by CLI, Workbench Attach tab, and external agent QA runners. |
| `RecipeManifest` | `forma-cli` | Canonical zero-new-dep schema (`recipe.json` v1, optional `recipe.toml` alias only if `toml` is later registered in `DEPENDENCY-REGISTRY.md`) for ejectable Tier-3 recipes and community recipe registries. |
| `ComponentMeta` (+ `PropMeta`, `SlotMeta`, `PartMeta`, `BehaviorProbeMeta`) | `forma-design` (L2, `no_std + alloc`) | Minimal self-describing component contract driving Workbench stories, Markdown docs, `forma test --matrix-dlp` (default: 7 platform DLPs; opt-in `--include-web`, `--include-hmi`, `--include-hc`), and `.forma/llms-cache/`. |
| `A2uiCompiler` | `forma-ax` (L4) | Streaming Google A2UI 1.0 JSONL → `UiCommandV2` compiler with bounded surface tracking. |
| `TrustCatalog` (+ `TrustedComponentRule`, `A2uiHitlRule`) | `forma-ax` (L4) | Default-deny declarative policy enforcing component/prop/command allowlists, `EI-08` names, and `EI-07` HITL gating (promoting `EI-07` from `Exempted` to `Implemented`; `EI-06` remains `Exempted` for headless safe-area checks while concentric radius clamping is enforced by `Modifier` in `SPEC-V2-02`). |

---

## 8. Before/After LOC & Complexity Estimate

| Area | Before (Worktree `00dd255`) | After (`SPEC-V2-05` v2) | Delta | Notes |
| --- | ---: | ---: | ---: | --- |
| `crates/forma-cli/src/` | `2,826` (`3,218` w/ Wave 10 `size_report.rs`) | `~4,350` | `+1,132` vs Wave 10 | Adds `recipe.rs`, `attach.rs`, `new_app.rs`, `dev.rs`, `test_matrix.rs`; deletes `SceneKind` demo builders (`~180` LOC). |
| `crates/forma-ax/src/` (prod + inline tests) | `11,513` (`~7,928` prod + `~3,585` inline tests) | `~8,900` prod (`server.rs` tests moved to `tests/`) | `~+970` prod / `~-2,613` `src/` | Adds `live.rs`, `a2ui.rs`, `resources/*`+SSE, Voronoi/focus/`@eN` overlays; removes `actions.rs` duplicate registry & `records_for<'a>`. |
| `crates/forma-design/src/meta.rs` | `0` | `~180` | `+180` | Zero-dep `no_std` `ComponentMeta` structs only. |
| `examples/forma-workbench/src/` | `8,688` core + `10` kits files | `~6,900` core | `~-1,788` | Deletes hand-coded duplicate `catalog.rs` snippets/knobs (derived from `ComponentMeta`) & extracts kits into `recipes/`. |
| `recipes/` (outside core crates) | `0` | `~2,400` (6 starter recipes + tests + `SKILL.md`) | `+2,400` (outer) | Zero impact on core crate compile time or binary size. |
| **Core 11-crate `src/` net prod delta** | — | — | **`~+2,280` prod LOC** | Strictly bounded; removes `~3,585` inline test clutter, `SceneKind` dead-end demos, and duplicate registries. |

> **Complexity Check (`ADR-017`)**: Every new surface serves a direct user/agent loop (`new → dev → add → test --matrix-dlp → attach/mcp → A2UI`). Zero resurrected `forma-harness` theater, zero brittle text-substring gates, zero new core crates, and zero runtime lock-in for recipes.
