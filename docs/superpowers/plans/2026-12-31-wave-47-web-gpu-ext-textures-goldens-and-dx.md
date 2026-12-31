# Wave 47: Web GPU Vector/Glyph Pipeline, True External Textures, Multi-OS Goldens & DX Leapfrog Implementation Plan

> **For agentic workers:** REQUIRED SUB-SKILL: Use superpowers:subagent-driven-development (recommended) or superpowers:executing-plans to implement this plan task-by-task. Steps use checkbox (`- [ ]`) syntax for tracking.

**Goal:** Deliver `wasm32` native GPU vector/glyph-atlas `SceneDirect` + Web Worker `ComputePool` + WASM budget margin gate (closing baseline `FG-21`/`FG-22`), real zero-copy external texture binding/compositing (`FG-06`) + `WideColor` pipeline propagation (`IC-06`), multi-OS golden matrix (`BackdropBlur`/HDR/DPR>1) + `ttff_ms`/RSS/GPU-ASan CI gates, and text/DnD/`.fuic` hot-reload leapfrog features (`F2`, `F3`, `T5-R4`).

**Architecture:** Transitions Web away from per-frame `CpuPixels` blits, upgrades `forma-render` from counter-only external textures and `Rgba8Unorm`-only targets to retained/composited `wgpu::Texture` + `Rgba16Float`/`WideColor` + bounded GPU deterministic glyph atlas, and institutionalizes multi-OS visual/performance regression gates culminating in a fresh 4-stage re-audit packet.

**Tech Stack:** Rust 2024, `wgpu 29` (WebGPU/WebGL2/Metal/Vulkan/DX12), Web Workers (`wasm-bindgen`), `forma-text`/ICU/CLDR, `forma-cli`, GitHub Actions YAML.

**Spec:** `docs/sdd/v5/SPEC-V5-06-WEB-GPU-EXT-TEXTURES-GOLDENS-AND-DX.md` (with `docs/sdd/v5/TASK-CHARTER.md`)

## Global Constraints

- Depends on Waves 42–46.
- WASM `-O1`/`-Oz` gzip-9 MUST stay `<= 1,192,755 B` (at least `64 KiB` headroom under `1,258,291 B`), or update budget formally via ADR with split font packs.
- Traces `FG-06`, `IC-06`, `T1` risks, `T4-RISK-03/05/06/08`, `T5-R1/R4/R6`, baseline `FG-21`/`FG-22`.

## Review Focus

1. **Web Worker unavailable or COOP/COEP headers absent**: `ComputePool` on `wasm32` must gracefully report capability status rather than hanging promises (pinned in Task 1).
2. **External texture dropped/destroyed while still referenced by queued frame**: `register_external_texture_import` must track ownership/generation safely so dangling texture IDs return `Err` instead of GPU validation panic (pinned in Task 2).
3. **`on_resize` to zero width/height (`0x0`)**: `damage_offscreen` invalidation must skip zero-extent surface reallocation without panicking (pinned in Task 2).
4. **BiDi visual cursor traversal across mixed LTR+RTL+Emoji grapheme clusters**: arrow left/right must move by visual grapheme cluster without splitting multi-codepoint Emoji ZWJ sequences (pinned in Task 4).
5. **`.fuic` hot reload failing parse mid-edit**: must keep the previous valid UI tree and runtime signal state intact while logging a structured error (pinned in Task 4).

---

## File Map

| Action | Path | Responsibility |
| --- | --- | --- |
| Modify | `crates/forma-platform/src/web/canvas.rs`, `crates/forma-runtime/src/compute.rs`, `scripts/check-web-e2e.sh` | `wasm32` GPU vector/glyph-atlas `SceneDirect`, Web Worker `ComputePool`, WASM size trend JSON & `>= 64 KiB` headroom gate |
| Modify | `crates/forma-render/src/{gpu,lib}.rs`, `crates/forma-design/src/color.rs`, `crates/forma-kernel/` | Real `wgpu::Texture` retention/bind/composite, `WideColor` → `Rgba16Float`, GPU `deterministic_atlas`, bounded LRU `active_atlas_map`, `on_resize` damage fix, `ImageBlobCache` patchless fix, remove `overlay_pool.clone()` |
| Modify | `tests/goldens/manifest.json`, `crates/forma-cli/src/capture.rs`, `.github/workflows/ci.yml` | Multi-OS golden matrix (`BackdropBlur`, `wide_color`, `dpr_2x`), `ttff_ms`/peak RSS gates, GPU-enabled `asan-lsan` |
| Modify | `crates/forma-text/`, `crates/forma-layout/`, `crates/forma-platform/`, `crates/forma-cli/src/dev.rs` | Outbound desktop DnD, RGB subpixel AA, CJK/Arabic/Emoji fallback, visual BiDi cursor, ICU/CLDR formatting, `.fuic` incremental hot reload |
| Create | `docs/acceptance/wave-47-reaudit-packet.md` | Full SDD v5 exit evidence & trigger packet for 3rd 4-stage dual-track audit |

---

### Task 1: Web `wasm32` `SceneDirect` GPU Rasterizer, Web Worker & WASM Headroom Gate (`SPEC-V5-06-R1`, Baseline `FG-21`/`FG-22`, `T4-RISK-05/06`)

**Files:** `crates/forma-platform/src/web/canvas.rs:1395-1435`, `crates/forma-runtime/src/compute.rs`, `scripts/check-web-e2e.sh`

**Deliverables (产物):** `PresentFrame::SceneDirect` accepted via WebGPU/WebGL2 vector/glyph-atlas pipeline; Web Worker `ComputePool`; WASM size JSON report with `>= 64 KiB` headroom assertion.

**Acceptance Criteria (验收标准):**
- Web CDP E2E confirms `SceneDirect` presentation without per-frame `CpuPixels` upload
- `scripts/check-web-e2e.sh` enforces `gzip-9 <= 1,192,755 B` (or ADR-approved font-pack split)

- [ ] **Step 1: Write failing Web `SceneDirect` and missing-COOP Worker fallback tests**
- [ ] **Step 2: Implement `wasm32` GPU vector/glyph-atlas renderer, Web Worker pool, and size trend reporting**
- [ ] **Step 3: Run `bash scripts/check-web-e2e.sh` and `cargo test -p forma-runtime compute`**
- [ ] **Step 4: Commit** `feat(web): add wasm32 SceneDirect GPU rasterizer, Worker ComputePool, and size margin gate`

### Task 2: Real External Texture Binding, `WideColor` Propagation & Renderer Hardening (`SPEC-V5-06-R2`, `FG-06`, `IC-06`, `T1`, `T4-RISK-03`)

**Files:** `crates/forma-render/src/{gpu,lib}.rs`, `crates/forma-design/src/color.rs`, `crates/forma-kernel/`

**Deliverables (产物):** Retained/bound/composited `wgpu::Texture` in `register_external_texture_import` with stale-generation guard; `WideColor` flowing into `SceneItem`/shaders/`Rgba16Float`; GPU `deterministic_atlas`; bounded LRU `active_atlas_map`; `on_resize` (incl. `0x0`) and `ImageBlobCache` patchless fixes; eliminate hot-path `overlay_pool.clone()`.

**Acceptance Criteria (验收标准):**
- GPU test samples composited external texture pixels matching input with zero CPU readback
- `grep -rn 'WideColor' crates/forma-render crates/forma-kernel` hits `>= 4`
- 10,000-glyph LRU stress test stays bounded; `0x0` resize test passes without panic

- [ ] **Step 1: Write failing external-texture pixel-equality, stale-gen, `0x0` resize, and LRU bound tests**
- [ ] **Step 2: Implement real texture binding, `WideColor` pass-through, deterministic GPU atlas, and cache fixes**
- [ ] **Step 3: Verify `cargo test -p forma-render --features gpu` (and hardware/WARP/Lavapipe CI)**
- [ ] **Step 4: Commit** `feat(render): composite real external textures, wire WideColor/Rgba16Float, and harden caches`

### Task 3: Multi-OS Goldens, `ttff_ms`/RSS Gates & GPU ASan/LSan (`SPEC-V5-06-R3`, `T4-RISK-08`, `T5-R1`)

**Files:** `tests/goldens/manifest.json`, `crates/forma-cli/src/capture.rs`, `.github/workflows/ci.yml`

**Deliverables (产物):** Multi-OS golden baselines (`>= 5` OSes) adding `backdrop_blur`, `wide_color`, and `dpr_2x`; CI `ttff_ms` and peak RSS thresholds; GPU-enabled `asan-lsan` job.

**Acceptance Criteria (验收标准):**
- `forma capture --check` reports `SSIM >= 0.995` across all scenes including `backdrop_blur`/`wide_color`/`dpr_2x`
- CI prints & gates `ttff_ms` and `peak_rss_bytes`; `asan-lsan` runs with `--features gpu` green

- [ ] **Step 1: Extend `CPU_GPU_SCENES` and generate baselines across matrix OS runners**
- [ ] **Step 2: Add `ttff_ms`/`peak_rss_bytes` gates and GPU `asan-lsan` feature flags in `ci.yml`**
- [ ] **Step 3: Run `forma capture --check --backends cpu,gpu,web` and verify CI**
- [ ] **Step 4: Commit** `test(ci): expand multi-OS golden matrix, perf/RSS gates, and GPU ASan/LSan`

### Task 4: Text/Emoji/BiDi, Outbound DnD, `.fuic` Hot Reload & Final Re-Audit Packet (`SPEC-V5-06-R4`)

**Files:** `crates/forma-text/`, `crates/forma-layout/`, `crates/forma-platform/`, `crates/forma-cli/src/dev.rs`, `docs/acceptance/wave-47-reaudit-packet.md`

**Deliverables (产物):** Desktop outbound `start_drag`, RGB subpixel AA, packable CJK/Arabic/Emoji fallback, visual BiDi+ZWJ cursor traversal, ICU/CLDR formatting, rollback-safe `.fuic` incremental hot reload, and `docs/acceptance/wave-47-reaudit-packet.md`.

**Acceptance Criteria (验收标准):**
- Visual BiDi+ZWJ cursor, Emoji fallback, outbound DnD, and `.fuic` mid-edit rollback hot-reload E2E tests pass
- Dual-OS Wave Exit Gate passes; `wave-47-reaudit-packet.md` documents zero open `P0/P1` items

- [ ] **Step 1: Write failing BiDi/ZWJ, Emoji, outbound DnD, and malformed-`.fuic` rollback tests**
- [ ] **Step 2: Implement text/DnD/hot-reload features**
- [ ] **Step 3: Run dual-OS Wave Exit Gate and assemble `docs/acceptance/wave-47-reaudit-packet.md`**
- [ ] **Step 4: Commit** `feat(dx,text): add outbound DnD, subpixel/BiDi/ICU text, .fuic hot reload, and Wave 47 packet`
