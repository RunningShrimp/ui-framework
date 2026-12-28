# Wave 12: Render `GlyphRun`, Cross-Platform GPU Direct & `FrameEngine` Split Implementation Plan

> **For agentic workers:** REQUIRED SUB-SKILL: Use superpowers:subagent-driven-development (recommended) or superpowers:executing-plans to implement this plan task-by-task. Steps use checkbox (`- [ ]`) syntax for tracking.

**Goal:** Eliminate per-glyph `Path` cloning and duplicated `thread_local!` font registration via `SceneItem::GlyphRun` + shared font cache + color font rendering, generalize `GpuSurfaceSource` with `wgpu::PipelineCache`, Dual-Kawase `BackdropBlur`, optional `vello_hybrid` evaluation, and 120 Hz VSync, split `engine.rs` (`3,850` LOC) into 6 cohesive submodules (`<= 900` LOC each), and make `round_layout` DPR-aware.

**Architecture:** `forma-kernel` (L0 `no_std + alloc`) gains `GlyphRunData`/`PositionedGlyph`/`SceneItem::GlyphRun` with zero external deps. `forma-text` (L1) replaces `thread_local! EDIT_ENGINE` with an `OnceLock`-backed shared registry and emits color glyph payloads. `forma-render` (L1) consumes `GlyphRun` across `CpuBackend` (`vello_cpu/text` `glifo`) and `GpuBackend` (`vello::Scene::draw_glyphs`), replaces the solid-color `BackdropBlur` stub with Dual-Kawase passes, and expands `GpuSurfaceSource` to 7 platform variants. `forma-runtime` (L3) modularizes `engine.rs` into `engine/{mod,frame,tree,paint,input,overlay}.rs` with zero public API breakage.

**Tech Stack:** Rust 2024 (`rust-version = "1.92"`), `vello_cpu 0.5.0`, `vello 0.9`, `wgpu 29`, `parley 0.14.0`, `ttf-parser 0.25`, `taffy 0.9`, optional `vello_hybrid` (feature-gated after `DEPENDENCY-REGISTRY.md` registration), Podman `docker.io/library/rust:1.99-trixie`.

**Spec:** `docs/sdd/v3/SPEC-V3-01-RENDER-GPU-GLYPHRUN-AND-ENGINE-MODULARIZATION.md` (with `docs/sdd/v3/TASK-CHARTER.md` and `docs/adr/ADR-020-RENDER-ENGINE-PERFORMANCE-ARCHITECTURE.md`)

## Global Constraints

- Core `crates/` strictly locked at **11** (`ADR-018`); `forma-kernel` and `forma-layout` remain `no_std + alloc` with zero external deps on `forma-kernel`.
- Any new external dependency (`vello_hybrid`, `vello_cpu/text` if transitive deps change) MUST be registered in `docs/design/DEPENDENCY-REGISTRY.md` before `Cargo.toml` edits and pass `forma-cli arch-lint`.
- Workspace `unsafe_code = deny` (unsafe isolated solely in `gpu_window.rs` and platform `ffi.rs` with `// SAFETY:` comments); zero `unwrap`/`expect` in library code; unified `forma_kernel::FormaError`.
- Flat Rust API: zero `<'a>` borrowed lifetimes returned from public APIs; `NodeId` stays `Copy`; reactive handles remain `Clone` non-`Copy` (`ADR-013`).
- `crates/forma-runtime/src/engine/*.rs` MUST each be `<= 900` LOC; `AGENTS.md` strictly `<= 3000` chars.
- Target budgets: Workbench dirty frame `< 3.5 ms`; `scale_factor` rounding error `< 1e-3` physical px.

## Verified Baseline at 558a51a

- `ImageBuffer` (`crates/forma-kernel/src/extension.rs:179`) already uses `Arc<[u8]>` + monotonic `content_id`. Do NOT rewrite it.
- `SceneItem` (`crates/forma-kernel/src/extension.rs:246`) has NO `GlyphRun` variant yet; `engine.rs:2404` (`refresh_glyphs`) and `:2972` (`record_node_items`) still clone glyph `Path`s.
- `crates/forma-text/src/editing.rs:20-21` still holds `thread_local! static EDIT_ENGINE` (2.33 MiB embedded fonts per thread).
- `crates/forma-text/src/outline.rs:57` detects `COLR`/`sbix`/`CBDT` via `is_color_font` but drops color glyph rendering.
- `crates/forma-render/src/gpu_window.rs:23,255,273` (`1,183` LOC) accepts Apple `CAMetalLayer` only; `gpu.rs:366,1050` `BackdropBlur` is still a solid-color placeholder; no `wgpu::PipelineCache` exists.
- `crates/forma-runtime/src/engine.rs` is `3,850` LOC; `crates/forma-layout/src/world.rs:411` calls `round_layout(&mut world, pack(root))` without DPR scaling.

## Review Focus

1. **Non-finite or zero DPR `scale_factor` (`0.0`, `-2.0`, `NaN`, `Inf`) in `compute_with_scale`**: MUST normalize safely to `1.0` (or return `FormaError::InvalidInput`) and never divide by zero or emit `NaN` rects (pinned in Task 8).
2. **Corrupted or version-mismatched `wgpu::PipelineCache` blob on disk**: loading truncated/garbage bytes MUST discard the cache file, rebuild cleanly without panicking, and log a diagnostic (pinned in Task 5).
3. **Unknown or unloaded `font_id` in `SceneItem::GlyphRun`**: both CPU and GPU renderers MUST skip or emit a fallback diagnostic without panicking or indexing out of bounds (pinned in Task 3).
4. **Zero-area or extreme `blur_sigma` (`0.0`, `100.0`) in Dual-Kawase `BackdropBlur`**: MUST clamp iterations to `1..=5`, no-op cleanly when `width == 0 || height == 0`, and never reallocate textures per frame (pinned in Task 6).
5. **Non-Apple `GpuSurfaceSource` variants and `wasm32` build**: constructing `Win32Hwnd`/`WaylandSurface`/`OhosNativeWindow` with null pointers MUST return explicit `FormaError` (never `"only Apple"` rejection), and `PipelineCache` disk I/O MUST be `#[cfg(not(target_arch = "wasm32"))]` (pinned in Task 5).

## File Map

| Action | Path | Responsibility |
| --- | --- | --- |
| Modify | `crates/forma-kernel/src/extension.rs` | Add `PositionedGlyph`, `GlyphRunData`, and `SceneItem::GlyphRun` (`no_std + alloc`) |
| Modify | `crates/forma-kernel/src/lib.rs` | Re-export `PositionedGlyph`, `GlyphRunData` |
| Modify | `crates/forma-text/src/editing.rs` | Replace `thread_local! EDIT_ENGINE` with `OnceLock<Arc<SharedFontRegistry>>` |
| Modify | `crates/forma-text/src/outline.rs` | Emit color glyph payload (`COLR` layer list / `sbix`/`CBDT` RGBA) instead of dropping |
| Modify | `crates/forma-render/Cargo.toml` | Enable `vello_cpu/text` (and optional `vello-hybrid` feature after registry check) |
| Modify | `crates/forma-render/src/lib.rs` | Render `SceneItem::GlyphRun` in `CpuBackend` via `glifo` atlas + missing-font guard |
| Modify | `crates/forma-render/src/gpu.rs` | Render `SceneItem::GlyphRun` via `vello::Scene::draw_glyphs`; replace `BackdropBlur` stub with Dual-Kawase |
| Modify | `crates/forma-render/src/gpu_window.rs` | Cross-platform `GpuSurfaceSource` enum (7 variants), `PipelineCache` load/save, `VsyncScheduler` trait |
| Modify | `docs/design/DEPENDENCY-REGISTRY.md` | Register any newly enabled feature/dep (`vello_hybrid` evaluation result) |
| Modify | `crates/forma-runtime/src/present.rs` | Wire `PresentPlanner::decide` and `VsyncScheduler` into live surface submit |
| Delete | `crates/forma-runtime/src/engine.rs` | Replaced by cohesive `engine/` submodule directory |
| Create | `crates/forma-runtime/src/engine/{mod,frame,tree,paint,input,overlay}.rs` | Six cohesive submodules (`<= 900` LOC each); `paint.rs` emits `SceneItem::GlyphRun` |
| Modify | `crates/forma-layout/src/world.rs` | Add DPR-aware `compute_with_scale` physical pixel rounding |
| Modify | `crates/forma-platform/src/{macos,win32,linux}/surface.rs` | Implement `VsyncScheduler` hooks (`CVDisplayLink` / DXGI / Wayland `wl_surface::frame`) |

---

### Task 1: Add `SceneItem::GlyphRun` to `forma-kernel` (`SPEC-V3-01-R1`)

**Files:**
- Modify: `crates/forma-kernel/src/extension.rs:246-320`
- Modify: `crates/forma-kernel/src/lib.rs`
- Test: `crates/forma-kernel/src/extension.rs` (`#[cfg(test)] mod tests`)

**Interfaces:**
- Consumes: existing `forma_kernel::Rect`, `alloc::vec::Vec`
- Produces: `pub struct PositionedGlyph { pub glyph_id: u32, pub x: f32, pub y: f32 }`, `pub struct GlyphRunData { pub font_id: u64, pub font_index: u32, pub font_size: f32, pub rgba: [u8; 4], pub is_color: bool, pub variations: Vec<(u32, f32)>, pub glyphs: Vec<PositionedGlyph> }`, `SceneItem::GlyphRun { run: GlyphRunData, bounds: Rect, clip: Option<Rect> }`

- [ ] **Step 1: Write the failing test**

Add `glyph_run_scene_item_is_constructible_no_std` asserting `SceneItem::GlyphRun` round-trips `font_id == 42`, `is_color == true`, `glyphs.len() == 2`, and `bounds` equality.

- [ ] **Step 2: Run test to verify it fails**

Run: `cargo test -p forma-kernel glyph_run_scene_item_is_constructible_no_std`
Expected: FAIL (`PositionedGlyph` / `SceneItem::GlyphRun` not defined).

- [ ] **Step 3: Implement `PositionedGlyph`, `GlyphRunData`, and `SceneItem::GlyphRun` in `extension.rs`**

Add derives `Clone, Debug, PartialEq` (plus `Copy` on `PositionedGlyph`), document出处 `SPEC-V3-01-R1`, and re-export from `crates/forma-kernel/src/lib.rs`. Keep exhaustive `match` arms updated across workspace (minimal stub arm in `forma-render` until Task 3).

- [ ] **Step 4: Run test to verify it passes**

Run: `cargo test -p forma-kernel glyph_run_scene_item_is_constructible_no_std && cargo build -p forma-kernel --no-default-features`
Expected: PASS and `no_std` build exits `0`.

- [ ] **Step 5: Commit**

```bash
git add crates/forma-kernel/src/extension.rs crates/forma-kernel/src/lib.rs
git commit -m "feat(kernel): add no_std SceneItem::GlyphRun primitive"
```

### Task 2: Shared Font Registry & Color Glyph Extraction in `forma-text` (`SPEC-V3-01-R1`)

**Files:**
- Modify: `crates/forma-text/src/editing.rs:20-25,390-470`
- Modify: `crates/forma-text/src/outline.rs:34-120`
- Test: `crates/forma-text/src/editing.rs`, `crates/forma-text/src/outline.rs`

**Interfaces:**
- Consumes: `std::sync::{Arc, OnceLock, Mutex}`
- Produces: `pub fn shared_font_registry_init_count() -> usize` (test/diagnostic), `pub fn shared_font_id(data_hash: u64) -> Option<u64>`, `pub enum ColorGlyphPayload { BitmapRgba { width: u32, height: u32, rgba: Vec<u8> }, ColrLayers(Vec<(Path, [u8; 4])>) }`

- [ ] **Step 1: Write the failing tests**

Add `editing_engine_initializes_shared_registry_once_across_threads` (spawns 4 threads, asserts `shared_font_registry_init_count() == 1`) and `color_font_extracts_non_empty_color_payload` (parses synthetic `COLR`/`sbix` fixture, asserts `>= 2` distinct non-background RGB hues).

- [ ] **Step 2: Run tests to verify they fail**

Run: `cargo test -p forma-text editing_engine_initializes_shared_registry_once_across_threads color_font_extracts_non_empty_color_payload`
Expected: FAIL (`thread_local!` initializes once per thread; color payload dropped).

- [ ] **Step 3: Implement shared `OnceLock` registry and `ColorGlyphPayload` extraction**

Replace `thread_local! static EDIT_ENGINE` with `static SHARED_FONTS: OnceLock<Mutex<TextEngine>>` and track init count with `AtomicUsize`. Extend `outline.rs` to return `Option<ColorGlyphPayload>` whenever `is_color_font` is true.

- [ ] **Step 4: Run tests to verify they pass**

Run: `cargo test -p forma-text && ! rg "thread_local!" crates/forma-text/src/editing.rs`
Expected: PASS and zero `thread_local!` matches in `editing.rs`.

- [ ] **Step 5: Commit**

```bash
git add crates/forma-text/src/editing.rs crates/forma-text/src/outline.rs
git commit -m "perf(text): replace thread_local EDIT_ENGINE with shared registry and preserve color glyphs"
```

### Task 3: Render `SceneItem::GlyphRun` in CPU (`glifo`) & GPU (`draw_glyphs`) (`SPEC-V3-01-R2`)

**Files:**
- Modify: `crates/forma-render/Cargo.toml`
- Modify: `crates/forma-render/src/lib.rs`
- Modify: `crates/forma-render/src/gpu.rs`
- Test: `crates/forma-render/src/lib.rs`, `crates/forma-render/src/gpu.rs`

**Interfaces:**
- Consumes: `forma_kernel::SceneItem::GlyphRun`, `forma_text` `font_id` resolver callback
- Produces: `CpuBackend::register_font_bytes(font_id: u64, bytes: Arc<[u8]>) -> Result<(), FormaError>`, `GpuBackend::register_font_bytes(font_id: u64, bytes: Arc<[u8]>) -> Result<(), FormaError>`

- [ ] **Step 1: Write the failing tests**

Add `cpu_backend_renders_glyph_run_and_skips_unknown_font` (asserts non-blank pixels for valid `font_id`, zero panic and zero crash for `font_id == 999_999`) and `gpu_backend_encodes_glyph_run_without_path_fallback` (asserts glyph run count encoded directly).

- [ ] **Step 2: Run tests to verify they fail**

Run: `cargo test -p forma-render cpu_backend_renders_glyph_run_and_skips_unknown_font && cargo test -p forma-render --features gpu gpu_backend_encodes_glyph_run_without_path_fallback`
Expected: FAIL (stub match arm and missing `register_font_bytes`).

- [ ] **Step 3: Implement `GlyphRun` drawing in CPU and GPU backends**

Enable `vello_cpu` `text` feature (after confirming `Cargo.lock` compatibility in `DEPENDENCY-REGISTRY.md`). Route `SceneItem::GlyphRun` to `vello_cpu` `glyph_run` (`glifo` atlas) and `vello::Scene::draw_glyphs`, forwarding `is_color` hint. Unknown `font_id` increments a diagnostic counter and returns safely without panicking.

- [ ] **Step 4: Run tests to verify they pass**

Run: `cargo test -p forma-render && cargo check -p forma-render --features gpu`
Expected: PASS.

- [ ] **Step 5: Commit**

```bash
git add crates/forma-render/Cargo.toml crates/forma-render/src/lib.rs crates/forma-render/src/gpu.rs docs/design/DEPENDENCY-REGISTRY.md
git commit -m "feat(render): consume SceneItem::GlyphRun via glifo and vello draw_glyphs"
```

### Task 4: Split `crates/forma-runtime/src/engine.rs` (`3,850` LOC) into 6 Submodules (`SPEC-V3-01-R5`)

**Files:**
- Delete: `crates/forma-runtime/src/engine.rs`
- Create: `crates/forma-runtime/src/engine/{mod,frame,tree,paint,input,overlay}.rs`
- Test: `crates/forma-runtime/src/engine_tests.rs`

**Interfaces:**
- Consumes: existing `FrameEngine` types and `engine_tests.rs`
- Produces: identical public `forma_runtime::engine::FrameEngine` API surface with every submodule `<= 900` LOC

- [ ] **Step 1: Record red/baseline test pass & exact line counts**

Run: `wc -l crates/forma-runtime/src/engine.rs && cargo test -p forma-runtime`
Expected: `3850` lines baseline and existing tests PASS.

- [ ] **Step 2: Add submodule LOC guard test `engine_submodules_stay_under_900_loc`**

Add a unit test in `crates/forma-runtime/src/engine_tests.rs` checking every `.rs` file under `src/engine/` has `<= 900` lines and `src/engine.rs` no longer exists.

- [ ] **Step 3: Move `FrameEngine` methods into `engine/{mod,frame,tree,paint,input,overlay}.rs`**

Split strictly by cohesion table in `SPEC-V3-01` §3.4: `mod.rs` (struct + ctors + re-exports), `frame.rs` (P0–P7 `run_frame`), `tree.rs` (`mount`/`unmount_subtree`/`TableCounts`), `paint.rs` (`refresh_glyphs`/`record_node_items`), `input.rs` (events/gestures/IME), `overlay.rs` (`overlay_stack`/`PortalSpec`/`DragSession`/AX). Zero behavioral changes in this commit.

- [ ] **Step 4: Run tests and verify line budgets**

Run: `wc -l crates/forma-runtime/src/engine/*.rs && cargo test -p forma-runtime`
Expected: all 6 files `<= 900` lines, `engine_submodules_stay_under_900_loc` and all existing tests PASS.

- [ ] **Step 5: Commit**

```bash
git add crates/forma-runtime/src/engine crates/forma-runtime/src/engine_tests.rs
git rm crates/forma-runtime/src/engine.rs
git commit -m "refactor(runtime): split engine.rs into 6 cohesive submodules under 900 LOC"
```

### Task 5: Emit `SceneItem::GlyphRun` from `engine/paint.rs` (`SPEC-V3-01-R2`)

**Files:**
- Modify: `crates/forma-runtime/src/engine/paint.rs`
- Test: `crates/forma-runtime/src/engine_tests.rs`

**Interfaces:**
- Consumes: `SceneItem::GlyphRun`, `GlyphRunData`, `PositionedGlyph` (Task 1), `forma_text` font registry (Task 2)
- Produces: `FrameEngine` emitting `SceneItem::GlyphRun` for text nodes without cloning `Path`s

- [ ] **Step 1: Write the failing test**

Add `record_node_items_emits_glyph_run_for_200_char_cjk_latin` mounting a 200-char Chinese+English text node, stepping one frame, and asserting `glyph_run_count >= 1` and `text_path_count == 0`.

- [ ] **Step 2: Run test to verify it fails**

Run: `cargo test -p forma-runtime record_node_items_emits_glyph_run_for_200_char_cjk_latin`
Expected: FAIL (`glyph_run_count == 0`, text still emits `SceneItem::Path`).

- [ ] **Step 3: Update `refresh_glyphs` and `record_node_items` in `engine/paint.rs`**

Cache `GlyphRunData` per text node (invalidated only on `DirtyFlags::TEXT | LAYOUT | FONT`) and push `SceneItem::GlyphRun` into `RecordedSceneFrame`.

- [ ] **Step 4: Run test & benchmark check**

Run: `cargo test -p forma-runtime record_node_items_emits_glyph_run_for_200_char_cjk_latin && cargo run -q -p forma-cli -- bench`
Expected: test PASS; record Workbench dirty frame P50 targeting `< 3.5 ms`.

- [ ] **Step 5: Commit**

```bash
git add crates/forma-runtime/src/engine/paint.rs crates/forma-runtime/src/engine_tests.rs
git commit -m "perf(runtime): emit SceneItem::GlyphRun instead of cloned glyph Paths"
```

### Task 6: Cross-Platform `GpuSurfaceSource`, `PipelineCache` & `vello_hybrid` Gate (`SPEC-V3-01-R3`)

**Files:**
- Modify: `crates/forma-render/src/gpu_window.rs:23-60,255-320`
- Modify: `crates/forma-runtime/src/present.rs`
- Modify: `docs/design/DEPENDENCY-REGISTRY.md`
- Test: `crates/forma-render/src/gpu_window.rs`

**Interfaces:**
- Consumes: `forma_render::ladder::PresentPlanner`
- Produces: `pub enum GpuSurfaceSource` (7 variants), `pub struct GpuWindowConfig { pub pipeline_cache_path: Option<PathBuf>, pub enable_vello_hybrid: bool }`, `pub fn load_pipeline_cache_bytes(path: &Path) -> Option<Vec<u8>>`

- [ ] **Step 1: Write the failing tests**

Add `gpu_surface_source_rejects_null_non_apple_with_explicit_error` (tests `Win32Hwnd`, `WaylandSurface`, `OhosNativeWindow` with `0` pointers and asserts error does NOT contain `"only Apple"`), and `corrupted_pipeline_cache_is_discarded_without_panic` (writes garbage bytes to temp file, verifies graceful rebuild).

- [ ] **Step 2: Run tests to verify they fail**

Run: `cargo test -p forma-render --features gpu gpu_surface_source_rejects_null_non_apple corrupted_pipeline_cache_is_discarded`
Expected: FAIL (`GpuSurfaceSource` only has `calayer_ptr`).

- [ ] **Step 3: Implement cross-platform `GpuSurfaceSource`, `PipelineCache`, and `PresentPlanner::decide` wiring**

Replace struct with 7-variant enum + `from_apple_calayer(u64)` helper. Guard disk cache with `#[cfg(not(target_arch = "wasm32"))]`, validate magic/version header before handing bytes to `wgpu::Device::create_pipeline_cache`. Evaluate `vello_hybrid` behind optional feature `vello-hybrid` (record compatibility verdict in `DEPENDENCY-REGISTRY.md` and `ADR-020` note if incompatible with `wgpu 29`).

- [ ] **Step 4: Run tests to verify they pass**

Run: `cargo test -p forma-render --features gpu && cargo build -p forma-platform --target wasm32-unknown-unknown`
Expected: PASS.

- [ ] **Step 5: Commit**

```bash
git add crates/forma-render/src/gpu_window.rs crates/forma-runtime/src/present.rs docs/design/DEPENDENCY-REGISTRY.md
git commit -m "feat(render): generalize GpuSurfaceSource across 7 platforms with PipelineCache"
```

### Task 7: Dual-Kawase `BackdropBlur` & 120 Hz `VsyncScheduler` (`SPEC-V3-01-R4`)

**Files:**
- Modify: `crates/forma-render/src/gpu.rs:366-410,1045-1070`
- Modify: `crates/forma-render/src/gpu_window.rs`
- Modify: `crates/forma-platform/src/{macos,win32,linux}/surface.rs`
- Test: `crates/forma-render/src/gpu.rs`

**Interfaces:**
- Consumes: `SceneItem::BackdropBlur`, `GpuWindowBackend`
- Produces: `pub trait VsyncScheduler { fn next_frame_deadline_ns(&self) -> u64; fn request_frame_callback(&mut self); fn refresh_rate_hz(&self) -> f32; }`, Dual-Kawase shader pipeline & pooled intermediate textures

- [ ] **Step 1: Write the failing tests**

Add `dual_kawase_blur_reduces_checkerboard_variance` (asserts `iterations` clamped to `1..=5` for `blur_sigma` `0.0` and `100.0`, no-op on zero-area rect, and variance drops `>= 40%` on `sigma = 8.0` checkerboard with mean strictly between black and white) and `vsync_scheduler_fallback_returns_monotonic_60hz_deadline`.

- [ ] **Step 2: Run tests to verify they fail**

Run: `cargo test -p forma-render --features gpu dual_kawase_blur_reduces_checkerboard_variance vsync_scheduler_fallback`
Expected: FAIL (`BackdropBlur` outputs solid color; `VsyncScheduler` missing).

- [ ] **Step 3: Implement Dual-Kawase WGSL passes and platform `VsyncScheduler` adapters**

Replace `gpu.rs:366` placeholder with pooled downsample/upsample WGSL passes using `iterations = ((blur_sigma / 4.0).ceil() as u32).clamp(1, 5)`. Wire `CVDisplayLink` (macOS), DXGI frame wait (Win32), and `wl_surface::frame` hook (Linux) with monotonic fallback.

- [ ] **Step 4: Run tests to verify they pass**

Run: `cargo test -p forma-render --features gpu && cargo check -p forma-platform`
Expected: PASS.

- [ ] **Step 5: Commit**

```bash
git add crates/forma-render/src/gpu.rs crates/forma-render/src/gpu_window.rs crates/forma-platform/src/macos/surface.rs crates/forma-platform/src/win32/surface.rs crates/forma-platform/src/linux/surface.rs
git commit -m "feat(render): replace BackdropBlur placeholder with Dual-Kawase and add VsyncScheduler"
```

### Task 8: DPR-Aware Physical Pixel Layout Rounding (`SPEC-V3-01-R6`)

**Files:**
- Modify: `crates/forma-layout/src/world.rs:400-425`
- Test: `crates/forma-layout/src/world.rs`

**Interfaces:**
- Consumes: existing `round_layout` (`taffy`)
- Produces: `pub fn compute_with_scale(&mut self, root: NodeId, available_w: f32, available_h: f32, scale_factor: f32) -> Result<(), FormaError>`

- [ ] **Step 1: Write the failing test**

Add `compute_with_scale_snaps_to_physical_pixels_and_guards_invalid_dpr` testing `scale_factor` in `[1.0, 1.25, 1.5, 2.0, 3.0]` (asserting `(v * scale - (v * scale).round()).abs() < 1e-3`) plus `[0.0, -2.0, f32::NAN, f32::INFINITY]` (asserting safe normalization to `1.0`, zero `NaN`s).

- [ ] **Step 2: Run test to verify it fails**

Run: `cargo test -p forma-layout compute_with_scale_snaps_to_physical_pixels`
Expected: FAIL (`compute_with_scale` not defined).

- [ ] **Step 3: Implement `compute_with_scale` in `crates/forma-layout/src/world.rs`**

Normalize invalid/non-positive/non-finite `scale_factor` to `1.0`, multiply computed logical coordinates by `scale`, round, and divide back by `scale`.

- [ ] **Step 4: Run test to verify it passes**

Run: `cargo test -p forma-layout && cargo build -p forma-layout --no-default-features`
Expected: PASS.

- [ ] **Step 5: Commit**

```bash
git add crates/forma-layout/src/world.rs
git commit -m "feat(layout): add DPR-aware compute_with_scale physical pixel rounding"
```

## Wave Exit Gate

- [ ] Run full dual-OS gate:
  - `cargo fmt --all --check && cargo clippy --workspace --all-targets --all-features -- -D warnings && cargo test --workspace`
  - `cargo build -p forma-kernel --no-default-features && cargo check -p forma-render --features gpu && cargo build -p forma-platform --target wasm32-unknown-unknown`
  - `cargo run -q -p forma-cli -- arch-lint && cargo run -q -p forma-cli -- codegen-ir --check`
  - `cargo run -q -p forma-cli -- bench` (verify Workbench dirty frame `< 3.5 ms`)
  - `podman run --rm -v "$PWD:/work" -w /work docker.io/library/rust:1.99-trixie cargo test --workspace`
  - `test $(wc -m < AGENTS.md) -le 3000`
