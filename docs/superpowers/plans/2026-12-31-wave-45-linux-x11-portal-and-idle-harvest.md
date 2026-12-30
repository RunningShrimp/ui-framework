# Wave 45: Linux X11 Parity, `linux-portal` CI & Idle Capability Harvest Implementation Plan

> **For agentic workers:** REQUIRED SUB-SKILL: Use superpowers:subagent-driven-development (recommended) or superpowers:executing-plans to implement this plan task-by-task. Steps use checkbox (`- [ ]`) syntax for tracking.

**Goal:** Bring Linux X11 up to parity with Wayland (viewport/scale/fonts/multi-screen/XIM/XInput2/VSync/GPU CI, `FG-08`), enable and wire `linux-portal` in CI (`FG-18`, `IC-09`), harvest all S/M idle capabilities (`IC-01..05`, `IC-07`, `IC-08`, `IC-10`, `FG-09`), and replace Forma-TS's 15+ hollow widget wrappers with a behavior-level `codegen-ir --check-widget-catalog` gate (`FG-05`).

**Architecture:** Reuses already-tested engine primitives (`run_layout_with_text_dpr_dir`, `query_system_locale`, `attach_with_config`, `VsyncDriver`, `Router`, `Display::Grid`, `FenwickHeights`, `linux/portal.rs`) instead of rewriting subsystems (`ADR-017`).

**Tech Stack:** Rust 2024, XCB/X11/XIM/XInput2, D-Bus `org.freedesktop.appearance`, `wgpu 29`, `forma-rust-dsl`, QuickJS/Node.js (`packages/forma-ts`), GitHub Actions YAML.

**Spec:** `docs/sdd/v5/SPEC-V5-04-LINUX-X11-PORTAL-AND-IDLE-HARVEST.md` (with `docs/sdd/v5/TASK-CHARTER.md`)

## Global Constraints

- Depends on Wave 42 (`SPEC-V5-01`).
- Keep `forma-kernel` `< 15,000` LOC with zero external deps.
- All new production wiring must have runtime/unit tests verifying live execution (no dead call sites).
- Traces `FG-05`, `FG-08`, `FG-09`, `FG-18`, `IC-01..05`, `IC-07..10`, `PC-02/04/07/08/09`.

## Review Focus

1. **X11 CPU fallback latch after transient attach failure**: transient surface failure during resize must allow retry on next configure rather than locking `vulkan_xcb_probe = false` permanently (pinned in Task 1).
2. **`linux-portal` unavailable in minimal headless container**: surface startup must fall back cleanly without failing init when portal daemon is absent (pinned in Task 2).
3. **RTL mirroring breaking LTR widget offsets**: `FrameEngine` calling `run_layout_with_text_dpr_dir` must preserve exact LTR coordinates when `LayoutDirection::Ltr` and mirror horizontal axes cleanly when `LayoutDirection::Rtl` (pinned in Task 3).
4. **`FenwickHeights` variable-height scroll jitter at list boundaries (`scroll_y < 0` or past end)**: `clamp_sticky_header_y` and `reconcile_slots_with` must clamp cleanly with zero out-of-bounds panic (pinned in Task 4).
5. **`codegen-ir --check-widget-catalog` accepting stub wrappers returning only `widgetBox("Generic", ...)`**: gate must explicitly fail on a hollow-stub fixture (pinned in Task 5).

---

## File Map

| Action | Path | Responsibility |
| --- | --- | --- |
| Modify | `crates/forma-platform/src/linux/x11/{surface,input}.rs`, `crates/forma-render/src/gpu_window.rs`, `.github/workflows/platform-matrix.yml` | X11 viewport/scale/fonts/RandR screen, retryable GPU probe, `XOpenIM`/`XCreateIC`, `XInput2`, `X11VsyncDriver`, GPU CI + goldens |
| Modify | `crates/forma-platform/src/linux/{wayland,x11}/mod.rs`, `crates/forma-platform/src/linux/portal.rs`, `.github/workflows/ci.yml` | Wire `read_appearance_settings`/`parse_setting_changed_signal` and test `linux-portal` in CI |
| Modify | `crates/forma-runtime/src/engine/mod.rs`, `crates/forma-platform/src/{macos,ios,win32,harmonyos,web}/`, `apps/` or `examples/forma-workbench/` | Wire `run_layout_with_text_dpr_dir`, `query_system_locale`, `attach_with_config`, `vsync_driver_mut`, `Router`, unified Web event drain |
| Modify | `crates/forma-rust-dsl/`, `crates/forma-design/`, `.github/workflows/ci.yml` | Expose `Display::Grid` DSL builder, wire `FenwickHeights`/`clamp_sticky_header_y`/`reconcile_slots_with` into `DataTable`/`LogViewer`/`mount.rs`, add `--variable-height` to `ci.yml:503` |
| Modify | `packages/forma-ts/src/forma.js`, `crates/forma-cli/src/codegen_ir.rs` | Replace 15+ hollow wrappers; upgrade `--check-widget-catalog` to behavioral checks |
| Create | `docs/acceptance/wave-45-x11-and-harvest-log.md` | Machine-checkable verification log |

---

### Task 1: Linux X11 Parity with Wayland (`SPEC-V5-04-R1`, `FG-08`, `PC-02/04/07/09`)

**Files:** `crates/forma-platform/src/linux/x11/{surface,input}.rs`, `crates/forma-render/src/gpu_window.rs:1045-1065`, `.github/workflows/platform-matrix.yml`

**Deliverables (产物):** X11 `viewport`/`scale_factor`/`register_font_bytes`/RandR default screen, retryable Vulkan-XCB probe, `XOpenIM`/`XCreateIC`, `XInput2` smooth scroll/touch, `X11VsyncDriver`, and GPU/golden `linux-x11` CI steps.

**Acceptance Criteria (验收标准):**
- `grep -q 'register_font_bytes' crates/forma-platform/src/linux/x11/surface.rs`
- `! grep -q 'viewport: _, scale_factor: _' crates/forma-platform/src/linux/x11/surface.rs`
- `grep -q 'XOpenIM' crates/forma-platform/src/linux/x11/input.rs`
- `platform-matrix.yml` `linux-x11` job runs `--features gpu` and `capture --check --backends cpu,gpu`

- [ ] **Step 1: Add failing X11 DPI/font/retryable-probe/XIM unit tests**
- [ ] **Step 2: Implement X11 surface, input, VSync, and CI workflow updates**
- [ ] **Step 3: Verify via Podman `xvfb-run` + `forma-platform` tests**
- [ ] **Step 4: Commit** `feat(x11): add viewport/DPI/fonts/XIM/XInput2/VSync and GPU golden CI`

### Task 2: Enable `linux-portal` in CI & Wire Appearance Listeners (`SPEC-V5-04-R2`, `FG-18`, `IC-09`, `PC-08`)

**Files:** `crates/forma-platform/src/linux/{wayland,x11}/mod.rs`, `crates/forma-platform/src/linux/portal.rs`, `.github/workflows/ci.yml`

**Deliverables (产物):** Live `org.freedesktop.appearance` dark/high-contrast polling + graceful fallback when portal absent + CI `--features linux-portal` test step.

**Acceptance Criteria (验收标准):**
- `grep -rn 'read_appearance_settings\|parse_setting_changed_signal' crates/forma-platform/src/linux/{wayland,x11}` hits `>= 2`
- `cargo test -p forma-platform --features linux-portal` passes in CI

- [ ] **Step 1: Write failing appearance-sync and missing-portal fallback tests**
- [ ] **Step 2: Wire portal calls in Wayland/X11 and enable `linux-portal` in CI**
- [ ] **Step 3: Verify via Podman Linux**
- [ ] **Step 4: Commit** `feat(linux): wire linux-portal appearance listeners and enable CI gate`

### Task 3: Harvest S/M Runtime & Platform Idle Capabilities (`SPEC-V5-04-R3`, `IC-03..05`, `IC-07`, `IC-08`, `IC-10`, `FG-09`)

**Files:** `crates/forma-runtime/src/engine/mod.rs:1930-1955`, `crates/forma-platform/src/{macos,ios,win32,harmonyos,web}/`, `examples/forma-workbench/`

**Deliverables (产物):** Production callers for `run_layout_with_text_dpr_dir`, `query_system_locale`, `attach_with_config` (DisplayP3/HDR), `vsync_driver_mut`, `forma_runtime::Router`, and unified Web event drain.

**Acceptance Criteria (验收标准):**
- Each of the 4 symbols hits in non-test code under `crates/forma-runtime`, `crates/forma-platform`, `apps`, or `examples`
- LTR coordinate invariance + RTL mirroring tests, Web unified event drain test, and `Router` workbench test pass

- [ ] **Step 1: Write failing tests for RTL layout mirroring, unified Web drain, and DisplayP3 config propagation**
- [ ] **Step 2: Wire the 6 idle capabilities cleanly with minimal edits**
- [ ] **Step 3: Verify `cargo test --workspace`**
- [ ] **Step 4: Commit** `feat(harvest): wire DPR/RTL layout, locale, DisplayP3 config, VSync, Router, and Web drain`

### Task 4: Expose `Display::Grid` DSL & Wire `FenwickHeights` + `--variable-height` (`SPEC-V5-04-R3`, `IC-01`, `IC-02`)

**Files:** `crates/forma-rust-dsl/`, `crates/forma-design/`, `.github/workflows/ci.yml:495-515`

**Deliverables (产物):** `Display::Grid` DSL builder + example; `FenwickHeights`/`clamp_sticky_header_y`/`reconcile_slots_with` wired in `DataTable`/`LogViewer`/`mount.rs`; `ci.yml:503` runs `--variable-height`.

**Acceptance Criteria (验收标准):**
- `ci.yml` `bench-gate` contains `--variable-height` and passes
- Boundary scroll tests (`scroll_y < 0`, past end) pass without panic

- [ ] **Step 1: Write failing `Grid` DSL and `DataTable`/`LogViewer` variable-height boundary tests**
- [ ] **Step 2: Implement builder/wiring and add `--variable-height` to `ci.yml`**
- [ ] **Step 3: Run `forma-cli bench --variable-height --items 100000 --frames 500` and tests**
- [ ] **Step 4: Commit** `feat(layout,design): expose Grid DSL, wire FenwickHeights virtual scroll, gate --variable-height`

### Task 5: Replace 15+ Forma-TS Hollow Wrappers & Upgrade Catalog Gate (`SPEC-V5-04-R4`, `FG-05`)

**Files:** `packages/forma-ts/src/forma.js:2960-3160`, `crates/forma-cli/src/codegen_ir.rs:1705-1745`, `docs/acceptance/wave-45-x11-and-harvest-log.md`

**Deliverables (产物):** Real structure/state/events for `DataTable`, `DatePicker`, `LogViewer`, and remaining 12+ Forma-TS widgets; behavior-level `codegen-ir --check-widget-catalog` rejecting stub fixtures; Wave 45 gate log.

**Acceptance Criteria (验收标准):**
- Negative fixture test proves a hollow `widgetBox("Generic", ...)` wrapper FAILS `--check-widget-catalog`
- `forma-ts` tests + `cargo run -q -p forma-cli -- codegen-ir --check-widget-catalog` + dual-OS Wave Exit Gate pass

- [ ] **Step 1: Upgrade `--check-widget-catalog` with behavioral checks and confirm red failure on current hollow wrappers**
- [ ] **Step 2: Implement real structure/state/events in `packages/forma-ts/src/forma.js`**
- [ ] **Step 3: Run full `forma-ts` suite, catalog gate, dual-OS Wave Exit Gate, and save `docs/acceptance/wave-45-x11-and-harvest-log.md`**
- [ ] **Step 4: Commit** `feat(forma-ts): replace hollow widget wrappers and add behavioral catalog gate`
