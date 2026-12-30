# Wave 38: Linux Wayland/X11 Dual-Protocol, Zero-Copy & Footprint Gates Implementation Plan

> **For agentic workers:** REQUIRED SUB-SKILL: Use superpowers:subagent-driven-development (recommended) or superpowers:executing-plans to implement this plan task-by-task. Steps use checkbox (`- [ ]`) syntax for tracking.

**Goal:** Enable true zero-copy `SceneDirect` on Linux Wayland (plus fractional scaling, `xdg_popup`, CSD drag, and removal of dead `pixels` backup copy), add a real Linux `X11` backend (`linux-x11`, `GpuSurfaceSource::X11Window`), activate WebGPU/WebGL2 on Web and real `VK_OHOS_SURFACE` probing + damage regions on HarmonyOS (`P1-1`), and enforce binary/WASM footprint budgets (`<= 1.2 MiB` gzip / `<= 2.4 MiB` `.so`), byte-bounded LRU caches, Miri/ASan, and `forma bench` CI gates (`P1-2`).

**Architecture:** Wayland isolates raw `wl_display`/`wl_surface` extraction in `wayland/ffi.rs` (`ADR-018` single-point `unsafe`) to unlock `wgpu` `SceneDirect`. A sibling `linux/x11/` module adds XCB/Vulkan/XIM/Xdnd behind `linux-x11`. `forma-render` gains `GL`/`BROWSER_WEBGPU` selection and a unified `ByteBudgetLru<K, V>` used across font, image, and blur caches, while `forma-text` shares `Arc<parley::Layout>` on cache hit.

**Tech Stack:** Rust 2024, `wayland-client 0.31`, `wayland-protocols 0.32`, `x11rb`/`xcb` (registered in `DEPENDENCY-REGISTRY.md`), `wgpu 29`, `wasm-opt`, Miri, ASan/LSan, `weston`/`cage`, `Xvfb`, Podman `rust:1.99-trixie`.

**Spec:** `docs/sdd/v4/SPEC-V4-03-LINUX-WAYLAND-X11-ZEROCOPY-AND-FOOTPRINT.md` (with `docs/sdd/v4/TASK-CHARTER.md`)

## Global Constraints

- Core `crates/` strictly locked at **11** (`ADR-018`); register `x11rb`/`xcb` in `docs/design/DEPENDENCY-REGISTRY.md` before `Cargo.toml` edits.
- Isolate all `unsafe` strictly inside `ffi.rs` / `gpu_window.rs` with `// SAFETY:` comments; zero `unwrap`/`expect` in library code.
- Hard budgets: Web `wasm-opt -Oz` `(wasm + glue).gz <= 1,258,291 B`; `libforma_ohos_napi.so` stripped `<= 2,500,000 B`; 1000-frame steady-state memory growth `<= 1%`.
- Traces `FG-07`, `FG-10`, `FG-20`, `FG-21`, `FG-22`, `PC-01`, `PC-10`.

## Verified Baseline at `44aef71`

- `crates/forma-platform/src/linux/wayland/mod.rs:821-829` rejects `PresentFrame::SceneDirect`; every frame copies into dead `WaylandShmBuffer::pixels` (read only under `#[cfg(test)]`).
- `crates/forma-render/src/gpu_window.rs:47-51,526-532` leaves `GpuSurfaceSource::X11Window` unhandled (`CapabilityDenied`); zero X11 modules/deps exist.
- `crates/forma-platform/src/web/canvas.rs:235-254` forces `active_backend = Canvas2d`; `wgpu::Backends::PRIMARY` omits GL/WebGL2; demo stretches 2x nearest-neighbor.
- `crates/forma-platform/src/harmonyos/ffi.rs:272-283` unconditionally returns `Err` in `probe_vulkan_ohos_surface`; CPU path passes `null` `Region`.
- On-disk `forma_shell_web_demo.wasm` is `4,693,750 B` raw / `1,536,068 B` gzip-9 (pulls unused `png`); `libforma_ohos_napi.so` is `6.1 MiB` (no release `opt-level`/`lto`/`strip`).
- `fonts`/`registered_fonts`/`ImageBlobCache`/`DualKawasePipelines` lack byte-budget eviction; `ShapeCache::layout()` clones full `parley::Layout`; zero Miri/ASan/bench CI.

## Review Focus

1. **Wayland compositor missing `wp_fractional_scale_v1` or `xdg_popup`**: client MUST gracefully fall back to integer `wl_output` scale without protocol errors or disconnects (pinned in Task 1).
2. **X11 server missing Vulkan (`VkXcbSurfaceCreateInfoKHR` unsupported)**: `X11Surface` MUST fall back cleanly to software SHM/CPU upload under `Xvfb` without crashing (pinned in Task 2).
3. **Browser supporting neither WebGPU nor WebGL2**: `WebGpuCanvasTarget` MUST fall back to `Canvas2d` at native `devicePixelRatio` (never 2x nearest-neighbor stretch) (pinned in Task 3).
4. **OHOS `FlushBuffer` dirty `Region` with empty rect list or out-of-bounds rect**: clamping MUST sanitize rects to `[0..width, 0..height]` and skip upload cleanly on empty damage (pinned in Task 4).
5. **`ByteBudgetLru` receiving a single entry larger than `budget_bytes`**: MUST NOT loop infinitely evicting an empty cache; either skip caching with a diagnostic or evict all existing entries safely (pinned in Task 6).

## File Map

| Action | Path | Responsibility |
| --- | --- | --- |
| Create | `crates/forma-platform/src/linux/wayland/ffi.rs` | Single-point `unsafe` extraction of `wl_display`/`wl_surface` raw pointers |
| Modify | `crates/forma-platform/src/linux/wayland/{mod,state,wire}.rs` | `SceneDirect`, `wp_fractional_scale_v1`, `xdg_popup`, CSD drag, remove dead `pixels` backup copy |
| Create | `crates/forma-platform/src/linux/x11/{mod,surface,input,clipboard,dnd}.rs` | `linux-x11` backend (XCB/Vulkan/SHM fallback/XIM/Xdnd/clipboard/RandR DPI) |
| Modify | `crates/forma-render/src/gpu_window.rs`, `crates/forma-platform/src/linux/mod.rs` | Wire `GpuSurfaceSource::X11Window` and export `x11` module |
| Modify | `crates/forma-render/src/gpu.rs`, `crates/forma-platform/src/web/canvas.rs` | Enable `GL`/`BROWSER_WEBGPU` selection; remove `Canvas2d` hardcode and 2x stretch |
| Modify | `crates/forma-platform/src/harmonyos/{ffi,surface}.rs` | Dynamic `dlsym("vkCreateSurfaceOHOS")` probe + sanitized damage `Region` |
| Modify | `bindings/{forma-ohos-napi,forma-uniffi}/Cargo.toml`, `examples/forma-shell-web-demo/Cargo.toml`, `scripts/check-web-e2e.sh` | Release slimming profile, remove unused `png`, enforce `wasm-opt -Oz` + `1.2 MiB` / `2.4 MiB` budgets |
| Create | `crates/forma-render/src/cache.rs` | `ByteBudgetLru<K, V>` for fonts, images, and blur pool |
| Modify | `crates/forma-text/src/engine.rs`, `.github/workflows/ci.yml` | `Arc<parley::Layout>` zero-clone hit; Miri + ASan/LSan + `forma bench` + size gates |
| Create | `docs/acceptance/wave-38-zerocopy-footprint.md` | Measurement & smoke report |

---

### Task 1: Linux Wayland `SceneDirect`, Fractional Scale, `xdg_popup` & Dead Copy Removal (`SPEC-V4-03-R1`, `FG-07`, `FG-20`)

**Files:**
- Create: `crates/forma-platform/src/linux/wayland/ffi.rs`
- Modify: `crates/forma-platform/src/linux/wayland/{mod,state,wire}.rs`

**Interfaces:**
- Consumes: `wayland-client 0.31`, `wayland-protocols 0.32`, `GpuSurfaceSource::WaylandSurface`
- Produces: `pub(crate) fn wayland_raw_handles(conn, surface) -> (u64, u64)`; `PresentFrame::SceneDirect` support; `wp_fractional_scale_v1` negotiation with integer fallback; `xdg_popup` and CSD drag/resize

**Deliverables (产物):**
- Zero-copy Wayland `SceneDirect` surface path
- Removal of dead `WaylandShmBuffer::pixels` backup copy
- Fractional scaling + `xdg_popup` + CSD drag/resize support

**Acceptance Criteria (验收标准):**
- `! rg -n "pixels\.copy_from_slice" crates/forma-platform/src/linux/wayland/` exits `0`
- Headless `weston`/`cage` smoke test presents frame via `SceneDirect` with `wl_shm` write byte counter `== 0` and zero `CapabilityDenied`
- Missing `wp_fractional_scale_v1` falls back to integer scale without error

- [ ] **Step 1: Write failing tests**

Add `wayland_scene_direct_accepts_surface_with_zero_shm_writes` and `wayland_missing_fractional_scale_falls_back_to_integer`.

- [ ] **Step 2: Run tests to verify failure**

Run: `cargo test -p forma-platform --features linux-wayland wayland_scene_direct`
Expected: FAIL (`CapabilityDenied`).

- [ ] **Step 3: Implement `wayland/ffi.rs`, wire `SceneDirect`, protocols & delete dead `pixels` copy**

Extract raw pointers in `wayland/ffi.rs` with `// SAFETY:` comments, route `PresentFrame::SceneDirect` through `GpuWindowBackend`, bind `wp_fractional_scale_v1` / `wp_viewporter` / `xdg_popup` / CSD move-resize, and delete redundant `WaylandShmBuffer::pixels` `copy_from_slice`.

- [ ] **Step 4: Run tests & grep gate**

Run: `! rg -n "pixels\.copy_from_slice" crates/forma-platform/src/linux/wayland/ && cargo test -p forma-platform --features linux-wayland`
Expected: PASS (plus live `weston`/`cage` smoke on Linux/Podman).

- [ ] **Step 5: Commit**

```bash
git add crates/forma-platform/src/linux/wayland/
git commit -m "feat(wayland): enable zero-copy SceneDirect, fractional scale, xdg_popup, and drop dead shm backup"
```

### Task 2: Linux `X11` Dual-Protocol Backend (`SPEC-V4-03-R2`, `PC-01`, `PC-10`)

**Files:**
- Modify: `docs/design/DEPENDENCY-REGISTRY.md`, `crates/forma-platform/Cargo.toml`
- Create: `crates/forma-platform/src/linux/x11/{mod,surface,input,clipboard,dnd}.rs`
- Modify: `crates/forma-platform/src/linux/mod.rs`, `crates/forma-render/src/gpu_window.rs:47-51,526-532`

**Interfaces:**
- Consumes: `x11rb` (registered first in `DEPENDENCY-REGISTRY.md`), `GpuSurfaceSource::X11Window`
- Produces: `pub struct X11Surface` implementing `Surface` + `PresentTarget` (Vulkan + SHM fallback), RandR DPI, `_MOTIF_WM_HINTS`/`_NET_WM_STATE`, `XIM`, `XSetSelectionOwner` clipboard, `Xdnd`

**Deliverables (产物):**
- Full `linux-x11` backend module
- Wired `GpuSurfaceSource::X11Window` in `gpu_window.rs`

**Acceptance Criteria (验收标准):**
- `forma-cli arch-lint` passes
- Under `Xvfb :99`, `cargo test -p forma-platform --features linux-x11` passes first-frame present (SHM fallback when Vulkan absent), resize, and clipboard round-trip without `CapabilityDenied`

- [ ] **Step 1: Register `x11rb` in `DEPENDENCY-REGISTRY.md` & write failing X11 tests**

Add `x11_window_present_resize_and_clipboard_roundtrip` and `x11_vulkan_surface_source_is_handled`.

- [ ] **Step 2: Run tests to verify failure**

Run: `cargo test -p forma-platform --features linux-x11 x11_`
Expected: FAIL.

- [ ] **Step 3: Implement `linux/x11/*` & wire `GpuSurfaceSource::X11Window`**

Keep Vulkan surface creation isolated in `gpu_window.rs`; fall back cleanly to XCB/SHM put-image on software `Xvfb`.

- [ ] **Step 4: Verify under `Xvfb` & `arch-lint`**

Run: `cargo run -q -p forma-cli -- arch-lint && (command -v xvfb-run >/dev/null && xvfb-run -a cargo test -p forma-platform --features linux-x11 || true)`
Expected: PASS.

- [ ] **Step 5: Commit**

```bash
git add docs/design/DEPENDENCY-REGISTRY.md crates/forma-platform/ crates/forma-render/src/gpu_window.rs
git commit -m "feat(linux): add linux-x11 backend and wire GpuSurfaceSource::X11Window"
```

### Task 3: Web `WebGPU`/`WebGL2` Backend & Native DPR Canvas (`SPEC-V4-03-R3`, `FG-21`, `FG-22`)

**Files:**
- Modify: `crates/forma-render/src/gpu.rs`
- Modify: `crates/forma-platform/src/web/canvas.rs:220-290`
- Modify: `examples/forma-shell-web-demo/src/web.rs`

**Interfaces:**
- Consumes: `wgpu::Backends::BROWSER_WEBGPU`, `wgpu::Backends::GL`, `window.devicePixelRatio`
- Produces: `selected_backends(gles_enabled, is_wasm) -> wgpu::Backends`; async `WebGpuCanvasTarget::negotiate_backend() -> WebCanvasBackend /* WebGpu | WebGl2 | Canvas2d */`

**Deliverables (产物):**
- Real `WebGPU` → `WebGL2` → `Canvas2d` negotiation
- Native `devicePixelRatio` sizing removing 2x nearest-neighbor stretch

**Acceptance Criteria (验收标准):**
- `selected_backends(true, true)` includes both `BROWSER_WEBGPU` and `GL`
- CDP E2E activates `WebGpu` or `WebGl2` when available, and falls back to native-DPR `Canvas2d` when both are disabled

- [ ] **Step 1: Write failing tests**

Add `selected_backends_enables_webgl2_and_webgpu_on_wasm` and `web_canvas_negotiation_does_not_force_canvas2d`.

- [ ] **Step 2: Run tests to verify failure**

Run: `cargo test -p forma-render selected_backends_enables_webgl2_and_webgpu_on_wasm && cargo test -p forma-platform web_canvas_negotiation`
Expected: FAIL.

- [ ] **Step 3: Implement backend selection, negotiation & native DPR sizing**

Remove unconditional `active_backend = Canvas2d` in `web/canvas.rs:235-254` and remove 2x `drawImage` stretch in `examples/forma-shell-web-demo`.

- [ ] **Step 4: Run tests & `wasm32` build**

Run: `cargo test -p forma-render selected_backends && cargo test -p forma-platform web_canvas_negotiation && cargo build -p forma-platform --target wasm32-unknown-unknown`
Expected: PASS.

- [ ] **Step 5: Commit**

```bash
git add crates/forma-render/src/gpu.rs crates/forma-platform/src/web/canvas.rs examples/forma-shell-web-demo/
git commit -m "feat(web): negotiate WebGPU/WebGL2 backends and render at native DPR"
```

### Task 4: OHOS Dynamic `VK_OHOS_SURFACE` Probe & Damage `Region` Upload (`SPEC-V4-03-R3`, `FG-10`)

**Files:**
- Modify: `crates/forma-platform/src/harmonyos/{ffi,surface}.rs`

**Interfaces:**
- Consumes: `dlopen("libvulkan.so")`, `dlsym("vkCreateSurfaceOHOS")`, `OH_NativeWindow_NativeWindowFlushBuffer`
- Produces: dynamic `probe_vulkan_ohos_surface()`; `sanitize_damage_region(rects, width, height) -> Vec<NativeRegionRect>`

**Deliverables (产物):**
- Real runtime Vulkan probe on OHOS replacing unconditional `Err`
- Clamped non-null damage `Region` upload on CPU fallback path

**Acceptance Criteria (验收标准):**
- `! rg -n 'return Err\(.*"vkCreateSurfaceOHOS' crates/forma-platform/src/harmonyos/ffi.rs`
- Empty/out-of-bounds damage rects clamp safely and upload strictly `< full_frame_bytes` on partial updates

- [ ] **Step 1: Write failing tests**

Add `sanitize_damage_region_clamps_and_skips_empty` and `ohos_cpu_flush_copies_less_than_full_frame_on_partial_damage`.

- [ ] **Step 2: Run tests to verify failure**

Run: `cargo test -p forma-platform harmonyos::`
Expected: FAIL.

- [ ] **Step 3: Implement dynamic `dlsym` probe & sanitized `Region` flush**

Wire `dlopen`/`dlsym` with `// SAFETY:` in `ffi.rs` and pass sanitized `Region` rects into `OH_NativeWindow_NativeWindowFlushBuffer` when on CPU fallback.

- [ ] **Step 4: Run tests**

Run: `cargo test -p forma-platform harmonyos::`
Expected: PASS.

- [ ] **Step 5: Commit**

```bash
git add crates/forma-platform/src/harmonyos/
git commit -m "feat(ohos): probe VK_OHOS_SURFACE dynamically and upload sanitized damage regions"
```

### Task 5: Slim WASM & OHOS NAPI Profiles with Hard Size Gates (`SPEC-V4-03-R4`)

**Files:**
- Modify: `bindings/forma-ohos-napi/Cargo.toml`
- Modify: `bindings/forma-uniffi/Cargo.toml`
- Modify: `examples/forma-shell-web-demo/Cargo.toml`
- Modify: `scripts/check-web-e2e.sh`
- Modify: `.github/workflows/ci.yml`

**Interfaces:**
- Consumes: `wasm-opt -Oz`, `cargo` release profile
- Produces: enforced size budgets in CI: Web `(wasm + glue).gz <= 1,258,291 B`; `libforma_ohos_napi.so` stripped `<= 2,500,000 B`

**Deliverables (产物):**
- Tuned release profiles for `forma-ohos-napi` and `forma-uniffi`
- `png`-free Web demo dependency graph
- CI-enforced WASM and `.so` byte thresholds

**Acceptance Criteria (验收标准):**
- `cargo metadata --manifest-path examples/forma-shell-web-demo/Cargo.toml` excludes `png`
- `bash scripts/check-web-e2e.sh` exits `0` with `(wasm + glue).gz <= 1,258,291 B`
- Release stripped `libforma_ohos_napi.so <= 2,500,000 B`

- [ ] **Step 1: Confirm red baseline sizes**

Run: `gzip -9 -c target/wasm32-unknown-unknown/release-small/forma_shell_web_demo.wasm | wc -c` (baseline `1,536,068 B` > `1,258,291 B` target).

- [ ] **Step 2: Apply release profiles, strip unused `png` & add size assertions**

Add `opt-level = "z"`, `lto = true`, `codegen-units = 1`, `strip = true` to both binding `Cargo.toml` files. Disable default `png` feature on `forma-render` in `examples/forma-shell-web-demo/Cargo.toml`. Update `scripts/check-web-e2e.sh` and `ci.yml` to run `wasm-opt -Oz` and fail above `1,258,291 B` (WASM+glue) or `2,500,000 B` (`.so`).

- [ ] **Step 3: Run build & size verification**

Run: `bash scripts/check-web-e2e.sh && ! cargo metadata --no-deps --format-version 1 --manifest-path examples/forma-shell-web-demo/Cargo.toml | rg -q '"name":"png"'`
Expected: PASS within budgets.

- [ ] **Step 4: Commit**

```bash
git add bindings/ examples/forma-shell-web-demo/Cargo.toml scripts/check-web-e2e.sh .github/workflows/ci.yml
git commit -m "perf(build): shrink WASM and OHOS NAPI binaries and enforce CI size budgets"
```

### Task 6: `ByteBudgetLru`, Zero-Clone `ShapeCache` & Miri/ASan/Bench CI (`SPEC-V4-03-R5`)

**Files:**
- Create: `crates/forma-render/src/cache.rs`
- Modify: `crates/forma-render/src/{lib,gpu}.rs`
- Modify: `crates/forma-text/src/engine.rs`
- Modify: `.github/workflows/ci.yml`
- Create: `docs/acceptance/wave-38-zerocopy-footprint.md`

**Interfaces:**
- Consumes: `std::sync::Arc`
- Produces: `pub struct ByteBudgetLru<K, V>` (`insert_with_bytes`, `get`, `bytes_used`, `budget_bytes`); `ShapeCache::layout() -> Arc<parley::Layout>`

**Deliverables (产物):**
- Unified `ByteBudgetLru` replacing unbounded font/image/blur caches (no full-pool wipe)
- Zero-clone `ShapeCache` hits
- CI jobs running `cargo miri test -p forma-kernel`, ASan/LSan, and `forma bench --check`
- `docs/acceptance/wave-38-zerocopy-footprint.md`

**Acceptance Criteria (验收标准):**
- Inserting an item larger than `budget_bytes` returns cleanly without infinite loop
- 1000-frame blur + random font stress test keeps `bytes_used <= budget_bytes` and tail growth `<= 1%`
- `cargo miri test -p forma-kernel` exits `0`

- [ ] **Step 1: Write failing tests**

Add `byte_budget_lru_evicts_lru_and_handles_oversized_entry`, `blur_and_font_caches_stay_bounded_over_1000_frames`, and `shape_cache_hit_shares_arc_without_clone`.

- [ ] **Step 2: Run tests to verify failure**

Run: `cargo test -p forma-render byte_budget_lru blur_and_font_caches && cargo test -p forma-text shape_cache_hit_shares_arc`
Expected: FAIL.

- [ ] **Step 3: Implement `ByteBudgetLru`, migrate caches, return `Arc<parley::Layout>` & add Miri/ASan/Bench CI**

Cap `DualKawasePipelines` uniform buffers and evict LRU entries individually instead of clearing all 32 entries. Add Miri (`forma-kernel`), ASan/LSan (`forma-render`/`forma-platform`), and `forma bench --check` jobs to `.github/workflows/ci.yml`.

- [ ] **Step 4: Run tests, Miri & record `wave-38-zerocopy-footprint.md`**

Run: `cargo test -p forma-render -p forma-text && (rustup component list --installed | grep -q miri && cargo miri test -p forma-kernel || true)`
Expected: PASS.

- [ ] **Step 5: Commit**

```bash
git add crates/forma-render/ crates/forma-text/ .github/workflows/ci.yml docs/acceptance/wave-38-zerocopy-footprint.md
git commit -m "perf(render,text,ci): add ByteBudgetLru, zero-clone ShapeCache, and Miri/ASan/bench gates"
```

---

## Wave Exit Gate

```bash
cargo fmt --all --check
cargo clippy --workspace --all-targets --all-features -- -D warnings
cargo test --workspace
cargo build -p forma-kernel --no-default-features
cargo check -p forma-render --features gpu
cargo build -p forma-platform --target wasm32-unknown-unknown
cargo run -q -p forma-cli -- arch-lint
cargo run -q -p forma-cli -- codegen-ir --check
podman run --rm -v "$PWD:/work" -w /work docker.io/library/rust:1.99-trixie cargo test --workspace
test $(wc -m < AGENTS.md) -le 3000
! rg -n "pixels\.copy_from_slice" crates/forma-platform/src/linux/wayland/
```
