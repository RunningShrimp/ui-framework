# Wave 49 Acceptance Gate Log (`SPEC-V6-02`)

- **Spec:** `docs/sdd/v6/SPEC-V6-02-GPU-WINDOW-EXT-TEXTURES-HDR-AND-WEB-PIPELINE.md`
- **Plan:** `docs/superpowers/plans/2026-12-31-wave-49-gpu-window-ext-textures-hdr-and-web-pipeline.md`
- **Branch:** `feat/wave49-gpu-window-ext-textures-hdr-and-web-pipeline`
- **Base Commit:** `62246b5` (`feat/wave48-security-ci-truth-and-safety-hygiene`)
- **Pre-stamp HEAD:** `f6b4cee` (8 code/test/doc commits: `d1ca929`, `4c5958c`, `5bb8e5c`, `d08d50a`, `09b9f68`, `966068f`, `d397ec7`, `f6b4cee`)
  - Task 1 (`P0-1`, `T4-03`, `R2`): `d1ca929` (`ExternalTextureTable` tombstone auto-reclaim + monotonic `retired_floor_generation`)
  - Task 2 (`P0-1`, `FG-01`, `IC-01`, `T4-03`, `R1`): `4c5958c` (`GpuWindowBackend` external textures + `WideColorPipeline` + non-Apple HDR/P3 negotiation + iOS `potentialEDRHeadroom`)
  - Task 3 (`P0-4`, `IC-04`, `PG-05`, `R3`, `R5`): `5bb8e5c` (Web `negotiate_backend` fallback, `CpuPixels` non-lockout, zero `Closure::once_into_js` in `canvas.rs`)
  - Task 4 (`P0-4`, `FG-02`, `P1-2`, `PG-05`, `R4`, `R6`): `d08d50a` (`SceneDirect` `damage`/Dual-Kawase `BackdropBlur`/`WideRect` telemetry, `BoundedImageCache` oversize reject, `ShelfAtlasPacker` LRU)
  - Task 5 (`P1-2`, `FG-05`, `PG-05`, `R5`): `09b9f68`, `966068f` (Rust WASM Worker + `SharedArrayBuffer`/`Atomics` ring buffer + cooperative cancel + SAB cancel-drain & init-cleanup review fixes)
  - Task 6 (`P0-4`, `AC3..AC8`, `R4`): `d397ec7` (`Cuts 1–9` WASM trims, `check-web-e2e.sh` CDP parity upgrades, CI `target/wasm-size-report.json` artifact upload, and this gate log)
  - Final Review Fix (`canvas.rs`): `f6b4cee` (fail closed on rejected `popErrorScope()` promise; document HTML `<canvas>` 2D-context binding caveat on `implicit_canvas2d_from_cpu`)
- **Host OS / Toolchain:** macOS arm64, `rustc 1.99.1 (58cf8f9c3 2026-10-13)`
- **Linux Container:** `localhost/forma-wayland-vm:trixie` (`rustc 1.99.1 (58cf8f9c3 2026-10-13)`, `--offline --locked -j 1`, `CARGO_INCREMENTAL=0`, named volumes `forma-cc-registry` + `forma-linux-target`; cached image lacks `rustfmt` and `clippy-driver` components)

## `SPEC-V6-02` AC1–AC8 Tracking Table

| AC | Audit IDs | Criterion | Exact Command | Local / Task Output Snapshot | Dual-OS / Remote Closure Status |
| --- | --- | --- | --- | --- | --- |
| **AC1** | `P0-1`, `FG-01`, `IC-01`, `T4-03` | `GpuWindowBackend` renders external textures & `WideRect` with `read_pixels_calls == 0`, `encoded_ext_textures >= 1`, `encoded_wide_rects >= 1`; selects `Rgba16Float` when supported; `ExternalTextureTable` survives `2,048` create/destroy rounds without resurrection | `cargo test -p forma-render --features gpu -- external_texture wide_color gpu_window --nocapture` | macOS (Metal): `39 passed; 0 failed; 0 ignored; 57 filtered out`; Podman Linux (Lavapipe): `39 passed; 0 failed; 0 ignored; 57 filtered out` (full `forma-render --features gpu`: `96 passed; 0 failed`) | `CLOSED_LOCAL` (Dual-OS Metal + Lavapipe) |
| **AC2** | `P0-1`, `IC-01` | Non-Apple HDR/P3 negotiation selects `Rgba16Float` when supported; iOS queries `potentialEDRHeadroom` guarded by `respondsToSelector:` | `cargo test -p forma-render --features gpu -- color_space_negotiation && cargo check -p forma-platform --target aarch64-apple-ios --features gpu && grep -n "currentPotentialEDRHeadroom\|potentialEDRHeadroom" crates/forma-platform/src/ios/ffi.rs` | `color_space_negotiation_selects_rgba16float_on_non_apple_when_supported`: PASS (macOS & Podman); `aarch64-apple-ios --features gpu`: PASS; `ios/ffi.rs:173,188,193,213` match `potentialEDRHeadroom` | `CLOSED_LOCAL` / `PENDING-HARDWARE-IOS` (physical EDR screen runtime) |
| **AC3** | `P0-4`, `IC-04` | `negotiate_backend` falls back across `WebGPU` → `WebGL2` → `Canvas2d` on `Err` without permanent `dev.lost` lockout; `CpuPixels` does not block GPU negotiation (Rust state metric `implicit_canvas2d_from_cpu`; see naming/DOM note below); `WEBGL_lose_context` restores cleanly | `bash scripts/check-web-e2e.sh` (CDP A3) | `PASS A3 fallback: backend=webgl2 restore=webgl2-restored(1)` (injected `injected-webgpu-fail`, mandatory `WEBGL_lose_context` lose & restore, zero dropped-closure errors); Pass 2 `backend=canvas2d dpr=2 backing=2240x1400` `E2E PASS` | `CLOSED_LOCAL` (macOS Chromium CDP) |
| **AC4** | `P0-4`, `FG-02`, `PG-05` | `SceneDirect` honors `damage` (`dirty_rects_honored >= 1`), runs Dual-Kawase `BackdropBlur` (or explicit fallback count), and reports `wide_color_mode` (`hdr-p3` vs `srgb8-clamped` + `wide_color_clamped`) | `bash scripts/check-web-e2e.sh` (CDP A2) `&& cargo test -p forma-platform -- web_scene_gpu` | `PASS A2 scene effects: dirty_rects_honored=1 blur=kawase(fb=0) wide=srgb8-clamped(clamp=2)`; host `web_scene_gpu_tracks_damage_backdrop_blur_and_wide_rect_telemetry`: PASS | `CLOSED_LOCAL` |
| **AC5** | `P0-4`, `ADR-026` | `full_demo.total_gz9 <= 1228800` (`>= 29,491 B / 28.80 KiB` headroom under immutable `1,258,291 B` ceiling; `30 KiB` ref `1,227,571 B`), `web_slim.total_gz9 <= 1192755`, CI uploads `target/wasm-size-report.json` | `bash scripts/check-web-e2e.sh && jq -e '(.full_demo.total_gz9 \| type == "number") and (.web_slim.total_gz9 \| type == "number") and .full_demo.total_gz9 <= 1228800 and .web_slim.total_gz9 <= 1192755' target/wasm-size-report.json && grep -n "wasm-size-report.json" .github/workflows/ci.yml .github/workflows/platform-matrix.yml` | `full_demo.total_gz9 = 1,225,728 B` (`+32,563 B / 31.80 KiB` headroom vs `1,258,291 B`; `-3,072 B` vs `1,228,800 B`; `-1,843 B` vs `1,227,571 B`), `web_slim.total_gz9 = 428,099 B` (`+764,656 B` headroom); `jq -e` exited `0` (`true`); `ci.yml:490` & `platform-matrix.yml:544` upload via `actions/upload-artifact@v4` (`if: always()`, `if-no-files-found: error`) | `CLOSED_LOCAL` / `PENDING-CI-REMOTE` (remote GitHub Actions artifact upload run) |
| **AC6** | `P1-2`, `FG-05`, `PG-05` | Real Rust WASM Worker (`worker_kind == "wasm"`), real `wasm-trap` + `panic_test` isolation & recovery, COOP/COEP `SharedArrayBuffer`/`Atomics` ring buffer, cooperative cancel, 100-cycle `closure_live_count` delta `== 0`, zero `Closure::once_into_js` | `bash scripts/check-web-e2e.sh` (Pass 1 A & Pass 1b D) `&& ! git grep -n "Closure::once_into_js" crates/ examples/` | Pass 1 A (no COOP/COEP): `kind=wasm wait=async-poll status=message-workers-only shm_reject_ms=0.3 echo=forma-ok panic=wasm-trap+recovered cancel=cooperative leak_delta=0`; Pass 1b D (COOP/COEP): `kind=wasm wait=async-poll transport=atomics-ring rt=0->1 cancel=cooperative leak_delta=0`; `git grep` zero hits across `crates/` and `examples/` | `CLOSED_LOCAL` |
| **AC7** | `P1-2`, `PG-05` | `BoundedImageCache::insert` rejects `bytes > max_bytes` without evicting healthy entries; `ShelfAtlasPacker` reuses stale slots via frame-level LRU without full-page reset | `cargo test -p forma-platform -- bounded_image_cache shelf_atlas_lru` | `bounded_image_cache_rejects_oversize_without_evicting_healthy_entries`: PASS; `shelf_atlas_lru_reuses_stale_slots_without_full_page_reset`: PASS | `CLOSED_LOCAL` |
| **AC8** | Exit Gate | Dual-OS workspace gate green (`fmt`, `clippy`, `test`, `gpu`, `wasm32`, `arch-lint`, `codegen-ir`, `capture --check`, `forma-kernel --no-default-features`, `< 15,000` LOC, `AGENTS.md <= 3,000` chars) | macOS + Podman Linux exit gate commands below | macOS: `62 suites, 1833 passed, 0 failed, 3 ignored`, `capture --check --backends cpu,gpu,web` `13/13 PASS` (`workbench-default` `max_channel_diff=0, ssim=1.0`); Podman Linux: `62 suites, 1792 passed, 0 failed, 3 ignored`, `forma-render --features gpu` `96/0`, `forma-platform --features gpu` `271/0 + 4/0`, `arch-lint: clean (11 crates checked, 0 violations)`; `KERNEL_LOC=11693`, `AGENTS_MD_CHARS=2841`, `CORE_CRATES=11` | `CLOSED_LOCAL` (Dual-OS; Podman `rustfmt`/`clippy` image gap & remote CI noted below) |

## WASM Size Progression (`full_demo`, `wasm-opt -O1 --converge` + `gzip-9`)

> `ADR-026` ceilings untouched: `MAX_GZ_BYTES=1258291`, `TARGET_HEADROOM_GZ_BYTES=1192755`. Wave 49 internal gate: `INTERNAL_FULL_DEMO_GZ_BYTES=1228800`.

| Stage | `opt_wasm_bytes` | `opt_wasm_gz9` | `js_glue_gz9` | `total_gz9` | vs `1,258,291 B` | vs `1,228,800 B` |
| --- | ---: | ---: | ---: | ---: | ---: | ---: |
| Post-T4 (`d08d50a`) | `3,361,261` | `1,263,886` | `10,247` | `1,274,133` | `-15,842` (OVER) | `+45,333` (OVER) |
| Post-T5 (`09b9f68`) | `3,380,166` | `1,270,972` | `10,793` | `1,281,765` | `-23,474` (OVER) | `+52,965` (OVER) |
| Cuts 1–3 (`ir.rs`, `mount.rs`, `forma-text` SFNT reader, `--remap-path-prefix`, `966068f`, `web.rs`) | `3,290,182` | `1,251,450` | `10,908` | `1,262,358` | `-4,067` (OVER) | `+33,558` (OVER) |
| Cut 4 (`preview.rs` `full-showcase` gating) | `3,280,178` | `1,246,849` | `10,906` | `1,257,755` | `+536` | `+28,955` (OVER) |
| Cuts 5–8 (private `BTreeMap`/`BTreeSet`/`HashMap` trims + `wasm32 !full-showcase` `ui.rs`/`catalog.rs`) | `3,184,363` | `1,221,031` | `10,905` | `1,231,936` | `+26,355` | `+3,136` (OVER) |
| **Cut 9 (Task 6 `d397ec7`: `i18n.rs`, `catalog.rs` ASCII `title_case_id`, `preview.rs`, `ui.rs`)** | `3,167,030` | `1,214,811` | `10,907` | `1,225,718` | `+32,573` (`31.81 KiB`) | `-3,082` (PASS) |
| **Final Review Fix (`f6b4cee`: `canvas.rs` `popErrorScope` fail-closed)** | **`3,167,057`** | **`1,214,821`** | **`10,907`** | **`1,225,728`** | **`+32,563` (`31.80 KiB`)** | **`-3,072` (PASS)** |

## Verbatim `target/wasm-size-report.json` (Final Clean Working Tree, `f6b4cee`)

> Note: `"commit": "d397ec7"` records `HEAD` at measurement time immediately prior to committing `f6b4cee`.

```json
{
  "commit": "d397ec7",
  "target": "wasm32-unknown-unknown",
  "profile": "release-small",
  "wasm_opt_level": "-O1",
  "budget_ceiling_gz9": 1258291,
  "target_headroom_gz9": 1192755,
  "embedded_fonts_in_wasm": false,
  "web_slim": {
    "reachable_entries": 401,
    "raw_in_bytes": 2106535,
    "raw_in_gz9": 631358,
    "bindgen_wasm_bytes": 1131415,
    "bindgen_wasm_gz9": 424930,
    "opt_wasm_bytes": 1093867,
    "opt_wasm_gz9": 420627,
    "js_glue_bytes": 38244,
    "js_glue_gz9": 7472,
    "snippet_files": 0,
    "total_gz9": 428099,
    "concat_gz9": 427984,
    "ceiling_gz9": 1192755,
    "headroom_bytes": 764656,
    "pass": true,
    "sections": {
      "code_raw": 1213650,
      "data_raw": 99352
    }
  },
  "full_demo": {
    "reachable_entries": 405,
    "raw_in_bytes": 4526935,
    "raw_in_gz9": 1471014,
    "bindgen_wasm_bytes": 3371975,
    "bindgen_wasm_gz9": 1229748,
    "opt_wasm_bytes": 3167057,
    "opt_wasm_gz9": 1214821,
    "js_glue_bytes": 65691,
    "js_glue_gz9": 10907,
    "snippet_files": 0,
    "total_gz9": 1225728,
    "concat_gz9": 1225711,
    "ceiling_gz9": 1258291,
    "headroom_bytes": 32563,
    "pass": true,
    "sections": {
      "code_raw": 3218715,
      "data_raw": 491280
    },
    "internal_target_gz9": 1228800,
    "internal_pass": true
  },
  "reachable_crates": 405,
  "raw_in_bytes": 4526935,
  "raw_in_gz9": 1471014,
  "bindgen_wasm_bytes": 3371975,
  "bindgen_wasm_gz9": 1229748,
  "opt_wasm_bytes": 3167057,
  "opt_wasm_gz9": 1214821,
  "js_glue_bytes": 65691,
  "js_glue_gz9": 10907,
  "total_gz9": 1225728,
  "concat_gz9": 1225711,
  "headroom_bytes": 32563,
  "sections": {
    "code_raw": 3218715,
    "data_raw": 491280
  }
}
```

## Verbatim Dual-OS Wave 49 Exit Gate Metrics

```text
PRE_STAMP_HEAD:           f6b4cee (branch feat/wave49-gpu-window-ext-textures-hdr-and-web-pipeline, base 62246b5; commits: d1ca929, 4c5958c, 5bb8e5c, d08d50a, 09b9f68, 966068f, d397ec7, f6b4cee)
REVIEWER_VERDICT:         APPROVED (Final Branch Reviewer b70a4ffc: 0 Critical, 2 Important fixed in f6b4cee and verified PASS by scoped re-reviewer b0ecb533, 7 Final deferred minors + 1 T5 deferred minor)
CORE_CRATES:              11
KERNEL_LOC:               11693 (< 15000)
AGENTS_MD_CHARS:          2841 (<= 3000)

# macOS Host Exit Gate
MACOS_RUSTC:              rustc 1.99.1 (58cf8f9c3 2026-10-13)
MACOS_FMT:                PASS (cargo fmt --all --check)
MACOS_CLIPPY:             PASS (cargo clippy --workspace --all-targets --all-features -- -D warnings; forma-platform wasm32 --all-features -- -D warnings; forma-shell-web-demo wasm32 -- -D warnings)
MACOS_TEST_WORKSPACE:     62 suites, 1833 passed, 0 failed, 3 ignored (dev_reload_e2e 5/0/3; live_ax_attach_e2e 2/2)
MACOS_RENDER_GPU_FILTER:  39 passed; 0 failed; 0 ignored; 57 filtered out (external_texture wide_color gpu_window color_space_negotiation)
MACOS_PLATFORM_GPU:       312 passed; 0 failed; 0 ignored (+ backdrop 2/2, hybrid_contract_suite 4/4, macos_ime 4/4, macos_main_thread 17/17)
MACOS_PLATFORM_WEB_TESTS: 3 passed; 0 failed; 0 ignored (bounded_image_cache, shelf_atlas_lru, web_scene_gpu)
MACOS_WASM_IOS_KERNEL:    PASS (forma-platform wasm32-unknown-unknown; aarch64-apple-ios --features gpu; forma-kernel --no-default-features)
MACOS_ARCH_LINT:          clean (11 crates checked, 0 violations)
MACOS_CODEGEN_IR:         codegen-ir --check OK: forma-design parity and Forma-TS IR v2 artifacts match.
MACOS_CAPTURE_CHECK:      overall_pass=true (13/13: cpu 6/6 max_diff=0 ssim=1.0; gpu 5/6 max_diff=0 ssim=1.0 + default max_diff=1 ssim=0.9999999989831182; web-chromium/web/workbench-default 1120x700 max_diff=0 mean_abs_err=0.0 ssim=1.0)
MACOS_WEB_E2E:            PASS (refreshed on f6b4cee tree: 0 wasm32 compiler warnings; web_slim=428,099 / 1,192,755 B (+764,656 B); full_demo=1,225,728 / 1,258,291 B (+32,563 B / 31.80 KiB, internal <= 1,228,800 PASS); Pass 1 WebGPU scene_direct=5 cpu_uploads=0 atlas_uploads=331; worker no COOP/COEP kind=wasm wait=async-poll status=message-workers-only shm_reject_ms=0.3 echo=forma-ok panic=wasm-trap+recovered cancel=cooperative leak_delta=0; A2 dirty_rects_honored=1 blur=kawase(fb=0) wide=srgb8-clamped(clamp=2); A3 backend=webgl2 restore=webgl2-restored(1); Pass 1b COOP/COEP kind=wasm wait=async-poll transport=atomics-ring rt=0->1 cancel=cooperative leak_delta=0; Pass 2 canvas2d@DPR=2 2240x1400 E2E PASS; forma-ts 20/20)
ACTIONLINT_SHELLCHECK:    PASS (actionlint .github/workflows/*.yml; shellcheck scripts/check-web-e2e.sh)
CLOSURE_ONCE_INTO_JS:     0 hits across crates/ and examples/
IOS_EDR_GREP:             ios/ffi.rs:173,188,193,213 (potentialEDRHeadroom with respondsToSelector: guard)
CI_ARTIFACT_GREP:         .github/workflows/ci.yml:490, .github/workflows/platform-matrix.yml:544 (target/wasm-size-report.json)

# Podman Linux Exit Gate
PODMAN_IMAGE:             localhost/forma-wayland-vm:trixie (--offline --locked -j 1, CARGO_INCREMENTAL=0; disk after surgical forma-linux-target cleanup: 46G free -> 31G free / 75% used)
PODMAN_RUSTC:             rustc 1.99.1 (58cf8f9c3 2026-10-13)
PODMAN_FMT:               SKIPPED_OFFLINE_COMPONENT_ABSENT (cached offline image ships only cargo/rustc/rustdoc/rust-std; macOS cargo fmt --all --check PASS on identical bind-mounted tree)
PODMAN_CLIPPY:            SKIPPED_OFFLINE_COMPONENT_ABSENT (cached offline image lacks clippy-driver; macOS cargo clippy --workspace --all-targets --all-features -- -D warnings PASS)
PODMAN_CHECK_DEFAULT:     PASS (cargo check --workspace --all-targets --offline --locked -j 1, 35.09s; note --all-features on Linux hits pre-existing untouched gtk-ffi GtkWindowHandles: !Copy at crates/forma-platform/src/linux/surface.rs:309)
PODMAN_CHECK_WAYLAND_GPU: PASS (cargo check -p forma-platform --features "linux-wayland,fbdev,gpu" --all-targets; 1 pre-existing/non-Apple dead_code warning resolve_apple_gpu_window_config at crates/forma-platform/src/common/mod.rs:240:15)
PODMAN_TEST_WORKSPACE:    62 suites, 1792 passed, 0 failed, 3 ignored (live_ax_attach_e2e: 1/1 passed, TCP/Unix/pipe bridge only — live AT-SPI probe skipped, dbus-run-session absent locally)
PODMAN_RENDER_GPU:        96 passed; 0 failed; 0 ignored (Lavapipe; filtered AC1/AC2: 39 passed; 0 failed; 0 ignored; 57 filtered out)
PODMAN_PLATFORM_GPU:      271 passed; 0 failed; 0 ignored (+ 4 passed; 0 failed; 1 non-Apple dead_code warning resolve_apple_gpu_window_config at crates/forma-platform/src/common/mod.rs:240:15)
PODMAN_KERNEL_NO_STD:     PASS (cargo build -p forma-kernel --no-default-features)
PODMAN_ARCH_LINT:         clean (11 crates checked, 0 violations)
```

## Explicit Pending Remote / Hardware / Pre-Existing Out-of-Scope Ledger

- `PENDING-CI-REMOTE`: Remote GitHub Actions runs uploading `target/wasm-size-report.json` (`ci.yml:490`, `platform-matrix.yml:544`), Weston `wayland_weston_subsurface_mount_position_z_order_destroy`, Xvfb `x11_hybrid_shape_live_xvfb`, `windows-latest` `dev_reload_fuic`, `e2e-cron.yml` SwiftShader `ADAPTER_PROBE`, and `nightly-2026-10-15` GPU `asan-lsan`.
- `PENDING-HARDWARE-IOS` / `PENDING-HARDWARE-OHOS`: Physical iOS EDR display verification (`potentialEDRHeadroom > 1.0`), 2/9 OHOS `exit 2`, and non-local OS goldens remain outside Wave 49 scope.
- **Deferred Follow-Ups & Naming Notes:** Non-Apple OS compositor colorspace metadata (Task 2 follow-up); `WaitMode::AtomicsBlocking.as_str()` returns `"atomics-ring"` on native OS threads too (Task 5 deferred minor matching the 2-label spec contract); `WebGpuCanvasTarget::implicit_canvas2d_from_cpu()` maps to `SPEC-V6-02-R3.3`'s `implicit_canvas2d_lock` (Rust state stays unlocked, while HTML `<canvas>` permanently binds the DOM element to `"2d"` on first `getContext("2d")`, documented in `canvas.rs:3825-3833`); 7 minor polish items from Final Branch Review `b70a4ffc` deferred (see PR/final report).
- **Pre-Existing Out-of-Scope Tracked Items:** `crates/forma-platform/src/linux/surface.rs:309` (`gtk-ffi` `GtkWindowHandles: !Copy` under Linux `--all-features`, untouched in Wave 49); `crates/forma-platform/src/linux/x11/ffi.rs:131` (unused re-export `GpuAttachError` under `linux-x11,gpu`); `crates/forma-platform/src/common/mod.rs:240` (`resolve_apple_gpu_window_config` unused warning on non-Apple `forma-platform --features gpu`); `crates/forma-text/src/font_pack.rs:123` (unused `TextSpec` under `--no-default-features` test); `attach.rs:1682` & `live_ax_attach_e2e.rs:25` (Wave 51 Windows `--tests`); `crates/forma-android-e2e/src/lib.rs:25,27` (2 `dead_code` warnings).
