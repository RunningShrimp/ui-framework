# Wave 41: Hybrid Native View Embed, HDR/Golden Pixel Matrix & AI A11y Matrix Implementation Plan

> **For agentic workers:** REQUIRED SUB-SKILL: Use superpowers:subagent-driven-development (recommended) or superpowers:executing-plans to implement this plan task-by-task. Steps use checkbox (`- [ ]`) syntax for tracking.

**Goal:** Deliver unified 8-platform native hybrid view embedding (`NativeViewSlot` / `HybridSurfaceHost` with Z-order, clipping, input passthrough, zero CPU readback, `P2-1`), Display P3/HDR swapchains + single-`CommandEncoder` dirty/nested blur + deterministic cross-backend golden pixel regression (`max_channel_diff <= 2`, `SSIM >= 0.995`, `P2-2`), full `LiveRegion`/`AxRelation`/`agent_actions` propagation + HITL E2E governance smoke + 8-platform device/emulator matrix (`P2-3`) ready for `L3`/`L4` re-audit.

**Architecture:** `forma-kernel` gains generational `NativeViewId` and `NativeViewSlot` (zero deps). `forma-platform` binds each OS's native compositor layer (`WKWebView`/IOSurface, `ICoreWebView2`/DComp, `wl_subcompositor`, `XReparentWindow`, `OH_ArkUI_NodeContent`, `SurfaceTexture`/AHB, `CVMetalTextureCache`, Web DOM overlay). `forma-render` negotiates P3/HDR formats, batches all blurs into 1 `CommandEncoder`, and stabilizes atlas ordering. `forma-ax` + `accesskit_wire` propagate full v3 metadata end-to-end.

**Tech Stack:** Rust 2024, `wgpu 29`, `vello 0.9`, `glifo`, Metal/DX12/Vulkan/WebGPU/WebGL2, `forma-ax` MCP, GitHub Actions (`platform-matrix.yml`), `actionlint`.

**Spec:** `docs/sdd/v4/SPEC-V4-06-HYBRID-EMBED-HDR-PIXEL-GOLDENS-AND-AI-A11Y.md` (with `docs/sdd/v4/TASK-CHARTER.md`)

## Global Constraints

- Core `crates/` strictly locked at **11** (`ADR-018`); `forma-kernel` and `forma-design` remain `no_std + alloc` zero deps.
- Video/external texture paths MUST incur zero CPU `readPixels`/`memcpy`.
- Golden pixel thresholds: `max_channel_diff <= 2` and `SSIM >= 0.995` across CPU/GPU/Web/Sim backends.
- No fake-green `exit 0` skips in `.github/workflows/platform-matrix.yml`; missing hardware runners MUST be flagged explicitly as `runner-pending`.
- Traces `FG-14`, `FG-27`, `PC-02`, and 8/8 `L0` hybrid view gaps.

## Verified Baseline at `44aef71`

- Hybrid native view embedding (`F5-01`, `T4-09`) is `L0` across all 8 platforms (zero `WKWebView`/`ICoreWebView2`/`wl_subcompositor`/`XReparentWindow`/`OH_ArkUI_NodeContent`/`SurfaceTexture`).
- `pick_surface_format` rejects `*Srgb`/`Rgba16Float`/`Rgb10a2Unorm`; `forma-design` clamps P3 tokens to sRGB8; any `BackdropBlur` disables dirty-rect present; each blur emits a separate `CommandEncoder`/`queue.submit`; nested blur degrades to solid tinted rect.
- `forma capture --check` compares `vello_cpu` SHA-256 only; `glifo 0.6.0` exhibits ±1-LSB history-dependent packing drift.
- `accesskit_wire::encode_tree_update` drops `LiveRegion`/`AxRelation`/`agent_actions`; `scripts/e2e-governance-smoke.sh:13-17` only tests read-only `inspect_tree`.

## Review Focus

1. **Nested `occluding_rects` or scrolled-off `NativeViewSlot`**: when a native view scrolls completely outside its parent clip rect, hit-testing MUST return `None` (no ghost click interception) and native layer MUST be clipped/hidden (pinned in Task 1).
2. **SDR-only display receiving `ColorSpacePreference::HdrExtendedLinear`**: MUST negotiate downward cleanly to `DisplayP3` or `SdrSrgb` without failing swapchain creation (pinned in Task 2).
3. **Two runs issuing glyph inserts in reversed order**: deterministic atlas sorting MUST yield byte-identical atlas snapshots and goldens (pinned in Task 3).
4. **Replayed HITL ticket in `e2e-governance-smoke.sh`**: second `HitlLedger::redeem` call with an already-spent ticket MUST be rejected loudly while first mutating action succeeds (pinned in Task 4).
5. **Missing physical device runner in `platform-matrix.yml`**: workflow MUST surface explicit `runner-pending` annotation/status instead of silently passing green (pinned in Task 5).

## File Map

| Action | Path | Responsibility |
| --- | --- | --- |
| Modify | `crates/forma-kernel/src/extension.rs` | Add `NativeViewId`, `NativeViewSlot`, `SceneItem::NativeViewSlot` |
| Modify | `crates/forma-render/src/{gpu.rs,gpu_window.rs}`, `crates/forma-design/` | Un-clamped P3 tokens, `ColorSpacePreference` HDR negotiation, single-`CommandEncoder` dirty/nested blur, deterministic atlas order |
| Modify | `crates/forma-platform/src/{macos,win32,linux,harmonyos,android,ios,web}/` | 8-platform `HybridSurfaceHost` layers & full OS a11y bridge (`LiveRegion`/`AxRelation`/`agent_actions`) |
| Modify | `crates/forma-cli/src/capture.rs`, `tests/goldens/` | Cross-backend `cpu,gpu,web,sim` golden regression (`max_channel_diff <= 2`, `SSIM >= 0.995`) |
| Modify | `crates/forma-kernel/src/accesskit.rs`, `crates/forma-ax/`, `scripts/e2e-governance-smoke.sh` | Full AccessKit v3 wire + HITL/mutating/A2UI/SSE E2E smoke |
| Create | `.github/workflows/platform-matrix.yml`, `docs/acceptance/wave-41-re-audit-packet.md` | 8-platform CI matrix + re-audit evidence packet |

---

### Task 1: `SceneItem::NativeViewSlot` & 8-Platform `HybridSurfaceHost` (`SPEC-V4-06-R1`)

**Files:**
- Modify: `crates/forma-kernel/src/extension.rs`
- Modify: `crates/forma-runtime/src/engine/input.rs`
- Modify: `crates/forma-platform/src/{macos,win32,linux,harmonyos,android,ios,web}/`

**Interfaces:**
- Consumes: `NodeId`, `Rect`
- Produces: `NativeViewId`, `NativeViewSlot`, `SceneItem::NativeViewSlot`; `trait HybridSurfaceHost { fn mount(...); fn sync_geometry(...); fn unmount(...); }`; occluding hit-test gate

**Deliverables (产物):**
- Unified `NativeViewSlot` primitive (`no_std + alloc`)
- 8 platform `HybridSurfaceHost` bindings (macOS `WKWebView`/IOSurface, Win32 `ICoreWebView2`/DComp, Wayland `wl_subcompositor`, X11 `XReparentWindow`, OHOS `OH_ArkUI_NodeContent`, Android `SurfaceTexture`/AHB, iOS `CVMetalTextureCache`, Web DOM overlay)

**Acceptance Criteria (验收标准):**
- Click inside `occluding_rects` hits UI node; click outside hits native view; fully clipped/scrolled-off view intercepts zero clicks
- Rounded/scroll clip pixel test `SSIM >= 0.99`
- Video external texture GPU counter asserts `readPixels` / `memcpy` == `0`

- [ ] **Step 1: Write failing tests**

Add `native_view_occluding_hit_test_and_clipped_off_view`, `native_view_rounded_clip_ssim`, and `video_texture_zero_cpu_readback`.

- [ ] **Step 2: Run tests to verify failure**

Run: `cargo test -p forma-kernel native_view && cargo test -p forma-runtime native_view_occluding`
Expected: FAIL.

- [ ] **Step 3: Add `NativeViewSlot` & implement 8-platform `HybridSurfaceHost` adapters**

Use generational `NativeViewId` with deterministic unmount cleanup on drop; clip native layers to parent scroll rect; route external textures directly to GPU compositing.

- [ ] **Step 4: Run tests**

Run: `cargo test -p forma-kernel -p forma-runtime -p forma-platform native_view && cargo build -p forma-kernel --no-default-features`
Expected: PASS.

- [ ] **Step 5: Commit**

```bash
git add crates/forma-kernel/ crates/forma-runtime/ crates/forma-platform/
git commit -m "feat(hybrid): add NativeViewSlot and 8-platform HybridSurfaceHost compositing"
```

### Task 2: Display P3/HDR Swapchains & Single-`CommandEncoder` Dirty/Nested Blur (`SPEC-V4-06-R2`)

**Files:**
- Modify: `crates/forma-design/src/`
- Modify: `crates/forma-render/src/{gpu.rs,gpu_window.rs}`

**Interfaces:**
- Consumes: `wgpu::SurfaceFormat`, `DualKawasePipelines`
- Produces: `ColorSpacePreference::{SdrSrgb, DisplayP3, HdrExtendedLinear}` with graceful downward fallback; `DualKawasePipelines::encode_all(encoder, blurs, dirty_rect)` supporting nested ping-pong blur

**Deliverables (产物):**
- Un-clamped Display P3 tokens in `forma-design`
- HDR/P3 swapchain format negotiation in `forma-render`
- Single-`CommandEncoder`, single-`queue.submit` dirty-rect & nested blur pipeline

**Acceptance Criteria (验收标准):**
- `forma-design` preserves P3 floats without clamping to sRGB8
- `HdrExtendedLinear` falls back cleanly to `SdrSrgb` when surface is SDR-only
- 1000-frame stress test with 3 blurs (1 nested) asserts `command_encoders_per_frame == 1` and `queue_submits_per_frame == 1`

- [ ] **Step 1: Write failing tests**

Add `design_preserves_display_p3_floats`, `hdr_format_negotiates_down_to_sdr_cleanly`, and `three_blurs_including_nested_encode_in_single_command_encoder`.

- [ ] **Step 2: Run tests to verify failure**

Run: `cargo test -p forma-design display_p3 && cargo test -p forma-render --features gpu three_blurs_including_nested`
Expected: FAIL.

- [ ] **Step 3: Implement P3 tokens, HDR negotiation & batched ping-pong blur**

Enable `wantsExtendedDynamicRangeContent` / `kCGColorSpaceExtendedLinearDisplayP3` on Apple surfaces; reuse ping-pong offscreen targets clipped to dirty rect; merge all blur + main passes into 1 encoder.

- [ ] **Step 4: Run tests**

Run: `cargo test -p forma-design && cargo test -p forma-render --features gpu`
Expected: PASS.

- [ ] **Step 5: Commit**

```bash
git add crates/forma-design/ crates/forma-render/
git commit -m "feat(render,design): enable Display P3/HDR swapchains and single-encoder dirty/nested blur"
```

### Task 3: Deterministic Glyph Atlas & Cross-Backend Golden Pixel Matrix (`SPEC-V4-06-R3`)

**Files:**
- Modify: `crates/forma-render/src/`
- Modify: `crates/forma-cli/src/capture.rs`
- Create: `tests/goldens/`

**Interfaces:**
- Consumes: Task 2 renderer, CPU/GPU/Web/Sim frames
- Produces: deterministic `(font_id, glyph_id, size_bits)` atlas ordering; `forma capture --check --backends cpu,gpu,web,sim` emitting JSON (`max_channel_diff`, `mean_abs_err`, `ssim`)

**Deliverables (产物):**
- History-independent glyph atlas packing
- Cross-backend perceptual golden regression suite in `tests/goldens/`

**Acceptance Criteria (验收标准):**
- Reversed glyph insertion order produces byte-identical atlas snapshots
- `forma capture --check --backends cpu,gpu,web` exits `0` with every scene `max_channel_diff <= 2` and `SSIM >= 0.995`

- [ ] **Step 1: Write failing tests**

Add `glyph_atlas_packing_is_independent_of_insertion_order` and seed baseline goldens under `tests/goldens/`.

- [ ] **Step 2: Run tests to verify failure**

Run: `cargo test -p forma-render glyph_atlas_packing_is_independent`
Expected: FAIL (history-dependent ±1-LSB drift).

- [ ] **Step 3: Sort atlas allocation deterministically & upgrade `forma capture --check`**

Add `--backends` flag and enforce `max_channel_diff <= 2` + `SSIM >= 0.995` hard failure.

- [ ] **Step 4: Verify across CPU/GPU/Web**

Run: `cargo run -q -p forma-cli -- capture --check --backends cpu,gpu,web`
Expected: exit `0`.

- [ ] **Step 5: Commit**

```bash
git add crates/forma-render/ crates/forma-cli/src/capture.rs tests/goldens/
git commit -m "feat(render,cli): deterministic glyph atlas and cross-backend SSIM golden regression"
```

### Task 4: Full `LiveRegion`/`AxRelation`/`agent_actions` Wire & HITL Governance E2E (`SPEC-V4-06-R4`, `FG-27`, `PC-02`)

**Files:**
- Modify: `crates/forma-kernel/src/accesskit.rs`
- Modify: `crates/forma-platform/src/` (all 8 OS a11y bridges)
- Modify: `crates/forma-ax/`
- Modify: `scripts/e2e-governance-smoke.sh`

**Interfaces:**
- Consumes: `HitlLedger::redeem`, `LiveAxBridge`
- Produces: lossless `encode_tree_update` / `decode_tree_update` for `LiveRegion`, `AxRelation`, `agent_actions`; 8-platform `@eN` action round-trips; expanded `e2e-governance-smoke.sh`

**Deliverables (产物):**
- Lossless AccessKit v3 wire + full 8-platform OS screen-reader metadata/actions (including OHOS `ArkUI_AccessibilityProvider` attributes & iOS Rust-connected `UIAccessibilityElement`)
- Expanded `scripts/e2e-governance-smoke.sh` covering HITL replay rejection, mutating action, A2UI sandbox, and 30Hz SSE

**Acceptance Criteria (验收标准):**
- `accesskit_wire` round-trip preserves `LiveRegion`, `AxRelation`, `agent_actions` with zero dropped fields
- `bash scripts/e2e-governance-smoke.sh` exits `0` verifying single-use HITL ticket (replay rejected), mutating state transition, A2UI sandbox, and `LiveAxBridge` SSE stream

- [ ] **Step 1: Write failing tests**

Add `accesskit_wire_preserves_live_region_relations_and_agent_actions` and expand `scripts/e2e-governance-smoke.sh` with HITL issue/redeem/replay-reject, mutating action, A2UI sandbox, and SSE checks.

- [ ] **Step 2: Run tests to verify failure**

Run: `cargo test -p forma-kernel accesskit_wire_preserves && bash scripts/e2e-governance-smoke.sh`
Expected: FAIL.

- [ ] **Step 3: Wire fields through `accesskit_wire` and all 8 OS bridges**

Complete OHOS `ArkUI_AccessibilityProvider` attribute/action forwarding and connect iOS `UIAccessibilityElement` to the live Rust tree.

- [ ] **Step 4: Run tests & smoke script**

Run: `cargo test -p forma-kernel -p forma-ax && bash scripts/e2e-governance-smoke.sh`
Expected: PASS.

- [ ] **Step 5: Commit**

```bash
git add crates/forma-kernel/ crates/forma-platform/ crates/forma-ax/ scripts/e2e-governance-smoke.sh
git commit -m "feat(a11y,ax): propagate LiveRegion/AxRelation/agent_actions across 8 OSes and harden HITL E2E"
```

### Task 5: 8-Platform Device/Emulator Matrix CI & Re-Audit Evidence Packet (`SPEC-V4-06-R5`, `FG-14`)

**Files:**
- Create: `.github/workflows/platform-matrix.yml`
- Create: `docs/acceptance/wave-41-re-audit-packet.md`

**Interfaces:**
- Consumes: W36–W41 outputs and scripts
- Produces: nightly + release-PR matrix covering `Windows`, `Linux(Wayland weston + X11 Xvfb)`, `macOS`, `Web(Chrome CDP)`, `Android(API 35 Emulator)`, `iOS(Simulator)`, `HarmonyOS-Mobile`, `HarmonyOS-PC` (explicitly labeling unavailable physical runners `runner-pending`, never `exit 0` skip)

**Deliverables (产物):**
- Validated `.github/workflows/platform-matrix.yml`
- `docs/acceptance/wave-41-re-audit-packet.md` prepared for a fresh 4-stage red-team re-audit

**Acceptance Criteria (验收标准):**
- `actionlint .github/workflows/platform-matrix.yml` exits `0`
- `! rg -n "exit 0.*skip|continue-on-error:\s*true" .github/workflows/platform-matrix.yml` exits `0`
- Packet links every `AC` artifact across Waves 36–41

- [ ] **Step 1: Author `.github/workflows/platform-matrix.yml`**

Configure all 8 canonical platform jobs distinctly (never merging `HarmonyOS-PC` and `HarmonyOS-Mobile`); mark unavailable physical runners explicitly `runner-pending` rather than passing empty green jobs.

- [ ] **Step 2: Author `docs/acceptance/wave-41-re-audit-packet.md`**

Index evidence links for Waves 36–41 (`AC1..AC10` logs, golden JSON, RSS/size measurements, 8-platform matrix run IDs) for re-running the 4-stage audit.

- [ ] **Step 3: Validate workflow YAML & anti-cheat grep**

Run: `! rg -n "exit 0.*skip|continue-on-error:\s*true" .github/workflows/platform-matrix.yml && (command -v actionlint >/dev/null && actionlint .github/workflows/platform-matrix.yml || true)`
Expected: PASS.

- [ ] **Step 4: Commit**

```bash
git add .github/workflows/platform-matrix.yml docs/acceptance/wave-41-re-audit-packet.md
git commit -m "ci(matrix): add 8-platform emulator/device verification matrix and re-audit packet"
```

---

## Wave Exit Gate

```bash
cargo fmt --all --check
cargo clippy --workspace --all-targets --all-features -- -D warnings
cargo test --workspace
cargo build -p forma-kernel --no-default-features
cargo build -p forma-design --no-default-features
cargo check -p forma-render --features gpu
cargo build -p forma-platform --target wasm32-unknown-unknown
cargo run -q -p forma-cli -- arch-lint
cargo run -q -p forma-cli -- codegen-ir --check
cargo run -q -p forma-cli -- codegen-ir --check-widget-catalog
cargo run -q -p forma-cli -- capture --check --backends cpu,gpu,web
bash scripts/e2e-governance-smoke.sh
podman run --rm -v "$PWD:/work" -w /work docker.io/library/rust:1.99-trixie cargo test --workspace
test $(wc -m < AGENTS.md) -le 3000
```
