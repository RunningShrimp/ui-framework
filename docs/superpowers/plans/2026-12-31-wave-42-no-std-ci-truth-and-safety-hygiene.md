# Wave 42: `no_std` Repair, CI Truth & Safety Hygiene Implementation Plan

> **For agentic workers:** REQUIRED SUB-SKILL: Use superpowers:subagent-driven-development (recommended) or superpowers:executing-plans to implement this plan task-by-task. Steps use checkbox (`- [ ]`) syntax for tracking.

**Goal:** Restore green `no_std` lib-test compilation (`FG-02`/`ci.yml:190`), fix `forma-inspect --no-default-features` and hardcoded APCA overlay (`FG-03`/`FG-04`), eliminate silent GPU test skips / `ComputePool` panic swallowing / unbounded `dep_depth` (`FG-07`/`FG-21`), fix OHOS `dlopen` leak and packaging/test script drift (`FG-15..17`), pin CI toolchains, remove podman soft-skip, and add missing `// SAFETY:` comments across all 34 production `unsafe {` blocks (`FG-01`/`FG-20`).

**Architecture:** Minimal, strictly targeted fixes across `forma-design`, `forma-kernel`, `forma-layout`, `apps/forma-inspect`, `forma-render`, `forma-runtime`, `harmonyos/ffi.rs`, CI workflows, and shell scripts. Zero new external dependencies and zero architectural redesigns so P0 stabilizes the baseline immediately.

**Tech Stack:** Rust 2024 (`no_std + alloc` & `std`), `wgpu 29`, GitHub Actions YAML, POSIX Bash, Podman `rust:1.99-trixie`.

**Spec:** `docs/sdd/v5/SPEC-V5-01-NO-STD-CI-TRUTH-AND-SAFETY-HYGIENE.md` (with `docs/sdd/v5/TASK-CHARTER.md`)

## Global Constraints

- Core `crates/` strictly locked at **11** (`ADR-018`); `forma-kernel` remains `no_std + alloc`, zero external dependencies, `< 15,000` LOC (currently `11,010`).
- Zero `unwrap`/`expect` in library code; unified `forma_kernel::FormaError`; `AGENTS.md <= 3000` chars.
- Zero `continue-on-error: true` in `.github/workflows/`; zero new external dependencies.
- `main` only accepts PRs from `dev`; feature branches target `dev`.
- Traces `FG-01..04`, `FG-07`, `FG-15..17`, `FG-20`, `FG-21`, `T2-RISK-01`, `T2-RISK-05`, `T3-RISK-05`, `T5-R5`.

## Review Focus

1. **`no_std` tests gated too broadly**: gating out entire behavioral tests instead of only `std::time::Instant` timing lines would silently reduce `no_std` test coverage — keep functional assertions running in `no_std` (pinned in Task 1).
2. **APCA contrast edge cases (transparent/equal foreground & background)**: real APCA calculation must handle `fg == bg` (returns `0.0`, fail) and alpha compositing cleanly without `NaN` or division by zero (pinned in Task 2).
3. **`ComputePool` worker panic leaving job slot hung or caller deadlocked**: panic propagation must release the worker slot and wake any waiting handle/channel so subsequent jobs still execute (pinned in Task 3).
4. **OHOS `test-ohos-hap.sh` dynamic regex rejecting valid higher counts or accepting `failed=1`**: regex MUST match `passed=([0-9]+) failed=0` and enforce `passed >= 26` and `failed == 0` (pinned in Task 4).
5. **Misleading `// SAFETY:` boilerplate**: each of the 34 missing `SAFETY:` comments MUST document the real pointer/FFI precondition from that exact call site, not generic copy-paste filler (pinned in Task 5).

---

## File Map

| Action | Path | Responsibility |
| --- | --- | --- |
| Modify | `crates/forma-design/src/state/collections.rs` | Gate `std::time::Instant::now()` at line 1121 for `no_std` |
| Modify | `crates/forma-kernel/src/accesskit.rs` | Add `alloc::string::ToString` / `no_std` test imports (16 errors) |
| Modify | `crates/forma-layout/src/world.rs` | Add `alloc::string::ToString` / `no_std` test imports (6 errors) |
| Modify | `apps/forma-inspect/src/ui/overlay_pane.rs`, `apps/forma-inspect/tests/forma_inspect_e2e.rs` | Real APCA computation replacing hardcoded `APCA_PASS_RGBA`; fix `--no-default-features` `TrustCatalog` test |
| Modify | `crates/forma-render/src/gpu.rs` | Remove 3 `if !super::gpu_available() { return; }` skips (lines 2613, 2648, 2740) |
| Modify | `crates/forma-runtime/src/compute.rs` | Propagate worker panics instead of `let _ = catch_unwind(...)` (line 402) |
| Modify | `crates/forma-kernel/src/reactive.rs` | Bound/make iterative `ReactiveGraph::dep_depth` (`MAX_REACTIVE_DEPTH = 64`) |
| Modify | `crates/forma-platform/src/harmonyos/ffi.rs` | Wrap `dlopen("libpasteboard.so")` in `DlHandleGuard` (lines 1778-1799) |
| Modify | `scripts/build-ohos-host.sh`, `scripts/test-ohos-hap.sh` | Sync `EntryAbility.js` (`setFormFactor`/`applyPcWindowChrome`); dynamic `passed=N failed=0` parser |
| Modify | `.github/workflows/ci.yml`, `.github/workflows/e2e-cron.yml`, `scripts/cross-check.sh`, `.gitignore` | Pin `nightly-YYYY-MM-DD`, read `wasm-bindgen-cli` version from `Cargo.lock`, stop silent podman skip, ignore `pkg/`/`pkg12/` |
| Modify | `crates/forma-platform/src/{android,ios,harmonyos,linux,macos,win32}/ffi.rs` | Add accurate `// SAFETY:` comments within 5 lines above the 34 flagged `unsafe {` blocks |
| Create | `docs/acceptance/wave-42-gate-log.md` | Machine-checkable AC1..AC8 verification log + `tech_T5` `live_ax_attach_e2e` citation correction |

---

### Task 1: Fix `no_std` Lib-Test Compilation (`SPEC-V5-01-R1`, `FG-02`, `T2-RISK-01`)

**Files:**
- Modify: `crates/forma-design/src/state/collections.rs:1110-1145`
- Modify: `crates/forma-kernel/src/accesskit.rs:1010-1060`
- Modify: `crates/forma-layout/src/world.rs:1100-1220`

**Deliverables (产物):**
- Zero-error `--no-default-features --lib --no-run` builds for `forma-design`, `forma-kernel`, and `forma-layout`
- Restored green Linux PR gate `.github/workflows/ci.yml:190`

**Acceptance Criteria (验收标准):**
- `cargo test -p forma-design --no-default-features --lib --no-run` exits `0`
- `cargo test -p forma-kernel --no-default-features --lib --no-run` exits `0`
- `cargo test -p forma-layout --no-default-features --lib --no-run` exits `0`

- [ ] **Step 1: Reproduce all 3 compile failures (red baseline)**

Run: `cargo test -p forma-design --no-default-features --lib --no-run; cargo test -p forma-kernel --no-default-features --lib --no-run; cargo test -p forma-layout --no-default-features --lib --no-run`
Expected: FAIL (`collections.rs:1121` `std::time::Instant::now()`; 16 errors in `forma-kernel`; 6 errors in `forma-layout`).

- [ ] **Step 2: Fix `no_std` imports and `std::time::Instant` gating**

Gate only the `std::time::Instant` elapsed measurement behind `#[cfg(feature = "std")]` (keeping all functional assertions active in `no_std`). Import `alloc::string::ToString` (and any missing `alloc::format`/`alloc::vec`) in `accesskit.rs` and `world.rs` `#[cfg(test)]` modules.

- [ ] **Step 3: Verify green compilation and tests**

Run: `cargo test -p forma-design --no-default-features --lib --no-run && cargo test -p forma-kernel --no-default-features --lib --no-run && cargo test -p forma-layout --no-default-features --lib --no-run && cargo build -p forma-kernel --no-default-features`
Expected: exit `0`.

- [ ] **Step 4: Commit**

```bash
git add crates/forma-design/src/state/collections.rs crates/forma-kernel/src/accesskit.rs crates/forma-layout/src/world.rs
git commit -m "fix(no_std): repair --no-default-features lib test compilation in kernel, layout, and design"
```

### Task 2: Fix `forma-inspect` `--no-default-features` E2E & Real APCA Overlay (`SPEC-V5-01-R2`, `FG-03`, `FG-04`)

**Files:**
- Modify: `apps/forma-inspect/src/ui/overlay_pane.rs:135-170`
- Modify: `apps/forma-inspect/tests/forma_inspect_e2e.rs:385-415`

**Deliverables (产物):**
- Passing `forma-inspect --no-default-features` E2E test
- Real APCA contrast evaluation in `overlay_pane.rs` with pass/fail color distinction + unit test for low-contrast (`fg == bg`)

**Acceptance Criteria (验收标准):**
- `cargo test --manifest-path apps/forma-inspect/Cargo.toml --no-default-features` exits `0`
- `! rg -n 'APCA_PASS_RGBA' apps/forma-inspect/src/ui/overlay_pane.rs` exits `0`

- [ ] **Step 1: Reproduce red baseline**

Run: `cargo test --manifest-path apps/forma-inspect/Cargo.toml --no-default-features`
Expected: FAIL at `forma_inspect_e2e.rs:401` (`TrustCatalog` diagnostic missing).

- [ ] **Step 2: Write unit test for real APCA pass/fail overlay coloring (including `fg == bg`)**

Add test asserting a high-contrast rect uses pass color and a low-contrast / identical `fg == bg` rect uses fail color (no `NaN`).

- [ ] **Step 3: Implement real APCA check and fix `TrustCatalog` diagnostic path under `--no-default-features`**

Replace hardcoded `APCA_PASS_RGBA` with computed APCA contrast check using `forma_ax::overlay` helpers; fix `TrustCatalog` emission/feature gate in `forma-inspect` so `--no-default-features` emits the diagnostic properly.

- [ ] **Step 4: Verify**

Run: `cargo test --manifest-path apps/forma-inspect/Cargo.toml --no-default-features && cargo test --manifest-path apps/forma-inspect/Cargo.toml --all-features && ! rg -n 'APCA_PASS_RGBA' apps/forma-inspect/src/ui/overlay_pane.rs`
Expected: exit `0`.

- [ ] **Step 5: Commit**

```bash
git add apps/forma-inspect/
git commit -m "fix(inspect): restore --no-default-features E2E and compute real APCA overlay status"
```

### Task 3: Remove 3 `gpu.rs` Skips, Propagate `ComputePool` Panics & Bound `dep_depth` (`SPEC-V5-01-R3`, `FG-07`, `FG-21`, `T2-RISK-05`)

**Files:**
- Modify: `crates/forma-render/src/gpu.rs:2605-2755`
- Modify: `crates/forma-runtime/src/compute.rs:385-430`
- Modify: `crates/forma-kernel/src/reactive.rs:245-275`

**Deliverables (产物):**
- Zero `if !super::gpu_available() { return` early returns in `gpu.rs`
- Explicit worker panic reporting in `ComputePool` (plus slot cleanup so pool stays healthy)
- Iterative / `MAX_REACTIVE_DEPTH`-bounded `ReactiveGraph::dep_depth`

**Acceptance Criteria (验收标准):**
- `! rg -nE 'if !super::gpu_available\(\) \{ return' crates/forma-render/src/gpu.rs` exits `0`
- `cargo test -p forma-runtime` verifies panicked job notifies error state and subsequent job succeeds
- `cargo test -p forma-kernel` verifies deep `dep_depth` chain does not overflow stack

- [ ] **Step 1: Add failing unit tests for worker panic propagation and deep `dep_depth`**

Write `compute_pool_propagates_worker_panic_and_keeps_serving` and `reactive_dep_depth_bounded_on_deep_chain`. Run them to verify red baseline.

- [ ] **Step 2: Remove 3 `gpu.rs` early returns, wire panic capture/signal in `ComputePool`, convert `dep_depth` to iterative stack bounded by `MAX_REACTIVE_DEPTH`**

Use existing strict GPU adapter helper in `gpu.rs:2613,2648,2740`. Store panic payload summary in job completion error state and release worker slot cleanly. Use explicit stack with cycle/depth guard in `dep_depth`.

- [ ] **Step 3: Verify**

Run: `! rg -nE 'if !super::gpu_available\(\) \{ return' crates/forma-render/src/gpu.rs && cargo test -p forma-render --features gpu && cargo test -p forma-runtime compute && cargo test -p forma-kernel reactive`
Expected: exit `0`.

- [ ] **Step 4: Commit**

```bash
git add crates/forma-render/src/gpu.rs crates/forma-runtime/src/compute.rs crates/forma-kernel/src/reactive.rs
git commit -m "fix(core): remove GPU test skips, propagate ComputePool panics, bound dep_depth"
```

### Task 4: Fix OHOS `libpasteboard.so` Leak, `EntryAbility.js` Drift & `test-ohos-hap.sh` Count (`SPEC-V5-01-R4`, `FG-15..17`)

**Files:**
- Modify: `crates/forma-platform/src/harmonyos/ffi.rs:1775-1805`
- Modify: `scripts/build-ohos-host.sh:265-440`
- Modify: `scripts/test-ohos-hap.sh:1600-1625`

**Deliverables (产物):**
- `DlHandleGuard`-managed `libpasteboard.so` probe (zero leaked `dlopen` handle)
- Synced `EntryAbility.js` containing `setFormFactor` and `applyPcWindowChrome`
- Dynamic `passed=N failed=0` parser enforcing `N >= 26 && failed == 0`

**Acceptance Criteria (验收标准):**
- `grep -q 'setFormFactor' scripts/build-ohos-host.sh && grep -q 'applyPcWindowChrome' scripts/build-ohos-host.sh`
- `! grep -q 'passed=26 failed=0' scripts/test-ohos-hap.sh`
- Shell parser unit check passes for `passed=26 failed=0`, `passed=31 failed=0`, and REJECTS `passed=25 failed=0` and `passed=30 failed=1`

- [ ] **Step 1: Update `harmonyos/ffi.rs` to wrap `dlopen` handle in `DlHandleGuard`**
- [ ] **Step 2: Sync `EntryAbility.js` in `scripts/build-ohos-host.sh` and replace hardcoded `passed=26 failed=0` in `scripts/test-ohos-hap.sh`**
- [ ] **Step 3: Verify shell syntax, parser cases, and `forma-platform` build**

Run: `bash -n scripts/build-ohos-host.sh scripts/test-ohos-hap.sh && grep -q 'setFormFactor' scripts/build-ohos-host.sh && grep -q 'applyPcWindowChrome' scripts/build-ohos-host.sh && ! grep -q 'passed=26 failed=0' scripts/test-ohos-hap.sh && cargo check -p forma-platform`
Expected: exit `0`.

- [ ] **Step 4: Commit**

```bash
git add crates/forma-platform/src/harmonyos/ffi.rs scripts/build-ohos-host.sh scripts/test-ohos-hap.sh
git commit -m "fix(ohos): close libpasteboard dlopen leak, sync EntryAbility.js, parse HAP test counts"
```

### Task 5: Pin CI Toolchains, Remove Soft-Skip, Clean `pkg/`, Add 34 `// SAFETY:` Comments & Gate Log (`SPEC-V5-01-R5`, `FG-01`, `FG-20`, `T3-RISK-05`, `T5-R5`)

**Files:**
- Modify: `.github/workflows/ci.yml:460-490`
- Modify: `.github/workflows/e2e-cron.yml:45-60`
- Modify: `scripts/cross-check.sh:95-115`
- Modify: `.gitignore`
- Modify: `crates/forma-platform/src/{android,ios,harmonyos,linux,macos,win32}/ffi.rs` (34 exact sites listed in `cross_redteam.json` `prod_unsafe_missing_safety_comment`)
- Create: `docs/acceptance/wave-42-gate-log.md`

**Deliverables (产物):**
- Date-pinned `nightly-YYYY-MM-DD` for Miri/ASan in `ci.yml`
- Dynamic `Cargo.lock` `wasm-bindgen-cli` version extraction in `e2e-cron.yml`
- Fail-closed `scripts/cross-check.sh` (unless `--allow-skip-podman`)
- Removed local untracked `pkg/`/`pkg12/` (after confirming `.gitignore`)
- Accurate `// SAFETY:` comments for all 34 flagged `unsafe {` blocks
- `docs/acceptance/wave-42-gate-log.md` noting `live_ax_attach_e2e` runs Windows-only (`platform-matrix.yml:75`) until Wave 46

**Acceptance Criteria (验收标准):**
- `! rg -n 'dtolnay/rust-toolchain@nightly\b' .github/workflows/` exits `0`
- `actionlint` passes on `.github/workflows/*.yml`
- Python `SAFETY:` audit script reports `0` missing comments out of production `unsafe {` blocks
- Dual-OS exit gate passes

- [ ] **Step 1: Pin `nightly` date, switch `e2e-cron.yml` to dynamic `Cargo.lock` version, harden `cross-check.sh`, update `.gitignore` and remove local `pkg/`/`pkg12/`**
- [ ] **Step 2: Add accurate call-site `// SAFETY:` comments to all 34 production `unsafe {` blocks**
- [ ] **Step 3: Write `docs/acceptance/wave-42-gate-log.md` and run Wave Exit Gate**

Run: `cargo fmt --all --check && cargo clippy --workspace --all-targets --all-features -- -D warnings && cargo test --workspace && cargo run -q -p forma-cli -- arch-lint && cargo run -q -p forma-cli -- codegen-ir --check`
Expected: all exit `0`.

- [ ] **Step 4: Commit**

```bash
git add .github/workflows/ scripts/cross-check.sh .gitignore crates/forma-platform/src/ docs/acceptance/wave-42-gate-log.md
git commit -m "chore(ci,safety): pin nightly/wasm-bindgen, remove soft-skip, document 34 SAFETY blocks"
```
