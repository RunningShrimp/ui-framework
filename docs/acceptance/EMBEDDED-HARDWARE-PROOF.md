# Embedded Hardware Proof (`SPEC-V3-04` / Wave 15)

> **Policy**: Honest evidence only. Host simulation and Linux container test runs are recorded separately from physical board measurements. Every target without attached physical hardware is explicitly marked `pending-hardware`.

## 1. Baseline Delta Recorded at `9fc8df0`

| Spec Reference | Actual Repository State at `9fc8df0` | Wave 15 Action |
| --- | --- | --- |
| `crates/forma-render/src/embedded/` | Extracted to `packages/forma-render-embedded/src/` (`StripRenderer`, `FONT_5X7`) | Reused `StripRenderer` directly; added budget regression tests in `packages/forma-render-embedded/src/tests.rs` |
| `forma_render_embedded::font::BitmapFont` | Not yet present in `packages/forma-render-embedded/src/font.rs` | `forma bake-font` emits standalone `#![no_std]` Rust modules defining `BitmapFont` + `BakedBitmapFont` + `binary_search_by_key` |
| `forma-render --features embedded` | Feature removed when embedded crate split out | `.github/workflows/ci.yml` `embedded-bare-metal` targets `forma-render-embedded` alongside `forma-kernel`, `forma-layout`, `forma-design` |
| `packages/forma-render-embedded/Cargo.toml` | Previously omitted `default-features = false` on `forma-kernel` (pulled `std`) | Fixed in Fix Round 1: `forma-kernel` now uses `default-features = false` with optional `std = ["forma-kernel/std"]`; `cargo build -p forma-render-embedded --no-default-features` passes |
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

> Local toolchain: Rust `1.99.1` with both `thumbv7em-none-eabihf` and `riscv32imac-unknown-none-elf` targets installed.

| Target | Toolchain Status (Local Host) | Build Command | Status |
| --- | --- | --- | --- |
| `thumbv7em-none-eabihf` | Installed locally (Rust `1.99.1`) | `cargo build --target thumbv7em-none-eabihf --release -p forma-kernel -p forma-layout -p forma-design --no-default-features` + `cargo build --target thumbv7em-none-eabihf --release --manifest-path packages/forma-render-embedded/Cargo.toml --no-default-features` | **PASS (local cross-build)** |
| `riscv32imac-unknown-none-elf` | Installed locally (Rust `1.99.1`) | `cargo build --target riscv32imac-unknown-none-elf --release -p forma-kernel -p forma-layout -p forma-design --no-default-features` + `cargo build --target riscv32imac-unknown-none-elf --release --manifest-path packages/forma-render-embedded/Cargo.toml --no-default-features` | **PASS (local cross-build)** |

## VM & QEMU Emulation Verification (Non-Physical Hardware)

> **Evidence boundary**: All measurements in this section come from virtual machines, kernel virtual devices (`vkms` / `uinput`), containers, QEMU bare-metal emulation, or local CLI dry-runs. They do **not** replace physical board proof in Section 5 (`pending-hardware`) or HarmonyOS DevEco signing (`pending-sdk`). See [VM-AND-EMULATOR-SOLUTIONS.md](./VM-AND-EMULATOR-SOLUTIONS.md) for the Apple Silicon (`arm64`) VM and emulator roadmap covering all 5 `pending-hardware` / `pending-sdk` targets.

| Surface | Environment | Measured Result | Notes / Known Gaps |
| --- | --- | --- | --- |
| Linux DRM/KMS (`vkms`) | Linux `7.2.7` (`podman-machine-default`, Fedora 44 AppleHV VM, `/dev/dri/card0`) | **PASS** (`VKMS_DRM_OK`): `EmbeddedDisplayBackend::open_best_effort()` negotiated real **`mode=Atomic`** (`DRM_IOCTL_MODE_ATOMIC`) at `1024x768`, `open_ms=16.44`, frames `seq=16219..16221` at `14.63 / 16.55 / 16.23 ms` (~60 Hz); `examples/forma-embedded-rpi` (`--release`, `e96e0fe`) exited `0`: `forma-embedded-rpi: mode=Atomic dims=1024x768 font_flash=20086B strips=48 evdev=0 host_first_frame=32.84ms` | Linux `rust:1.99-trixie` `cargo test -p forma-platform --features fbdev linux -j 2`: `18 passed; 0 failed; 0 ignored; 59 filtered out` (`0.00s`); physical Raspberry Pi HDMI VBlank and cold boot remain `pending-hardware` |
| Linux `/dev/uinput` Virtual Touchscreen Hot-Plug | Linux `7.2.7` (`EvdevHotplugManager::new_linux`) | **PASS** (`HOTPLUG_OK events=2`): auto-attached kernel `event1` (`t_ms=1048 attached=1`), decoded calibrated `Down`/`Up` at `(512.12506, 384.09378)` from raw `(2048, 2048)` mapped to `1024x768`, detached on kernel `ENODEV` (`t_ms=2258 attached=0`), re-attached second virtual touchscreen preserving `TouchAxisCalibration` (`t_ms=3610 attached=1`) | Virtual `/dev/uinput` device; physical USB/I2C touch panels remain `pending-hardware` |
| Headless Wayland (`weston`) | `localhost/forma-wayland-vm:trixie`, `weston 14.0.2-1` | **PASS** (`3/3` Wayland tests in `0.00s`): live socket `/tmp/xdg-rt/wayland-0`, `ldd` confirms **0** `libgtk-4`/`libglib-2`/`libpango-1` links, test runner `max_rss_kb=10,968 (10.71 MiB)` (`weston` `15.4 MiB`) | Full native Wayland socket transport remains `pending-hardware` |
| Linux VM Flagship Apps | `rust:1.99-trixie` (`aarch64`) | **PASS**: `forma-hmi-twin` `device` (`15 passed; 0 failed`), `console` (`12 passed; 0 failed`); `forma-inspect` `--all-features --locked` (`26 lib + 1 bin + 10 e2e = 37 passed; 0 failed`), release binary `3,806,776 B` (`~3.63 MiB < 8 MiB`), `max_rss_kb=10,368 (10.12 MiB)` | Headless Linux VM verification; native desktop windowing remains `pending-hardware` |
| Parallels `Ubuntu 26.04 ARM64` | Parallels Desktop `27.1.0`, `Linux 7.0.0-48-generic aarch64` (2 vCPU / 4 GiB, `virtio-pci` DRM `/dev/dri/card1` + GNOME Wayland `/run/user/1000/wayland-0`, restored `suspended`) | **PASS**: `forma-embedded-rpi` exit `0` (`mode=FbdevFallback dims=1024x768 font_flash=20086B strips=48 evdev=11 host_first_frame=76.84ms`); `forma-platform` (`fbdev`+`wayland`) `18/18`; `forma-inspect` (`3,806,776 B`, `max_rss_kb=12,756` / `12.46 MiB`, zero GTK/GLib/Pango) headless OK + `e2e` `10/10`; `forma-hmi-twin` `console` `12/12`, `device` `15/15` | Full details in [VM-AND-EMULATOR-SOLUTIONS.md](./VM-AND-EMULATOR-SOLUTIONS.md); GNOME Wayland holds DRM master on `/dev/dri/card1` (11 `/dev/input/event*` devices); physical RPi remains `pending-hardware` |
| Parallels `Ubuntu 26.04 (with Rosetta)` | Parallels Desktop `27.1.0`, `Linux 7.0.0-29-generic aarch64` + `RosettaLinux` (`dpkg foreign: amd64`, 2 vCPU / 4 GiB, restored `suspended`) | **PASS** (`276 passed, 0 failed`): 6 static-pie `x86-64` musl binaries (`forma_design` `107`, `spec03_design` `3`, `forma_kernel` `124`, `forma_layout` `14`, `forma_render_embedded` `8`, `forma_render` `20`) | Full details in [VM-AND-EMULATOR-SOLUTIONS.md](./VM-AND-EMULATOR-SOLUTIONS.md); Rosetta translation, not bare-metal x86-64 |
| Parallels `Windows 11` (Prism `x86-64`) | Parallels Desktop `27.1.0`, `NT 10.0.26300.0` `ARM64` w/ Prism `x86-64` (4 vCPU / 6 GiB, `+crt-static` PE32+, stock DLLs only, restored `suspended`) | **PASS** (`225 passed, 0 failed` + `forma-inspect` headless OK): `forma_kernel` `124`, `forma_platform` (incl. Win32 unit tests) `75`, `forma_hmi_twin` `device` `15`, `forma_inspect_bin` `1`, `forma_inspect_e2e` `10` | Full details in [VM-AND-EMULATOR-SOLUTIONS.md](./VM-AND-EMULATOR-SOLUTIONS.md); filtered `windows` rerun hit `PrlJob_GetResult: Invalid argument` quirk; `crates/forma-ax/src/live.rs:12` unused `Path` warning fixed on this branch |
| QEMU Bare-Metal ARM Cortex-M4 | `mps2-an386` (`thumbv7em-none-eabihf`), `128x64` `Mono1Bpp`, `strip_height=8`, `HMI_CJK_16`, `64 KiB` bump heap, `opt-level="z"`, LTO | **PASS** (exit `0`): `ELF=144,320 B`, `strip=128B font_flash=7980B strips=8 flushed=1024B heap_used=59136B crc32=0x6af62b04` | Identical CRC32 (`0x6af62b04`) to RISC-V 32; physical RP2350 timing remains `pending-hardware` |
| QEMU Bare-Metal RISC-V 32 | `virt` (`riscv32imac-unknown-none-elf`), `128x64` `Mono1Bpp`, `strip_height=8`, `HMI_CJK_16`, `64 KiB` bump heap, `opt-level="z"`, LTO | **PASS** (exit `0`): `ELF=99,692 B`, `strip=128B font_flash=7980B strips=8 flushed=1024B heap_used=59136B crc32=0x6af62b04` | Byte-for-byte identical CRC32 (`0x6af62b04`) across both architectures; physical ESP32-S3 timing remains `pending-hardware` |
| Web `wasm-opt -Oz` (`web-slim` probe) | `binaryen 134`; `forma-platform --no-default-features --features web-slim`, `forma-runtime --no-default-features`, `forma-render`, `forma-design`, `forma-layout`, `forma-kernel` | **PASS** (`< 1.5 MiB` gzip): `raw=3,089,986 B` (`gzip-9=937,944 B`), `opt=2,233,077 B` / **`opt_gzip9=824,262 B` (`~0.79 MiB`)** | Core `web-slim` runtime probe only |
| Web `wasm-opt -Oz` (full demo) | `binaryen 134`; `examples/forma-shell-web-demo` (includes `forma-workbench` + embedded fonts + demos) | Measured: `raw=11,845,852 B` (`gzip-9=6,030,498 B`), `opt=10,409,719 B` (`gzip-9=5,863,273 B`, `~5.59 MiB`) | Full demo bundle, not `web-slim` profile |
| HarmonyOS Release Packaging Dry-Run | `scripts/ohos-package-release.sh --dry-run` | **PASS** (validation gates): missing env rejected, repo-internal cert path rejected, external temp cert dry-run passed | `hvigorw` / `hap-sign-tool` signing remains `pending-sdk`; real HarmonyOS NEXT device remains `pending-hardware` |

## 5. Physical Board Cold-Boot & Frame-Rate Proof (`< 100 ms` Target)

| Board | Display / Input | Firmware / Git Commit | Build Command | Stripped Binary / Flash | Cold Boot to First Frame (`< 100 ms`) | Sustained FPS | Capture / Logic Analyzer Evidence | Status |
| --- | --- | --- | --- | --- | --- | --- | --- | --- |
| Raspberry Pi 4B / 5 (Linux DRM/KMS) | HDMI/DSI + USB/I2C Touch + Rotary `evdev` | `feat/wave15-embedded-drm-mcu` | `cargo build --release --manifest-path examples/forma-embedded-rpi/Cargo.toml` | `pending-hardware` | `pending-hardware` | `pending-hardware` | `pending-hardware` | `pending-hardware` |
| RP2350 (ARM Cortex-M33, `thumbv7em-none-eabihf`) | `128x64` SSD1306 OLED (SPI/I2C `Mono1Bpp`) | `feat/wave15-embedded-drm-mcu` | `cargo build --release --target thumbv7em-none-eabihf --manifest-path examples/forma-embedded-mcu/Cargo.toml` | `pending-hardware` | `pending-hardware` | `pending-hardware` | `pending-hardware` | `pending-hardware` |
| ESP32-S3 / RISC-V MCU (`riscv32imac-unknown-none-elf`) | `320x240` ST7789 SPI TFT (`Rgb565Le`) | `feat/wave15-embedded-drm-mcu` | `cargo build --release --target riscv32imac-unknown-none-elf --manifest-path examples/forma-embedded-mcu/Cargo.toml` | `pending-hardware` | `pending-hardware` | `pending-hardware` | `pending-hardware` | `pending-hardware` |

### How to Record Physical Hardware Proof

1. **Raspberry Pi**: Build `examples/forma-embedded-rpi` on-device or cross-compile for `aarch64-unknown-linux-gnu`. Record `power-on / process-exec -> first DRM VBlank flip-complete` timestamp using `clock_gettime(CLOCK_MONOTONIC)` and verify hot-unplugging `/dev/input/event*` recovers touch calibration without stalling frames.
2. **RP2350 / ESP32-S3**: Wire board HAL `DisplaySink` + linker script + `#[global_allocator]`, record `reset-vector -> first CS-low SPI flush complete` on a logic analyzer, and attach waveform PNG/CSV plus `rust-size` output here.
