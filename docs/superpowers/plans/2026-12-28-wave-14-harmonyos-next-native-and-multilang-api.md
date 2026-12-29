# Wave 14: HarmonyOS NEXT Native CAPI/NAPI & Unified Multi-Language API Implementation Plan

> **For agentic workers:** REQUIRED SUB-SKILL: Use superpowers:subagent-driven-development (recommended) or superpowers:executing-plans to implement this plan task-by-task. Steps use checkbox (`- [ ]`) syntax for tracking.

**Goal:** Wire HarmonyOS NEXT pure-safe `stage.rs` state machines to real OHOS CAPI (`OH_ArkUI_SurfaceHolder`, `VK_OHOS_SURFACE` GPU with CPU fallback, `OH_InputMethod`, `OH_ArkUI_AccessibilityProvider`, `Window.AvoidArea`, PC `2in1` 5-step immersive titlebar, UDMF drag/drop), add `FHMC` `onContinue` + HMAF `insight_intent.json` + AGC release packaging script, and ship unified multi-language bindings (Python UniFFI wheel + thin ArkTS `ohos-rs` NAPI facade) over the Rust SSOT.

**Architecture:** All `OH_*` CAPI externs live inside `crates/forma-platform/src/harmonyos/ffi.rs` under `#[cfg(target_env = "ohos")]`, driving existing pure-safe `stage.rs` state machines tested on macOS/Linux hosts via ABI stubs. `bindings/forma-uniffi` gains Python packaging (`pyproject.toml` + `HilHarness`), while `bindings/forma-ohos-napi/` stays outside `crates/` (preserving `ADR-018` 11 core crates) and exposes only thin `FUIC v2`/`FUEV v2`/`FHMC`/`AvoidArea` calls with zero duplicated reactive state.

**Tech Stack:** Rust 2024 (`rust-version = "1.92"`), OHOS NDK CAPI (`OH_ArkUI_SurfaceHolder`, `VK_OHOS_SURFACE`, `OH_InputMethod`, `OH_ArkUI_AccessibilityProvider`), `uniffi` + Python `pytest` + `maturin`, `ohos-rs` NAPI (outside `crates/`), `forma-cli`, Podman `docker.io/library/rust:1.99-trixie`.

**Spec:** `docs/sdd/v3/SPEC-V3-03-HARMONYOS-NEXT-NATIVE-AND-MULTILANG-API.md` (with `docs/sdd/v3/TASK-CHARTER.md` and `docs/adr/ADR-019-UNIFFI-UNIFIED-MULTILANG-API.md`)

## Global Constraints

- Core `crates/` strictly locked at **11** (`ADR-018`); ArkTS NAPI lives under `bindings/forma-ohos-napi/` (NOT `crates/`).
- Zero duplicated reactive graph or layout engine in ArkTS or Python; Rust microkernel stays SSOT (`FUIC v2` / `FUEV v2`).
- Zero plaintext secrets/certificates (`.p12`, `.cer`, `.p7b`, API keys) committed to Git.
- `FHMC` `onContinue` envelope bounded to `<= 128 KiB` with magic/version/route whitelist validation.
- Workspace `unsafe_code = deny` (unsafe isolated solely in `harmonyos/ffi.rs` and NAPI boundary with `// SAFETY:`); zero `unwrap`/`expect` in library code; `AGENTS.md <= 3000` chars.
- Any new external dependency (`ohos-rs`, `napi-ohos`) MUST be registered in `docs/design/DEPENDENCY-REGISTRY.md`.

## Verified Baseline at 558a51a

- `crates/forma-platform/src/harmonyos/stage.rs` (`856` LOC) already implements pure-safe `HarmonySurfaceHolder`, `HarmonySafeInsets`, `TitlebarAvoidRect`, and `HarmonyAvoidArea`. Do NOT rewrite those state machines.
- `crates/forma-platform/src/harmonyos/ffi.rs` (`302` LOC) only binds legacy `OH_NativeWindow` + `mmap`/`munmap` copy (no `OH_ArkUI_*` or `OH_InputMethod`).
- `bindings/forma-uniffi/src/session.rs` already exposes `sync_tree`, `apply_fuic_v2`, `drain_events_v2`, and `set_action_handler`.

## Review Focus

1. **`VK_OHOS_SURFACE` creation failure on emulator/older driver**: MUST fall back cleanly to `OH_NativeWindow` CPU copy via `PresentPlanner::decide` without black screen or panic (pinned in Task 1).
2. **PC `2in1` 5-step immersive titlebar called out-of-order or missing step**: MUST return structured `FormaError` and refuse content layout overlapping the top-right window control avoid rect (pinned in Task 3).
3. **Malformed or oversized `FHMC` `onContinue` `wantParam` payload (`> 128 KiB`, bad magic, unknown version, disallowed route)**: MUST reject with `FormaError` before mutating app state (pinned in Task 4).
4. **Missing AGC signing env vars in `scripts/ohos-package-release.sh`**: MUST exit non-zero with actionable error message and never fall back to a checked-in debug key (pinned in Task 5).
5. **Python `HilHarness` interacting with headless `FormaSession`**: invalid modifiers, missing role, or malformed A2UI JSONL MUST surface Python exceptions mapped from `FormaFfiError`, never abort the interpreter (pinned in Task 6).

## File Map

| Action | Path | Responsibility |
| --- | --- | --- |
| Modify | `crates/forma-platform/src/harmonyos/ffi.rs` | `OH_ArkUI_SurfaceHolder`, `VK_OHOS_SURFACE`, `OH_InputMethod`, `OH_ArkUI_AccessibilityProvider` bindings (`#[cfg(target_env = "ohos")]`) |
| Modify | `crates/forma-platform/src/harmonyos/surface.rs` | Connect `HarmonySurfaceHolder` to GPU direct present w/ CPU fallback |
| Create | `crates/forma-platform/src/harmonyos/ime_a11y.rs` | Safe mapping layer for OHOS IME & AccessibilityProvider callbacks |
| Create | `crates/forma-platform/src/harmonyos/desktop_2in1.rs` | 5-step immersive titlebar guard & `UdmfDropPayload` bridge |
| Create | `crates/forma-platform/src/harmonyos/continuity.rs` | `FHMC` `ContinuityEnvelope` bounded codec + route whitelist |
| Modify | `crates/forma-cli/src/lib.rs` | Register `export-ohos-intents` subcommand |
| Create | `crates/forma-cli/src/ohos_intents.rs` | Export HMAF `insight_intent.json` from `CommandRegistry` |
| Create | `scripts/ohos-package-release.sh` | Env-var-driven AGC signing & `.app`/`.hap` packaging script |
| Create | `bindings/forma-uniffi/pyproject.toml` + `python/forma_ui/__init__.py` + `python/tests/test_hil.py` | Python wheel config, `HilHarness` helper, pytest suite |
| Create | `bindings/forma-ohos-napi/{Cargo.toml,src/lib.rs}` | Thin `ohos-rs` ArkTS NAPI facade over `FUIC v2`/`FUEV v2`/`FHMC` |
| Modify | `docs/design/DEPENDENCY-REGISTRY.md` | Register `ohos-rs` conditional dependency |

---

### Task 1: Wire `OH_ArkUI_SurfaceHolder` & `VK_OHOS_SURFACE` w/ CPU Fallback (`SPEC-V3-03-R1`)

**Files:**
- Modify: `crates/forma-platform/src/harmonyos/ffi.rs`
- Modify: `crates/forma-platform/src/harmonyos/surface.rs`
- Test: `crates/forma-platform/src/harmonyos/surface.rs`

**Interfaces:**
- Consumes: `stage::HarmonySurfaceHolder`, `GpuSurfaceSource::OhosNativeWindow` (Wave 12), `PresentPlanner::decide`
- Produces: `pub enum OhosPresentPath { VulkanDirect, NativeWindowCpu }`, `HarmonySurfaceAdapter::on_surface_created(native_window_ptr: u64, try_vulkan: bool) -> OhosPresentPath`

- [ ] **Step 1: Write the failing test**

Add `harmonyos_surface_falls_back_to_cpu_when_vulkan_unavailable` verifying `HarmonySurfaceHolder` lifecycle transitions (`Created` → `Active` → `Destroyed`) and automatic fallback to `OhosPresentPath::NativeWindowCpu` on simulated Vulkan init error.

- [ ] **Step 2: Run test to verify it fails**

Run: `cargo test -p forma-platform harmonyos_surface_falls_back_to_cpu`
Expected: FAIL.

- [ ] **Step 3: Implement `OH_ArkUI_SurfaceHolder` CAPI hooks and fallback logic**

Gate actual `extern "C"` symbols behind `#[cfg(target_env = "ohos")]`; keep legacy `OH_NativeXComponent` behind `legacy-xcomponent` feature only.

- [ ] **Step 4: Run tests to verify they pass**

Run: `cargo test -p forma-platform harmonyos`
Expected: PASS.

- [ ] **Step 5: Commit**

```bash
git add crates/forma-platform/src/harmonyos/ffi.rs crates/forma-platform/src/harmonyos/surface.rs
git commit -m "feat(harmonyos): wire OH_ArkUI_SurfaceHolder and VK_OHOS_SURFACE with CPU fallback"
```

### Task 2: `OH_InputMethod` & `OH_ArkUI_AccessibilityProvider` Bridges (`SPEC-V3-03-R2`)

**Files:**
- Create: `crates/forma-platform/src/harmonyos/ime_a11y.rs`
- Modify: `crates/forma-platform/src/harmonyos/{ffi.rs,mod.rs}`
- Test: `crates/forma-platform/src/harmonyos/ime_a11y.rs`

**Interfaces:**
- Consumes: `EngineInput::{ImePreedit, ImeCommit, SemanticAction}`, `ImeCursorRect`, `AccessKitV3Update` (Wave 13)
- Produces: `map_ohos_ime_event`, `project_accesskit_to_ohos_elements`, `map_ohos_a11y_action`

- [ ] **Step 1: Write the failing test**

Add `ohos_ime_and_a11y_abi_stubs_map_roundtrip` verifying preedit/commit/cursor rect mapping and reverse `Click` action translating to `EngineInput::SemanticAction { node_id, action: AxAction::Press }`.

- [ ] **Step 2: Run test to verify it fails**

Run: `cargo test -p forma-platform ohos_ime_and_a11y_abi_stubs`
Expected: FAIL.

- [ ] **Step 3: Implement `ime_a11y.rs` and `#[cfg(target_env = "ohos")]` extern wrappers in `ffi.rs`**

Ensure zero `unsafe` leaks out of `ffi.rs`.

- [ ] **Step 4: Run tests to verify they pass**

Run: `cargo test -p forma-platform ohos_ime_and_a11y_abi_stubs`
Expected: PASS.

- [ ] **Step 5: Commit**

```bash
git add crates/forma-platform/src/harmonyos/ime_a11y.rs crates/forma-platform/src/harmonyos/ffi.rs crates/forma-platform/src/harmonyos/mod.rs
git commit -m "feat(harmonyos): add OH_InputMethod and OH_ArkUI_AccessibilityProvider bridges"
```

### Task 3: `AvoidArea`, PC `2in1` 5-Step Immersive Titlebar & UDMF Drop (`SPEC-V3-03-R3`)

**Files:**
- Create: `crates/forma-platform/src/harmonyos/desktop_2in1.rs`
- Modify: `crates/forma-platform/src/harmonyos/mod.rs`
- Test: `crates/forma-platform/src/harmonyos/desktop_2in1.rs`

**Interfaces:**
- Consumes: `stage::{HarmonyAvoidArea, TitlebarAvoidRect}`
- Produces: `pub struct ImmersiveTitlebarChain` (5 ordered steps), `pub struct UdmfDropPayload { pub mime_types: Vec<String>, pub text: Option<String>, pub uri_list: Vec<String>, pub point: (f32, f32) }`

- [ ] **Step 1: Write the failing tests**

Add `titlebar_chain_rejects_out_of_order_and_protects_control_buttons` (checks missing step returns `FormaError`; verifies `1920x1080` and `2560x1600` content top rect does not intersect top-right control avoid rect) and `udmf_drop_converts_to_engine_drag_drop`.

- [ ] **Step 2: Run tests to verify they fail**

Run: `cargo test -p forma-platform titlebar_chain_rejects udmf_drop_converts`
Expected: FAIL.

- [ ] **Step 3: Implement `ImmersiveTitlebarChain` and `UdmfDropPayload` conversion**

Enforce strict sequence: ① `DecorHidden` → ② `DecorHeightSet` → ③ `AvoidRectReported` → ④ `DragRegionBound` → ⑤ `SafePaddingApplied`.

- [ ] **Step 4: Run tests to verify they pass**

Run: `cargo test -p forma-platform titlebar_chain_rejects udmf_drop_converts`
Expected: PASS.

- [ ] **Step 5: Commit**

```bash
git add crates/forma-platform/src/harmonyos/desktop_2in1.rs crates/forma-platform/src/harmonyos/mod.rs
git commit -m "feat(harmonyos): enforce PC 2in1 5-step immersive titlebar and add UDMF drop bridge"
```

### Task 4: `FHMC` `onContinue` Continuity Envelope & HMAF `insight_intent.json` (`SPEC-V3-03-R4`)

**Files:**
- Create: `crates/forma-platform/src/harmonyos/continuity.rs`
- Create: `crates/forma-cli/src/ohos_intents.rs`
- Modify: `crates/forma-platform/src/harmonyos/mod.rs`, `crates/forma-cli/src/lib.rs`
- Test: `crates/forma-platform/src/harmonyos/continuity.rs`, `crates/forma-cli/src/ohos_intents.rs`

**Interfaces:**
- Consumes: `forma_kernel::command::CommandRegistry`
- Produces: `ContinuityEnvelope::{encode, decode}` (`FHMC`, v1, max `128 KiB`, route whitelist), `forma-cli export-ohos-intents --manifest <path> --out <dir>`

- [ ] **Step 1: Write the failing tests**

Add `fhmc_roundtrip_and_rejects_bad_magic_version_oversize_and_route` (`128 KiB + 1` rejected) and `export_ohos_intents_sets_require_hitl_for_high_risk_commands`.

- [ ] **Step 2: Run tests to verify they fail**

Run: `cargo test -p forma-platform fhmc_roundtrip && cargo test -p forma-cli export_ohos_intents`
Expected: FAIL.

- [ ] **Step 3: Implement `ContinuityEnvelope` and `ohos_intents.rs`**

Wire `export-ohos-intents` into `crates/forma-cli/src/lib.rs`. Ensure valid JSON output mapping `command_id` and `require_hitl: true` for high/destructive risk tiers.

- [ ] **Step 4: Run tests to verify they pass**

Run: `cargo test -p forma-platform fhmc_roundtrip && cargo test -p forma-cli export_ohos_intents`
Expected: PASS.

- [ ] **Step 5: Commit**

```bash
git add crates/forma-platform/src/harmonyos/continuity.rs crates/forma-platform/src/harmonyos/mod.rs crates/forma-cli/src/ohos_intents.rs crates/forma-cli/src/lib.rs
git commit -m "feat(harmonyos): add FHMC continuity codec and HMAF insight_intent.json CLI export"
```

### Task 5: AGC Release Signing & Packaging Script (`SPEC-V3-03-R4`)

**Files:**
- Create: `scripts/ohos-package-release.sh`
- Test: shell smoke test verifying missing env vars exit non-zero

**Interfaces:**
- Consumes: env vars `OHOS_SIGN_STORE_FILE`, `OHOS_SIGN_STORE_PASSWORD`, `OHOS_SIGN_KEY_ALIAS`, `OHOS_SIGN_PROFILE`, `OHOS_SIGN_CERT_PATH`
- Produces: reproducible signed `.hap`/`.app` packaging command with zero checked-in keys

- [ ] **Step 1: Write script skeleton checking required env vars and run negative test**

Run: `bash scripts/ohos-package-release.sh` (with empty env)
Expected: FAIL with exit code != 0 explaining missing `OHOS_SIGN_*` env vars.

- [ ] **Step 2: Complete packaging invocation & repo secret scan**

Add `set -euo pipefail`, strict env validation, and zero secret echo. Run `git grep -E "(BEGIN.*PRIVATE KEY|\.p12|\.cer)"` confirming zero matches.

- [ ] **Step 3: Commit**

```bash
git add scripts/ohos-package-release.sh
git commit -m "build(harmonyos): add env-driven AGC release packaging script"
```

### Task 6: Python UniFFI Wheel & `HilHarness` (`SPEC-V3-03-R5`)

**Files:**
- Create: `bindings/forma-uniffi/pyproject.toml`
- Create: `bindings/forma-uniffi/python/forma_ui/__init__.py`
- Create: `bindings/forma-uniffi/python/tests/test_hil.py`

**Interfaces:**
- Consumes: `FormaSession::{sync_tree, dispatch_key_v2, apply_fuic_v2, export_ax_tree_json, render_png}` (Wave 13)
- Produces: `HilHarness.{step_frames, click_role, send_key, assert_ax_contains, apply_a2ui_jsonl, export_png}`

- [ ] **Step 1: Write the failing pytest suite `test_hil.py`**

Test building a minimal tree, clicking by `(role, name)`, sending `Ctrl+K`, asserting AX snapshot JSON text, rejecting malformed A2UI JSONL with Python exception, and exporting a non-empty PNG.

- [ ] **Step 2: Implement `pyproject.toml` and `HilHarness` wrapper**

Use `maturin` metadata referencing `bindings/forma-uniffi/Cargo.toml`; delegate 100% of state/layout/rendering to the Rust `FormaSession`.

- [ ] **Step 3: Run tests**

Run: `pytest bindings/forma-uniffi/python/tests` (skip gracefully only if UniFFI cdylib build toolchain absent, recording exact command)
Expected: PASS.

- [ ] **Step 4: Commit**

```bash
git add bindings/forma-uniffi/pyproject.toml bindings/forma-uniffi/python
git commit -m "feat(uniffi): add Python packaging and HilHarness automation wrapper"
```

### Task 7: Thin ArkTS NAPI Facade (`bindings/forma-ohos-napi/`) (`SPEC-V3-03-R6`)

**Files:**
- Create: `bindings/forma-ohos-napi/Cargo.toml`
- Create: `bindings/forma-ohos-napi/src/lib.rs`
- Modify: `docs/design/DEPENDENCY-REGISTRY.md`
- Test: `bindings/forma-ohos-napi/src/lib.rs`

**Interfaces:**
- Consumes: `forma-runtime` (`FUIC v2`/`FUEV v2`), `forma-platform::harmonyos::ContinuityEnvelope` (Task 4)
- Produces: `createSession`, `submitFuicV2`, `drainEventsV2`, `onAvoidArea`, `exportContinuityFhmc`, `restoreContinuityFhmc`

- [ ] **Step 1: Write failing host unit test for protocol facade**

Add `napi_facade_roundtrips_fuic_v2_and_fhmc_without_ohos_sdk` exercising pure-Rust session manager functions behind the NAPI exports.

- [ ] **Step 2: Implement `bindings/forma-ohos-napi/` with `ohos-rs` gated behind `target_env = "ohos"`**

Keep `bindings/forma-ohos-napi/` outside `crates/` (11 core crates untouched); register `ohos-rs` in `DEPENDENCY-REGISTRY.md`.

- [ ] **Step 3: Run tests & `arch-lint`**

Run: `cargo test --manifest-path bindings/forma-ohos-napi/Cargo.toml && cargo run -q -p forma-cli -- arch-lint`
Expected: PASS and core `crates/` count == `11`.

- [ ] **Step 4: Commit**

```bash
git add bindings/forma-ohos-napi docs/design/DEPENDENCY-REGISTRY.md
git commit -m "feat(harmonyos): add thin ohos-rs ArkTS NAPI facade over FUIC v2 SSOT"
```

## Wave Exit Gate

- [ ] Run full dual-OS gate:
  - `cargo fmt --all --check && cargo clippy --workspace --all-targets --all-features -- -D warnings && cargo test --workspace`
  - `cargo run -q -p forma-cli -- arch-lint && cargo run -q -p forma-cli -- codegen-ir --check`
  - `git grep -E "(BEGIN.*PRIVATE KEY|\.p12|\.cer)"` returns empty (zero secrets)
  - `podman run --rm -v "$PWD:/work" -w /work docker.io/library/rust:1.99-trixie cargo test --workspace`
  - `test $(wc -m < AGENTS.md) -le 3000`
