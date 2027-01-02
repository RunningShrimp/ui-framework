# ADR-029: HarmonyOS `libforma_ohos_napi.so` Panic Containment Strategy (`B-abort` vs `panic = "unwind"`)

- **Status**: Accepted (Wave 50 Task 7, `SPEC-V6-03-R6`, `P2-5`)
- **Date**: 2027-01-02
- **Related**: [ADR-017](./ADR-017-CODE-IS-A-LIABILITY.md) · [ADR-018](./ADR-018-RADICAL-REFACTOR-AND-BOUNDARY-CONSOLIDATION.md) · [ADR-025](./ADR-025-V1-API-STABILITY-CONTRACT.md) · [ADR-026](./ADR-026-WEB-WASM-SLIM-RUNTIME-AND-FONT-PACK-BUDGET.md) · [SPEC-V6-03](../sdd/v6/SPEC-V6-03-HARMONYOS-PARITY-SCENEDIRECT-AND-MULTIWINDOW.md)
- **Enforcement**: [`scripts/build-ohos-host.sh`](../../scripts/build-ohos-host.sh) (`MAX_OHOS_NAPI_SO_BYTES=2500000`), [`bindings/forma-ohos-napi/Cargo.toml`](../../bindings/forma-ohos-napi/Cargo.toml), [`.github/workflows/ci.yml`](../../.github/workflows/ci.yml) (conditional `OHOS_NDK_HOME` check)

## Context (`P2-5`)

`bindings/forma-ohos-napi` exposes `39` C-ABI symbols (`2` safe `extern "C"` + `37` `unsafe extern "C"`) loaded via `dlopen`/`dlsym` by the HarmonyOS NEXT ArkTS/XComponent host (`examples/forma-ohos-host`). Prior audit item `P2-5` flagged a tension between:

1. **Unwind-based isolation**: `ReactiveGraph` and `ComputePool` use `std::panic::catch_unwind` internally on unwind targets to contain unexpected panics from third-party/transitive crates (`std`/OOM, `parley`, `vello_cpu`, etc.) without aborting the host process.
2. **Hard stripped `.so` ceiling (`<= 2,500,000 B`)**: `ADR-018:60` and `scripts/build-ohos-host.sh` enforce stripped `aarch64-unknown-linux-ohos` `libforma_ohos_napi.so <= 2,500,000 B`. In Wave 43 (`d70349c`), enabling `panic = "unwind"` produced `2,961,960 B` (`+461,960 B` over ceiling), forcing Branch B (`panic = "abort"` + `discard-eh.lds`, `2,376,664 B`).

During Wave 50, `bindings/forma-ohos-napi` expanded from `25` to `39` exported C-ABI symbols (multi-crease folds, dynamic DPI scale, back-press, axis, hover, multi-touch batch, image clipboard, UDMF validation, locale, IME cursor rect, A11y IPC action, PC window hooks, and `NodeContent` unmount). With the local DevEco Studio OpenHarmony SDK (`OHOS (dev) clang 15.0.4`, `rustc 1.99.1`), we re-measured both strategies and the full optional feature matrix on HEAD `d2332c9`.

## Decision

**Retain Branch B (`panic = "abort"` + `-C force-unwind-tables=no` + `discard-eh.lds`) for the default v6 `libforma_ohos_napi.so` release artifact**, because `panic = "unwind"` still exceeds the immutable `2,500,000 B` ceiling by **`+408,256 B`** (`2,908,256 B` stripped).

- Default `bindings/forma-ohos-napi/Cargo.toml` stays `default = []`, `opt-level = "z"`, `lto = "fat"`, `codegen-units = 1`, `strip = "symbols"`, `panic = "abort"` in both `[profile.release]` and `[profile.release-small]`.
- Because `panic = "unwind"` is **not** `<= 2,500,000 B`, we do **not** flip `Cargo.toml` to `panic = "unwind"` and do **not** re-introduce `catch_unwind` wrappers across `capi.rs`.
- Revisit this decision only when a fresh `aarch64-unknown-linux-ohos` stripped measurement proves `panic = "unwind"` (with `.eh_frame`, `.eh_frame_hdr`, and `.gcc_except_table` intact) fits `<= 2,500,000 B`.

## Empirical Measurements (Wave 43 vs Wave 50)

Toolchain on macOS arm64 host (Wave 50 Task 7, commit baseline `d2332c9`):

- `OHOS (dev) clang version 15.0.4 (llvm-project a359c65afa45153835502e07f65d5e89d8b6ea1b)`
- `sysroot`: `/Applications/DevEco-Studio.app/Contents/sdk/default/openharmony/native/sysroot`
- `rustc 1.99.1 (58cf8f9c3 2026-10-13)` / `cargo 1.99.1 (5f94df478 2026-08-27)`
- Build profile: `--profile release-small --lib --crate-type cdylib --target aarch64-unknown-linux-ohos --offline`, stripped with SDK `llvm-strip`.
- `panic = "unwind"` measured without modifying `Cargo.toml` via `CARGO_PROFILE_RELEASE_PANIC=unwind CARGO_PROFILE_RELEASE_SMALL_PANIC=unwind`, omitting `-C force-unwind-tables=no`, `-Wl,--no-eh-frame-hdr`, and `discard-eh.lds`.

### 1. Default `B-abort` vs `panic = "unwind"` Comparison

| Metric | Wave 43 `B-abort` (`ADR-018:60`) | Wave 43 `unwind` (`ADR-018:60`) | Wave 50 `B-abort` (`d2332c9`) | Wave 50 `unwind` (`d2332c9`) | Hard Ceiling |
| --- | ---: | ---: | ---: | ---: | ---: |
| **Stripped `libforma_ohos_napi.so`** | `2,376,664 B` | `2,961,960 B` | **`2,345,232 B`** | `2,908,256 B` | `2,500,000 B` |
| **Margin vs `2,500,000 B`** | `-123,336 B` (PASS) | `+461,960 B` (OVER) | **`-154,768 B` (PASS)** | `+408,256 B` (OVER) | — |
| **Delta `unwind − B-abort`** | — | `+585,296 B` | — | `+563,024 B` | — |
| **`.text`** | `1,793,032 B` | `1,859,884 B` | `1,755,248 B` (`0x1ac870`) | `1,817,604 B` (`0x1bbc04`) | — |
| **`.eh_frame`** | absent (`0 B`) | `364,268 B` | absent (`0 B`) | `351,724 B` (`0x055dec`) | — |
| **`.eh_frame_hdr`** | absent (`0 B`) | `97,388 B` | absent (`0 B`) | `93,900 B` (`0x016ecc`) | — |
| **`.gcc_except_table`** | absent (`0 B`) | `55,180 B` | absent (`0 B`) | present (not separately captured; see note) | — |
| **`.data` / `.bss`** | — | — | `3,496 B` / `2,893 B` | `3,496 B` / `2,893 B` | — |
| **`DT_NEEDED` / Flags** | `[libc.so]` (`BIND_NOW`) | `[libc.so]` (`BIND_NOW`) | `[libc.so]` (`BIND_NOW`, `NOW`) | `[libc.so]` (`BIND_NOW`, `NOW`) | — |
| **Exported `forma_ohos_*` symbols** | `25` | `25` | `39` (`2` safe + `37` unsafe) | `39` (`2` safe + `37` unsafe) | — |

> *Section-parsing note:* The `llvm-readelf -S -W` awk filter in the Wave 50 measurement command captured `.text`, `.eh_frame`, `.eh_frame_hdr`, `.data`, `.bss`, plus an unnamed wrapped column `SEC 9] size=0x028cf0` (`167,152 B`) unique to the `unwind` build and `SEC 8]` (`0x01bb80` vs `0x01bcd8`). The exact `.gcc_except_table` row name was not retained after temporary workspace cleanup, so only verified section sizes are recorded above.

### 2. Wave 50 Unsigned HAP Packaging (`scripts/build-ohos-host.sh --out /tmp/forma-ohos-wave50-build`)

| Artifact | Wave 43 | Wave 50 (`d2332c9`) | Notes |
| --- | ---: | ---: | --- |
| `libforma_ohos_napi.so` (stripped) | `2,376,664 B` | `2,345,232 B` | `-31,432 B` vs Wave 43 (`154,768 B` headroom below `2,500,000 B`) |
| `libforma_ohos_host.so` (stripped) | `35,376 B` | `166,560 B` | Includes per-window `HostState` table, `node_content_register`, IMEKit, A11y provider, Axis/Hover/multi-touch, full keymap; `-std=c++17 -nostdlib++ -Wall -Wextra -Werror` |
| `entry-unsigned.hap` | `2,431,235 B` | `2,539,119 B` | `hap_headroom_3mib = 606,609 B` (`3,145,728 − 2,539,119`) |

### 3. Optional Feature Matrix under `B-abort` (`d2332c9`)

| Feature Flag | Stripped `.so` | Delta vs `default` | vs `2,500,000 B` | `.text` | Status / Packaging Mode |
| --- | ---: | ---: | ---: | ---: | --- |
| `default = []` | **`2,345,232 B`** | `0 B` | `-154,768 B` | `1,755,248 B` | **PASS** — default shipping CPU-only runtime |
| `--features system-fonts` | `2,348,520 B` | `+3,288 B` | `-151,480 B` | `1,758,184 B` | **PASS** — opt-in fontique discovery (`default` uses `register_font_data`) |
| `--features latin-only` | `2,976,936 B` | `+631,704 B` | `+476,936 B` | `1,764,796 B` | **OVER** — external font-pack mode only |
| `--features cjk-lite` | `6,028,616 B` | `+3,683,384 B` | `+3,528,616 B` | `1,772,316 B` | **OVER** — external font-pack / opt-in mode only |
| `--features full-cjk` | `7,853,400 B` | `+5,508,168 B` | `+5,353,400 B` | `1,774,420 B` | **OVER** — NEVER enable in `default` |
| `--features gpu` | `2,345,088 B` | `-144 B` | `-154,912 B` | `1,755,068 B` | **COMPILES; LTO-stripped caveat** (see below) |

> **Important caveat on `--features gpu` (`2,345,088 B`):** `wgpu 29`, `vello 0.9`, `naga 29`, and `ash 0.38` compiled cleanly for `aarch64-unknown-linux-ohos`, but `bindings/forma-ohos-napi/src/{lib,capi}.rs` currently still instantiate `CpuBackend` and `HarmonySurfaceAdapter` without calling `HarmonyosSurface` / `GpuWindowBackend` / `present_vulkan_scene_direct`. Fat LTO therefore dead-code-eliminates `wgpu` from the final `.so`. This measurement **must not** be cited as proof that a live `OH_Vulkan` `SceneDirect` `.so` fits under `2,500,000 B`; once `lib.rs`/`capi.rs` wire live `OhosNativeWindow` `SceneDirect`, re-measure and keep GPU behind an opt-in artifact/budget ADR.

All 6 builds retained `DT_NEEDED = [libc.so]` (`BIND_NOW`, `NOW`) and `39` exported `forma_ohos_*` symbols.

## Safety Invariants Under `B-abort`

Retaining `panic = "abort"` is acceptable for v6 only while all of the following invariants hold:

1. **Zero panic / unwrap / expect in binding crate**: `bindings/forma-ohos-napi/Cargo.toml` enforces `clippy::unwrap_used = "deny"`, `clippy::expect_used = "deny"`, and `clippy::panic = "deny"`.
2. **Contained `unsafe` surface**: `bindings/forma-ohos-napi/src/lib.rs` enforces `#![deny(unsafe_code)]`. All raw-pointer FFI lives strictly in `bindings/forma-ohos-napi/src/capi.rs` (exempted by `forma-cli arch-lint`), with pointer null/alignment/length/UTF-8/finite-float checks before touching Rust state.
3. **Zero dead `catch_unwind` wrappers**: `capi.rs` contains zero `catch_unwind` / `AssertUnwindSafe` wrappers, avoiding misleading dead code that `panic = "abort"` compiles away.
4. **Frozen C-ABI error codes (`FORMA_OHOS_ABI_VERSION = 3`)**: All recoverable errors return explicit negative `i32`/`i64` codes: `-1` (`ERR_NULL_PTR`), `-2` (`ERR_INVALID_ARG`), `-3` (`ERR_BUFFER_TOO_SMALL`), `-4` (`ERR_RUNTIME`), `-5` (`ERR_OVERFLOW`), `-7` (`ERR_INVALID_UTF8`), and `-10` (`FORMA_OHOS_ERR_ABI_MISMATCH`). Code `-6` remains permanently retired (never reused); `-7` and `-10` are never renumbered.
5. **Honest residual risk**: Transitive dependencies (`std`/OOM, `parley`, `vello_cpu`, etc.) are not mathematically proven panic-free. An unexpected panic inside `release`/`release-small` cleanly aborts the process via `panic = "abort"` rather than causing undefined behavior by unwinding across `extern "C"`.

## Honest CI and Hardware Scope

- **Local macOS DevEco SDK**: Verified real cross-compilation of `libforma_ohos_napi.so`, `libforma_ohos_host.so`, `es2abc` (`scripts/build-ohos-host.sh`'s inline `EntryAbility.js`/`Index.js` stubs, not `EntryAbility.ets`), `restool`, and `entry-unsigned.hap` (`exit 0`).
- **`PENDING-CI-OHOS-SDK` (GitHub-hosted `ubuntu-latest`)**: `.github/workflows/ci.yml:321,375-435` runs `aarch64-unknown-linux-ohos` `cargo check` unconditionally and executes the `libforma_ohos_napi.so <= 2,500,000 B` cdylib gate when `OHOS_NDK_HOME` is present; GitHub-hosted `ubuntu-latest` lacks `OHOS_NDK_HOME`, so remote PR CI skips the `.so` byte check explicitly rather than proxying with a host `.so`.
- **`PENDING-HARDWARE-OHOS`**: No physical Mate 90 Pro (port `10002`) or MateBook Pro `2in1` (port `10003`) device or emulator boot was executed in Task 7. Runtime `OH_Vulkan` `VK_OHOS_surface` swapchain presentation, `IMEKit`/`AccessibilityProvider` IPC, `SYSTEM_FLOAT_WINDOW` permission behavior, and multi-window `XComponent` routing remain `PENDING-HARDWARE-OHOS`.

## Roadmap to Recover `panic = "unwind"` Under `<= 2,500,000 B`

Reclaiming the `408,256 B` overshoot of `panic = "unwind"` (`2,908,256 B` vs `2,500,000 B`, plus headroom) requires coordinated cuts in subsequent waves:

1. **External font packs (already enforced, keep invariant)**: Keep `latin-only` (`+631,704 B`), `cjk-lite` (`+3,683,384 B`), and `full-cjk` (`+5,508,168 B`) out of `default`; deliver fonts dynamically via `register_font_data` (matching `ADR-026` on Web).
2. **Decouple `vello_cpu` once `OH_Vulkan` `SceneDirect` ships on hardware**: Once physical HarmonyOS devices/runners promote `OH_Vulkan` `SceneDirect`, splitting `vello_cpu` out of the default CPU-fallback `.so` (or offering a `cpu-slim` vs `gpu` artifact split) can recover a large share of `.text` + `.eh_frame` because `vello_cpu`/`vello_common`/`fearless_simd` contribute a major fraction of the `1.76 MiB` `.text` footprint.
3. **Nightly `-Z build-std=std,panic_unwind` with `opt-level = "z"`**: Standard prebuilt `rust-std` for `aarch64-unknown-linux-ohos` is optimized for speed (`opt-level = 3`) and includes full formatting/backtrace machinery. Rebuilding `std` + `panic_unwind` from source with `-Z build-std=std,panic_unwind` and `opt-level = "z"` (paired with `optimize_for_size` / stripping unused backtrace symbolization while preserving real unwinding for `catch_unwind`) is expected to shrink both `.text` and `.eh_frame` substantially — validate empirically before adopting a nightly pin for OHOS release builds.
4. **C-ABI unwinding boundary test requirement**: Only after an `unwind` build measures `<= 2,500,000 B` stripped on `aarch64-unknown-linux-ohos` should a dedicated follow-up task re-enable `panic = "unwind"` in `bindings/forma-ohos-napi/Cargo.toml`, restore `catch_unwind` at `extern "C"` boundaries, and add a real cross-`extern "C"` panic-interception test.

## Consequences

- Default HarmonyOS `.so` stays **`2,345,232 B`** (`154,768 B` below `2,500,000 B`), improving **`-31,432 B`** over Wave 43 even while adding 14 new C-ABI exports.
- `entry-unsigned.hap` packages cleanly at **`2,539,119 B`** (`606,609 B` under `3 MiB`).
- No dead `catch_unwind` illusions exist; safety relies on `clippy` panic bans, strict boundary validation, and clean `abort` on unexpected transitive panics.
- Optional font/CJK builds (`latin-only`, `cjk-lite`, `full-cjk`) are empirically quantified and confirmed strictly opt-in / external-font-pack only.
