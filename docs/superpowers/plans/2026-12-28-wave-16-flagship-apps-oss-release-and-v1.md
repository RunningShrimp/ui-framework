# Wave 16: Flagship Apps (`Forma-Inspect` & `Forma-HMI-Twin`), OSS Governance, `crates.io` & `v1.0` Freeze Implementation Plan

> **For agentic workers:** REQUIRED SUB-SKILL: Use superpowers:subagent-driven-development (recommended) or superpowers:executing-plans to implement this plan task-by-task. Steps use checkbox (`- [ ]`) syntax for tracking.

**Goal:** Ship two real dogfooding flagship apps (`apps/forma-inspect/` and `apps/forma-hmi-twin/`), clean up stale governance docs (`INSTANCE.md`, `ai-native-harness-and-governance.md`, `ADR-H01..H06`), complete OSS discoverability & licensing (`LICENSE-MIT`, `LICENSE-APACHE`, `CONTRIBUTING.md`, `SECURITY.md`, `llms.txt`, `.well-known/skills/index.json`), enable `crates.io` publication + reusable `forma-test` GitHub Action with Playwright/Electron benchmark, and freeze the `v1.0` API contract (`ADR-025`).

**Architecture:** Both flagship apps live outside `crates/` under `apps/` (preserving `ADR-018` 11 core crates) and reuse `forma-rust-dsl`, `forma-ax::LiveAxBridge`, `forma-design`, `recipes/`, and Wave 14/15 backends without adding business widgets to core crates. Stability guarantees are enforced mechanically by golden contract snapshot tests covering `forma-kernel`, `forma-design`, `forma-ax`, and `FUIC v2` wire bytes.

**Tech Stack:** Rust 2024 (`rust-version = "1.92"`), `forma-ax` `LiveAxBridge`, Python `HilHarness` (Wave 14), DRM/KMS + `embedded_hmi_pack` (Wave 15), GitHub Composite Actions, `cargo publish --dry-run`, Podman `docker.io/library/rust:1.99-trixie`.

**Spec:** `docs/sdd/v3/SPEC-V3-05-FLAGSHIP-APPS-OSS-RELEASE-AND-V1-FREEZE.md` (with `docs/sdd/v3/TASK-CHARTER.md` and `docs/adr/ADR-017-CODE-IS-A-LIABILITY.md`)

## Global Constraints

- Core `crates/` strictly locked at **11** (`ADR-018`); `apps/` and `.github/actions/` do NOT add core crates.
- Zero new business-specific widgets inside `crates/forma-rust-dsl`.
- `Forma-Inspect` budgets: stripped release binary `< 8,388,608` bytes (`8 MiB`), steady-state RSS `< 30 MB`.
- All transitive default dependencies MUST be compatible with `MIT OR Apache-2.0` (zero GPL/AGPL).
- `.github/actions/forma-test` MUST use `permissions: contents: read` and pinned toolchain versions.
- `AGENTS.md` strictly `<= 3000` chars.

## Verified Baseline at 558a51a

- `[workspace.package]` already declares `license = "MIT OR Apache-2.0"`; root `LICENSE-MIT`, `LICENSE-APACHE`, `CONTRIBUTING.md`, `SECURITY.md`, and `llms.txt` do NOT exist yet.
- `.well-known/skills/index.json` has only 1 entry (`forma-kernel`, 140 bytes).
- Exactly 4 crates still carry `publish = false`: `crates/forma-design/Cargo.toml`, `crates/forma-layout/Cargo.toml`, `crates/forma-rust-dsl/Cargo.toml`, and `bindings/forma-uniffi/Cargo.toml`.
- `docs/architecture/ai-native-harness-and-governance.md` and `docs/adr/ADR-H01..H06` still cite deleted `crates/forma-harness`.
- `docs/project/INSTANCE.md` still has `UNKNOWN`/`pending` rows for confirmed decisions.

## Review Focus

1. **`Forma-Inspect` binary bloat or RSS regression above `8 MiB` / `30 MB`**: release build step MUST verify stripped size and measure Wayland/headless RSS directly (pinned in Task 1).
2. **`Forma-HMI-Twin` HITL bypass on parameter calibration**: calibration command MUST be rejected when `HitlLedger` approval token is missing/expired/replayed (pinned in Task 2).
3. **Broken paths inside `.well-known/skills/index.json` or exceeding `budget_chars`**: automated JSON validator MUST verify every `path` exists and total chars stay within budget (pinned in Task 4).
4. **Topological `cargo publish --dry-run` failing due to missing `description`/`license`/`repository` or cyclic dev-deps**: verify exact L0→L4 order in Task 5.
5. **Silent wire-protocol or MCP tool-schema breakage after `v1.0` freeze**: golden contract tests MUST fail on any changed `FUIC v2` magic/opcode or renamed `forma-ax` tool (pinned in Task 7).

## File Map

| Action | Path | Responsibility |
| --- | --- | --- |
| Create | `apps/forma-inspect/{Cargo.toml,src/main.rs,src/ui.rs}` | Flagship App #1: self-inspectable MCP & Agent desktop debugger |
| Create | `apps/forma-hmi-twin/{Cargo.toml,src/main.rs,src/domain.rs,hil/test_hmi_twin.py}` | Flagship App #2: dual-target RPi DRM/KMS + desktop/OHOS console + Python HIL |
| Modify | `docs/project/INSTANCE.md` | Populate confirmed 2026-12-27 strategic decisions & gates |
| Modify | `docs/architecture/{ai-native-harness-and-governance.md,FORMAUI-ARCHITECTURE-MASTER.md}` | Replace active `crates/forma-harness` references with `forma-ax` + `forma-cli` |
| Modify | `docs/adr/ADR-H01*.md`..`ADR-H06*.md` | Mark status `Superseded by ADR-018 / ADR-024` |
| Modify | `.well-known/skills/index.json` | Expand skill catalog across active crates & recipes |
| Create | `llms.txt`, `LICENSE-MIT`, `LICENSE-APACHE`, `CONTRIBUTING.md`, `SECURITY.md` | Root OSS governance & Agent discovery files |
| Modify | `crates/{forma-design,forma-layout,forma-rust-dsl}/Cargo.toml`, `bindings/forma-uniffi/Cargo.toml` | Remove `publish = false` and complete crate metadata |
| Create | `.github/actions/forma-test/action.yml` | Reusable headless matrix test Composite Action |
| Create | `docs/acceptance/BENCHMARK-VS-PLAYWRIGHT-ELECTRON.md` | Reproducible speed/RSS/token benchmark report |
| Create | `docs/adr/ADR-025-V1-API-STABILITY-CONTRACT.md` | `v1.0` stability policy for kernel, design, ax, and `FUIC v2` |
| Create | `tests/v1_contract_freeze.rs` | Golden snapshot contract tests for `v1.0` surfaces |

---

### Task 1: Flagship App #1 `Forma-Inspect` (`apps/forma-inspect/`) (`SPEC-V3-05-R1`)

**Files:**
- Create: `apps/forma-inspect/Cargo.toml`
- Create: `apps/forma-inspect/src/{main.rs,ui.rs}`
- Test: `apps/forma-inspect/src/ui.rs`

**Interfaces:**
- Consumes: `forma-rust-dsl`, `forma-ax::LiveAxBridge`, `forma-text` persistent `IncrementalHighlighter`
- Produces: self-inspectable desktop binary with `TreeView`, `DataTable`, syntax-highlighted `LogViewer`, `CommandPalette`, and `HitlApprovalCard`

- [ ] **Step 1: Write the failing test**

Add `forma_inspect_self_exposes_ax_tree_with_all_five_core_views` verifying `LiveAxBridge` returns valid `@eN` nodes covering TreeView, DataTable, LogViewer, CommandPalette, and HitlApprovalCard.

- [ ] **Step 2: Implement `apps/forma-inspect/`**

Compose existing DSL v2 widgets and `recipes/` patterns (zero new widgets added to `crates/forma-rust-dsl`). Enable `opt-level = "z"`, `lto = true`, `strip = true` in release profile.

- [ ] **Step 3: Build, verify size/RSS budgets, and run tests**

Run: `cargo test --manifest-path apps/forma-inspect/Cargo.toml && cargo build --release --manifest-path apps/forma-inspect/Cargo.toml && ls -l apps/forma-inspect/target/release/forma-inspect`
Expected: PASS, stripped binary `< 8,388,608` bytes, steady-state RSS `< 30 MB`.

- [ ] **Step 4: Commit**

```bash
git add apps/forma-inspect
git commit -m "feat(apps): ship self-inspectable Forma-Inspect flagship desktop debugger"
```

### Task 2: Flagship App #2 `Forma-HMI-Twin` (`apps/forma-hmi-twin/`) (`SPEC-V3-05-R2`)

**Files:**
- Create: `apps/forma-hmi-twin/{Cargo.toml,src/main.rs,src/domain.rs,hil/test_hmi_twin.py}`
- Test: `apps/forma-hmi-twin/src/domain.rs`, `apps/forma-hmi-twin/hil/test_hmi_twin.py`

**Interfaces:**
- Consumes: `embedded_hmi_pack` (`|Lc| >= 75`), `HitlLedger`, `DrmKmsPipeline` (Wave 15), Python `HilHarness` (Wave 14)
- Produces: dual-feature crate (`--features device` and `--features console`) + Python HIL calibration test

- [ ] **Step 1: Write the failing tests**

Add Rust test `hmi_calibration_blocks_without_valid_hitl_token` (blocks missing/expired/replayed token, accepts valid once) and Python test `test_hmi_twin.py` exercising alarm & HITL calibration flows.

- [ ] **Step 2: Implement `domain.rs`, `main.rs`, and `hil/test_hmi_twin.py`**

Share 100% of telemetry/calibration state and view definitions across `device` (RPi DRM/KMS + rotary + `HMI_CJK_16`) and `console` (desktop/HarmonyOS companion) features.

- [ ] **Step 3: Verify both feature builds and tests**

Run: `cargo check --manifest-path apps/forma-hmi-twin/Cargo.toml --features device && cargo check --manifest-path apps/forma-hmi-twin/Cargo.toml --features console && cargo test --manifest-path apps/forma-hmi-twin/Cargo.toml`
Expected: PASS.

- [ ] **Step 4: Commit**

```bash
git add apps/forma-hmi-twin
git commit -m "feat(apps): ship Forma-HMI-Twin dual-target edge HMI and companion console"
```

### Task 3: Sync `INSTANCE.md` & Clean Stale `forma-harness` Docs/ADRs (`SPEC-V3-05-R3`)

**Files:**
- Modify: `docs/project/INSTANCE.md`
- Modify: `docs/architecture/ai-native-harness-and-governance.md`
- Modify: `docs/architecture/FORMAUI-ARCHITECTURE-MASTER.md`
- Modify: `docs/adr/ADR-H01*.md`..`ADR-H06*.md`

**Interfaces:**
- Consumes: locked decisions in `docs/research/FUTURE-DIRECTION-AND-ROADMAP.md` §7
- Produces: clean current-state governance docs free of active `crates/forma-harness` claims

- [ ] **Step 1: Update `INSTANCE.md`, mark `ADR-H01..H06` `Superseded`, and rewrite stale architecture headers**

Clearly point readers to `forma-ax` + `forma-cli` under `ADR-018` / `ADR-024`. Preserve historical context only inside explicit archive banners.

- [ ] **Step 2: Verify cleanup**

Run: `rg -n "crates/forma-harness" docs/architecture/ && head -n 5 docs/adr/ADR-H0*.md`
Expected: `crates/forma-harness` appears only in historical archive notes; all 6 `ADR-H0*` files show `Superseded`.

- [ ] **Step 3: Commit**

```bash
git add docs/project/INSTANCE.md docs/architecture docs/adr/ADR-H0*.md
git commit -m "docs(governance): sync INSTANCE.md and supersede stale forma-harness docs"
```

### Task 4: Root OSS Files, `llms.txt` & Expanded `.well-known/skills/index.json` (`SPEC-V3-05-R4`)

**Files:**
- Create: `LICENSE-MIT`, `LICENSE-APACHE`, `CONTRIBUTING.md`, `SECURITY.md`, `llms.txt`
- Modify: `.well-known/skills/index.json`

**Interfaces:**
- Consumes: workspace `MIT OR Apache-2.0` license declaration, active `SKILL.md` files
- Produces: valid JSON skills index + root OSS community & Agent discovery files

- [ ] **Step 1: Create root OSS standard files and concise `llms.txt`**

Include 4-step workflow & PR gates in `CONTRIBUTING.md`, vulnerability reporting & `unsafe`/HITL scope in `SECURITY.md`, and CLI/Recipes/API quick map in `llms.txt`.

- [ ] **Step 2: Expand `.well-known/skills/index.json` and validate**

Run a Python check confirming valid JSON, every `path` exists on disk, and total `chars <= budget_chars`.

- [ ] **Step 3: Commit**

```bash
git add LICENSE-MIT LICENSE-APACHE CONTRIBUTING.md SECURITY.md llms.txt .well-known/skills/index.json
git commit -m "docs(oss): add root licenses, governance guides, llms.txt, and skills index"
```

### Task 5: Prepare `crates.io` Topological Publish (`SPEC-V3-05-R5`)

**Files:**
- Modify: `crates/forma-design/Cargo.toml`, `crates/forma-layout/Cargo.toml`, `crates/forma-rust-dsl/Cargo.toml`, `bindings/forma-uniffi/Cargo.toml`

**Interfaces:**
- Consumes: workspace metadata in root `Cargo.toml`
- Produces: `publish = false` removed from all 4 crates with valid `description`, `readme`, `categories`, `keywords`

- [ ] **Step 1: Update the 4 `Cargo.toml` files**

Remove `publish = false` and fill complete crate metadata inheriting `license`/`edition`/`repository` from workspace.

- [ ] **Step 2: Run topological `cargo publish --dry-run` checks**

Run: `cargo publish --dry-run -p forma-layout && cargo publish --dry-run -p forma-design && cargo publish --dry-run -p forma-rust-dsl && cargo publish --dry-run --manifest-path bindings/forma-uniffi/Cargo.toml`
Expected: PASS (exit `0`) or documented local-workspace `--allow-dirty` clean check.

- [ ] **Step 3: Commit**

```bash
git add crates/forma-design/Cargo.toml crates/forma-layout/Cargo.toml crates/forma-rust-dsl/Cargo.toml bindings/forma-uniffi/Cargo.toml
git commit -m "chore(release): prepare forma-design, layout, rust-dsl, and uniffi for crates.io"
```

### Task 6: Reusable `forma-test` GitHub Action & Benchmark Report (`SPEC-V3-05-R5`)

**Files:**
- Create: `.github/actions/forma-test/action.yml`
- Create: `docs/acceptance/BENCHMARK-VS-PLAYWRIGHT-ELECTRON.md`

**Interfaces:**
- Consumes: `forma-cli test --matrix-dlp --scale 1.0,2.0,3.0`
- Produces: reusable Composite Action with `permissions: contents: read` + reproducible cold-start/RSS/time/token benchmark table

- [ ] **Step 1: Author `.github/actions/forma-test/action.yml` and validate YAML**

Pin Rust toolchain version, accept inputs `manifest`, `scales`, `artifact-dir`, and upload `< 2k token` failure bundle.

- [ ] **Step 2: Record reproducible benchmark vs Playwright/Electron**

Populate `docs/acceptance/BENCHMARK-VS-PLAYWRIGHT-ELECTRON.md` with exact commands, hardware spec, cold start, RSS, suite duration, and semantic snapshot token counts.

- [ ] **Step 3: Commit**

```bash
git add .github/actions/forma-test/action.yml docs/acceptance/BENCHMARK-VS-PLAYWRIGHT-ELECTRON.md
git commit -m "feat(ci): add reusable forma-test GitHub Action and Playwright/Electron benchmark"
```

### Task 7: `ADR-025` `v1.0` Public API Contract Freeze & Golden Tests (`SPEC-V3-05-R6`)

**Files:**
- Create: `docs/adr/ADR-025-V1-API-STABILITY-CONTRACT.md`
- Create: `tests/v1_contract_freeze.rs`

**Interfaces:**
- Consumes: `forma-kernel` core types, `forma-design` DTCG/roles/icons, `forma-ax` 11 MCP tool schemas, `FUIC v2` magic/opcodes
- Produces: SemVer-guarded golden snapshot tests failing on any unapproved breaking change

- [ ] **Step 1: Write `tests/v1_contract_freeze.rs` golden checks**

Pin exact assertions for: `FUIC v2` magic bytes & opcode table, `forma-ax` 11 core tool names & `"ui-state-not-instructions"` envelope, `forma-kernel` `NodeId`/`DirtyFlags`/`FormaError` invariants, and `forma-design` `ColorRole`/`TextRole`/`IconId::BUILTINS` count.

- [ ] **Step 2: Author `ADR-025-V1-API-STABILITY-CONTRACT.md` and verify tests pass**

Run: `cargo test --test v1_contract_freeze`
Expected: PASS.

- [ ] **Step 3: Commit**

```bash
git add docs/adr/ADR-025-V1-API-STABILITY-CONTRACT.md tests/v1_contract_freeze.rs
git commit -m "docs(adr): freeze v1.0 API stability contract with golden snapshot tests"
```

## Wave Exit Gate

- [ ] Run full dual-OS gate:
  - `cargo fmt --all --check && cargo clippy --workspace --all-targets --all-features -- -D warnings && cargo test --workspace`
  - `cargo run -q -p forma-cli -- arch-lint && cargo run -q -p forma-cli -- codegen-ir --check`
  - `test -f LICENSE-MIT -a -f LICENSE-APACHE -a -f CONTRIBUTING.md -a -f SECURITY.md -a -f llms.txt`
  - `podman run --rm -v "$PWD:/work" -w /work docker.io/library/rust:1.99-trixie cargo test --workspace`
  - `test $(wc -m < AGENTS.md) -le 3000`
