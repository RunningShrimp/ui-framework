# Wave 38 Zero-Copy, Multi-Backend & Footprint Evidence Log (`SPEC-V4-03`)

- **Spec:** `docs/sdd/v4/SPEC-V4-03-LINUX-WAYLAND-X11-ZEROCOPY-AND-FOOTPRINT.md`
- **Branch:** `feat/wave38-linux-wayland-x11-zerocopy-and-footprint`
- **Baseline HEAD (prior to final polish commit):** `f7199b4` (`perf(render,text,ci): add ByteBudgetLru, zero-clone ShapeCache, and Miri/ASan/bench gates`)
- **Final Polish Commit:** recorded immediately on top of `f7199b4` (`fix(wave38): polish stale ShmCompletion drain, keymap bound, and docs`)
- **Host OS / Toolchain (Task 6 local run):** macOS (arm64), `rustc 1.99.1 (58cf8f9c3 2026-10-13)`, toolchains installed: `stable-aarch64-apple-darwin` (active, default), `1.98.1-aarch64-apple-darwin` — **neither `nightly` nor `miri` is installed locally** (`NO_MIRI`).
- **CI Workflow & macOS Exit-Gate Verification:** `/Users/rs/go/bin/actionlint .github/workflows/ci.yml` -> `ACTIONLINT_OK`; zero `continue-on-error` entries in `.github/workflows/ci.yml` (`NO_CONTINUE_ON_ERROR`); `W38_MACOS_GATE_OK`, `AGENTS_MD_CHARS=2841`, `codegen-ir --check OK`, `arch-lint` clean (11 crates checked, 0 violations).
- **Repository Invariants (whole branch `7824422..HEAD`):** zero new direct external crates (only transitive `scoped-tls 1.0.1` added in `Cargo.lock`, `apps/forma-hmi-twin/Cargo.lock`, and `apps/forma-inspect/Cargo.lock` for `wayland-client ["system", "dlopen"]`); `AGENTS.md` untouched (`2841 <= 3000` chars); `unsafe` strictly isolated inside `linux/wayland/ffi.rs`, `linux/x11/ffi.rs`, `harmonyos/ffi.rs`, and existing `gpu_window.rs` with `// SAFETY:`; zero `unwrap`/`expect` in non-test library code; zero `<'a>` borrowed returns in public API.

## Task Summary (`7824422..HEAD`)

| Task | Commit Range | Key Changes & Exact Measured Evidence | Status / Pending Items |
| --- | --- | --- | --- |
| **Task 1 (Wayland zero-copy & fractional scale)** | `47c5c3b..4c22792` | `WAYLAND_GREP_OK` (0 `pixels.copy_from_slice`); exact `u128` `WaylandScaleState::physical_size` (`140/120` @ `105` -> `123`); `replay_registered_fonts` eviction; macOS `205/205` (+12); Linux `localhost/forma-wayland-vm:trixie` `175/175` + `13/13` `wayland_` + live `weston` SHM roundtrip; `libwayland-client0` registered in `DEPENDENCY-REGISTRY.md:20`; PR-blocking headless `weston`+Lavapipe CI step | **PASS** (local + Linux container); `PENDING-LOCAL-ICD` |
| **Task 2 (Pure-Rust X11 backend)** | `4c22792..ba13908` | Zero-dep pure-Rust `linux-x11 = []`; multi-rect `MIT-SHM` `in_flight_events`; `read_property_bounded` aligned chunks; bounded `deferred` + `requestor`/`target` check; `GpuSurfaceSource::X11Window` wired; `x11_` `9/9` macOS+Podman (1 ignored `x11_live_xvfb_smoke`); `x11_vulkan_surface_source_is_handled` `1/1`; PR-blocking `xvfb-run` CI step | **PASS** (local + Podman); `PENDING-LOCAL-XVFB`, `PENDING-FULL-XIM` |
| **Task 3 (WebGPU/WebGL2 & native DPR)** | `ba13908..4d11964` | `selected_backends(true, true) == BROWSER_WEBGPU \| GL`; native DPR `set_surface_scale` + route-restore persistence; real Chrome CDP `webgpu`@DPR=1, SwiftShader `webgl2`@DPR=1.5, `canvas2d`@DPR=2 (all `160/160` `wb:theme` RGB delta); `forma-render --features gpu` `55/55` macOS Metal; `selected_backends` Linux Podman; `forma-ts` `7/7` | **PASS** (local Metal + real Chrome CDP + Podman) |
| **Task 4 (HarmonyOS Vulkan & partial upload)** | `7824422..47c5c3b` | Dynamic `dlopen("libvulkan.so")` / `dlsym("vkCreateSurfaceOHOS")` probe (0 matches on all 3 forbidden regexes); sanitized `NativeRegionRect` partial upload (`768 < 16384` B in test); `harmonyos::` `22/22`; OHOS `cargo check --tests -D warnings` | **PASS** (local + cross-check); `PENDING-HARDWARE-OHOS` (triple-buffered `BufferQueue` buffer-age, `dlclose`, deferred `OhosNativeWindow` `wgpu` swapchain) |
| **Task 5 (WASM & OHOS NAPI footprint)** | `4d11964..cc02b8b` | `png` & `forma-syntax` excluded from reachable `wasm32` graph (`134` crates, `cargo tree --locked -p`); WASM `wasm-opt -Oz --converge --low-memory-unused --strip-debug --strip-producers` `(OPT_GZ9 + JS_GZ9) = 1,250,620 B <= 1,258,291 B` (`7,671 B` headroom; `-O1 = 1,207,745 B`, `50,546 B` headroom; Binaryen `version_134.a` SHA-256 `1d36402f83ccef82f7d53ed5cc4a1f55b73b4e9e141e469397cdcdc33d46f6dd`); OHOS stripped `libforma_ohos_napi.so = 2,296,120 B <= 2,500,000 B` (`203,880 B` headroom via `panic = "abort"` + LLD `discard-eh.lds`, `PHDR`/`LOAD 0`/`DYNAMIC`/`GNU_RELRO`/`NOTE` + 16 `forma_ohos_*` exports intact, 0 `.eh_frame*`/`.gcc_except_table*`); `forma-uniffi` keeps unwinding (NO `panic = "abort"`); `workspace` `1521/0`, `forma-uniffi` `32/0`, `forma-ohos-napi` `10/0`, `forma-inspect` `44/0`, `forma-hmi-twin` `17+15/0` | **PASS** (local); `PENDING-CI-OHOS-SDK`, `PENDING-HARDWARE-OHOS` (`discard-eh.lds` on-device `dlopen`) |
| **Task 6 (`ByteBudgetLru`, zero-clone `ShapeCache`, Miri/ASan/Bench CI)** | `cc02b8b..f7199b4` | Unified `ByteBudgetLru<K, V>` (`crates/forma-render/src/cache.rs`, `#[cfg(feature = "std")]`) replacing `ImageSourceCache`, `ImageBlobCache`, unbounded `fonts` in `CpuBackend`/`GpuBackend`/`GpuWindowBackend`, and full-pool `DualKawasePipelines::pool.clear()`; capped UBO rings (`MAX_BLUR_UNIFORM_BUFFERS = 16`, `MAX_COMP_UNIFORM_BUFFERS = 8`) with wrapping slot cursors; `ShapeCache::layout() -> Option<Arc<parley::Layout<[u8; 4]>>>` zero-clone hits and misses; `forma bench --check` / `--max-p95-ms`; PR-blocking `miri`, `asan-lsan`, and `bench-gate` jobs in `.github/workflows/ci.yml` | **PASS** (local macOS + Metal + `actionlint`); `PENDING-LOCAL-MIRI`, `PENDING-LOCAL-ASAN`, `PENDING-CI-MIRI`, `PENDING-CI-ASAN-LSAN`, `PENDING-CI-BENCH` |

## Task 6 Verbatim Verification Evidence (macOS arm64)

### 1. Format, Clippy, `no_std`, `arch-lint`, CI YAML & `AGENTS.md`

```text
cargo fmt --all --check -> FMT_OK
cargo clippy --workspace --all-targets --all-features -- -D warnings -> Finished `dev` profile [unoptimized + debuginfo] target(s) in 9.64s (CLIPPY_OK)
cargo check -p forma-render --no-default-features -> Finished `dev` profile [unoptimized + debuginfo] target(s) in 0.53s
cargo build -p forma-kernel --no-default-features -> Finished `dev` profile [unoptimized + debuginfo] target(s) in 0.03s (NO_STD_OK)
cargo run -q -p forma-cli -- arch-lint -> arch-lint: clean (11 crates checked, 0 violations)
/Users/rs/go/bin/actionlint .github/workflows/ci.yml -> ACTIONLINT_OK
! grep -rn "continue-on-error" .github/workflows/ci.yml -> NO_CONTINUE_ON_ERROR
wc -m < AGENTS.md -> 2841 (<= 3000)
```

### 2. Targeted Task 6 Tests & Crate Test Suites

```text
cargo test -p forma-render -- byte_budget_lru blur_and_font_caches
  test cache::tests::byte_budget_lru_evicts_lru_and_handles_oversized_entry ... ok
  test cpu_backend::tests::blur_and_font_caches_stay_bounded_over_1000_frames ... ok
  test result: ok. 2 passed; 0 failed; 0 ignored; 0 measured; 21 filtered out; finished in 0.01s

cargo test -p forma-text shape_cache_hit_shares_arc
  test engine::tests::shape_cache_hit_shares_arc_without_clone ... ok
  test result: ok. 1 passed; 0 failed; 0 ignored; 0 measured; 34 filtered out; finished in 2.22s

cargo test -p forma-cli bench_check_enforces_p95_threshold
  test bench::tests::bench_check_enforces_p95_threshold ... ok
  test result: ok. 1 passed; 0 failed; 0 ignored; 0 measured; 90 filtered out; finished in 0.00s

cargo test -p forma-render --features gpu
  test gpu::tests::dual_kawase_blur_reduces_checkerboard_variance ... ok
  test gpu::tests::dual_kawase_translucent_composite_preserves_alpha_without_double_blend ... ok
  test gpu::tests::gpu_cached_font_preserves_stable_blob_id_for_atlas_cache ... ok
  test gpu_window::tests::gpu_window_cached_font_preserves_blob_id_across_reregistration ... ok
  test result: ok. 57 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out; finished in 2.52s

cargo test -p forma-render -p forma-text -p forma-cli
  forma-cli (unit):   test result: ok. 91 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out; finished in 8.52s
  forma-cli (live_ax):test result: ok. 1 passed; 0 failed; 0 ignored; 0 measured; 1 filtered out; finished in 2.31s
  forma-render:       test result: ok. 23 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out; finished in 0.09s
  forma-text:         test result: ok. 35 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out; finished in 1.79s
```

### 3. `forma bench --check` (Pass & Failure-Path JSON Integrity)

```text
cargo run -q -p forma-cli -- bench --runs 3 --items 1000 --frames 24 --check
  bench: workload=collection-view backend=vello_cpu_headless items=1000 runs=3 frames_per_run=24
    run 0: ttff=153.08ms p50=8.44ms p95=8.74ms p99=8.82ms duration=354.80ms window=17
    run 1: ttff=118.25ms p50=8.49ms p95=8.72ms p99=8.72ms duration=320.80ms window=17
    run 2: ttff=116.59ms p50=8.47ms p95=8.65ms p99=8.67ms duration=317.03ms window=17
    aggregate: p50=8.47ms p95=8.72ms p99=8.82ms rss_bytes=None artifact_bytes=Some(54524968)

cargo run -q -p forma-cli -- bench --runs 3 --items 1000 --frames 24 --check --json
  { "workload": "collection-view", "backend": "vello_cpu_headless", "items": 1000, "frames_per_run": 24,
    "runs": [
      { "run_index": 0, "ttff_ms": 151.495208, "p50_ms": 8.515375, "p95_ms": 8.7295, "p99_ms": 8.81925, "duration_ms": 353.848416, "window_rows": 17 },
      { "run_index": 1, "ttff_ms": 116.960959, "p50_ms": 8.405291, "p95_ms": 8.714292, "p99_ms": 8.719417, "duration_ms": 317.867917, "window_rows": 17 },
      { "run_index": 2, "ttff_ms": 117.674375, "p50_ms": 8.398041000000001, "p95_ms": 8.782417, "p99_ms": 8.862874999999999, "duration_ms": 318.831209, "window_rows": 17 }
    ],
    "p50_ms": 8.428875000000001, "p95_ms": 8.747916, "p99_ms": 8.862874999999999, "rss_bytes": null, "artifact_bytes": 54524968 }

cargo run -q -p forma-cli -- bench --runs 3 --items 100 --frames 4 --check --max-p95-ms 0.001 --json
  BENCH_FAIL_RC=1
  forma: bench gate failed: p95_ms=8.261 exceeds max_p95_ms=0.001
  forma: exit code 1
  BENCH_FAIL_JSON_VALID=true
```

(Debug build timings above; CI `bench-gate` runs `--release --runs 3 --items 1000 --frames 24 --check --max-p95-ms 50.0 --json`.)

## Honest Residual Deltas & Pending Items

### `AC7` Residual Scope Disclosures
1. `ShapeCache::layout()` performs 0 heap allocations (`Arc::clone` only), and `TextEngine::cached_layout()` shares a single `Arc<parley::Layout<[u8; 4]>>` on both hit and miss; `cached_layout()` still returns `text.to_owned()` (`String`) rather than `Arc<str>`.
2. `GlyphRun` scratch-buffer pooling (`SPEC-V4-03` §3.3) is deferred to a follow-up task if profiling warrants it.
3. `forma-platform` `registered_fonts` (`macos`/`ios`/`android`/`win32`) remains an un-evicted surface-recreation font replay map so GPU device recovery cannot silently lose registered fonts.

### Pending Verification Items
- `PENDING-LOCAL-ICD`: Host lacks local Vulkan ICD for full Wayland GPU swapchain verification (covered by PR-blocking headless `weston` + Lavapipe CI step).
- `PENDING-LOCAL-XVFB`: Host lacks `Xvfb` for live `x11_live_xvfb_smoke` (covered by PR-blocking `xvfb-run` CI step).
- `PENDING-FULL-XIM`: Full XIM input-method composition on X11 remains deferred.
- `PENDING-HARDWARE-OHOS`: Real HarmonyOS device validation pending for triple-buffered `BufferQueue` buffer-age, `dlclose`, deferred `OhosNativeWindow` `wgpu` swapchain, and `discard-eh.lds` on-device `dlopen`.
- `PENDING-CI-OHOS-SDK`: Full OHOS SDK CI build validation pending.
- `PENDING-LOCAL-MIRI`: Local macOS host has no `nightly`/`miri` toolchain (`NO_MIRI`); `cargo miri test -p forma-kernel` (`MIRIFLAGS="-Zmiri-strict-provenance"`) runs strictly in PR-blocking CI job `miri`.
- `PENDING-LOCAL-ASAN`: Local macOS host has no `nightly` toolchain for `-Z sanitizer=address`; ASan/LSan (`forma-render` & `forma-platform` CPU libs, intentionally omitting `--features gpu` to avoid Mesa/Lavapipe C-driver LSan noise) runs strictly in PR-blocking CI job `asan-lsan`.
- `PENDING-CI-MIRI` / `PENDING-CI-ASAN-LSAN` / `PENDING-CI-BENCH`: Awaiting first green GitHub Actions run (and dated nightly pin after first green CI run for `miri` and `asan-lsan`).
