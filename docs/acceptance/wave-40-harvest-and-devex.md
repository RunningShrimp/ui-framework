# Wave 40 Idle Capability Harvest & DevEx Reality Evidence Log (`SPEC-V4-05`)

- **Spec:** `docs/sdd/v4/SPEC-V4-05-IDLE-CAPABILITY-HARVEST-AND-DEVEX-REALITY.md`
- **Branch:** `feat/wave40-idle-capability-harvest-and-devex-reality`
- **Merge-Base:** `e7a5504` (Wave 39 HEAD pushed to `origin/feat/wave39-multimodal-input-text-i18n-and-os-shell`)
- **Wave 40 Task Range:** `e7a5504..HEAD`
- **Host OS / Toolchain (Task 5 local run):** macOS (arm64), `cargo test` (root workspace + standalone `apps/forma-inspect`), `forma-render --features gpu` (real Metal GPU), `scripts/check-web-e2e.sh` (headless Chrome WebGPU/Canvas2D + `forma-ts`), unsigned `scripts/build-ohos-host.sh`.
- **Repository Invariants (`e7a5504..HEAD`):**
  - Core crate count locked at `11` (`arch-lint: clean (11 crates checked, 0 violations)`).
  - Zero new external crates (`Cargo.lock` added only the internal dev-dep edge `forma-cli -> forma-runtime-ts` in Task 4; `oxc_*` stays strictly in `[dev-dependencies]`).
  - `forma-kernel`: `KERNEL_LOC=10138` (`< 15,000 LOC`, Wave 40 baseline `10,078`), zero deps, `no_std + alloc` builds cleanly (`cargo build -p forma-kernel --no-default-features`).
  - `forma-design` & `forma-layout`: `no_std + alloc`.
  - `AGENTS.md` untouched: `AGENTS_MD_CHARS=2841` (`<= 3000`).
  - Zero `unsafe` added across Wave 40 Tasks 1–5; zero `unwrap`/`expect` in library code; flat owned Rust API (zero `<'a>` borrowed returns).
  - `bindings/forma-ohos-napi/Cargo.lock` not retained (`OHOS_LOCK_CLEAN=1`).
  - Standalone `apps/forma-inspect` (`[workspace]`) verified outside root `Cargo.toml`.

## Key Rulings

- **Virtual-workspace matrix test path:** `tests/parity/tests/idle_harvest_matrix.rs` covers all **18 canonical `cross_ref_tags` / 54 `(tag, platform)` pairs** (`IC-01..IC-54`) with real public bindings.
- **OHOS ABI v2 preserved (`NEEDS-ABI-V3`):** `FORMA_OHOS_ABI_VERSION` remains `2` (`bindings/forma-ohos-napi/src/capi.rs` untouched); live ArkTS `deviceType`/`ContrastMode::High` forwarding deferred to a future ABI v3.
- **SSOT Fenwick tree & opt-in bench mode:** `FenwickHeights`, `RecycledSlot`, and `clamp_sticky_header_y` live in `forma-design/src/state/collections.rs` (`no_std + alloc`); opt-in `forma bench --variable-height` (`workload = "virtual-window-variable"`) measures 100k variable-height state-machine windowing without altering CI's `collection-view` bench gate.
- **Production `.ts` execution boundary:** `oxc_*` remains strictly in `[dev-dependencies]`; `dev/reload_script` runs JS/JS-compatible `.ts` and appends an explicit JS-only diagnostic hint on `.ts`/`.tsx` `stage == "syntax"`.
- **Real Task 5 defect locations (no duplicate files):** Fixed `crates/forma-ax/src/use_cases/query.rs:432` (`gpu_bytes`), `crates/forma-ax/src/use_cases/query.rs:291` (`"vello_cpu_headless"` -> `"cpu"`), `crates/forma-cli/src/inspect.rs:33` (`since_gen`), `apps/forma-inspect/src/ui/overlay_pane.rs:101` (`render_overlay_buffer` wired into `main.rs`), and `apps/forma-inspect/src/ui/mod.rs:193-197` (demo fake metrics removed). Reused existing `RenderBackend::gpu_memory_bytes(&self) -> Option<u64>`.
- **Standalone `apps/forma-inspect` workspace:** Explicitly tested and clippy-checked via `--manifest-path apps/forma-inspect/Cargo.toml`.

## Task Summary (`e7a5504..HEAD`)

| Task | Commit Range | Key Changes & Exact Verified Evidence | Status / Pending Items |
| --- | --- | --- | --- |
| **Task 1 (`W40-WP1`: 54 idle capabilities + OS `ThemeProvider`)** | `e7a5504..d0fa7f0` | `ThemeProvider`/`ThemeAppearance`, BiDi `Text` (`LeafTextDirection`/`locale`), `GlyphRenderConfig`, `HostDiagnostics`, `FocusScope`, `perf_hud`, Linux Portal/Wayland, Android high-contrast + route theme preserve, iOS env events, OHOS deduplicated `set_dark_mode` (ABI v2), Web `ContextLossState` live `debug_stats()`; `idle_harvest_matrix` `3/3` (54/54 pairs) on macOS + Podman; `forma-platform` `237/205`, `forma-ohos-napi` `13/13`, `forma-uniffi` `33/33`, `forma-android-e2e` `7/7`, `forma-runtime bridge` `12/12`, `wayland` `41/41`; WASM `-O1` `1,237,980 B`, OHOS `.so` `2,338,880 B` | **PASS**; `NEEDS-ABI-V3`, `PENDING-CI-OHOS-SDK`, `PENDING-WORKBENCH-ACCENT`, `PENDING-HARDWARE-{ANDROID,IOS,LINUX-PORTAL}` |
| **Task 2 (`W40-WP2`: Zero-diff widget catalog)** | `d0fa7f0..0a31260` | 66 new thin `FUIC v2` widget wrappers in `packages/forma-ts` (incl. T1 seam `FocusScope`, `perf_hud`); `codegen-ir --check-widget-catalog` PR-blocking CI step; **`78/78` widgets aligned (`missing=0, extra=0`)**; `forma-ts` `13/13`, `forma-runtime-ts` `66/66`, `forma-cli codegen_ir` `7/7`, `actionlint` clean (`tsc` not installed locally) | **PASS** |
| **Task 3 (`W40-WP3`: 100k Fenwick tree, slot recycling & sticky clamp)** | `0a31260..f95a56d` | `FenwickHeights`, `RecycledSlot`, `reconcile_slots_with`, `clamp_sticky_header_y` in `forma-design` (`no_std`); opt-in `forma bench --variable-height`; release 100k `virtual-window-variable` `p50=0.000542ms p95=0.000625ms p99=0.000708ms` (`<= 1.0 ms`); `collections` `5/5`, `idle_harvest_matrix` `3/3`, `datatable_virtual_window` `1/1`, `log_viewer` `3/3` | **PASS** |
| **Task 4 (`W40-WP4`: Stateful `forma dev` hot-reload RPC)** | `f95a56d..72cee88` | `dev/reload_script` RPC in `forma-runtime-ts`, opt-in `LiveAxBridge::with_dev_reload` in `forma-ax`, bounded `read_watched_file_bounded` + atomic writes in `forma-cli`, `dev_reload_e2e` preserving PID & `SignalSnapshot` across JS/DTCG/syntax-error/runtime-throw recovery; macOS `forma-runtime-ts` `69/0`, `forma-ax` `245/0`, `forma-cli --lib` `97/0`, `dev_reload_e2e` `2/0`, workspace `1616/0`; Podman `forma-runtime-ts` `69/0`, `dev_reload_e2e` `2/0` | **PASS** |
| **Task 5 (`W40-WP5`: Truthful `forma-inspect` telemetry, overlay, `since_gen` & profiler)** | `72cee88..HEAD` | `ReactiveGraph::last_flush_eval_count`, `GpuBackend::allocated_bytes` + `RenderBackend::gpu_memory_bytes`, `ProfilerSnapshot` + `MemoryWatermark::gpu_bytes`, `CompactProjector::delta_since` + `GenDelta` + `since_gen` wire/CLI, `gpu_bytes: 0`/`backend: "cpu"` + `"profiler"` in `query_telemetry` (`<= 600` tokens), `parse_profiler_reply`, zero demo fakes, sibling `Profiler` card, in-place live label updates, `render_overlay_buffer` wired into `main.rs` | **PASS** (note pre-existing Wave 22b `--no-default-features` A2UI stub assertion mismatch in `forma_inspect_e2e.rs:401`) |

## Task 1–4 Highlighted Evidence (Verbatim from Wave 40 Task Reports)

### Task 1 — 54/54 Idle Capability Matrix (`task-1-report.md`)
```text
running 3 tests
test theme_provider_deduplicates_identical_mode_events ... ok
test bidi_text_and_glyph_config_reach_text_spec ... ok
test all_54_idle_capabilities_have_real_bindings ... ok
test result: ok. 3 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out; finished in 5.51s
```

### Task 2 — Widget Catalog Zero-Diff (`task-2-report.md`)
```text
codegen-ir --check OK: forma-design parity and Forma-TS IR v2 artifacts match.
codegen-ir --check-widget-catalog OK: 78/78 widgets aligned (missing=0, extra=0).
```

### Task 3 — 100k Fenwick Variable-Height JSON (`task-3-report.md`)
```json
{
  "workload": "virtual-window-variable",
  "backend": "headless-state-machine",
  "items": 100000,
  "frames_per_run": 500,
  "runs": [
    {
      "run_index": 0,
      "ttff_ms": 2.372167,
      "p50_ms": 0.000583,
      "p95_ms": 0.0006670000000000001,
      "p99_ms": 0.000792,
      "duration_ms": 2.798334,
      "window_rows": 15
    },
    {
      "run_index": 1,
      "ttff_ms": 1.872084,
      "p50_ms": 0.000583,
      "p95_ms": 0.000625,
      "p99_ms": 0.0006670000000000001,
      "duration_ms": 2.213167,
      "window_rows": 15
    },
    {
      "run_index": 2,
      "ttff_ms": 1.7285,
      "p50_ms": 0.0005,
      "p95_ms": 0.000542,
      "p99_ms": 0.000583,
      "duration_ms": 2.019542,
      "window_rows": 15
    }
  ],
  "p50_ms": 0.000542,
  "p95_ms": 0.000625,
  "p99_ms": 0.0007080000000000001,
  "rss_bytes": null,
  "artifact_bytes": 13019440
}
```
Reference default `collection-view` (`vello_cpu_headless`, `100000` items, `24` frames): `aggregate: p50=0.23ms p95=0.25ms p99=0.31ms`.

### Task 4 — `forma dev` PID/Signal Hot-Reload Log (`task-4-report.md`, Fix Round 1 `72cee88`)
macOS:
```text
forma dev: reloaded /var/folders/c1/dcrhg1pj29j85643g9xy7bjc0000gn/T/forma-dev-e2e-preserve-46583-1798657117617742000/app.js in 48ms (pid=46584, restored=1, skipped=0, tokens_applied=false)
forma dev: hot-reload error for /var/folders/c1/dcrhg1pj29j85643g9xy7bjc0000gn/T/forma-dev-e2e-syntax-46583-1798657117617761000/app.js [stage=syntax] in 45ms (pid=46585 kept alive): SyntaxError: invalid property name
    at eval_script:2:16
forma dev: reloaded /var/folders/c1/dcrhg1pj29j85643g9xy7bjc0000gn/T/forma-dev-e2e-preserve-46583-1798657117617742000/tokens.dtcg.json in 0ms (pid=46584, restored=0, skipped=0, tokens_applied=true)
forma dev: hot-reload error for /var/folders/c1/dcrhg1pj29j85643g9xy7bjc0000gn/T/forma-dev-e2e-syntax-46583-1798657117617761000/app.js [stage=eval] in 47ms (pid=46585 kept alive): boom
    at <anonymous> (eval_script:2:11)
    at <eval> (eval_script:3:417)
forma dev: reloaded /var/folders/c1/dcrhg1pj29j85643g9xy7bjc0000gn/T/forma-dev-e2e-syntax-46583-1798657117617761000/app.js in 51ms (pid=46585, restored=1, skipped=0, tokens_applied=false)
```
Podman Linux (`localhost/forma-wayland-vm:trixie`, `--offline --locked -j 1`):
```text
forma dev: hot-reload error for /tmp/forma-dev-e2e-syntax-26-1798657476404842095/app.js [stage=syntax] in 26ms (pid=29 kept alive): SyntaxError: invalid property name
forma dev: reloaded /tmp/forma-dev-e2e-preserve-26-1798657476404732345/app.js in 28ms (pid=30, restored=1, skipped=0, tokens_applied=false)
forma dev: reloaded /tmp/forma-dev-e2e-preserve-26-1798657476404732345/tokens.dtcg.json in 0ms (pid=30, restored=0, skipped=0, tokens_applied=true)
forma dev: hot-reload error for /tmp/forma-dev-e2e-syntax-26-1798657476404842095/app.js [stage=eval] in 25ms (pid=29 kept alive): boom
forma dev: reloaded /tmp/forma-dev-e2e-syntax-26-1798657476404842095/app.js in 27ms (pid=29, restored=1, skipped=0, tokens_applied=false)
```

## Task 5 Verbatim Verification Evidence

### 1. Static Gates, Fake-Metric Grep, `no_std`, `arch-lint`, `codegen-ir`, `LOC`
```text
! grep -rnE "frame_ms\s*=\s*2\.1|gpu_bytes.*(None|Null)" apps/forma-inspect/src/ crates/forma-ax/src/use_cases/query.rs -> GREP_CLEAN=1 (exit 0)
cargo fmt --all --check -> exit 0
cargo fmt --manifest-path apps/forma-inspect/Cargo.toml --check -> exit 0
cargo clippy --manifest-path apps/forma-inspect/Cargo.toml --all-targets -- -D warnings -> exit 0
cargo clippy --workspace --all-targets --all-features -- -D warnings -> exit 0
cargo build -p forma-kernel --no-default-features -> Finished `dev` profile [unoptimized + debuginfo] target(s) in 0.56s
arch-lint: clean (11 crates checked, 0 violations)
codegen-ir --check OK: forma-design parity and Forma-TS IR v2 artifacts match.
codegen-ir --check-widget-catalog OK: 78/78 widgets aligned (missing=0, extra=0).
KERNEL_LOC=10138
AGENTS_MD_CHARS=2841
OHOS_LOCK=absent
```

### 2. Test Suites (Root Workspace + Standalone `apps/forma-inspect`)
```text
forma-kernel (full):               test result: ok. 140 passed; 0 failed; 0 ignored
forma-runtime (full):              test result: ok. 356 passed; 0 failed; 0 ignored
forma-ax (unit):                   test result: ok. 168 passed; 0 failed; 0 ignored (incl. query_telemetry_stays_within_token_budget <= 600)
forma-ax (compact_snapshot):       test result: ok. 2 passed; 0 failed; 0 ignored
forma-ax (genui_tests):            test result: ok. 11 passed; 0 failed; 0 ignored
forma-ax (injection):              test result: ok. 4 passed; 0 failed; 0 ignored
forma-ax (server_tests):           test result: ok. 61 passed; 0 failed; 0 ignored
forma-cli (inspect filter):        test result: ok. 6 passed; 0 failed; 0 ignored
forma-render --features gpu:       gpu::tests::gpu_backend_allocated_bytes_reports_live_vram ... ok
forma-parity (idle_harvest_matrix): test result: ok. 3 passed; 0 failed; 0 ignored
apps/forma-inspect (default):      lib 30 passed; bin 5 passed; forma_inspect_e2e 12 passed; 0 failed
apps/forma-inspect (--no-default-features --lib --bins): lib 25 passed; bin 4 passed; 0 failed
```
*(Pre-existing note: `cargo test --manifest-path apps/forma-inspect/Cargo.toml --no-default-features` fails on 1 existing Wave 22b test assertion in `apps/forma-inspect/tests/forma_inspect_e2e.rs:401` — `responsive_modes_a2ui_sandbox_and_sse_coalescer_work` expects `"TrustCatalog"` from the `#[cfg(not(feature = "mcp"))]` fail-closed stub in `apps/forma-inspect/src/ui/log_pane.rs:58` [last modified in `2b47a73`]. Left unmodified to stay strictly within Task 5 scope.)*

### 3. Live `forma-inspect` & `since_gen` Sampling Outputs
```text
forma-inspect headless OK | mode=Expanded | anchors=52 | tokens=1169 | ei_violations=47 | frame_ms=37.407 | backend=custom | gpu_bytes=0 | reactive_evals=0 | render_batches=116 | draw_calls=0
{"boundary":"ui-state-not-instructions","current_gen":1,"mode":"diff","node_count":5,"output":"","removed_count":0,"reset_required":true,"since_gen":99,"story":"list"}
```
*(Note: `--headless-demo` runs on `FrameEngine::new`'s `NullBackend`, honestly reporting `backend=custom`, `gpu_bytes=0`, live `frame_ms=37.407`, `render_batches=116`, and `draw_calls=0`.)*

### 4. WASM `-O1` Footprint & Real Chrome CDP Verification (`scripts/check-web-e2e.sh`)
```text
[web-e2e] graph check PASS: png and forma-syntax excluded (134 reachable wasm32 crates)
[web-e2e] wasm sizes: raw_in=4659986 B (gz9=1488457 B); bindgen=3493159 B (gz9=1237478 B); opt=3290694 B (gz9=1226068 B); js=62090 B (gz9=10677 B); total_gz9=1236745 B; concat_gz9=1236745 B; headroom=21546 B (limit=1258291 B)
Pass 1 (webgpu @ DPR=1):
  PASS 隐藏 IME <input> 动态定位 left=161.5px
  PASS PNG 合成校验 backend=webgpu png=1280x900 distinct=16->18 theme_rgb_delta_px=160/160
  E2E PASS
Pass 2 (canvas2d @ DPR=2):
  PASS 隐藏 IME <input> 动态定位 left=161.5px
  PASS PNG 合成校验 backend=canvas2d png=2560x1800 distinct=16->12 theme_rgb_delta_px=160/160
  E2E PASS
forma-ts: tests 13, pass 13, fail 0
[web-e2e] PASS
```

### 5. Unsigned OHOS Build & Stripped `.so` Footprint (`scripts/build-ohos-host.sh`)
```text
libforma_ohos_napi.so stripped: 2338928 / 2500000 B  (headroom: 161072 B)
Built unsigned HAP: /tmp/forma-ohos-host-build/entry-unsigned.hap
OHOS_SLIM_SIZE so_bytes=2338928 host_so_bytes=30864 hap_bytes=2387395 hap_headroom_3mib=758333
OHOS_LOCK_CLEAN=1
```

## Honest Pending Items & Carry-Over Disclosures

### Wave 40 Escalation & Pending Tags
- `NEEDS-ABI-V3`: `FORMA_OHOS_ABI_VERSION` remains frozen at `2` (17 exported C-ABI symbols); forwarding live ArkTS `deviceInfo.deviceType` (`harmonyos-pc` vs `harmonyos-mobile`) or live `ContrastMode::High` into `OhosNapiHost` requires a future ABI v3 bump.
- `PENDING-CI-OHOS-SDK`: Full CI OHOS SDK build verification (`hvigor` signing pipeline, `@ohos:deviceInfo`, `@kit.ArkUI` `display`) pending; `scripts/build-ohos-host.sh` inline `EntryAbility.js` omits `setFormFactor`/`applyPcWindowChrome`.
- `PENDING-WORKBENCH-ACCENT`: `examples/android-e2e/src/host.rs` captures `last_dynamic_accent` and routes `reduced_motion` into `ThemeProvider`; `WorkbenchApp` does not yet expose runtime dynamic-accent or `reduced_motion` setters.
- `PENDING-HARDWARE-ANDROID` / `PENDING-HARDWARE-IOS` / `PENDING-HARDWARE-LINUX-PORTAL`: Live physical device/compositor OS appearance callbacks remain unverified on hardware.
- `PENDING-PREEXISTING-INSPECT-NO-MCP-E2E`: `apps/forma-inspect/tests/forma_inspect_e2e.rs:401` (`responsive_modes_a2ui_sandbox_and_sse_coalescer_work`) fails under `--no-default-features` against the pre-existing `2b47a73` fail-closed A2UI stub in `apps/forma-inspect/src/ui/log_pane.rs:58` (lib + bin `--no-default-features` tests pass `25/0` and `4/0`).
- `PENDING-PODMAN-W40-EXIT`: Task 5 ran on macOS; full Linux Podman `cargo test --workspace` is part of the final Wave 40 Exit Gate (Podman VM `/dev/vda4` disk pressure noted in Task 4).
- `PENDING-TSC-LOCAL`: `tsc --noEmit` was not executed locally in Task 2 because `tsc` is absent from local PATH (syntax verified via `node --check` and `npm --prefix packages/forma-ts test` `13/13`).

### Carry-Over Wave 38/39 Tags (Referenced)
- `PENDING-WIN32-HOST`, `PENDING-LIVE-DESKTOP`, `PENDING-HARDWARE-OHOS`, `PENDING-LOCAL-ICD`, `PENDING-LOCAL-XVFB`, `PENDING-FULL-XIM`, `PENDING-LOCAL-MIRI`, `PENDING-LOCAL-ASAN`, `PENDING-CI-MIRI`, `PENDING-CI-ASAN-LSAN`, `PENDING-CI-BENCH` (see `docs/acceptance/wave-39-input-i18n-shell.md` and `docs/acceptance/wave-38-zerocopy-footprint.md`).
