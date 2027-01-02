# Wave 52 Acceptance Gate Log (`SPEC-V6-05`)

- **Spec:** `docs/sdd/v6/SPEC-V6-05-LAYOUT-PERF-GOLDENS-TEXT-AND-PROTOCOLS.md`
- **Plan:** `docs/superpowers/plans/2026-12-31-wave-52-layout-perf-goldens-text-and-protocols.md`
- **Branch:** `feat/wave52-layout-perf-goldens-text-and-protocols`
- **Base Commit:** `afce902` (`dev`, synced with `origin/dev`; `main` @ `a89fcfe`)
- **Code HEAD:** `cabd16b` (18 commits on top of `afce902`; this gate-log commit is docs-only on top of `cabd16b`)
  - Task 1 (`R1`, `AC1`, `AC2`): `2590daa`, `5944e63` (`ADR-027` reconciliation, `no_std` sparse `style_overrides` eliminating full `StyleTable` clone, `invalidate_text_resettle_ancestors`, `EditorRollbackSnapshot` + `#[must_use]` LIFO `StateStoreCheckpoint`)
  - Task 2 (`R2`, `AC3`): `8e94769`, `a3740a6`, `4942e43` (`VirtualWindowState::sticky_header_y` visual pinning in `forma-rust-dsl`, `createVirtualHeightIndex` 1-indexed Fenwick tree + `filteredHeightIndexCache` with element-wise `origIndices` validation in `packages/forma-ts/src/forma.js`)
  - Task 3 (`R1`, `R2`, `AC4`): `a171f5a`, `09ce93a` (`ADR-018` target-gated `forma-cli -> forma-platform` macOS/Windows addendum + `arch_lint.rs`, macOS `mach task_info` & Windows `K32GetProcessMemoryInfo` RSS, real 100k `--variable-height` `vello_cpu_headless` bench + peak `window_rows` gate, `ShapeCache` read-hit LRU promotion, non-atlas parity test)
  - Task 4 (`R3`, `R4`, `AC5`, `AC6`, `AC7`): `7f77e03`, `417167b` (`GlyphCacheKey` `direction`/`locale` aligned via `resolve_effective_locale`, `wasm32` BiDi `CaretAffinity` enabled + standalone `bidi_text_probe.rs`, `apply_display_subpixel_order` wired in `ScaledCpuBackend` & `forma-platform`, Web `extract_route_from_parts` root query+hash preservation, idempotent `RouteSubscription`, `ResizeObserver` + `matchMedia` re-arming)
  - Task 5 (`R4`, `AC8`): `1693764`, `7059306`, `b877407` (X11 bounded inbound `INCR` with `drain_stale_property_events` barrier, XIM `setlocale(LC_CTYPE, "")` + `XIMPreeditCallbacks` with `CallbackCtxPtr`, `open_popup` + `active_pointer_grab` + `begin_interactive_resize`, RandR per-monitor DPI with `i64` bounds)
  - Task 6 (`R4`, `AC8`): `de93807`, `e928ad9` (Wayland `wp_viewporter` with `checked_viewport_source` + `clip_radius > 0` `CapabilityDenied`, `wl_output.mode` mHz→Hz `VsyncScheduler`, `zwp_text_input_v3` `DeleteSurroundingText` + bounded `VecDeque` cap 256, AT-SPI2 `Socket.Embed` + `is_valid_peer_bus_name` + `read_reply_for_serial_with_dispatch`)
  - Task 7 (`R5`, `AC9`): `84ebe8f`, `c25a4fc`, `007d911` (`load_manifest_for_check` strict v2 gate, `android-emu.arch="arm64-v8a"`, `check-android-run.sh` `e2e_safe_area` wait/validation, `check-ios-sim.sh` + Swift 6 `SendingRisksDataRace` fix, native Xcode iOS Simulator baseline `ios-sim/sim/default` with truthful `renderer: "vello_cpu-sim"`)
  - Final Fix Wave (`9a001c61` review → `cabd16b`, scoped re-review `40ed167d` clean): `codegen_ir.rs` `TS_RUNTIME_EXPORTS` (`createVirtualHeightIndex`) & `TS_INTERNAL_KEYS` (`_filteredHeightBuildCount`), `macos/ffi.rs` `// SAFETY:` on `unsafe extern "C"` + `read_non_negative_i64_pair` signed `int64_t` decode, `VsyncScheduler::set_refresh_hz` `.max(1)` clamp
- **Host OS / Toolchain:** macOS arm64, `rustc 1.99.1 (58cf8f9c3 2026-10-13)`
- **Linux Container:** `localhost/forma-wayland-vm:trixie` (`rustc 1.99.1 (58cf8f9c3 2026-10-13)`, `--offline --locked -j 1`, `CARGO_INCREMENTAL=0`, named volumes `forma-cc-registry` + `forma-linux-target`; image includes `weston` 14.0.2, lacks `rustfmt`, `clippy-driver`, `xvfb-run`, `Xvfb`, `dbus-run-session`, `dbus-daemon`)

## Hard Boundary Verification

| Invariant | Limit / Rule | Measured Value at `cabd16b` | Status |
| --- | --- | --- | --- |
| `AGENTS.md` size | `<= 3,000` chars | `2,841` chars | PASS |
| `crates/forma-kernel` LOC | `< 15,000` LOC | `11,693` LOC | PASS |
| `Cargo.lock` & `crates/forma-kernel` diff vs `afce902` | Unchanged | `git diff --quiet afce902 -- Cargo.lock crates/forma-kernel` exit `0` | PASS |
| Core crate count & `arch-lint` | `11` crates, 0 violations | `arch-lint: clean (11 crates checked, 0 violations)` | PASS |
| New external Cargo/npm deps | `0` | `0` (`windows-sys` only enabled existing `Win32_System_ProcessStatus`) | PASS |
| `no_std` builds | `forma-kernel`, `forma-layout`, `forma-design` | All 3 pass `--no-default-features` | PASS |
| Bindings lockfiles | `forma-uniffi/Cargo.lock` kept; `forma-ohos-napi/Cargo.lock` absent | `forma-uniffi --locked` PASS (`UNIFFI_LOCK_PRESENT=true`); `forma-ohos-napi` PASS (generated lock removed, absent in tree) | PASS |

## `SPEC-V6-05` AC1–AC10 Verification Table

| AC | Audit IDs | Criterion | Verification Command / Source | Measured Result at `cabd16b` | Status |
| --- | --- | --- | --- | --- | --- |
| **AC1** | `P1-4` | Zero full `StyleTable` clone, partial text-resettle invalidation, `ADR-027` `composite_layout_cap()` reconciliation | `cargo test --workspace` (incl. `forma-runtime` `style_table_no_full_clone`, `text_resettle_partial_invalidation`, `composite_layout_cap`) | Covered & green in macOS (`62 suites, 1891 passed, 0 failed, 3 ignored`) and Podman Linux (`62 suites, 1845 passed, 0 failed, 3 ignored`); `ADR-027` committed | `CLOSED_LOCAL` |
| **AC2** | `P1-4` | `apply_bytes_rollback_safe_restores_editor_and_state_store` restores caret, selection, affinity, and `NodeStateStore` | `cargo test --workspace` (`forma-runtime`) | Covered & green in both macOS & Podman Linux workspace suites (`0 failed`) | `CLOSED_LOCAL` |
| **AC3** | `FG-10`, `FG-11` | `sticky_header_offset_applied` in `forma-rust-dsl`; `DataTable`/`LogViewer` variable `rowHeights` + cached Fenwick index in `forma-ts` | `cargo test --workspace` + `npm --prefix packages/forma-ts test` (`check-web-e2e.sh` 6/6) | Rust suite green dual-OS; `forma-ts`: `tests 21, pass 21, fail 0, duration_ms 82.68` | `CLOSED_LOCAL` |
| **AC4** | `P1-4`, `IC-07`, `PG-10` | Real 100k `--variable-height` render bench (`backend != "headless-state-machine"`, bounded `window_rows`); Linux `collection-view` `peak_rss <= 48 MiB`, `rss <= 20 MiB`; macOS/Windows `peak_resident_bytes()` | `forma bench --check --json --items 100000 --frames 500 [--variable-height]` (macOS & Podman Linux) + `x86_64-pc-windows-gnu --tests` | **Podman Linux**: `collection-view` `vello_cpu_headless`, `window_rows=17`, `rss=peak=15,880,192 B` (`15.14 MiB`); `--variable-height` `vello_cpu_headless`, `window_rows=19`, `rss=peak=20,107,264 B` (`19.18 MiB`). **macOS**: `collection-view` `window_rows=17`, `rss=10,551,800 B`, `peak=10,650,104 B`; `--variable-height` `window_rows=19`, `rss=16,171,536 B`, `peak=16,187,920 B`. Windows target check PASS (runtime host check deferred — see `BLOCKED_EXTERNAL`). | `CLOSED_LOCAL` (macOS + Linux; Windows runtime `BLOCKED_EXTERNAL`) |
| **AC5** | `P1-5`, `PG-06` | `GlyphCacheKey` `direction`/`locale`; `wasm32` BiDi `CaretAffinity` enabled; `check-web-e2e.sh` green with `full_demo.total_gz9 <= 1,228,800 B` and `web_slim.total_gz9 <= 1,192,755 B` | `cargo check -p forma-runtime --target wasm32-unknown-unknown && bash scripts/check-web-e2e.sh && jq ... target/wasm-size-report.json` | `wasm32` check PASS; `check-web-e2e.sh` 6/6 PASS (`webgpu` pass 1, `atomics-ring` COOP/COEP pass 1b, `canvas2d` DPR=2 pass 2, `forma-ts` 21/21); `embedded_fonts_in_wasm=false`; `web_slim.total_gz9=426,568 B` (`+766,187 B` headroom); `full_demo.total_gz9=1,228,677 B` (`+123 B` vs `1,228,800 B`; `+29,614 B / 28.92 KiB` vs ADR-026 ceiling `1,258,291 B`); `jq -e` returned `true` | `CLOSED_LOCAL` |
| **AC6** | `IC-02` | `set_subpixel_order` wired in `forma-platform` and parity tested in `forma-render` | `grep -rn "set_subpixel_order" crates/forma-platform/` + `cargo test --workspace` | `1` production hit: `crates/forma-platform/src/common/mod.rs:321: backend.set_subpixel_order(info.order);`; `forma-render` suite green dual-OS | `CLOSED_LOCAL` |
| **AC7** | `P1-5`, `PG-07` | Web route root query+hash retention, `RouteSubscription` unsubscribe, `ResizeObserver` + `matchMedia` DPR re-arming | `cargo check -p forma-platform --target wasm32-unknown-unknown` + `cargo test --workspace` | `wasm32` check PASS; `forma-platform` tests green dual-OS | `CLOSED_LOCAL` |
| **AC8** | `FG-12`, `PG-04`, `PG-08` | X11 (`INCR`, XIM preedit callbacks, popup/resize, RandR DPI), Wayland (`wp_viewporter`, `wl_output` Hz, `text_input_v3`), AT-SPI2 (`Socket.Embed`) | Podman Linux `cargo test -p forma-platform --features linux-x11,linux-wayland,linux-atspi --offline --locked -j 1 -- <8 tests>` + headless Weston 14.0.2 | **8/8 passed** (`0 failed, 0 ignored, 0.51s`); headless Weston 14.0.2 live tests **2/2 passed** (`wayland_weston_subsurface_mount_position_z_order_destroy` + `wayland_live_compositor_shm_roundtrip_when_display_available`). Live `xvfb-run` & `dbus-run-session` (`FORMA_REQUIRE_LIVE_ATSPI=1`) await Linux CI (`BLOCKED_EXTERNAL`). | `CLOSED_LOCAL` (mock X11/D-Bus + live Weston; live Xvfb/AT-SPI2 `BLOCKED_EXTERNAL`) |
| **AC9** | `P1-1`, `PG-10` | Manifest v2 strict check, `android-emu.arch="arm64-v8a"`, non-OHOS golden matrix (`51` total) | `cargo run --release -p forma-cli -- capture --check --backends cpu,gpu --platform macos-aarch64` + `tests/goldens/manifest.json` audit | `schema_version=2`, `total_entries=75`, `android-emu.arch="arm64-v8a"`; `macos-aarch64` **12/12 PASS** (CPU 6/6 `max_diff=0, ssim=1.0`; GPU 5/6 `max_diff=0, ssim=1.0`, `gpu/default` `max_diff=1, ssim=0.99999996`); `ios-sim/sim/default` natively captured via Xcode iOS Simulator (`320x240`, `renderer="vello_cpu-sim"`, `sha256=50f610b54a776dc81621063d57b5139b065b103a8506b577176da3a25e04de20`, `max_channel_diff=0`, `ssim=1.0`); `web-chromium` **1/1** verified. `verified_non_ohos=14`, **`pending_non_ohos=37`** (`windows-x64` 12, `linux-wayland` 12, `linux-x11` 12, `android-emu` 1) honestly `PENDING-CI-REMOTE` due to GitHub billing lock; `pending_ohos=24` out of scope. | `PARTIAL / BLOCKED_EXTERNAL` (`14/51` verified; `37/51` blocked by GitHub billing lock) |
| **AC10** | Exit Gate | Full dual-OS workspace gate, `codegen-ir`, `actionlint`, `shellcheck`, `no_std`, `arch-lint` | macOS + Podman Linux full gate commands | **macOS**: `fmt` PASS, `clippy --all-targets --all-features -- -D warnings` PASS, `62 suites, 1891 passed, 0 failed, 3 ignored`, `codegen-ir --check` OK, `codegen-ir --check-widget-catalog` `79/79` aligned (`missing=0, extra=0, stubs=0`), `arch-lint` clean (`11` crates), `no_std` 3/3 PASS, `actionlint` PASS, `shellcheck` PASS. **Podman Linux**: `62 suites, 1845 passed, 0 failed, 3 ignored`, `forma-render --features gpu` PASS, `arch-lint` clean (`11` crates). | `CLOSED_LOCAL` |

## Cross-OS Benchmark Comparison (`100,000` items, `500` frames, `3` runs)

| Platform | Workload | Backend | `window_rows` | `cold_ttff_ms` | `p50_ms` | `p95_ms` | `p99_ms` | `rss_bytes` | `peak_rss_bytes` |
| --- | --- | --- | ---: | ---: | ---: | ---: | ---: | ---: | ---: |
| macOS arm64 | `collection-view` | `vello_cpu_headless` | `17` | `29.41` | `0.42` | `0.45` | `0.52` | `10,551,800` (`10.06 MiB`) | `10,650,104` (`10.16 MiB`) |
| macOS arm64 | `virtual-window-variable` | `vello_cpu_headless` | `19` | `30.41` | `0.51` | `0.55` | `0.59` | `16,171,536` (`15.42 MiB`) | `16,187,920` (`15.44 MiB`) |
| Podman Linux | `collection-view` | `vello_cpu_headless` | `17` | `27.36` | `2.81` | `3.61` | `5.36` | `15,880,192` (`15.14 MiB`) | `15,880,192` (`15.14 MiB`) |
| Podman Linux | `virtual-window-variable` | `vello_cpu_headless` | `19` | `14.97` | `3.18` | `3.52` | `4.77` | `20,107,264` (`19.18 MiB`) | `20,107,264` (`19.18 MiB`) |

> Linux `collection-view` `peak_rss_bytes` dropped from `78.7 MiB` baseline (`SPEC-V6-05` §1) to `15.14 MiB` (`-80.8%`), well below the `48 MiB` (`50,331,648 B`) ceiling.

## `target/wasm-size-report.json` Summary (`"commit": "cabd16b"`)

| Target | `opt_wasm_bytes` | `opt_wasm_gz9` | `js_glue_gz9` | `total_gz9` | Ceiling | Headroom |
| --- | ---: | ---: | ---: | ---: | ---: | ---: |
| `web_slim` | `1,089,911` | `419,096` | `7,472` | `426,568` | `1,192,755` | `+766,187 B` |
| `full_demo` | `3,165,662` | `1,217,769` | `10,908` | `1,228,677` | `1,228,800` (internal) / `1,258,291` (ADR-026) | `+123 B` (internal) / `+29,614 B` (`28.92 KiB` ADR-026) |

## `BLOCKED_EXTERNAL` Ledger (Honest Deferrals — Zero Local Fabrication)

1. **GitHub Actions billing lock (`37/51` non-OHOS remote golden baselines `PENDING-CI-REMOTE`)**
   - **Evidence:** Workflow dispatch run [`53288769107`](https://github.com/RunningShrimp/ui-framework/actions/runs/53288769107) (`platform-matrix.yml`, `update_goldens=true`) remained `queued` with `check_runs: []`; prior completed run `52690502582` (`2026-12-30T05:55:43Z`) failed with `steps: []` and check-run annotation: `"The job was not started because your account is locked due to a billing issue."`
   - **Blocked entries (`37`):** `windows-x64` (`12`), `linux-wayland` (`12`), `linux-x11` (`12`), `android-emu` (`1`).
   - **Verified non-OHOS entries (`14`):** `macos-aarch64` (`12`), `web-chromium` (`1`), `ios-sim` (`1`, natively captured on Apple Silicon Xcode iOS Simulator, `renderer: "vello_cpu-sim"`, `sha256: 50f610b54a776dc81621063d57b5139b065b103a8506b577176da3a25e04de20`).
   - **Exact post-unlock rerun command:**
     ```bash
     gh workflow run platform-matrix.yml --ref feat/wave52-layout-perf-goldens-text-and-protocols -f update_goldens=true
     # Download uploaded golden artifacts, verify SHA-256 & manifest schema_version=2, then run:
     python3 -c 'import json; m=json.load(open("tests/goldens/manifest.json")); assert m["schema_version"]==2; assert m["platforms"]["android-emu"]["arch"]=="arm64-v8a"; ohos={"harmonyos-pc","harmonyos-mobile"}; assert sum(1 for v in m["entries"].values() if v.get("platform") not in ohos and v.get("status")=="PENDING-CI-REMOTE")==0'
     ```
2. **Linux CI live `xvfb-run` & `dbus-run-session` (`FORMA_REQUIRE_LIVE_ATSPI=1`)**
   - **Reason:** Local Podman image `localhost/forma-wayland-vm:trixie` contains `weston` 14.0.2 (2/2 live Weston tests passed), but omits `xvfb-run`, `Xvfb`, `dbus-run-session`, and `dbus-daemon`. Protocol paths are covered locally by pure-Rust mock X11/D-Bus tests (`8/8` passed).
   - **Exact post-unlock CI check:**
     ```bash
     xvfb-run -a dbus-run-session -- env FORMA_REQUIRE_LIVE_ATSPI=1 \
       cargo test -p forma-platform --features linux-x11,linux-wayland,linux-atspi -- \
       x11_clipboard_inbound_incr x11_xim_preedit_callbacks x11_popup_and_resize x11_randr_per_monitor_dpi atspi_socket_embed_registers
     ```
3. **Windows host runtime RSS (`K32GetProcessMemoryInfo`)**
   - **Reason:** Cross-compilation verified via `cargo check -p forma-platform --target x86_64-pc-windows-gnu --tests`; native Windows execution of `bench::peak_resident_bytes()` awaits unlocked Windows CI runner.
   - **Exact post-unlock CI check:**
     ```powershell
     cargo test -p forma-cli -- peak_resident_bytes
     cargo run --release -p forma-cli -- bench --check --json --items 100000 --frames 500 --variable-height
     ```
4. **HarmonyOS golden entries (`24` `PENDING-CI-REMOTE`)**
   - `harmonyos-pc` (`12`) and `harmonyos-mobile` (`12`) are explicitly out of scope for Wave 52 per `SPEC-V6-05` §5 and tracked separately under `SPEC-V6-03-R5` / `W50-T6`.
