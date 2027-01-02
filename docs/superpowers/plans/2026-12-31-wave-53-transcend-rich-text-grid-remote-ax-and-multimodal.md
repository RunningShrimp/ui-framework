# Wave 53: Transcend (`OP_GRID`, RichEditor, Remote LiveAxBridge, Multimodal, Offline Fonts & Round 4 Packet) Implementation Plan

> **For agentic workers:** REQUIRED SUB-SKILL: Use superpowers:subagent-driven-development (recommended) or superpowers:executing-plans to implement this plan task-by-task. Steps use checkbox (`- [ ]`) syntax for tracking.

**Goal:** Deliver `OP_GRID` extensions (`minmax`/`fit-content`/`repeat`/named areas/spans with `ADR-025` amendment), live Taffy `ContainerQueryBox`, true multi-span `RichEditor` parity with anti-stub catalog gate (`FG-17`), governed remote `LiveAxBridge` + stateful hot reload for Web/Android/iOS/OHOS + `forma-inspect` attach + reverse ARIA listeners, multimodal pen/pressure/gestures (`PG-12`) + `CADisplayLink` + memory-trim hooks + `cold_ttff_ms`/JS-heap CI gates + GPU fault-injection tests, unified L0 CLDR plural rules + offline Arabic/CJK/Emoji font packs + footprint trend tracking, the Linux GTK4 scope ADR (`P2-5`), and `docs/acceptance/wave-53-reaudit-packet.md` triggering Round 4 audit.

**Architecture:** Extends existing `11` core crates cleanly under `ADR-018`: canonical plural rules live in zero-dep `forma-kernel::i18n` (`< 60` LOC, keeping `forma-kernel ~11,753 < 15,000` LOC) so L1 `forma-text` and L2 `forma-design` share rules with zero sibling edges. All remote `LiveAxBridge` and hot-reload transports route strictly through Wave 48's `GovernanceGate`, `AuditJournal`, and `ReadOnly` fail-closed enforcement. Optional Arabic/CJK/Emoji font packs remain decoupled from `web-slim` per `ADR-026`.

**Tech Stack:** Rust 2024, `taffy 0.9`, `parley 0.14.0`, `wgpu 29`, `wayland-protocols 0.32`, Win32 `WM_POINTER*`, AppKit/QuartzCore `CADisplayLink`, JNI/UniFFI, QuickJS-NG (`rquickjs 0.9.0`), Chrome CDP/WebSocket, `adb forward`, USB proxy, Node.js (`packages/forma-ts`), GitHub Actions YAML.

**Spec:** `docs/sdd/v6/SPEC-V6-06-TRANSCEND-RICH-TEXT-GRID-REMOTE-AX-AND-MULTIMODAL.md` (grounded at `main c6825fc` / `dev dc62f18`; depends on Wave 48 governance gate & Wave 52 completion)

## Global Constraints

- Baseline: `main c6825fc` / `dev dc62f18`, `forma-kernel` = `11,693 < 15,000` LOC (`no_std + alloc`, zero deps), `11` core crates, `AGENTS.md` = `2,841 <= 3,000` chars.
- Zero new unregistered Cargo crates (`docs/design/DEPENDENCY-REGISTRY.md`); `unsafe_code = deny` (isolated only in `ffi.rs`/`gpu_window.rs` with `// SAFETY:`, zero public raw pointers); zero `unwrap`/`expect` in library code; unified `forma_kernel::FormaError`; flat Rust API (zero `<'a>` borrowed returns).
- `OP_GRID` extension requires an `ADR-025` backward-compatibility amendment before changing `ir.rs`/`ir_schema.rs`.
- Every remote `LiveAxBridge` and `dev/reload_script` transport (Web, Android, iOS, OHOS) MUST enforce Wave 48's `GovernanceGate`, `AuditJournal` SHA-256 chain, and `SessionProfile::ReadOnly` fail-closed (`-32604`).
- `forma-text` (L1) and `forma-design` (L2) MUST NOT depend on each other (`ADR-018`); share canonical CLDR plural logic via L0 `forma-kernel::i18n`.
- Optional Arabic/CJK/Emoji font packs MUST stay outside default `web-slim`/`full_demo` `.wasm` (`ADR-026`).
- Verbatim IDs covered: `P2-1`, `P2-2`, `P2-3`, `P2-4`, `P2-5 (Linux GTK4 ADR)`, `FG-17`, `PG-12`.

## Review Focus

1. **Legacy `OP_GRID` bytecode decoded by upgraded runtime + malformed `repeat(0, ...)` / mismatched `grid-template-areas` row widths**: decoder must accept old v2 payloads unchanged and reject invalid track/area specs with structured `FormaError` (no panic or Taffy crash) (pinned in Task 1).
2. **Remote `LiveAxBridge` invoked with valid Bearer token on a `ReadOnly` profile or tampered `AuditJournal` chain**: Web WS, Android `adb forward`, and iOS/OHOS USB proxy must all fail closed with `-32604` without executing JS/actions (pinned in Task 3).
3. **`RichEditor` undo/redo across mixed-style split/merge spans & multi-codepoint Emoji ZWJ deletion**: deleting inside a bold Emoji cluster must remove the whole grapheme and restore exact span boundaries on undo (pinned in Task 2).
4. **Spurious or duplicate `onTrimMemory` / `onMemoryWarning` signals while a GPU frame is mid-encode**: cache trimming must defer/evict only unreferenced caches and never drop in-flight textures or panic on empty caches (pinned in Task 4).
5. **Unrecognized or mixed-case BCP 47 locale tag with `_` separator (e.g., `ru_RU`, `PL-pl`, `fr-CA`) passed to `forma-design::i18n` vs `forma-text::intl`**: both crates must normalize identically and return the exact same plural category across `0..=200` (pinned in Task 5).

---

## File Map

| Action | Path | Responsibility |
| --- | --- | --- |
| Modify | `docs/adr/ADR-025-V1-API-STABILITY-CONTRACT.md` | Backward-compatible `OP_GRID` extension amendment |
| Create | `docs/adr/ADR-028-LINUX-GTK4-BACKEND-SCOPE.md` | `P2-5 (Linux GTK4 ADR)`: promote full desktop backend vs scope as minimal embedded backend |
| Create | `crates/forma-kernel/src/i18n.rs` | `< 60` LOC zero-dep `no_std` canonical `cldr_cardinal_plural` + `PluralCategory` |
| Modify | `crates/forma-runtime/src/{ir.rs,ir_schema.rs,modifier.rs}`, `crates/forma-layout/src/` | Extended `OP_GRID` (`minmax`/`fit-content`/`repeat`/areas/spans) & live Taffy `ContainerQueryBox` |
| Modify | `crates/forma-rust-dsl/src/widgets/`, `packages/forma-ts/src/forma.js:4442-4465`, `crates/forma-cli/src/codegen_ir.rs` | True multi-span `RichEditor` (parity + undo/redo) & behavioral anti-stub gate in `codegen-ir --check-widget-catalog` (`FG-17`) |
| Modify | `crates/forma-ax/src/{live.rs,transport.rs}`, `apps/forma-inspect/src/`, `crates/forma-platform/src/web/aria_mirror.rs`, `crates/forma-cli/tests/live_ax_attach_e2e.rs` | Remote `LiveAxBridge` + stateful hot reload (Web WS/CDP, Android `adb forward`, iOS/OHOS USB proxy) strictly gated by Wave 48 `GovernanceGate`/`AuditJournal`, `forma-inspect --attach`, reverse ARIA DOM listeners |
| Modify | `crates/forma-platform/src/{win32,linux/wayland,macos,android,ios}/`, `crates/forma-render/src/gpu.rs`, `.github/workflows/{ci.yml,platform-matrix.yml}` | Multimodal pen/pressure/gestures (`PG-12`), macOS 15+ `CADisplayLink`, `onTrimMemory`/`onMemoryWarning`, `cold_ttff_ms`/memory/JS-heap `exit 1` CI gates, GPU `Shape`/`DualKawase`/`WideColor`/`vk_device_lost` tests |
| Modify | `crates/forma-design/src/i18n.rs:124`, `crates/forma-text/src/intl.rs:244`, `scripts/check-web-e2e.sh` | Unified CLDR plural delegation (`ru`/`uk`/`pl`/`fr`), offline Arabic/CJK/Emoji font-pack pipeline + CDP zero-tofu check, Web/OHOS footprint trend tracker |
| Create | `docs/acceptance/wave-53-reaudit-packet.md` | Consolidated Wave 48–53 evidence packet triggering Round 4 4-stage dual-track audit |

---

### Task 1: `OP_GRID` IR Extension (`ADR-025` Amendment) & Live Taffy `ContainerQueryBox` (`SPEC-V6-06-R1`, `P2-1`)

**Files:**
- Modify: `docs/adr/ADR-025-V1-API-STABILITY-CONTRACT.md`
- Modify: `crates/forma-runtime/src/{ir_schema.rs:237,ir.rs:80,ir.rs:1442,ir.rs:1776,modifier.rs:380}`, `crates/forma-layout/src/`
- Modify: `packages/forma-ts/src/forma.js`, `packages/forma-ts/src/ir_codec.js`
- Test: `crates/forma-runtime/src/ir.rs`, `crates/forma-layout/src/`, `packages/forma-ts/tests/forma_ts.test.mjs`

**Interfaces:**
- Consumes: `GridSpec`, `GridTrack`, `taffy 0.9` grid style primitives
- Produces: Backward-compatible `GridTrack::{MinMax, FitContent, Repeat}`, `GridSpec::areas`, child `GridPlacement { row_start, row_span, col_start, col_span, area }`, and reactive Taffy-measured `ContainerQueryBox` breakpoint updates

**Deliverables (产物):** `ADR-025` amendment, extended `OP_GRID` encoder/decoder (Rust & TS) + Taffy layout mapping, live `ContainerQueryBox` requiring zero tree rebuild on resize.

**Acceptance Criteria (验收标准):**
- Old `OP_GRID` payloads decode cleanly; `repeat(0, ...)` and ragged `grid-template-areas` return `Err(FormaError)` (Review Focus #1).
- `container_query_live_resize` switches breakpoints solely from viewport drag without rebuilding the component tree.

- [ ] **Step 1: Write failing tests for `grid_minmax_fit_repeat_areas_spans`, legacy v2 compatibility, malformed `repeat(0)`/ragged areas, and `container_query_live_resize`**
- [ ] **Step 2: Run RED verification**
  - Run: `cargo test -p forma-runtime -- grid_minmax_fit_repeat_areas_spans && cargo test -p forma-layout -- container_query_live_resize && npm --prefix packages/forma-ts test`
  - Expected: FAIL (unsupported track variants / static breakpoints).
- [ ] **Step 3: Amend `ADR-025`, extend `OP_GRID` in Rust/TS with backward-compatible extension flag, map to Taffy 0.9 grid placement, and wire Taffy measured container size into `ContainerQueryBox` breakpoint evaluation**
- [ ] **Step 4: Run GREEN verification**
  - Run: `cargo test -p forma-runtime -- grid_minmax_fit_repeat_areas_spans && cargo test -p forma-layout -- container_query_live_resize && npm --prefix packages/forma-ts test`
  - Expected: PASS.
- [ ] **Step 5: Commit** `feat(grid,layout): extend OP_GRID with minmax/repeat/areas/spans and live ContainerQueryBox`

---

### Task 2: True Multi-Span `RichEditor` Parity & Anti-Stub `codegen-ir --check-widget-catalog` Gate (`SPEC-V6-06-R1`, `P2-1`, `FG-17`)

**Files:**
- Modify: `crates/forma-rust-dsl/src/widgets/text_code.rs` (or owning `RichEditor` widget module)
- Modify: `packages/forma-ts/src/forma.js:4442-4465`
- Modify: `crates/forma-cli/src/codegen_ir.rs`
- Test: `crates/forma-rust-dsl/src/`, `packages/forma-ts/tests/forma_ts.test.mjs`, `crates/forma-cli/src/codegen_ir.rs`

**Interfaces:**
- Consumes: `forma_text` grapheme/ZWJ boundaries, `forma_runtime` text spans & undo/redo command codec
- Produces: Multi-span `RichEditor` (inline `bold`/`italic`/`underline`/`color`/`background`, selection, undo/redo stack, formatting commands) in Rust DSL + Forma-TS; behavioral catalog verifier rejecting thin alias shells

**Deliverables (产物):** Closes `FG-17` with real Rust/TS `RichEditor` parity and hardens `codegen-ir --check-widget-catalog` against future thin stubs.

**Acceptance Criteria (验收标准):**
- `rich_editor_spans_selection_undo_redo` passes in both Rust DSL and `forma_ts.test.mjs`, including Emoji ZWJ grapheme deletion + exact span restore on undo (Review Focus #3).
- `codegen-ir --check --check-widget-catalog` passes on real `RichEditor` and fails non-zero in unit test given the old thin `TextInput` stub fixture.

- [ ] **Step 1: Write failing parity tests (inline bold/italic, selection split/merge, Emoji ZWJ delete+undo) and anti-stub catalog test**
- [ ] **Step 2: Run RED verification**
  - Run: `cargo test -p forma-rust-dsl -- rich_editor && npm --prefix packages/forma-ts test && cargo test -p forma-cli -- widget_catalog_rejects_stub`
  - Expected: FAIL (thin shell has zero spans/undo; catalog verifier accepts stub).
- [ ] **Step 3: Implement multi-span `RichEditor` model/commands in Rust DSL & Forma-TS and add behavioral anti-stub assertions to `codegen_ir.rs`**
- [ ] **Step 4: Run GREEN verification**
  - Run: `cargo run -q -p forma-cli -- codegen-ir --check --check-widget-catalog && cargo test -p forma-rust-dsl -- rich_editor && npm --prefix packages/forma-ts test`
  - Expected: PASS.
- [ ] **Step 5: Commit** `feat(editor,cli): replace RichEditor thin shell with multi-span undo/redo and anti-stub gate`

---

### Task 3: Remote `LiveAxBridge`, Stateful Hot Reload, `forma-inspect --attach` & Reverse ARIA Listeners (`SPEC-V6-06-R2`, `P2-2`)

**Files:**
- Modify: `crates/forma-ax/src/{live.rs,transport.rs}`
- Modify: `apps/forma-inspect/src/`
- Modify: `crates/forma-platform/src/web/aria_mirror.rs`
- Test: `crates/forma-cli/tests/live_ax_attach_e2e.rs`, `crates/forma-platform/src/web/aria_mirror.rs`

**Interfaces:**
- Consumes: Wave 48 `GovernanceGate`, `AuditJournal`, `SessionProfile::ReadOnly` enforcement; `AriaMirrorNode` (`data-forma-id`)
- Produces: Unified `RemoteBridgeTransport` adapters for Web (WS/CDP), Android (`adb forward`), iOS/OHOS (USB proxy); `forma-inspect --attach <ws|adb|usb>`; reverse DOM `click`/`focus`/`blur` dispatch in `aria_mirror.rs` with clean `Drop` unbinding

**Deliverables (产物):** Remote governed `LiveAxBridge` + stateful hot reload across mobile/Web/OHOS, `forma-inspect` remote attach, and bidirectional `aria_mirror.rs`.

**Acceptance Criteria (验收标准):**
- `live_ax_attach_e2e` covers `web`, `android`, `ios`, and `ohos` mock/loopback transports, asserting `@eN` snapshots, `AuditJournal` SHA-256 hash-chain validity, and `ReadOnly` fail-closed `-32604` even with a valid Bearer token (Review Focus #2).
- `aria_mirror` reverse `click`/`focus` event test dispatches back to the kernel `NodeId` and unbinds listeners on removal.

- [ ] **Step 1: Write failing tests for Web/Android/iOS/OHOS `LiveAxBridge` transports, `ReadOnly` fail-closed check, `forma-inspect --attach`, and `aria_mirror` reverse listeners**
- [ ] **Step 2: Run RED verification**
  - Run: `cargo test -p forma-cli --test live_ax_attach_e2e && cargo test -p forma-platform -- aria_mirror_reverse`
  - Expected: FAIL (missing remote transports / missing reverse listeners).
- [ ] **Step 3: Implement remote transport adapters routed exclusively through Wave 48 `GovernanceGate` + `AuditJournal`, wire `forma-inspect --attach`, and add reverse DOM event listeners with lifecycle cleanup in `aria_mirror.rs`**
- [ ] **Step 4: Run GREEN verification**
  - Run: `cargo test -p forma-cli --test live_ax_attach_e2e && cargo test -p forma-platform -- aria_mirror_reverse && cargo test --manifest-path apps/forma-inspect/Cargo.toml`
  - Expected: PASS.
- [ ] **Step 5: Commit** `feat(ax,web): add governed remote LiveAxBridge transports, inspect attach, and reverse ARIA listeners`

---

### Task 4: Multimodal Input/Gestures, `CADisplayLink`, Memory Trim, `cold_ttff_ms` & GPU Fault-Injection Gates (`SPEC-V6-06-R3`, `P2-3`, `PG-12`)

**Files:**
- Modify: `crates/forma-platform/src/win32/{ffi.rs,surface.rs}` (`WM_POINTER*`, `GetPointerPenInfo`, pinch)
- Modify: `crates/forma-platform/src/linux/wayland/{mod.rs,state.rs}` (`zwp_tablet_manager_v2`, `zwp_pointer_gestures_v1`, real `ScrollPhase`)
- Modify: `crates/forma-platform/src/macos/{ffi.rs,vsync.rs,surface.rs}` (`magnify`/`rotate`, macOS 15+ `CADisplayLink`)
- Modify: `examples/android-e2e/java/com/formaui/e2e/FormaSurfaceView.java`, `examples/android-e2e/src/host.rs`, `bindings/forma-uniffi/src/`, `examples/forma-ios-host/Sources/FormaIosHost/FormaUIKitHost.swift` (full pressure/tilt + `onTrimMemory`/`onMemoryWarning`)
- Modify: `crates/forma-render/src/gpu.rs`, `.github/workflows/{ci.yml,platform-matrix.yml}`
- Test: `crates/forma-platform/src/`, `crates/forma-render/src/gpu.rs`

**Interfaces:**
- Consumes: `forma_kernel::EventType` pointer/gesture/scroll variants, existing `forma-render` `DualKawase`/`WideColor`/`ExternalTexture` pipelines
- Produces: Multimodal pen/pressure/tilt/gesture events across Win32/Wayland/macOS/Android/iOS; `CADisplayLink` frame pacer on macOS 15+; safe `trim_caches(level)` hooks; `cold_ttff_ms` + memory/JS-heap JSON CI gates (`exit 1`); `vk_device_lost` recovery test

**Deliverables (产物):** Closes `PG-12` and upgrades desktop/mobile input, pacing, memory pressure resilience, CI perf gates, and GPU fault-injection coverage.

**Acceptance Criteria (验收标准):**
- `win32_pointer_pen_pressure`, `wayland_tablet_v2_pressure`, `wayland_scroll_phases`, `macos_trackpad_magnify_rotate`, `mobile_pressure_tilt_and_trim_memory` pass on respective OS CI.
- Repeated/mid-encode `onTrimMemory`/`onMemoryWarning` signals never drop in-flight GPU textures or panic (Review Focus #4).
- `platform-matrix.yml` archives `cold_ttff_ms` + memory/PSS/JS-heap JSON on Web/Android/iOS/OHOS with `exit 1` budget checks; GPU `Shape`/`DualKawase`/`WideColor`/`vk_device_lost` test passes.

- [ ] **Step 1: Write failing tests for Win32 `WM_POINTER*`, Wayland tablet/gestures/scroll phases, macOS magnify/rotate/`CADisplayLink`, mobile pressure+`trim_caches` mid-encode safety, and `vk_device_lost` recovery**
- [ ] **Step 2: Run RED verification**
  - Run: `cargo test -p forma-platform -- win32_pointer_pen_pressure wayland_tablet_v2_pressure wayland_scroll_phases macos_trackpad_magnify_rotate mobile_pressure_tilt_and_trim_memory && cargo test -p forma-render --features gpu -- vk_device_lost`
  - Expected: FAIL (missing handlers / test targets).
- [ ] **Step 3: Implement OS input/gesture/`CADisplayLink`/memory-trim hooks (all `unsafe` confined to `ffi.rs` with `// SAFETY:`), add `Shape`/`DualKawase`/`WideColor`/`vk_device_lost` tests, and add `cold_ttff_ms` + memory/JS-heap `exit 1` gates in `platform-matrix.yml`**
- [ ] **Step 4: Run GREEN verification**
  - Run: `cargo test -p forma-platform -- win32_pointer_pen_pressure wayland_tablet_v2_pressure wayland_scroll_phases macos_trackpad_magnify_rotate mobile_pressure_tilt_and_trim_memory && cargo test -p forma-render --features gpu -- shape dual_kawase wide_color vk_device_lost`
  - Expected: PASS.
- [ ] **Step 5: Commit** `feat(platform,gpu,ci): add multimodal pen/gestures, CADisplayLink, trimMemory, TTFF gates, and GPU fault tests`

---

### Task 5: Unified L0 CLDR Plurals, Offline Arabic/CJK/Emoji Font Packs & Footprint Trend Tracker (`SPEC-V6-06-R4`, `P2-4`)

**Files:**
- Create: `crates/forma-kernel/src/i18n.rs` (`< 60` LOC, zero deps, `no_std + alloc`)
- Modify: `crates/forma-kernel/src/lib.rs` (export `pub mod i18n`)
- Modify: `crates/forma-design/src/i18n.rs:124`, `crates/forma-text/src/intl.rs:244`
- Modify: `scripts/check-web-e2e.sh`, `scripts/track-footprint.sh` (create)
- Test: `tests/parity/tests/i18n_rtl_shaping.rs` (cross-crate parity without violating `ADR-018` L1/L2 isolation), `crates/forma-text/src/intl.rs`, `crates/forma-design/src/i18n.rs`

**Interfaces:**
- Consumes: BCP 47 locale tags normalized to lowercase primary subtag (treating `_` as `-`)
- Produces: `forma_kernel::i18n::{PluralCategory, cldr_cardinal_plural(primary_subtag_lower: &str, count: u64) -> PluralCategory}` (shared by L1 `forma-text` & L2 `forma-design` per `ADR-018`); offline font-pack loader manifest; Web/OHOS footprint trend JSON tracker

**Deliverables (产物):** Zero-duplication CLDR cardinal plural table (`ar`/`he`/`ru`/`uk`/`pl`/`fr`/`zh`/`ja`/`ko`/default), optional offline Arabic/CJK/Emoji font-pack pipeline with CDP zero-tofu assertion, and Web/OHOS size trend tracker.

**Acceptance Criteria (验收标准):**
- `intl_plural_parity_with_design` passes for `0..=200` across `ar`, `he`, `ru_RU`, `uk`, `PL-pl`, `fr-CA`, `zh-Hans`, `ja`, `ko`, `en` (Review Focus #5).
- `cargo build -p forma-kernel --no-default-features` passes (`forma-kernel < 15,000` LOC).
- `scripts/check-web-e2e.sh` verifies Arabic RTL + CJK + Emoji ZWJ font packs yield `notdef_count == 0` under CDP while keeping `web-slim` free of embedded fonts; `scripts/track-footprint.sh` emits valid Web/OHOS size trend JSON.

- [ ] **Step 1: Write failing parity test in `tests/parity/tests/i18n_rtl_shaping.rs` comparing `forma-design::i18n::plural_category_for` vs `forma-text::intl::cldr_plural_category` on `ru_RU`/`uk`/`PL-pl`/`fr-CA` (`0..=200`)**
- [ ] **Step 2: Run RED verification**
  - Run: `cargo test -p forma-parity -- intl_plural_parity_with_design`
  - Expected: FAIL (`forma-design::i18n` missing `ru`/`uk`/`pl`/`fr`).
- [ ] **Step 3: Add `crates/forma-kernel/src/i18n.rs`, delegate both `forma-design` and `forma-text` to it, add optional offline Arabic/CJK/Emoji font-pack build + CDP zero-tofu assertion in `scripts/check-web-e2e.sh`, and add `scripts/track-footprint.sh`**
- [ ] **Step 4: Run GREEN verification**
  - Run: `cargo test -p forma-parity -- intl_plural_parity_with_design && cargo test -p forma-text -- intl && cargo test -p forma-design -- i18n && cargo build -p forma-kernel --no-default-features && bash scripts/check-web-e2e.sh`
  - Expected: PASS.
- [ ] **Step 5: Commit** `feat(i18n,web): unify L0 CLDR plurals, add offline font-pack zero-tofu CDP check, and track footprint`

---

### Task 6: Linux GTK4 Scope ADR (`P2-5`) & Round 4 Re-Audit Packet (`SPEC-V6-06-R5`)

**Files:**
- Create: `docs/adr/ADR-028-LINUX-GTK4-BACKEND-SCOPE.md`
- Modify: `crates/forma-platform/src/linux/surface.rs` (only if ADR-028 requires capability/doc alignment)
- Create: `docs/acceptance/wave-53-reaudit-packet.md`

**Interfaces:**
- Consumes: Outputs and CI artifact links from Waves 48–53; `round3_post_sdd_v5` baseline in `.audit/FINAL_AUDIT_REPORT.md`
- Produces: Approved `ADR-028` locking GTK4's exact scope/capabilities; `docs/acceptance/wave-53-reaudit-packet.md` ready to trigger Round 4 4-stage dual-track audit

**Deliverables (产物):** `ADR-028` deciding GTK4 fate (full promotion vs minimal embedded scope) and comprehensive Round 4 re-audit packet citing exact command outputs and remaining hardware-gated items (if any).

**Acceptance Criteria (验收标准):**
- `docs/adr/ADR-028-LINUX-GTK4-BACKEND-SCOPE.md` documents explicit option matrix, decision, capability flags, and CI implications.
- `docs/acceptance/wave-53-reaudit-packet.md` maps every `FG-01..FG-17`, `IC-01..IC-10`, and `PG-01..PG-14` ID to closing commit/CI run/honest residual status.
- Full workspace gate passes cleanly.

- [ ] **Step 1: Author `ADR-028-LINUX-GTK4-BACKEND-SCOPE.md` and align GTK4 capability flags/docs with the decision**
- [ ] **Step 2: Run full workspace verification & metrics capture**
  - Run: `cargo fmt --all --check && cargo clippy --workspace --all-targets --all-features -- -D warnings && cargo test --workspace && cargo run -q -p forma-cli -- arch-lint && cargo build -p forma-kernel --no-default-features`
  - Record exact `forma-kernel` LOC (`< 15,000`), `AGENTS.md` char count (`<= 3,000`), `manifest.json` (`51/51`), WASM/OHOS/iOS sizes, and `cold_ttff_ms`.
- [ ] **Step 3: Assemble `docs/acceptance/wave-53-reaudit-packet.md` triggering Round 4 4-stage dual-track audit**
- [ ] **Step 4: Commit** `docs(adr,acceptance): record Linux GTK4 scope ADR-028 and assemble Wave 53 Round 4 re-audit packet`
