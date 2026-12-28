# Wave 15: Embedded Phase E2 (DRM/KMS FFI, CJK Bitmap Font, Bare-Metal CI & Hardware Proof) Implementation Plan

> **For agentic workers:** REQUIRED SUB-SKILL: Use superpowers:subagent-driven-development (recommended) or superpowers:executing-plans to implement this plan task-by-task. Steps use checkbox (`- [ ]`) syntax for tracking.

**Goal:** Connect `DrmKmsPipeline` to real Linux DRM/KMS `ioctl`s with automatic legacy/fbdev fallback, add non-blocking `evdev` hot-plug recovery, ship `forma-cli bake-font` generating `no_std` CJK+Latin 12px/16px `BakedBitmapFont` tables, enforce `thumbv7em-none-eabihf` & `riscv32imac-unknown-none-elf` bare-metal CI gates, and deliver Raspberry Pi + RP2350/ESP32-S3 reference examples with an honest `< 100 ms` cold-boot proof template.

**Architecture:** `crates/forma-platform/src/linux/ffi.rs` isolates all raw `libc::ioctl`/`mmap`/`poll` DRM/KMS operations behind a safe `DrmCardHandle` wired into `fbdev.rs::DrmKmsPipeline`. A new `hotplug.rs` manages `evdev` attach/detach without blocking UI frames. `forma-cli bake-font` compiles offline TTF/OTF subsets directly into `no_std` Rust files implementing `forma_render::embedded::font::BitmapFont`. Core embedded crates keep `no_std + alloc` and `0 unsafe`.

**Tech Stack:** Rust 2024 (`rust-version = "1.92"`), POSIX `libc` (`ioctl`, `mmap`, `poll`), `ttf-parser 0.25` (CLI host tool only), `forma-render::embedded::DirectStripRenderer`, `thumbv7em-none-eabihf`, `riscv32imac-unknown-none-elf`, Podman `docker.io/library/rust:1.99-trixie`.

**Spec:** `docs/sdd/v3/SPEC-V3-04-EMBEDDED-PHASE-E2-DRMKMS-AND-MCU-HARDWARE.md` (with `docs/sdd/v3/TASK-CHARTER.md` and `docs/adr/ADR-022-EMBEDDED-LOW-RESOURCE-GRAPHICS.md`)

## Global Constraints

- Core `crates/` strictly locked at **11** (`ADR-018`); `forma-render/src/embedded/` MUST remain `0 unsafe` and `no_std + alloc`.
- Zero heap allocation inside `BakedBitmapFont` lookup or `DirectStripRenderer` pixel loops.
- Budgets: `128×64` Mono1bpp strip buffer `<= 128 B`; `320×240` RGB565 10-line strip `<= 8 KiB` (`6,400 B`) at `>= 30 FPS`; real hardware cold boot `< 100 ms`.
- Honest evidence rule: never fabricate hardware benchmarks when physical boards are unavailable; mark unrun items `pending-hardware`.
- `AGENTS.md` strictly `<= 3000` chars.

## Verified Baseline at 558a51a

- `DirectStripRenderer` (`crates/forma-render/src/embedded/raster.rs:603`) and `BitmapFont`/`BuiltinFont5x7` (`crates/forma-render/src/embedded/font.rs:230-342`) ALREADY landed. Do NOT rewrite them.
- `DrmKmsCapability`/`DrmKmsPipeline` (`crates/forma-platform/src/linux/fbdev.rs:615-793`) is pure-safe only; `linux/ffi.rs` has zero DRM/KMS `ioctl`s yet.
- `crates/forma-platform/src/linux/ffi.rs:788` `open_evdev` opens once without hot-plug recovery.
- `.github/workflows/ci.yml` has no bare-metal ARM/RISC-V compile gate yet.

## Review Focus

1. **Kernel DRM driver rejects `ATOMIC` commit or `/dev/dri/card0` is absent**: MUST degrade cleanly `ATOMIC` → legacy `PAGE_FLIP` → `FbdevSurface` with zero panic (pinned in Task 1).
2. **`evdev` USB/SPI rotary or touch disconnects mid-frame (`ENODEV`/`EIO`)**: MUST drop dead fd immediately without stalling UI frames and restore exact `TouchAxisCalibration` on replug (pinned in Task 2).
3. **Unmapped Unicode codepoint queried on `BakedBitmapFont`**: MUST return `None`/replacement box safely using `binary_search_by_key` without panicking or reading OOB (pinned in Task 3).
4. **Embedded strip renderer accidentally grows static/heap buffer past MCU budget**: automated test asserts `128×64` Mono1bpp `<= 128 B` and `320×240` RGB565 `<= 8 KiB` (pinned in Task 4).
5. **Bare-metal build accidentally pulls `std` or `unsafe` into `forma-kernel`/`forma-layout`/`forma-design`/`forma-render`**: CI fails on both `thumbv7em-none-eabihf` and `riscv32imac-unknown-none-elf` (pinned in Task 5).

## File Map

| Action | Path | Responsibility |
| --- | --- | --- |
| Modify | `crates/forma-platform/src/linux/ffi.rs` | `DrmCardHandle` with real `ioctl` (`GETRESOURCES`, `CREATE_DUMB`, `MAP_DUMB`, `ADDFB2`, `ATOMIC`/`PAGE_FLIP`, VBlank) |
| Modify | `crates/forma-platform/src/linux/fbdev.rs:615-793` | Wire `DrmKmsCapability::probe` & `EmbeddedDisplayBackend::open_best_effort` to `DrmCardHandle` w/ `FbdevSurface` fallback |
| Create | `crates/forma-platform/src/linux/hotplug.rs` | Non-blocking `EvdevHotplugManager` preserving `TouchAxisCalibration` |
| Modify | `crates/forma-platform/src/linux/mod.rs` | Export `hotplug` module |
| Create | `crates/forma-cli/src/bake_font.rs` | `forma bake-font` generating `no_std` `BakedBitmapFont` static Rust tables |
| Modify | `crates/forma-cli/src/lib.rs` | Register `bake-font` subcommand |
| Modify | `crates/forma-render/src/embedded/tests.rs` | Add `128×64` Mono1bpp `<= 128 B` & `320×240` RGB565 `<= 8 KiB` / `>= 30 FPS` tests |
| Modify | `.github/workflows/ci.yml` | Add `embedded-bare-metal` Job (`thumbv7em-none-eabihf`, `riscv32imac-unknown-none-elf`) |
| Create | `examples/forma-embedded-rpi/` | Raspberry Pi DRM/KMS + touch/rotary + CJK `HMI_CJK_16` demo |
| Create | `examples/forma-embedded-mcu/` | RP2350 / ESP32-S3 `no_std` `DirectStripRenderer` demo |
| Create | `docs/acceptance/EMBEDDED-HARDWARE-PROOF.md` | Reproducible hardware benchmark & cold-boot `< 100 ms` evidence log |

---

### Task 1: Real Linux DRM/KMS `ioctl` & Fallback Chain (`SPEC-V3-04-R1`)

**Files:**
- Modify: `crates/forma-platform/src/linux/ffi.rs`
- Modify: `crates/forma-platform/src/linux/fbdev.rs:615-793`
- Test: `crates/forma-platform/src/linux/fbdev.rs`

**Interfaces:**
- Consumes: `DrmMode`, `DrmAtomicCommit`, `DrmKmsPipeline`, `FbdevSurface`
- Produces: `pub struct DrmCardHandle`, `EmbeddedDisplayBackend::open_best_effort() -> Result<EmbeddedDisplayBackend, FormaError>`

- [ ] **Step 1: Write the failing tests**

Add `drm_kms_degrades_atomic_to_page_flip_and_missing_card_to_fbdev` using an injected driver-ops trait/stub testing `ENOTSUP` on `ATOMIC` and `ENOENT` on `/dev/dri/card0`.

- [ ] **Step 2: Run test to verify it fails**

Run: `cargo test -p forma-platform drm_kms_degrades_atomic_to_page_flip`
Expected: FAIL.

- [ ] **Step 3: Implement `DrmCardHandle` in `linux/ffi.rs` and fallback orchestration in `fbdev.rs`**

Isolate all `libc::ioctl`/`mmap`/`poll` inside `linux/ffi.rs` under `#[cfg(target_os = "linux")]` with `// SAFETY:` comments. Wire `DrmKmsCapability::probe()` to real card probing on Linux.

- [ ] **Step 4: Run tests to verify they pass**

Run: `cargo test -p forma-platform drm_kms` and verify in Linux Podman container.
Expected: PASS.

- [ ] **Step 5: Commit**

```bash
git add crates/forma-platform/src/linux/ffi.rs crates/forma-platform/src/linux/fbdev.rs
git commit -m "feat(embedded): wire real Linux DRM/KMS ioctl with legacy and fbdev fallback"
```

### Task 2: Non-Blocking `evdev` Hot-Plug Manager (`SPEC-V3-04-R2`)

**Files:**
- Create: `crates/forma-platform/src/linux/hotplug.rs`
- Modify: `crates/forma-platform/src/linux/mod.rs`
- Test: `crates/forma-platform/src/linux/hotplug.rs`

**Interfaces:**
- Consumes: `fbdev::{EvdevDecoder, TouchAxisCalibration}`, `ffi::open_evdev`
- Produces: `pub struct EvdevHotplugManager`, `poll_events(&mut self, now_ms: u64) -> Vec<PlatformEvent>`

- [ ] **Step 1: Write the failing test**

Add `evdev_hotplug_recovers_from_enodev_and_preserves_calibration` simulating read error `ENODEV`, confirming immediate fd drop and restored `TouchAxisCalibration` coordinates after re-attach on next scan interval (`>= 500 ms`).

- [ ] **Step 2: Run test to verify it fails**

Run: `cargo test -p forma-platform evdev_hotplug_recovers_from_enodev`
Expected: FAIL.

- [ ] **Step 3: Implement `EvdevHotplugManager` in `hotplug.rs`**

Use `O_NONBLOCK` reads and throttled `>= 500 ms` rescan interval so UI frames incur zero blocking I/O.

- [ ] **Step 4: Run tests to verify they pass**

Run: `cargo test -p forma-platform evdev_hotplug_recovers_from_enodev`
Expected: PASS.

- [ ] **Step 5: Commit**

```bash
git add crates/forma-platform/src/linux/hotplug.rs crates/forma-platform/src/linux/mod.rs
git commit -m "feat(embedded): add non-blocking evdev hot-plug recovery with calibration preservation"
```

### Task 3: Offline CJK+Latin `bake-font` CLI Generator (`SPEC-V3-04-R3`)

**Files:**
- Create: `crates/forma-cli/src/bake_font.rs`
- Modify: `crates/forma-cli/src/lib.rs`
- Test: `crates/forma-cli/src/bake_font.rs`

**Interfaces:**
- Consumes: `ttf-parser 0.25` (CLI host), `forma_render::embedded::font::BitmapFont`
- Produces: `forma bake-font --font <path> --charset <path> --size 12|16 --bpp 1|4 --name <IDENT> --out <file.rs>`

- [ ] **Step 1: Write the failing test**

Add `bake_font_generates_sorted_no_std_cjk_latin_table` asserting output contains `impl BitmapFont`, sorted unique codepoints (ASCII + 100 CJK chars), reports Flash byte total, and returns `None` for missing glyphs.

- [ ] **Step 2: Run test to verify it fails**

Run: `cargo test -p forma-cli bake_font_generates_sorted`
Expected: FAIL (`bake-font` not defined).

- [ ] **Step 3: Implement `bake_font.rs` and register subcommand in `lib.rs`**

Support `--bpp 1` (Mono1bpp OLED) and `--bpp 4` (grayscale TFT); use `binary_search_by_key` in emitted `BitmapFont::glyph` impl.

- [ ] **Step 4: Run tests to verify they pass**

Run: `cargo test -p forma-cli bake_font_generates_sorted`
Expected: PASS.

- [ ] **Step 5: Commit**

```bash
git add crates/forma-cli/src/bake_font.rs crates/forma-cli/src/lib.rs
git commit -m "feat(cli): add offline bake-font generator for no_std CJK bitmap subsets"
```

### Task 4: Verify `DirectStripRenderer` RAM & Throughput Budgets (`SPEC-V3-04-R3`)

**Files:**
- Modify: `crates/forma-render/src/embedded/tests.rs`

**Interfaces:**
- Consumes: `DirectStripRenderer`, `BitmapFont`
- Produces: automated regression gates for `<= 128 B` OLED and `<= 8 KiB` / `>= 30 FPS` RGB565

- [ ] **Step 1: Add budget assertion tests**

Add `mono1bpp_128x64_strip_buffer_fits_128_bytes` and `rgb565_320x240_10row_strip_fits_8kib_and_exceeds_30fps` (60 full frames timed, asserts `buffer.len() <= 6_400` and equivalent FPS `>= 30.0`).

- [ ] **Step 2: Run tests to verify budgets**

Run: `cargo test -p forma-render --no-default-features --features embedded`
Expected: PASS. Fix any buffer overhead in `raster.rs` if red.

- [ ] **Step 3: Commit**

```bash
git add crates/forma-render/src/embedded/tests.rs
git commit -m "test(embedded): pin OLED 128B and RGB565 8KiB/30FPS DirectStripRenderer budgets"
```

### Task 5: Bare-Metal ARM & RISC-V CI Gates (`SPEC-V3-04-R4`)

**Files:**
- Modify: `.github/workflows/ci.yml`

**Interfaces:**
- Consumes: `rustup` targets `thumbv7em-none-eabihf`, `riscv32imac-unknown-none-elf`
- Produces: `embedded-bare-metal` CI job checking 4 core crates + section size log

- [ ] **Step 1: Verify cross-compilation locally**

Run: `rustup target add thumbv7em-none-eabihf riscv32imac-unknown-none-elf` then `cargo build --target thumbv7em-none-eabihf -p forma-kernel -p forma-layout -p forma-design --no-default-features && cargo build --target thumbv7em-none-eabihf -p forma-render --no-default-features --features embedded` (and repeat for `riscv32imac-unknown-none-elf`).
Expected: Exit `0`, zero warnings.

- [ ] **Step 2: Add `embedded-bare-metal` job to `.github/workflows/ci.yml`**

Include both targets and print `.text`/`.rodata`/`.bss` summary if `rust-size`/`llvm-size` available.

- [ ] **Step 3: Commit**

```bash
git add .github/workflows/ci.yml
git commit -m "ci(embedded): add thumbv7em and riscv32imac bare-metal compile gates"
```

### Task 6: RPi & MCU Examples + Hardware Proof Package (`SPEC-V3-04-R5`)

**Files:**
- Create: `examples/forma-embedded-rpi/{Cargo.toml,src/main.rs}`
- Create: `examples/forma-embedded-mcu/{Cargo.toml,src/main.rs}`
- Create: `docs/acceptance/EMBEDDED-HARDWARE-PROOF.md`

**Interfaces:**
- Consumes: `EmbeddedDisplayBackend::open_best_effort`, `EvdevHotplugManager`, `bake-font` `HMI_CJK_16`, `DirectStripRenderer`
- Produces: buildable RPi & MCU demos and honest acceptance proof doc (`< 100 ms` cold boot or `pending-hardware`)

- [ ] **Step 1: Create `examples/forma-embedded-rpi/` and `examples/forma-embedded-mcu/`**

Place strictly outside `crates/` (`ADR-018`). Verify RPi demo compiles on Linux Podman and MCU demo passes `cargo check --target thumbv7em-none-eabihf`.

- [ ] **Step 2: Author `docs/acceptance/EMBEDDED-HARDWARE-PROOF.md`**

Record exact build commands, stripped binary/flash sizes, RAM strip budgets, and board measurement rows (`Raspberry Pi` & `RP2350/ESP32-S3` cold boot `< 100 ms`, explicitly marked `pending-hardware` until physical board logs are attached).

- [ ] **Step 3: Commit**

```bash
git add examples/forma-embedded-rpi examples/forma-embedded-mcu docs/acceptance/EMBEDDED-HARDWARE-PROOF.md
git commit -m "docs(embedded): add RPi/MCU demos and honest hardware proof package"
```

## Wave Exit Gate

- [ ] Run full dual-OS gate:
  - `cargo fmt --all --check && cargo clippy --workspace --all-targets --all-features -- -D warnings && cargo test --workspace`
  - Bare-metal `thumbv7em-none-eabihf` + `riscv32imac-unknown-none-elf` build exit `0`
  - `cargo run -q -p forma-cli -- arch-lint && cargo run -q -p forma-cli -- codegen-ir --check`
  - `podman run --rm -v "$PWD:/work" -w /work docker.io/library/rust:1.99-trixie cargo test --workspace`
  - `test $(wc -m < AGENTS.md) -le 3000`
