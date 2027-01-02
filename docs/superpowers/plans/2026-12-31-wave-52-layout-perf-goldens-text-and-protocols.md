# Wave 52: Layout Perf, Goldens (38/51), Text Cache & Web/Linux Protocols Implementation Plan

> **For agentic workers:** REQUIRED SUB-SKILL: Use superpowers:subagent-driven-development (recommended) or superpowers:executing-plans to implement this plan task-by-task. Steps use checkbox (`- [ ]`) syntax for tracking.

**Goal:** Eliminate `StyleTable` full-table clones and full `LayoutCacheTable` flushes, reconcile `composite_layout_cap()` via ADR, cut `collection-view` `VmHWM` from `78.7 MiB` to `<= 48 MiB`, complete `apply_bytes_rollback_safe` snapshots for `editor`/`state_store`, wire `VIRTUAL_STICKY_HEADER_Y_KEY`, fix Forma-TS `DataTable`/`LogViewer` variable `rowHeights`, replace the headless-state-machine `100k` bench with real layout+render, implement macOS/Windows `peak_resident_bytes()` (with `ADR-018` addendum + `arch_lint.rs` rule update), harden text cache/BiDi/`subpixel`/Web navigation+DPI/Linux X11+Wayland+AT-SPI2 protocols, and close all `38/51` `PENDING-CI-REMOTE` goldens across the 5 non-OHOS remote platforms with strict manifest v2 enforcement.

**Architecture:** Reuses existing L0–L4 crate boundaries (`11` core crates, `forma-kernel` = `11,693 < 15,000` LOC) with zero new external Cargo dependencies. Engine optimizations isolate style overrides and text-resettle invalidations inside `forma-runtime`; protocol fixes stay inside `forma-platform/src/{web,linux}/` with `unsafe` confined strictly to `ffi.rs` modules carrying `// SAFETY:`; golden capture runs exclusively on native CI runners with strict `schema_version = 2` rejection of missing/v1 manifests.

**Tech Stack:** Rust 2024 (`1.96+`, CI `1.99`), `taffy 0.9`, `parley 0.14.0`, `vello_cpu 0.5.0`, `wayland-client 0.31`/`wayland-protocols 0.32`, pure-Rust X11 11.0 & D-Bus 1.0 wire, `wasm-bindgen 0.2`/`web-sys 0.3`, Node.js (`packages/forma-ts`), GitHub Actions native runners (`windows-latest`, `ubuntu-latest`, `macos-latest`, API 35 emulator, iOS simulator).

**Spec:** `docs/sdd/v6/SPEC-V6-05-LAYOUT-PERF-GOLDENS-TEXT-AND-PROTOCOLS.md` (grounded at `main c6825fc` / `dev dc62f18`; depends on Wave 48 governance gate & Wave 49 reclaimed WASM headroom)

## Global Constraints

- Baseline: `main c6825fc` / `dev dc62f18`, `forma-kernel` = `11,693 < 15,000` LOC (`no_std + alloc`, zero deps), `11` core crates, `AGENTS.md` = `2,841 <= 3,000` chars.
- Zero new unregistered Cargo crates (`docs/design/DEPENDENCY-REGISTRY.md`); `unsafe_code = deny` (isolated only in `ffi.rs`/`gpu_window.rs` with `// SAFETY:`, zero public raw pointers); zero `unwrap`/`expect` in library code; unified `forma_kernel::FormaError`; flat Rust API (zero `<'a>` borrowed returns).
- Reconciling `composite_layout_cap()` (`8` vs `MAX_LAYOUT_PASSES = 4`) MUST pass an ADR (`docs/adr/ADR-027-LAYOUT-PASS-CAP-AND-TEXT-RESETTLE.md`) before updating `docs/architecture/` and `AGENTS.md` (staying `<= 3,000` chars).
- Restoring `wasm32` BiDi `CaretAffinity` (`engine/text.rs:1657`) depends on Wave 49's reclaimed headroom and MUST keep `.full_demo.total_gz9 <= 1,228,800` and `.web_slim.total_gz9 <= 1,192,755` (`>= 29,491 B (28.80 KiB)` headroom; `30 KiB = 30,720 B` ref `1,227,571 B`) in `target/wasm-size-report.json` emitted by `scripts/check-web-e2e.sh`.
- All `38/51` `PENDING-CI-REMOTE` golden baselines across the 5 non-OHOS remote platforms (`windows-x64`, `linux-wayland`, `linux-x11`, `android-emu`, `ios-sim` — i.e., `platform not in {"harmonyos-pc", "harmonyos-mobile"}`) MUST be captured on native CI runners (combined with already-verified `macos-aarch64` & `web-chromium` = 7/7 non-OHOS green; OHOS entries remain tracked separately under `W50-T6` / self-hosted runners) — NEVER fabricate cross-platform PNGs or hashes locally.
- Verbatim IDs covered: `P1-1`, `P1-4`, `P1-5`, `FG-10`, `FG-11`, `FG-12`, `IC-02`, `IC-07`, `PG-04`, `PG-06`, `PG-07`, `PG-08`, `PG-10`.

## Review Focus

1. **Rollback mid-edit with active IME marked text and non-empty `NodeStateStore` entries**: if a `.fuic` batch fails after mutating text/selection and custom state keys, `apply_bytes_rollback_safe` must restore exact pre-reload `caret`, `selection`, `caret_affinity`, `marked`, and `state_store` values without dangling `NodeId` entries (pinned in Task 1).
2. **`collection-view` variable heights containing `0.0`, `NaN`, or negative entries & scroll beyond total height**: TS `DataTable`/`LogViewer` Fenwick/prefix cache and Rust `clamp_sticky_header_y` must clamp safely to non-negative finite heights without infinite loops or `NaN` spacer nodes (pinned in Task 2).
3. **Oversized or truncated X11 inbound `INCR` clipboard stream (`> max_wire_bytes` or sender vanishes mid-transfer)**: `x11/clipboard.rs` must abort with bounded `FormaError` and time out cleanly instead of OOMing or hanging the event loop (pinned in Task 5).
4. **Web root URL with query + empty/bare hash (`/?a=1#`, `/?a=1#tab`) and double-unsubscribe on `on_route_change`**: `extract_route_from_parts` must preserve `?a=1` in both cases and calling unsubscribe twice must be an idempotent no-op without panicking inside `RefCell` (pinned in Task 4).
5. **Corrupt, v1, or missing `tests/goldens/manifest.json` during CI `--check`**: `load_manifest_for_check` must fail closed with non-zero exit code `EXIT_IO` rather than silently returning `Ok(None)` and passing green (pinned in Task 7).

---

## File Map

| Action | Path | Responsibility |
| --- | --- | --- |
| Create | `docs/adr/ADR-027-LAYOUT-PASS-CAP-AND-TEXT-RESETTLE.md` | Codify `MAX_TEXT_SETTLE_ROUNDS = 1` & derived `composite_layout_cap() = 8` relative to `MAX_LAYOUT_PASSES = 4` |
| Modify | `crates/forma-runtime/src/engine/mod.rs`, `crates/forma-runtime/src/ir.rs`, `crates/forma-runtime/src/engine_tests.rs` | Replace full `StyleTable` clone with sparse overlay, selective text-resettle invalidation, `editor`/`state_store` rollback snapshots |
| Modify | `crates/forma-rust-dsl/src/mount.rs`, `crates/forma-rust-dsl/src/widgets/data.rs`, `crates/forma-rust-dsl/src/widgets/log_viewer.rs`, `crates/forma-design/src/state/collections.rs` | Consume `VIRTUAL_STICKY_HEADER_Y_KEY` in layout/render offset (`IC-07`, `FG-10`) |
| Modify | `packages/forma-ts/src/forma.js`, `packages/forma-ts/tests/forma_ts.test.mjs` | Variable `rowHeights` rendering in `DataTable`/`LogViewer` + cached prefix/Fenwick structure (`FG-10`) |
| Modify | `docs/adr/ADR-018-RADICAL-REFACTOR-AND-BOUNDARY-CONSOLIDATION.md`, `crates/forma-cli/src/arch_lint.rs` | Target-gated (`macOS`/`Windows`, `default-features = false`) `ADR-018` addendum + `CRATE_RULES` (`arch_lint.rs:51-55`) update allowing `forma-cli` → `forma-platform` prod dep (mirroring `ADR-018:27` `forma-ax`) |
| Modify | `crates/forma-cli/src/bench.rs` | Real layout+render `100k --variable-height` mode (`FG-11`), `collection-view` `VmHWM` reduction (`<= 48 MiB`), macOS `mach task_info` & Windows `GetProcessMemoryInfo` RSS (`PG-10`) |
| Modify | `crates/forma-runtime/src/text_edit.rs`, `crates/forma-runtime/src/engine/text.rs`, `crates/forma-render/src/lib.rs`, `crates/forma-platform/src/{macos,win32,linux}/` | `direction`/`locale` in `GlyphCacheKey`, restore `wasm32` BiDi `CaretAffinity`, wire `CpuBackend::set_subpixel_order` (`IC-02`, `PG-06`) |
| Modify | `crates/forma-platform/src/web/navigation.rs`, `crates/forma-platform/src/web/web_surface.rs`, `scripts/check-web-e2e.sh` | Fix `/?query#hash` (`PG-08`), `on_route_change` unsubscribe, `ResizeObserver` + `matchMedia('(resolution: ...dppx)')` (`PG-07`), `wasm32` BiDi/font-pack smoke (`PG-06`) |
| Modify | `crates/forma-platform/src/linux/x11/{clipboard.rs,ffi.rs,surface.rs,input.rs}`, `crates/forma-platform/src/linux/wayland/{hybrid.rs,mod.rs}`, `crates/forma-platform/src/linux/atspi_dbus.rs` | X11 inbound `INCR`, `setlocale`, `XIMPreeditCallbacks`, `open_popup`, `begin_interactive_resize`, per-monitor RandR DPI (preserving Wave 48 Task 5 `dlclose` guard); Wayland `wp_viewporter` + rounded clip (`FG-12`), output Hz `VsyncScheduler`, `zwp_text_input_v3` `DeleteSurroundingText`/preedit cursor; AT-SPI2 `Socket.Embed`/`Registry` (`PG-04`) |
| Modify | `crates/forma-cli/src/capture.rs`, `tests/goldens/manifest.json`, `tests/goldens/**`, `.github/workflows/platform-matrix.yml` | Reject missing/v1 manifests, fix `android-emu.arch = "arm64-v8a"`, CI-native capture of `38/51` `PENDING-CI-REMOTE` baselines (`P1-1`, `PG-10`) |

---

### Task 1: Eliminate `StyleTable` Full Clone, Reconcile `composite_layout_cap`, Selective Cache Invalidation & Complete Rollback Snapshots (`SPEC-V6-05-R1`, `P1-4`)

**Files:**
- Create: `docs/adr/ADR-027-LAYOUT-PASS-CAP-AND-TEXT-RESETTLE.md`
- Modify: `docs/architecture/` (frame-loop layout bounds section), `AGENTS.md` (only if updating constant description; keep `<= 3,000` chars)
- Modify: `crates/forma-runtime/src/engine/mod.rs:190,247,641,2195-2265`
- Modify: `crates/forma-runtime/src/ir.rs:2692-2745`
- Test: `crates/forma-runtime/src/engine_tests.rs`, `crates/forma-runtime/src/ir.rs` (`#[cfg(test)] mod tests`)

**Interfaces:**
- Consumes: `forma_kernel::MAX_LAYOUT_PASSES` (`4`), `forma_kernel::LAYOUT_HYSTERESIS_DP` (`4.0`), `forma_layout::LayoutCacheTable`, `FrameEngine::editor`, `FrameEngine::state_store`
- Produces: `EngineRollbackCheckpoint` carrying `editor_snapshot` & `state_store_snapshot`; sparse `style_overrides: NodeTable<Style>` passed without cloning untouched `StyleTable` entries; `invalidate_text_resettle_ancestors(cache: &mut LayoutCacheTable, tree: &NodeTree, changed: &[NodeId])`

**Deliverables (产物):** `ADR-027`, zero full `StyleTable` clone on `content_clamps`/`root inset > 0`, selective ancestor invalidation on text re-settle, complete `editor`/`state_store` rollback in `apply_bytes_rollback_safe`.

**Acceptance Criteria (验收标准):**
- `style_table_no_full_clone` asserts `style_table_clones == 0` with `root inset > 0` and active `content_clamps`.
- `text_resettle_partial_invalidation` asserts sibling subtrees keep cached layout entries when one text leaf changes wrapped height.
- `composite_layout_cap_equals_registered_bound` passes matching `ADR-027` (`8` = `(MAX_TEXT_SETTLE_ROUNDS + 1) * MAX_LAYOUT_PASSES`).
- `apply_bytes_rollback_safe_restores_editor_and_state_store` restores exact `caret`, `selection`, `caret_affinity`, marked text, and `state_store` values on mid-commit failure (Review Focus #1).

- [ ] **Step 1: Write failing tests in `engine_tests.rs` and `ir.rs`**
  - Add `style_table_no_full_clone`, `text_resettle_partial_invalidation`, and `apply_bytes_rollback_safe_restores_editor_and_state_store` (mutating `editor` caret/marked state + `state_store` key before injecting `fail_after_cmd = Some(1)`).
- [ ] **Step 2: Run RED verification**
  - Run: `cargo test -p forma-runtime -- style_table_no_full_clone text_resettle_partial_invalidation apply_bytes_rollback_safe_restores_editor_and_state_store`
  - Expected: FAIL (missing tests / full clone counter `> 0` / sibling cache cleared / stale `editor` & `state_store` after rollback).
- [ ] **Step 3: Author `ADR-027`, implement sparse style overlay, ancestor-only cache invalidation, and `editor`/`state_store` snapshots**
  - Replace full `self.scene.styles.clone()` at `engine/mod.rs:2199` with sparse lookup overlay (or `forma_layout` `StyleOverrideView` without allocating untouched nodes).
  - Replace `self.cache.clear()` at `engine/mod.rs:2255` with dirty-leaf + ancestor invalidation and `round_dirty = Some(changed_text_nodes)`.
  - Extend `NodeUndoSnapshot` and `EngineRollbackCheckpoint` (`engine/mod.rs:641`) to clone/restore `self.editor` entries (caret/selection/affinity/IME preedit) and `self.state_store` keys per touched/all nodes; restore on error in `ir.rs:2700`.
- [ ] **Step 4: Run GREEN verification**
  - Run: `cargo test -p forma-runtime -- style_table_no_full_clone text_resettle_partial_invalidation composite_layout_cap apply_bytes_rollback_safe_restores_editor_and_state_store`
  - Expected: PASS (`0 failed`).
- [ ] **Step 5: Commit** `perf(runtime): avoid StyleTable clone and full cache flush, reconcile layout cap ADR, and complete rollback`

---

### Task 2: Sticky Header Wiring, TS Variable `rowHeights` (Fenwick/Prefix Cache) (`SPEC-V6-05-R2`, `P1-4`, `FG-10`, `IC-07`)

**Files:**
- Modify: `crates/forma-design/src/state/collections.rs:289`
- Modify: `crates/forma-rust-dsl/src/mount.rs:1153`, `crates/forma-rust-dsl/src/widgets/data.rs:89-95,487`, `crates/forma-rust-dsl/src/widgets/log_viewer.rs:200`
- Modify: `packages/forma-ts/src/forma.js:2708,3511-3635,3906-4005`
- Test: `crates/forma-rust-dsl/src/widgets/data.rs`, `packages/forma-ts/tests/forma_ts.test.mjs`

**Interfaces:**
- Consumes: `VIRTUAL_STICKY_HEADER_Y_KEY: NodeStateKey<f32>`, `clamp_sticky_header_y(section_y: f32, scroll_y: f32, next_section_y: f32, header_h: f32) -> f32` (`crates/forma-design/src/state/collections.rs:289-294`)
- Produces: Applied header layout Y translation in mounted virtual list/table/log trees; JS `createVirtualHeightIndex(rowHeights)` cached Fenwick/prefix-sum object consumed by `computeVirtualWindow`, `DataTable`, and `LogViewer`

**Deliverables (产物):** Live sticky header offset in Rust DSL layout/render; Forma-TS `DataTable`/`LogViewer` emitting real per-row `rowHeights[r]` backed by a cached Fenwick/prefix index.

**Acceptance Criteria (验收标准):**
- `sticky_header_offset_applied` verifies header node layout Y equals clamped `VIRTUAL_STICKY_HEADER_Y_KEY` across scroll positions.
- `forma_ts.test.mjs` verifies `DataTable` and `LogViewer` emit `height: 24, 48, 36` for `rowHeights: [24, 48, 36]`, clamp `0`/`NaN`/negative entries safely (Review Focus #2), and reuse cached prefix sums across scroll ticks without `O(N)` rebuild.

- [ ] **Step 1: Write failing Rust DSL sticky-header test and TS variable-height + invalid-height tests**
- [ ] **Step 2: Run RED verification**
  - Run: `cargo test -p forma-rust-dsl -- sticky_header_offset_applied && npm --prefix packages/forma-ts test`
  - Expected: FAIL (header Y unchanged / TS emits uniform `rowH`).
- [ ] **Step 3: Wire `VIRTUAL_STICKY_HEADER_Y_KEY` into header layout offset/translation; implement cached Fenwick/prefix height index in `forma.js` for `DataTable` & `LogViewer`**
- [ ] **Step 4: Run GREEN verification**
  - Run: `cargo test -p forma-rust-dsl -- sticky_header_offset_applied && npm --prefix packages/forma-ts test`
  - Expected: PASS.
- [ ] **Step 5: Commit** `feat(collections,ts): apply sticky header Y offset and cache variable rowHeights in DataTable/LogViewer`

---

### Task 3: Real `100k` Variable-Height Benchmark, `collection-view` `VmHWM` Reduction & Cross-OS `peak_resident_bytes()` (`SPEC-V6-05-R2`, `P1-4`, `FG-11`, `PG-10`)

**Files:**
- Modify: `docs/adr/ADR-018-RADICAL-REFACTOR-AND-BOUNDARY-CONSOLIDATION.md` (add target-gated `macOS`/`Windows` `forma-cli` → `forma-platform` addendum, `default-features = false`, mirroring `ADR-018:27` `forma-ax` Windows addendum)
- Modify: `crates/forma-cli/src/arch_lint.rs:51-55` (update `CRATE_RULES` to move `forma-platform` into `forma-cli`'s prod allowlist for target-gated RSS helper)
- Modify: `crates/forma-cli/Cargo.toml` (target-gated L4->L3 dependency on `forma-platform` with `default-features = false` for macOS/Windows RSS helper; zero new external crates)
- Modify: `crates/forma-cli/src/bench.rs:26,208-260,312-380,500-530`
- Modify: `crates/forma-platform/src/{macos,win32}/ffi.rs` (safe cross-OS RSS helper keeping `unsafe` strictly inside `ffi.rs`)
- Test: `crates/forma-cli/src/bench.rs` (`#[cfg(test)] mod tests`)

**Interfaces:**
- Consumes: `FrameEngine`, `CpuBackend` / optional `GpuBackend`, `VirtualWindowState`, OS process memory APIs (`mach task_info` on macOS, `GetProcessMemoryInfo` on Windows, `/proc/self/status` `VmHWM` + `smaps_rollup` on Linux)
- Produces: `pub fn resident_bytes() -> Option<u64>`, `pub fn peak_resident_bytes() -> Option<u64>`, real layout+shaping+render `measure_variable_window_run` (`backend != "headless-state-machine"`)

**Deliverables (产物):** `collection-view` Linux `VmHWM <= 48 MiB` (down from `78.7 MiB`, steady `14.74 MiB <= 20 MiB`), real `100k --variable-height` layout+render benchmark, cross-OS RSS/peak RSS reporting.

**Acceptance Criteria (验收标准):**
- `cargo run --release -p forma-cli -- bench --check --items 100000 --frames 500 --variable-height` prints JSON with `backend != "headless-state-machine"`, `window_rows <= viewport_cap + overscan`, `rss_bytes <= 20_971_520`, and `peak_rss_bytes <= 50_331_648`.
- `bench::tests::peak_resident_bytes_returns_nonzero_on_desktop_os` returns `Some(n)` (`n > 0`) on Linux, macOS, and Windows.

- [ ] **Step 1: Write failing tests asserting `backend != "headless-state-machine"`, `peak_resident_bytes().is_some()` on desktop OSes, and `collection-view` `VmHWM <= 48 MiB` threshold**
- [ ] **Step 2: Run RED verification**
  - Run: `cargo test -p forma-cli -- bench::tests && cargo run --release -p forma-cli -- bench --check --items 100000 --frames 500 --variable-height`
  - Expected: FAIL (`headless-state-machine`, `None` on macOS/Windows, or `VmHWM > 48 MiB`).
- [ ] **Step 3: Add `ADR-018` target-gated addendum & update `crates/forma-cli/src/arch_lint.rs:51-55` `CRATE_RULES` (mirroring `ADR-018:27` `forma-ax` Windows addendum), profile and eliminate transient full-list allocations in `collection-view`, route `--variable-height` through real `FrameEngine` + layout + shaping + render, and implement macOS `mach task_info` & Windows `GetProcessMemoryInfo` (`WorkingSetSize`/`PeakWorkingSetSize`) inside `crates/forma-platform/src/{macos,win32}/ffi.rs` with `// SAFETY:` comments, called from `bench.rs` via target-gated L4->L3 `forma-platform` (`default-features = false`)**
  - Note: Keep `unsafe` strictly inside `ffi.rs` (zero `unsafe` added to `bench.rs`, honoring `unsafe_code = deny`); zero new external crates added.
- [ ] **Step 4: Run GREEN verification**
  - Run: `cargo run -q -p forma-cli -- arch-lint && cargo test -p forma-cli -- bench::tests && cargo run --release -p forma-cli -- bench --check --items 100000 --frames 500 --variable-height`
  - Expected: PASS with `arch-lint` green, `VmHWM <= 48 MiB`, and `backend != "headless-state-machine"`.
- [ ] **Step 5: Commit** `perf(bench): run real 100k variable-height layout/render, lower VmHWM, and add macOS/Windows RSS`

---

### Task 4: Text Cache `direction`/`locale`, `wasm32` BiDi `CaretAffinity`, `subpixel.rs` Wiring & Web Navigation/DPI (`SPEC-V6-05-R3`, `SPEC-V6-05-R4`, `P1-5`, `IC-02`, `PG-06`, `PG-07`, `PG-08`)

**Files:**
- Modify: `crates/forma-runtime/src/text_edit.rs:338`, `crates/forma-runtime/src/engine/text.rs:1657`
- Modify: `crates/forma-render/src/lib.rs:217`, `crates/forma-platform/src/{macos,win32,linux}/` (wire `set_subpixel_order`)
- Modify: `crates/forma-platform/src/web/navigation.rs:62-80,424`, `crates/forma-platform/src/web/web_surface.rs`
- Modify: `scripts/check-web-e2e.sh`
- Test: `crates/forma-runtime/src/engine_tests.rs`, `crates/forma-render/src/subpixel.rs`, `crates/forma-platform/src/web/navigation.rs`

**Interfaces:**
- Consumes: Wave 49 reclaimed WASM `full_demo` headroom; `CpuBackend::set_subpixel_order(order: SubpixelOrder)`; `forma_text::CaretAffinity`
- Produces: `GlyphCacheKey` with `direction` & `locale: String`; `RouteSubscription` (idempotent `unsubscribe()`); `web_surface` `ResizeObserver` + `matchMedia('(resolution: ...dppx)')` observer lifecycle with clean `Drop`

**Deliverables (产物):** BiDi/locale-aware `GlyphCacheKey`, `wasm32` BiDi `CaretAffinity` enabled, OS display `set_subpixel_order` wiring, Web `/?query#hash` fix, `on_route_change` unsubscribe, `ResizeObserver`/`matchMedia` DPI listener, and `wasm32` BiDi/font-pack CI smoke.

**Acceptance Criteria (验收标准):**
- `glyph_cache_invalidates_on_bidi_and_locale` passes.
- `cargo check -p forma-runtime --target wasm32-unknown-unknown` passes without `#[cfg(not(target_arch = "wasm32"))]` on `engine/text.rs:1657`.
- `bash scripts/check-web-e2e.sh` passes with `wasm32` BiDi/font-pack assertions green and `jq -e '(.full_demo.total_gz9 | type == "number") and (.web_slim.total_gz9 | type == "number") and .full_demo.total_gz9 <= 1228800 and .web_slim.total_gz9 <= 1192755' target/wasm-size-report.json` exiting `0` (`>= 29,491 B (28.80 KiB)` headroom).
- `grep -rn "set_subpixel_order" crates/forma-platform/` hits `>= 1` and `subpixel_order_wired` passes.
- `web_navigation_root_query_hash` preserves `?a=1` for both `/?a=1#h` and `/?a=1#`; double-unsubscribe is an idempotent no-op (Review Focus #4).

- [ ] **Step 1: Write failing tests for `GlyphCacheKey` direction/locale, `subpixel_order_wired`, `web_navigation_root_query_hash` (incl. `/?a=1#`), `web_route_unsubscribe` (double-unsubscribe), and `web_resize_observer_dpr`**
- [ ] **Step 2: Run RED verification**
  - Run: `cargo test -p forma-runtime -- glyph_cache_invalidates_on_bidi_and_locale && cargo test -p forma-platform -- web_navigation_root_query_hash web_route_unsubscribe web_resize_observer_dpr`
  - Expected: FAIL (`/?a=1#h` drops `?a=1`, missing `direction`/`locale`, missing `unsubscribe`).
- [ ] **Step 3: Implement `GlyphCacheKey` fields, remove `cfg(not(wasm32))` guard at `engine/text.rs:1657`, wire `set_subpixel_order` from OS config, fix `extract_route_from_parts`, add `RouteSubscription`, attach `ResizeObserver` + `matchMedia('(resolution: ...dppx)')`, and add `wasm32` BiDi/font-pack check to `scripts/check-web-e2e.sh`**
- [ ] **Step 4: Run GREEN verification**
  - Run: `cargo test -p forma-runtime -- glyph_cache_invalidates_on_bidi_and_locale && cargo test -p forma-render -- subpixel_order_wired && cargo test -p forma-platform -- web_navigation_root_query_hash web_route_unsubscribe web_resize_observer_dpr && cargo check -p forma-runtime --target wasm32-unknown-unknown && bash scripts/check-web-e2e.sh`
  - Expected: PASS.
- [ ] **Step 5: Commit** `feat(text,web): fix GlyphCacheKey, enable wasm32 BiDi, wire subpixel order, and repair Web routing/DPI`

---

### Task 5: Linux X11 Inbound `INCR`, XIM `setlocale`/`XIMPreeditCallbacks`, `open_popup`/`resize` & Per-Monitor RandR DPI (`SPEC-V6-05-R4`, `P1-5`, `PG-04`)

**Files:**
- Modify: `crates/forma-platform/src/linux/x11/clipboard.rs:535-588`
- Modify: `crates/forma-platform/src/linux/x11/ffi.rs` (XIM `setlocale(LC_CTYPE, "")`, `XIMPreeditCallbacks`; preserve/verify `OnceLock` `DlCloseGuard` owned by Wave 48 Task 5 / `SPEC-V6-01-R6`)
- Modify: `crates/forma-platform/src/linux/x11/surface.rs`, `crates/forma-platform/src/linux/x11/input.rs`
- Test: `crates/forma-platform/src/linux/x11/tests.rs`

**Interfaces:**
- Consumes: `max_wire_bytes: usize`, X11 11.0 pure-Rust wire connection, `libX11` XIM FFI (strictly inside `x11/ffi.rs`)
- Produces: Bounded inbound `INCR` receiver with timeout & `max_wire_bytes` cap; `open_popup` & `begin_interactive_resize`; per-monitor RandR DPI lookup; `XIMPreeditCallbacks` preedit callback bridge

**Deliverables (产物):** X11 inbound `INCR`, XIM `setlocale` + `XIMPreeditCallbacks`, `open_popup`, `begin_interactive_resize`, and per-monitor RandR DPI (preserving Wave 48 Task 5's `x11/ffi.rs:268-272` `dlclose` guard).

**Acceptance Criteria (验收标准):**
- `x11_clipboard_inbound_incr` passes multi-chunk assembly, rejects streams `> max_wire_bytes`, and times out cleanly if sender disappears (Review Focus #3).
- `x11_xim_preedit_callbacks`, `x11_popup_and_resize`, and `x11_randr_per_monitor_dpi` pass under `xvfb-run`.

- [ ] **Step 1: Write failing X11 tests covering inbound `INCR` (valid, oversized, abandoned), `setlocale`/`XIMPreeditCallbacks`, `open_popup`/`begin_interactive_resize`, and multi-monitor RandR DPI**
- [ ] **Step 2: Run RED verification**
  - Run: `xvfb-run -a cargo test -p forma-platform --features linux-x11 -- x11_clipboard_inbound_incr x11_xim_preedit_callbacks x11_popup_and_resize x11_randr_per_monitor_dpi`
  - Expected: FAIL (`INCR` returns `CapabilityDenied`).
- [ ] **Step 3: Implement bounded inbound `INCR` loop (deleting property after each chunk until zero-length terminator), call `setlocale(LC_CTYPE, "")` + register `XIMPreeditCallbacks` (preserving Wave 48 Task 5's `OnceLock` `DlCloseGuard` without duplicating it), add `open_popup`/`begin_interactive_resize` (`_NET_WM_MOVERESIZE`), and compute DPI from the RandR output intersecting the window center**
- [ ] **Step 4: Run GREEN verification**
  - Run: `xvfb-run -a cargo test -p forma-platform --features linux-x11 -- x11_clipboard_inbound_incr x11_xim_preedit_callbacks x11_popup_and_resize x11_randr_per_monitor_dpi`
  - Expected: PASS.
- [ ] **Step 5: Commit** `feat(x11): support inbound INCR, XIM preedit callbacks, popups/resize, and per-monitor DPI`

---

### Task 6: Wayland `wp_viewporter`/Rounded Clip, Real Output Hz `VsyncScheduler`, `zwp_text_input_v3` & AT-SPI2 `Socket.Embed`/`Registry` (`SPEC-V6-05-R4`, `P1-5`, `FG-12`, `PG-04`)

**Files:**
- Modify: `crates/forma-platform/src/linux/wayland/hybrid.rs:1-60` (and live protocol binding)
- Modify: `crates/forma-platform/src/linux/wayland/mod.rs:442` (plus `wl_output.mode` refresh Hz & `zwp_text_input_v3` handlers)
- Modify: `crates/forma-platform/src/linux/atspi_dbus.rs`
- Test: `crates/forma-platform/src/linux/wayland/tests.rs`, `crates/forma-platform/src/linux/atspi_dbus.rs`

**Interfaces:**
- Consumes: `wayland-protocols 0.32` (`wp_viewporter`, `zwp_text_input_v3`), pure-Rust D-Bus 1.0 codec (`dbus_wire.rs`)
- Produces: Bound `wp_viewport` source crop & honest rounded-clip mask/capability; `VsyncScheduler` updated from `wl_output.mode` mHz; `DeleteSurroundingText` & preedit cursor forwarding; `org.a11y.atspi.Socket.Embed` + `Registry` registration

**Deliverables (产物):** Closes `FG-12` (`wp_viewporter` + rounded clip), dynamic Wayland output Hz pacing, complete `zwp_text_input_v3` surrounding delete + preedit cursor, and Orca-discoverable AT-SPI2 registration.

**Acceptance Criteria (验收标准):**
- `wayland_subsurface_viewporter_crop`, `wayland_output_hz_vsync`, `wayland_text_input_delete_and_cursor` pass under headless Weston.
- `atspi_socket_embed_registers` passes against live `dbus-run-session` (`FORMA_REQUIRE_LIVE_ATSPI=1`) verifying `Socket.Embed` reply `(bus_name, object_path)` and `Registry` child discovery.

- [ ] **Step 1: Write failing tests for `wp_viewporter` crop + rounded clip, `wl_output.mode` 120Hz `VsyncScheduler`, `DeleteSurroundingText` + preedit cursor, and AT-SPI2 `Socket.Embed`/`Registry`**
- [ ] **Step 2: Run RED verification**
  - Run: `cargo test -p forma-platform --features linux-wayland,linux-atspi -- wayland_subsurface_viewporter_crop wayland_output_hz_vsync wayland_text_input_delete_and_cursor atspi_socket_embed_registers`
  - Expected: FAIL (unbound `wp_viewporter`, hardcoded `60` Hz, missing `Embed` call).
- [ ] **Step 3: Bind `wp_viewporter` in `wayland/hybrid.rs` (applying `crop_rect` and enforcing rounded-clip mask or explicit unsupported diagnostic), wire `wl_output.mode` Hz into `VsyncScheduler`, handle `DeleteSurroundingText`/preedit cursor in `zwp_text_input_v3`, and add `Socket.Embed` + `Registry` handshake in `atspi_dbus.rs`**
- [ ] **Step 4: Run GREEN verification**
  - Run: `FORMA_REQUIRE_LIVE_ATSPI=1 dbus-run-session -- cargo test -p forma-platform --features linux-wayland,linux-atspi -- wayland_subsurface_viewporter_crop wayland_output_hz_vsync wayland_text_input_delete_and_cursor atspi_socket_embed_registers`
  - Expected: PASS (`0 ignored`).
- [ ] **Step 5: Commit** `feat(linux): bind Wayland wp_viewporter, output Hz vsync, text_input_v3, and AT-SPI2 Socket.Embed`

---

### Task 7: Strict Manifest v2 Gate, `android-emu` Arch Fix & Native CI Capture of `38/51` Goldens (`SPEC-V6-05-R5`, `P1-1`, `PG-10`)

**Files:**
- Modify: `crates/forma-cli/src/capture.rs:1875-1915`
- Modify: `tests/goldens/manifest.json:724` (plus all 38 native-CI-captured baseline hashes for the 5 non-OHOS remote platforms)
- Modify: `.github/workflows/platform-matrix.yml` (artifact-returning capture workflow mode)
- Test: `crates/forma-cli/src/capture.rs` (`#[cfg(test)] mod tests`)

**Interfaces:**
- Consumes: Native CI runners (`windows-latest`, `ubuntu-latest` Weston & Xvfb, API 35 `arm64-v8a` emulator, iOS simulator)
- Produces: Hard-failing `load_manifest_for_check` (`schema_version == 2` required); `android-emu.arch == "arm64-v8a"`; `51/51` verified PNG baselines across the 7 non-OHOS platforms (`0` `PENDING-CI-REMOTE` for `platform not in {"harmonyos-pc", "harmonyos-mobile"}`; OHOS entries remain tracked under `W50-T6` / self-hosted runners)

**Deliverables (产物):** Rejects missing/v1 manifests; fixes `android-emu` arch drift; closes all `38/51` `PENDING-CI-REMOTE` golden baselines across the 5 non-OHOS remote platforms from real native CI artifacts (zero local fabrication).

**Acceptance Criteria (验收标准):**
- `load_manifest_for_check_rejects_v1_and_missing` exits non-zero (`EXIT_IO`) for missing file, corrupt JSON, and `schema_version = 1` (Review Focus #5).
- `tests/goldens/manifest.json` has `schema_version == 2`, `platforms["android-emu"]["arch"] == "arm64-v8a"`, and `0` entries with `status == "PENDING-CI-REMOTE"` for `platform not in {"harmonyos-pc", "harmonyos-mobile"}` (7/7 non-OHOS platforms green; OHOS entries tracked separately under `W50-T6` / self-hosted runners).
- Every non-OHOS platform CI job passes `forma capture --check --backends cpu,gpu --platform <p>` with `max_channel_diff <= 2` and `ssim >= 0.995`.

- [ ] **Step 1: Write failing `capture.rs` unit tests for missing, corrupt, and v1 `manifest.json` rejection**
- [ ] **Step 2: Run RED verification**
  - Run: `cargo test -p forma-cli -- load_manifest_for_check_rejects_v1_and_missing`
  - Expected: FAIL (missing returns `Ok(None)`, v1 accepted).
- [ ] **Step 3: Tighten `load_manifest_for_check` to reject missing/`version != GOLDEN_MANIFEST_SCHEMA_VERSION`, fix `android-emu.arch` to `"arm64-v8a"`, trigger native CI capture on all 5 remote runners, download verified PNG artifacts/hashes, and update `tests/goldens/manifest.json`**
  - Hard rule: NEVER synthesize or copy PNGs from macOS to fill Windows/Linux/Android/iOS slots.
- [ ] **Step 4: Run GREEN verification & full Wave 52 dual-OS gate**
  - Run: `cargo fmt --all --check && cargo clippy --workspace --all-targets --all-features -- -D warnings && cargo test --workspace && cargo run -q -p forma-cli -- arch-lint && cargo build -p forma-kernel --no-default-features`
  - Expected: PASS (`0` `PENDING-CI-REMOTE` entries on `manifest.json` for `platform not in {"harmonyos-pc", "harmonyos-mobile"}`, `forma-kernel < 15,000` LOC, `AGENTS.md <= 3,000` chars).
- [ ] **Step 5: Commit** `test(goldens): enforce manifest v2, fix android-emu arch, and commit CI-captured 38/51 baselines`
