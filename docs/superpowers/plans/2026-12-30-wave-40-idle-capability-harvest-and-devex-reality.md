# Wave 40: Idle Capability Harvest, Fenwick Virtual List & DevEx Reality Implementation Plan

> **For agentic workers:** REQUIRED SUB-SKILL: Use superpowers:subagent-driven-development (recommended) or superpowers:executing-plans to implement this plan task-by-task. Steps use checkbox (`- [ ]`) syntax for tracking.

**Goal:** Harvest all **54 Idle Capabilities across 18 canonical `cross_ref_tags`** onto mobile, HarmonyOS, Web, and Linux hosts (`P1-5`), enforce 0-diff `Forma-TS` vs `forma-rust-dsl` widget catalogs, replace `O(N)` variable-height virtual scrolling with an `O(log N)` Fenwick tree + node recycling + real `sticky_header` clamping, turn `forma dev` into true stateful hot-reload RPC over `TsRuntime::reload_script`, and replace hardcoded `forma-inspect` fake metrics with live telemetry.

**Architecture:** `forma-runtime/src/collections.rs` replaces unbounded `HashMap` scans with `FenwickHeights` and fixed-size `NodeId` slot reuse. `forma-cli` gains `--check-widget-catalog` and a `dev/reload_script` RPC client preserving host PID and `SignalSnapshot`. `apps/forma-inspect` wires `overlay_pane::render_overlay_buffer`, real `FrameTelemetry`, `GpuBackend::allocated_bytes()`, generational `since_gen` diffs, and `ProfilerSnapshot`.

**Tech Stack:** Rust 2024, TypeScript/QuickJS (`packages/forma-ts`), `forma-cli`, `forma-inspect`, host showcase adapters (Android, iOS, HarmonyOS-PC/Mobile, Web, Linux).

**Spec:** `docs/sdd/v4/SPEC-V4-05-IDLE-CAPABILITY-HARVEST-AND-DEVEX-REALITY.md` (with `docs/sdd/v4/TASK-CHARTER.md`)

## Global Constraints

- Core `crates/` strictly locked at **11** (`ADR-018`); zero `unwrap`/`expect` in library code.
- `Forma-TS` MUST stay a thin frontend over the Rust kernel (`ADR-017`, no duplicate TS reactive graph).
- All 18 Idle Capability tags (54 pairs) listed in `TASK-CHARTER.md` §2.4 MUST map to verified non-stub bindings in `tests/idle_harvest_matrix.rs`.
- Performance gate: 100k variable-height virtual list scroll frame `<= 1.0 ms`.
- Traces `PC-07` and all 54 `idle_capabilities` (`layout_solver_flex_grid`, `widget_catalog_state`, `virtual_scroll_large_list`, `rich_text_editing_selection`, `focus_navigation_routing`, `perf_memory_zerocopy_footprint`, `a11y_semantic_tree_ai`, `theme_dark_mode_tokens`, `glyph_atlas_subpixel_render`, `text_shaping_complex_scripts`, `ime_composition_preedit`, `input_multimodal_pointer_key`, `multi_window_lifecycle`, `frameless_titlebar_backdrop`, `heterogeneous_dpi_scaling`, `devex_hotreload_inspector_ci`, `gpu_backend_fallback_rendergraph`, `surface_loss_hal_ffi`).

## Verified Baseline at `44aef71`

- 54 `(tag, platform)` pairs have `Tech >= L2` and `Func <= L1` (mostly missing upper-layer DSL/host bindings on Android, iOS, HarmonyOS-PC, HarmonyOS-Mobile, Web, Linux).
- `packages/forma-ts` widget exports lag `crates/forma-rust-dsl`.
- `crates/forma-runtime/src/collections.rs:284-316` falls back to `O(N)` scan with any measured row; lacks recycling; `sticky_header` is cosmetic.
- `crates/forma-cli/src/dev.rs:5,375` only polls mtime and restarts the whole process (leaving `TsRuntime::reload_script` disconnected).
- `apps/forma-inspect/src/ui/mod.rs:194` hardcodes `frame_ms = 2.1`; `query.rs:432` hardcodes `memory.gpu_bytes = null`; `overlay_pane.rs:101` is unwired in `main.rs`; `inspect.rs:33` ignores `since_gen`.

## Review Focus

1. **`FenwickHeights::set_height` called repeatedly on the same row index (dynamic resize / font scale change)**: MUST apply delta (`new_h - old_h`) rather than adding `new_h`, preventing prefix-sum drift (pinned in Task 3).
2. **`forma dev` receiving a syntax error during live TS reload**: MUST keep the previous valid script & `SignalSnapshot` running, return structured error diagnostics, and NOT crash or restart the host PID (pinned in Task 4).
3. **`forma-inspect` connected to a CPU-only target**: `memory.gpu_bytes` MUST report `0` with `backend: "cpu"` rather than `null` or crashing (pinned in Task 5).
4. **`since_gen` greater than current max generation (e.g., after hot reset or stale client cursor)**: MUST return an empty delta or explicit `reset_required: true` flag without underflow/panic (pinned in Task 5).
5. **`ThemeProvider` receiving duplicate OS dark-mode notifications**: MUST be idempotent and skip redundant full-tree restyle passes (pinned in Task 1).

## File Map

| Action | Path | Responsibility |
| --- | --- | --- |
| Create | `tests/idle_harvest_matrix.rs` | Automated contract suite checking all 18 tags / 54 pairs |
| Modify | `crates/forma-rust-dsl/`, `examples/{android-e2e,forma-ios-host,forma-ohos-host,forma-shell-web-demo}/` | Expose upper-layer DSL, `ThemeProvider` OS listeners & diagnostic panels |
| Modify | `packages/forma-ts/`, `crates/forma-cli/src/codegen_ir.rs` | Match `forma-rust-dsl` catalog 1:1; add `--check-widget-catalog` |
| Modify | `crates/forma-runtime/src/collections.rs` | `FenwickHeights`, `NodeId` slot recycling, real `sticky_header` clamp |
| Modify | `crates/forma-cli/src/dev.rs`, `crates/forma-runtime-ts/` | `dev/reload_script` RPC + `SignalSnapshot` state preservation |
| Modify | `apps/forma-inspect/src/{main.rs,ui/mod.rs,query.rs,overlay_pane.rs,inspect.rs}` | Wire real `frame_ms`, `gpu_bytes`, overlay render, `since_gen` delta, `ProfilerSnapshot` |
| Create | `docs/acceptance/wave-40-harvest-and-devex.md` | Benchmarks, reload PID log & Inspector probe JSON |

---

### Task 1: Harvest All 54 Idle Capabilities & Wire `ThemeProvider` OS Listeners (`SPEC-V4-05-R1`, `PC-07`)

**Files:**
- Modify: `crates/forma-rust-dsl/`, `crates/forma-platform/src/linux/`, `examples/{android-e2e,forma-ios-host,forma-ohos-host,forma-shell-web-demo}/`
- Create: `tests/idle_harvest_matrix.rs`

**Interfaces:**
- Consumes: W36–W39 platform/core APIs (including Web context-loss listener from W36)
- Produces: unified host showcase bindings for all 18 tags (Flex/Grid, ~61 widgets, `LazyList`, `RichEditor`, `FocusScope`, `AccessibilityTree`, `ThemeProvider`, glyph config, BiDi `Text`, IME preedit, pointer/key, multi-window, Wayland decoration, Android DPI, Web diagnostics/context-loss, perf HUD)

**Deliverables (产物):**
- `tests/idle_harvest_matrix.rs` covering 54/54 pairs
- Wired `ThemeProvider` listeners across Linux Portal, OHOS `ConfigurationUpdate`, Android `uiMode`, iOS `UITraitCollection` (removing OHOS hardcoded `Standard`)

**Acceptance Criteria (验收标准):**
- `cargo test --test idle_harvest_matrix` passes 54/54 assertions
- Duplicate OS dark-mode notifications trigger only `1` theme recompute

- [ ] **Step 1: Write failing `tests/idle_harvest_matrix.rs`**

Enumerate all 18 tags × assigned platforms and assert real non-stub binding invocation, plus `theme_provider_deduplicates_identical_mode_events`.

- [ ] **Step 2: Run test to verify failure**

Run: `cargo test --test idle_harvest_matrix`
Expected: FAIL.

- [ ] **Step 3: Wire missing upper-layer DSL/host bindings and `ThemeProvider` callbacks**

Expose existing `T2`/`T4`/`T1`/`T3` capabilities inside host showcase entry points and wire OS dark/high-contrast notifications idempotently.

- [ ] **Step 4: Run tests**

Run: `cargo test --test idle_harvest_matrix`
Expected: PASS.

- [ ] **Step 5: Commit**

```bash
git add tests/idle_harvest_matrix.rs crates/forma-rust-dsl/ crates/forma-platform/ examples/
git commit -m "feat(dsl,hosts): harvest all 54 idle capabilities and wire OS ThemeProvider listeners"
```

### Task 2: Align `Forma-TS` Widget Catalog with `forma-rust-dsl` (`SPEC-V4-05-R2`)

**Files:**
- Modify: `packages/forma-ts/src/`
- Modify: `crates/forma-cli/src/codegen_ir.rs`
- Modify: `.github/workflows/ci.yml`

**Interfaces:**
- Consumes: `forma-rust-dsl` `CORE_WIDGET_META` / public widget exports
- Produces: `forma codegen-ir --check-widget-catalog` gate; 0-diff `packages/forma-ts` exports

**Deliverables (产物):**
- Complete `Forma-TS` widget catalog wrappers (zero duplicate reactive runtime)
- `--check-widget-catalog` CLI sub-check wired into CI

**Acceptance Criteria (验收标准):**
- `cargo run -q -p forma-cli -- codegen-ir --check-widget-catalog` exits `0` (diff == `0`)
- `npm --prefix packages/forma-ts test` passes

- [ ] **Step 1: Add failing `--check-widget-catalog` check**

Run: `cargo run -q -p forma-cli -- codegen-ir --check-widget-catalog`
Expected: FAIL listing missing TS widget wrappers.

- [ ] **Step 2: Add missing thin TS widget wrappers in `packages/forma-ts/src/`**

Generate or emit thin `FUIC v2` builder functions matching every missing Rust widget entry.

- [ ] **Step 3: Wire check into `.github/workflows/ci.yml` and re-run**

Run: `cargo run -q -p forma-cli -- codegen-ir --check-widget-catalog && npm --prefix packages/forma-ts test`
Expected: PASS.

- [ ] **Step 4: Commit**

```bash
git add packages/forma-ts/ crates/forma-cli/src/codegen_ir.rs .github/workflows/ci.yml
git commit -m "feat(ts,cli): achieve zero-diff widget catalog between Forma-TS and forma-rust-dsl"
```

### Task 3: `FenwickHeights` `O(log N)` Virtual List, Recycling & Real `sticky_header` (`SPEC-V4-05-R3`)

**Files:**
- Modify: `crates/forma-runtime/src/collections.rs:270-360`

**Interfaces:**
- Consumes: `NodeId`, scroll viewport geometry
- Produces: `pub struct FenwickHeights` (`set_height`, `prefix_sum`, `find_offset`); recycled slot pool inside `VirtualWindowState`; clamped `sticky_header_y`

**Deliverables (产物):**
- `O(log N)` variable-height prefix-sum index
- Constant active `NodeId` slot pool across long scrolls
- Geometrically clamped `sticky_header`

**Acceptance Criteria (验收标准):**
- Repeated `set_height(5, 80.0)` then `set_height(5, 40.0)` keeps `prefix_sum(6)` exact (delta update, zero drift)
- 100k variable-height scroll frame `<= 1.0 ms`; scrolling 500 steps keeps active `NodeId` count bounded within window + overscan
- `sticky_header` position equals `clamp(section_y, scroll_y, next_section_y - header_h)`

- [ ] **Step 1: Write failing tests**

Add `fenwick_heights_handles_repeated_row_resizes_without_drift` and `virtual_window_100k_variable_height_bench_and_sticky_clamp`.

- [ ] **Step 2: Run tests to verify failure**

Run: `cargo test -p forma-runtime virtual_window_100k_variable_height_bench_and_sticky_clamp fenwick_heights`
Expected: FAIL.

- [ ] **Step 3: Implement `FenwickHeights`, slot recycling & `sticky_header` clamp**

Store `values: Vec<f64>` alongside `tree: Vec<f64>` so `set_height` updates by `delta = new_h - old_h`; binary-lift `find_offset` in `O(log N)`.

- [ ] **Step 4: Run tests & bench check**

Run: `cargo test -p forma-runtime collections && cargo run -q -p forma-cli -- bench`
Expected: PASS and 100k scroll frame `<= 1.0 ms`.

- [ ] **Step 5: Commit**

```bash
git add crates/forma-runtime/src/collections.rs
git commit -m "perf(runtime): replace O(N) virtual list scan with Fenwick tree, slot recycling, and sticky clamp"
```

### Task 4: Stateful `forma dev` Hot-Reload RPC (`SPEC-V4-05-R4`)

**Files:**
- Modify: `crates/forma-cli/src/dev.rs:1-40,350-420`
- Modify: `crates/forma-runtime-ts/src/`

**Interfaces:**
- Consumes: `TsRuntime::reload_script`, `SignalSnapshot`, local attach IPC port
- Produces: `dev/reload_script` RPC handler + client preserving PID and `Signal` values, keeping previous bundle alive on syntax error

**Deliverables (产物):**
- Real stateful hot-reload pipeline for `.ts`/`.js`/DTCG `.json` changes (Rust changes remain rebuild-and-restart)

**Acceptance Criteria (验收标准):**
- Editing UI label text preserves host PID and counter `Signal` value (`7 -> 7`) while updating rendered text
- Injecting a JS syntax error returns error diagnostics while keeping previous UI & `Signal` alive without restarting PID

- [ ] **Step 1: Write failing integration tests**

Add `dev_reload_script_preserves_pid_and_signals` and `dev_reload_syntax_error_keeps_previous_state_alive`.

- [ ] **Step 2: Run tests to verify failure**

Run: `cargo test -p forma-cli dev_reload_`
Expected: FAIL.

- [ ] **Step 3: Wire `dev/reload_script` RPC over local IPC**

Dispatch `.ts`/`.js`/DTCG `.json` file watcher events to `dev/reload_script` RPC; commit new script only after parse/eval succeeds, restoring `SignalSnapshot`.

- [ ] **Step 4: Run tests**

Run: `cargo test -p forma-cli dev_reload_ && cargo test -p forma-runtime-ts`
Expected: PASS.

- [ ] **Step 5: Commit**

```bash
git add crates/forma-cli/src/dev.rs crates/forma-runtime-ts/
git commit -m "feat(cli,ts): wire stateful dev/reload_script RPC preserving PID and SignalSnapshot"
```

### Task 5: Truthful `forma-inspect` Telemetry, Overlay, `since_gen` & Profiler (`SPEC-V4-05-R5`)

**Files:**
- Modify: `apps/forma-inspect/src/{main.rs,ui/mod.rs:185-210,query.rs:420-450,overlay_pane.rs:95-120,inspect.rs:25-55}`
- Create: `docs/acceptance/wave-40-harvest-and-devex.md`

**Interfaces:**
- Consumes: `FrameTelemetry`, `GpuBackend::allocated_bytes()`
- Produces: `ProfilerSnapshot { reactive_eval_count, reactive_duration_us, render_batches, draw_calls }`; live `overlay_pane` pixels; `since_gen` delta response with `reset_required: bool`

**Deliverables (产物):**
- Zero-fake-metric `forma-inspect` with live profiler and overlay rendering
- `docs/acceptance/wave-40-harvest-and-devex.md`

**Acceptance Criteria (验收标准):**
- `! rg -n "frame_ms\s*=\s*2\.1|gpu_bytes:\s*None" apps/forma-inspect/src/` exits `0`
- Injecting 10ms delay moves `frame_ms` from `< 5ms` to `>= 10ms`; CPU-only reports `gpu_bytes: 0, backend: "cpu"`
- `since_gen` returns only changed nodes (and `reset_required: true` when `since_gen > current_gen`)
- `overlay_pane` emits non-empty pixels

- [ ] **Step 1: Write failing tests**

Add `inspect_reports_live_frame_ms_and_cpu_gpu_bytes`, `inspect_since_gen_filters_and_handles_future_gen`, and `inspect_overlay_pane_renders_non_empty_pixels`.

- [ ] **Step 2: Run tests to verify failure**

Run: `cargo test --manifest-path apps/forma-inspect/Cargo.toml`
Expected: FAIL.

- [ ] **Step 3: Wire live metrics, `overlay_pane`, `since_gen` & `ProfilerSnapshot`**

Remove hardcoded `2.1` and `null`; connect `overlay_pane::render_overlay_buffer` in `main.rs`; add reactive/batch profiler panel.

- [ ] **Step 4: Run tests, grep gate & save evidence doc**

Run: `! rg -n "frame_ms\s*=\s*2\.1|gpu_bytes:\s*None" apps/forma-inspect/src/ && cargo test --manifest-path apps/forma-inspect/Cargo.toml`
Expected: PASS.

- [ ] **Step 5: Commit**

```bash
git add apps/forma-inspect/ docs/acceptance/wave-40-harvest-and-devex.md
git commit -m "fix(inspect): wire real frame_ms, gpu_bytes, overlay rendering, since_gen, and profiler"
```

---

## Wave Exit Gate

```bash
cargo fmt --all --check
cargo clippy --workspace --all-targets --all-features -- -D warnings
cargo test --workspace
cargo test --test idle_harvest_matrix
cargo run -q -p forma-cli -- codegen-ir --check-widget-catalog
cargo run -q -p forma-cli -- arch-lint
cargo run -q -p forma-cli -- codegen-ir --check
podman run --rm -v "$PWD:/work" -w /work docker.io/library/rust:1.99-trixie cargo test --workspace
test $(wc -m < AGENTS.md) -le 3000
! rg -n "frame_ms\s*=\s*2\.1|gpu_bytes:\s*None" apps/forma-inspect/src/
```
