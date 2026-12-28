# Embedded Hardware Proof (`SPEC-V3-04` / Wave 15)

> **Policy**: Honest evidence only. Host simulation and Linux container test runs are recorded separately from physical board measurements. Every target without attached physical hardware is explicitly marked `pending-hardware`.

## 1. Baseline Delta Recorded at `9fc8df0`

| Spec Reference | Actual Repository State at `9fc8df0` | Wave 15 Action |
| --- | --- | --- |
| `crates/forma-render/src/embedded/` | Extracted to `packages/forma-render-embedded/src/` (`StripRenderer`, `FONT_5X7`) | Reused `StripRenderer` directly; added budget regression tests in `packages/forma-render-embedded/src/tests.rs` |
| `forma_render_embedded::font::BitmapFont` | Not yet present in `packages/forma-render-embedded/src/font.rs` | `forma bake-font` emits standalone `#![no_std]` Rust modules defining `BitmapFont` + `BakedBitmapFont` + `binary_search_by_key` |
| `forma-render --features embedded` | Feature removed when embedded crate split out | `.github/workflows/ci.yml` `embedded-bare-metal` targets `forma-render-embedded` alongside `forma-kernel`, `forma-layout`, `forma-design` |
| `packages/forma-render-embedded/Cargo.toml` | `forma-kernel` dep omits `default-features = false` (pulls `std`) | Flagged outside Wave 15 exclusive ownership; required before bare-metal `thumbv7em-none-eabihf` / `riscv32imac-unknown-none-elf` link succeeds |
| `DrmKmsPipeline` in `linux/fbdev.rs` | Absent at `9fc8df0` (only `FbdevSurface` and `EvdevDecoder` existed) | Added `DrmCardHandle` + `DumbBuffer` in `linux/ffi.rs` and safe `DrmDriverOps` / `DrmKmsCapability` / `DrmKmsPipeline` / `EmbeddedDisplayBackend` in `linux/fbdev.rs` |

## 2. Host & Linux Container Verification Results

| Check | Command | Result | Notes |
| --- | --- | --- | --- |
| DRM/KMS & `evdev` hot-plug unit tests (macOS) | `cargo test -p forma-platform linux` | **PASS** (11/11) | Tests `ATOMIC` -> legacy `PAGE_FLIP` latching, missing card -> `FbdevSurface` fallback, `ENODEV`/`EIO` detach, `>= 500 ms` rescan throttle, and preserved `TouchAxisCalibration` |
| Linux DRM/KMS UAPI struct/ioctl ABI + FFI compile (Podman `rust:1.99-trixie`) | `podman run --rm -v "$PWD:/work" -w /work docker.io/library/rust:1.99-trixie cargo test -p forma-platform --features fbdev linux` | **PASS** (12/12) | Verified exact sizes/ioctl codes against `/usr/include/drm/drm_mode.h` (`DrmModeCardRes=64`, `DrmModeAtomic=56`, `DrmModeFbCmd2=104`, `DRM_IOCTL_MODE_ATOMIC=0xc03864bc`, etc.) |
| `StripRenderer` RAM & throughput budgets (host) | `cargo test -p forma-render-embedded` | **PASS** (8/8) | `128x64` `Mono1Bpp` `strip_height=8` encoded strip = `128 B` (`<= 128 B`); `320x240` `Rgb565Le` `strip_height=10` encoded strip = `6,400 B` (`<= 8 KiB`); 60 full frames rendered in `0.37 s` debug (`> 160 FPS` host, `>= 30 FPS`) |
| `forma bake-font` CFF OTF + TTF | `cargo test -p forma-cli bake_font` | **PASS** (2/2) | Zero new dependencies; baked 199/199 glyphs from `NotoSansSC-Regular.otf` (`missing=0`), standalone `rustc --crate-type lib` `#![no_std]` compile + runtime probe passed |
| `forma-embedded-mcu` host smoke | `cargo run --manifest-path examples/forma-embedded-mcu/Cargo.toml` | **PASS** (host sim) | `strip=128B font_flash=7980B strips=8 flushed=1024B` |
| `forma-embedded-rpi` host smoke | `cargo run --manifest-path examples/forma-embedded-rpi/Cargo.toml` | **PASS** (host sim) | `mode=FbdevFallback font_flash=20086B strips=24 evdev=0 host_first_frame=10.24ms` (software fallback; not real RPi hardware) |

> **Note on `StripRenderer` internal scratch buffer**: `encoded_strip` meets `<= 128 B` (OLED `128x64`) and `<= 6,400 B` (RGB565 `320x240` 10-row). `StripRenderer` also allocates an internal `rgba_strip` (`width * strip_height * 4`, i.e., `12,800 B` for `320x240x10`) inside `packages/forma-render-embedded/src/raster.rs` (outside Wave 15 file ownership).

## 3. Baked CJK+Latin Font Flash Footprint (`NotoSansSC-Regular.otf`, 199 glyphs: 95 ASCII + 104 CJK)

Full source OTF size: `1,822,536 B` (`1.74 MiB`). Charset: `examples/forma-embedded-rpi/charset.txt`.

| Variant | Size | BPP | Glyphs | Missing | Table Bytes | Bitmap Bytes | Total Flash | Savings vs OTF |
| --- | --- | --- | --- | --- | --- | --- | --- | --- |
| `HMI_CJK_12_1BPP` | 12 px | 1 | 199/199 | 0 | 3,184 B | 3,313 B | **6,497 B** | 99.64% |
| `HMI_CJK_16` (MCU) | 16 px | 1 | 199/199 | 0 | 3,184 B | 4,796 B | **7,980 B** | 99.56% |
| `HMI_CJK_12_4BPP` | 12 px | 4 | 199/199 | 0 | 3,184 B | 9,955 B | **13,139 B** | 99.28% |
| `HMI_CJK_16` (RPi) | 16 px | 4 | 199/199 | 0 | 3,184 B | 16,902 B | **20,086 B** | 98.90% |

## 4. Bare-Metal Cross-Compilation Matrix

| Target | Toolchain Status (Local Host) | Build Command | Status |
| --- | --- | --- | --- |
| `thumbv7em-none-eabihf` | Not installed locally (`rustup target list --installed` omits it) | `cargo build --target thumbv7em-none-eabihf --release -p forma-kernel -p forma-layout -p forma-design --no-default-features` | `pending-hardware` / CI job wired in `.github/workflows/ci.yml` |
| `riscv32imac-unknown-none-elf` | Not installed locally (`rustup target list --installed` omits it) | `cargo build --target riscv32imac-unknown-none-elf --release -p forma-kernel -p forma-layout -p forma-design --no-default-features` | `pending-hardware` / CI job wired in `.github/workflows/ci.yml` |

## 5. Physical Board Cold-Boot & Frame-Rate Proof (`< 100 ms` Target)

| Board | Display / Input | Firmware / Git Commit | Build Command | Stripped Binary / Flash | Cold Boot to First Frame (`< 100 ms`) | Sustained FPS | Capture / Logic Analyzer Evidence | Status |
| --- | --- | --- | --- | --- | --- | --- | --- | --- |
| Raspberry Pi 4B / 5 (Linux DRM/KMS) | HDMI/DSI + USB/I2C Touch + Rotary `evdev` | `feat/wave15-embedded-drm-mcu` | `cargo build --release --manifest-path examples/forma-embedded-rpi/Cargo.toml` | `pending-hardware` | `pending-hardware` | `pending-hardware` | `pending-hardware` | `pending-hardware` |
| RP2350 (ARM Cortex-M33, `thumbv7em-none-eabihf`) | `128x64` SSD1306 OLED (SPI/I2C `Mono1Bpp`) | `feat/wave15-embedded-drm-mcu` | `cargo build --release --target thumbv7em-none-eabihf --manifest-path examples/forma-embedded-mcu/Cargo.toml` | `pending-hardware` | `pending-hardware` | `pending-hardware` | `pending-hardware` | `pending-hardware` |
| ESP32-S3 / RISC-V MCU (`riscv32imac-unknown-none-elf`) | `320x240` ST7789 SPI TFT (`Rgb565Le`) | `feat/wave15-embedded-drm-mcu` | `cargo build --release --target riscv32imac-unknown-none-elf --manifest-path examples/forma-embedded-mcu/Cargo.toml` | `pending-hardware` | `pending-hardware` | `pending-hardware` | `pending-hardware` | `pending-hardware` |

### How to Record Physical Hardware Proof

1. **Raspberry Pi**: Build `examples/forma-embedded-rpi` on-device or cross-compile for `aarch64-unknown-linux-gnu`. Record `power-on / process-exec -> first DRM VBlank flip-complete` timestamp using `clock_gettime(CLOCK_MONOTONIC)` and verify hot-unplugging `/dev/input/event*` recovers touch calibration without stalling frames.
2. **RP2350 / ESP32-S3**: First fix `packages/forma-render-embedded/Cargo.toml` to pass `default-features = false` to `forma-kernel`. Wire board HAL `DisplaySink` + linker script + `#[global_allocator]`, record `reset-vector -> first CS-low SPI flush complete` on a logic analyzer, and attach waveform PNG/CSV plus `rust-size` output here.
