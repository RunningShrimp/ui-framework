# Apple Silicon (`arm64`) 虚拟机与仿真器方案指南

> **范围与原则**：本文档基于本机已核验环境与上游工具能力整理，覆盖当前 5 个跨端/硬件目标。状态标签严格区分非硅片证明（`verified-vm-drm` / `verified-qemu-spi` / `verified-dev-cert` / `verified-emulator`）与真实硬件/商业凭据（`pending-physical-board` / `pending-commercial-agc`）。配套实测记录见 [`EMBEDDED-HARDWARE-PROOF.md`](./EMBEDDED-HARDWARE-PROOF.md)。

## 1. 总览对比

| 目标平台 | 本机 (`macOS arm64`) 当前状态 | 推荐 VM / 仿真方案 | 仍需真实硬件 / 外部凭据的边界 |
| --- | --- | --- | --- |
| 原生 Linux Wayland socket 传输 | **已闭环并实测通过**（`weston 14.0.2-1` live socket，`5/5` tests in `0.01s`，`11.09 MiB` RSS，零 `libgtk-4`/`libglib-2`/`libpango-1` 链接） | 零外依 Unix socket + `wl_shm`（`memfd_create` + `SCM_RIGHTS` + `xdg-shell` + `wl_buffer.release`）已落地 `crates/forma-platform/src/linux/{ffi,wayland}.rs` | 无硬件阻塞；实机 GPU/DMA-BUF 合成、多显示器分数缩放与物理输入法候选窗仍属桌面后续实测 |
| Raspberry Pi 4B / 5 (`DRM/KMS` + `evdev`) | **Wave 18 已闭环（`verified-vm-drm`）**（`podman-machine-default` Linux `7.2.7` + `vkms` 120 帧 `60.00 FPS` + 零卡顿 `/dev/uinput` 热插拔；stripped ELF `529,240 B`，冷启动 `24.07–32.50 ms`） | 层级 2：UTM 或 `qemu-system-aarch64 -M virt,accel=hvf -cpu host -device virtio-gpu-pci`；证据见 [`rpi-vkms-vblank.csv`](./evidence/rpi-vkms-vblank.csv) 与 [`rpi-vkms-first-frame.png`](./evidence/rpi-vkms-first-frame.png) | 物理树莓派冷启动 `< 100 ms`、真实 `vc4-kms-v3d` HDMI VBlank 与 USB/I2C 触摸面板（`pending-physical-board`） |
| RP2350 (Cortex-M33 / Hazard3 + SSD1306 SPI OLED) | **Wave 18–19 已闭环（`verified-qemu-spi`）**（`mps2-an505` Cortex-M33 PL022 SSP0 `pl022_writes=1067`，`ELF=50,808 B`，`heap_used=15,168 B` [`-74.4%` vs `59,232 B`]，`tick_frame_done_cs_high=176,360` [`-52.5%` vs `371,580`]，`crc32=0x6af62b04`；CI 已接线 `thumbv8m.main-none-eabihf`） | Wokwi 配置已落仓 `examples/forma-embedded-mcu/wokwi/rp2350-ssd1306/`（`board-pi-pico-2` + `board-ssd1306`）；波形证据见 [`rp2350-m33-ssd1306-spi.csv`](./evidence/rp2350-m33-ssd1306-spi.csv) / [`.vcd`](./evidence/rp2350-m33-ssd1306-spi.vcd) / [`.png`](./evidence/rp2350-m33-ssd1306-waveform.png) | 物理 SSD1306 列优先 GDDRAM 转置、真实 SPI 时钟/上电复位至首帧 CS-low 波形与物理 OLED 对比度（`pending-physical-board`） |
| ESP32-S3 (Xtensa LX7 + ST7789 SPI TFT) | **Wave 18–19 已闭环（`verified-qemu-spi`，RV32 `virt`）**（`St7789SpiSink` `320x240` `Rgb565Le`，`data=153,600B`，`ELF=119,168 B`，`heap_used=31,584 B` [`-85.8%` vs `222,528 B`]，`done_cyc=40,472,000` [`-70.2%` vs `135,699,000`]，`crc32=0x826effc9`）；上游 `qemu-system-xtensa` (QEMU `11.1.4`) 不含 `esp32s3` 机型 | 官方 Espressif QEMU fork (`espressif/qemu`, `esp_lcd_qemu_rgb`)；Wokwi `examples/forma-embedded-mcu/wokwi/esp32s3-st7789/`；波形证据见 [`esp32-rv32-st7789-spi.csv`](./evidence/esp32-rv32-st7789-spi.csv) / [`.vcd`](./evidence/esp32-rv32-st7789-spi.vcd) / [`.png`](./evidence/esp32-rv32-st7789-waveform.png) | 物理 ESP32-S3 SPI DMA 吞吐、ST7789 `MADCTL` `MV` 横屏与 `SWRESET`/`SLPOUT` 延时（~120–150 ms）及实板冷启动（`pending-physical-board`） |
| HarmonyOS NEXT (API 12+ / Stage / NAPI / AGC) | **Wave 18 / 23B / 24C / 26 已闭环（`verified-dev-cert` / `verified-emulator`）**（`Mate 90 Pro` API `26`；`self-signed` `.hap` `437,386 B` `hdc install`/dump/uninstall 全通；`openharmony-sdk` `439,085 B` 验签通过并触发 BMS `9568332` 签名不一致检查；`forma-ohos-bench` 5x `0.179–59.883 ms`；Wave 23B AppSpawn `.hap` `22/22` 与 `3/3` `dlsym`；Wave 24C `6f49db9` `26/26` `harmonyos::*` 与 `5/5` `dlsym`；Wave 26 `MateBook Pro` `test-ohos-hap.sh` `26/0` + `sym_ok=5/5` + `JS_RUNPROBE rc=0`，`build-ohos-host.sh --sign-and-test` 双端 `Mate 90 Pro`/`MateBook Pro` exit `0`） | 直接调用 `Emulator -noWindow -hdcPort 10000` + `clang --target=aarch64-linux-ohos` + `restool` / `app_packing_tool.jar` + `scripts/ohos-package-release.sh --gen-dev-certs` + `scripts/test-ohos-hap.sh` + `scripts/build-ohos-host.sh` + `hdc` | 将工具加入 `$PATH`、商业 AGC `.p12`/`.p7b`/`.cer` 签名证书（`pending-commercial-agc`，注入 `scripts/ohos-package-release.sh`）、`napi-ohos` 注册与真机 NAPI/HMAF/AGC 验收（`pending-physical-board`） |

## 2. 分目标方案说明

### 2.1 原生 Linux Wayland socket 传输（已闭环并实测通过）

- **现状**：Wave 17 已在 `crates/forma-platform/src/linux/{ffi,wayland}.rs` 实现**零新增外依**的原生 Unix socket + `wl_shm` 线协议传输（`wl_display` / `wl_registry` / `wl_compositor` / `wl_shm` / `xdg_wm_base`，配合 `memfd_create` 与 `SCM_RIGHTS` 传递共享内存 fd、`xdg-shell` configure 往返及 `wl_buffer.release` 生命周期管理）。
- **安全与边界**：`unsafe` 严格隔离在 `crates/forma-platform/src/linux/ffi.rs`；socket 路径执行目录穿越校验；仅在收到 compositor `wl_buffer.release` 后才发送 `wl_buffer.destroy`；无任何 `libgtk-4` / `libglib-2` / `libpango-1` 动态链接。
- **实测验收**：直连 `localhost/forma-wayland-vm:trixie` 容器内 `weston 14.0.2-1 --backend=headless-backend.so --socket=wayland-0` 实跑通过：
  - Wayland 测试：**`5/5` 通过**（`0.01s`，含真实 SHM 往返测试 `wayland_live_compositor_shm_roundtrip_when_display_available`）；
  - 编译与依赖：`RUSTFLAGS="-D warnings"` 零警告；`ldd` 确认 **0** GTK/GLib/Pango 链接；
  - 内存占用：测试进程 `wayland_test_max_rss_kb=11360`（**`11.09 MiB`**，远低于 `40 MB` 阈值；`weston` `15.4 MiB`）。
- **后续桌面/硬件项**：GPU/DMA-BUF 零拷贝合成、多显示器分数缩放与物理输入法候选窗留作桌面后续跟进。
- **架构演进备注（Wave 22B / 23A）**：上述 Wave 17 实测记录历史手写 `wayland_ffi` 传输阶段；现行代码已在 Wave 22B 替换为零 `unsafe` 官方 `wayland-client 0.31` + `wayland-protocols 0.32`，并于 Wave 23A（`0fea54b`）拆分为 `crates/forma-platform/src/linux/wayland/{mod,state,wire,tests}.rs`（`772` / `766` / `1,105` / `722` 行）。

### 2.2 Raspberry Pi 4B / 5 (`DRM/KMS` + `evdev`)

- **层级 1（Wave 18 已闭环，`verified-vm-drm`）**：`podman-machine-default`（Linux `7.2.7` AppleHV VM，`--security-opt label=disable`）挂载 `vkms`（`/dev/dri/card0`，支持 `DRM_IOCTL_MODE_ATOMIC`）及 `/dev/uinput` 虚拟触摸设备（`input_event` `<qqHHi`）：
  - Stripped `aarch64` release ELF (`examples/forma-embedded-rpi`)：**`529,240 B`**（`text=500,358`，`data=16,080`，`bss=272`，零 GTK/GLib/Pango）；
  - 5 次冷启动（`--frames 1`）：**`24.07 / 27.70 / 28.15 / 32.50 / 31.51 ms`**（`< 100 ms`）；
  - 120 帧 VBlank + live `/dev/uinput` 热插拔：`mode=Atomic dims=1024x768 font_flash=20086B strips=48 evdev=1 host_first_frame=28.65ms frames=120 sustained_fps=60.00 p50_ms=16.67 p95_ms=16.71 max_ms=20.37 vblank_deltas=119 evdev_events=4 evdev_range=0-1`，`evdev_pointer: first=(512.1,384.1) last=(512.1,384.1)`；帧 `29` `ENODEV` 摘除（`dt=16.653ms`）、帧 `60` 重连（`dt=16.667ms`）、零掉帧且保留校准；
  - 证据文件：[`rpi-vkms-vblank.csv`](./evidence/rpi-vkms-vblank.csv)、[`rpi-vkms-first-frame.png`](./evidence/rpi-vkms-first-frame.png)（诚实记录：目检发现 `examples/forma-embedded-rpi` 缺字形 `'备'` U+5907 渲染为 `"设 : OK"`，MCU 侧已改 `"设定: OK"`，RPi 待跟进）。
- **层级 2（完整 ARM64 Linux 桌面 / 多核 VM）**：使用 UTM 或 `qemu-system-aarch64 -M virt,accel=hvf -cpu host -device virtio-gpu-pci`，提供标准 `virtio-gpu` DRM/KMS 与完整 systemd/udev 环境，适合验证启动服务、权限组（`video` / `input`）与多核调度。
- **已确认限制**：上游 `qemu-system-aarch64 -M raspi4b` 仅支持串口无头引导（`ttyAMA0`），**不模拟 VideoCore VI（`vc4-kms-v3d`）图形管线**。物理树莓派冷启动 `< 100 ms` 与真实 HDMI VBlank 仍需实板最终签收（`pending-physical-board`）。

### 2.3 RP2350 (ARM Cortex-M33 / Hazard3 + SSD1306 SPI OLED)

- **层级 1（Wave 18 已闭环，`verified-qemu-spi` + CI 已接线）**：
  - 三架构条带一致性基线：`qemu-system-arm -M mps2-an386`（Cortex-M4，`ELF=144,320 B`）、`mps2-an505`（Cortex-M33，`ELF=143,988 B`）与 `qemu-system-riscv32 -M virt`（`ELF=99,692 B`）逐字节 `crc32=0x6af62b04` 一致；`.github/workflows/ci.yml` 已接线 `thumbv8m.main-none-eabihf`；
  - **Wave 18 → Wave 19 PL022 SSP0 实测（`mps2-an505`，`0630d5b`）**：`#![no_std]` `Ssd1306SpiSink`（Page Addressing `0x20, 0x02`）驱动真实 ARM PrimeCell PL022 SSP0（`0x4020_5000`，`pl022_id0=0x00000022`，`CR0=0x07`，`CR1=0x02`，`SR=0x03`，`CPSR=0x02`，`pl022_active=1`，`pl022_writes=1067` = `43 B cmd + 1,024 B data`）+ MPS2 GPIO0（`CS_N`/`DC`）；`ELF = 50,808 B`（`.vector_table=8 B`，`.text=33,924 B` [`+2,768 B` vs `31,156 B`]，`.data=0 B`，`.bss=65,544 B`），`strip=128B`，`font_flash=7980B`，`strips=8`，`tx=9`，峰值 `SceneItem`s `244 → 50`（`-79.5%`，精确栈预分配，`0` 次扩容），**`heap_used=59,232 B → 15,168 B`**（`14.81 KiB`，**`-74.4%` / `-3.90×`**），黄金 **`crc32=0x6af62b04`**（逐字节一致）；
  - Wave 19 原始 SysTick 增量：`tick_init_cs_low=16,060`（原 `12,980`），`tick_first_data_cs_low=73,500`（原 `110,540`，`-33.5%`），**`tick_frame_done_cs_high=176,360`**（原 `371,580`，**`-52.5%` / `2.11×` 更快**；仅分析估算：`10 MHz` SPI 线传输 `1,067 B × 8 / 10 MHz ≈ 0.85 ms`，`176,360` ticks @ `150 MHz` `≈ 1.18 ms`，**非物理波形**）；
  - 证据文件：[`rp2350-m33-ssd1306-spi.csv`](./evidence/rp2350-m33-ssd1306-spi.csv)、[`rp2350-m33-ssd1306-spi.vcd`](./evidence/rp2350-m33-ssd1306-spi.vcd)、[`rp2350-m33-ssd1306-waveform.png`](./evidence/rp2350-m33-ssd1306-waveform.png)。`Ssd1306SpiSink` 为保 CRC32 一致直接转发按行 MSB-first `Mono1Bpp`，物理 SSD1306 列优先 GDDRAM 转置与逻辑分析仪实测留待 `pending-physical-board`。
- **层级 2（RP2350 专用外设仿真）**：
  - `rp2350-emu`：纯 Rust 实现，包含双核 M33 / Bootrom / XIP / PIO / DMA / SPI0-1 外设；
  - `rp2350js`：覆盖 M33 + Hazard3、GDB 调试桩与 SPI hook。
- **层级 3（可视化 SPI OLED / CI 自动化）**：
  - `wokwi-cli`：已落仓 `examples/forma-embedded-mcu/wokwi/rp2350-ssd1306/`（严格 `{version, firmware, elf}` `wokwi.toml` schema，使用 `board-pi-pico-2` + `board-ssd1306` 部件与 `scenario.yml`，用法见 `examples/forma-embedded-mcu/README.md`；CI 实跑需 `WOKWI_CLI_TOKEN`）；
  - **Renode**：支持 macOS arm64 原生运行，可通过 `.repl` / `.resc` 描述硬件并挂载 SPI OLED analyzer 做 CI 断言。

### 2.4 ESP32-S3 (Xtensa LX7 + ST7789 SPI TFT)

- **Wave 18 → Wave 19 QEMU RV32 实测（`verified-qemu-spi`，`virt`，`0630d5b`）**：
  - `#![no_std]` `St7789SpiSink`（`riscv32imac-unknown-none-elf`，`SWRESET`/`SLPOUT`/`COLMOD=0x55`/`MADCTL=0x00`/`INVON`/`NORON`/`DISPON`，`CASET`/`RASET`/`RAMWR`，零堆 64 B LE->BE swap 缓冲）；
  - `ELF = 119,168 B`（`.text=47,964 B` [`+3,744 B` vs `44,220 B`]，`.eh_frame=3,824 B`，`.data=0 B`，`.bss=196,616 B` = `64 KiB` bump heap + `128 KiB` 测试 `RLE_STORAGE` + `8 B` 偏移），`strip=6,400 B`（`<= 8 KiB`），`font_flash=7,980 B`，`strips=24`，`cmd=79 B`，`data=153,600 B`（CSV `dc=DATA` 合计 `153,794 B` 含 `194 B` 参数字节，`153` 行 / `31` tx），`rle_bytes=5,592 B`，黄金 **`crc32=0x826effc9`**（逐字节一致；文案 `"设定: OK"`，199 字形全量烘焙）；
  - **Wave 19 二维 span 合并与条带流式化（`0630d5b`，`examples/forma-embedded-mcu/src/spi_panel.rs`，`9/9` 测试，`-D clippy::indexing_slicing` 零告警）**：峰值 `SceneItem`s `540 → 57`（`-89.4%`，精确栈预分配，`0` 次扩容），bump 分配器实测峰值 **`heap_used=222,528 B → 31,584 B`**（`30.84 KiB`，**`-85.8%` / `-7.05×`**），现可装入 **`64 KiB` bump heap** 并保留 **`> 50%` 余量**（初期未优化时 `64 KiB` 堆曾如实 panic）；
  - Wave 19 原始 CSR/ACLINT 增量：`init_cyc=460,000`（`init_ins=461,000`，`init_mt=4,650`；原 `339,000` / `338,000` / `3,420`），`first_ramwr_cyc=4,901,000`（原 `8,079,000`，`-39.3%`），**`done_cyc=40,472,000`**（`done_ins=40,470,000`，`done_mt=404,620`；原 `135,699,000`，**`-70.2%` / `3.35×` 更快**；仅分析估算 `40 MHz` SPI 线传输 `≈ 30.7 ms`，不含 `194 B` 参数；含参数 `153,873 B × 8 / 40 MHz ≈ 30.8 ms`，**非物理波形**）；
  - 证据文件：[`esp32-rv32-st7789-spi.csv`](./evidence/esp32-rv32-st7789-spi.csv)、[`esp32-rv32-st7789-spi.vcd`](./evidence/esp32-rv32-st7789-spi.vcd)、[`esp32-rv32-st7789-waveform.png`](./evidence/esp32-rv32-st7789-waveform.png)。`MADCTL` `MV` 横屏旋转与 `SWRESET`/`SLPOUT` 延时（~120–150 ms）留待 `pending-physical-board`。
- **本机已核验事实**：Homebrew 上游 `qemu-system-xtensa`（QEMU `11.1.4`）机型列表仅含 `kc705` / `lx200` / `lx60` / `ml605` / `sim` / `virt` / `none`，**不含 `esp32s3` 机型**，无法直接跑 ESP32-S3 固件。
- **官方本地仿真**：使用 Espressif QEMU fork（`espressif/qemu`），通过 ESP-IDF 的 `idf_tools.py install qemu-xtensa` 安装 macOS arm64 预编译版。该 fork 不模拟物理 ST7789 SPI 芯片，显示验证需走 `esp_lcd_qemu_rgb` 虚拟帧缓冲，并在无头 CI 中配合 `SDL_VIDEODRIVER=dummy`。
- **SPI TFT 仿真 / CI 方案（配置已落仓）**：
  - `wokwi-cli`：已落仓 `examples/forma-embedded-mcu/wokwi/esp32s3-st7789/`，使用 `board-esp32-s3-devkitc-1` + `wokwi-ili9341`（SPI TFT 替代部件；Wokwi 无内置 `board-st7789` 部件），遵循严格 `wokwi.toml` schema（仅含 `{version, firmware, elf}`，不含 `target` 字段），配套 `scenario.yml` 与 `examples/forma-embedded-mcu/README.md`（CI 实跑需要 `WOKWI_CLI_TOKEN`）；
  - **Renode**：可在 Xtensa LX7 模型上挂接自定义 SPI TFT 外设模型。

### 2.5 HarmonyOS NEXT (API 12+ / Stage / NAPI / AGC)

- **本机已核验环境（DevEco Studio `26.0.1`）**：
  - IDE：`/Applications/DevEco-Studio.app`（`26.0.1`）已安装；
  - 模拟器 CLI（arm64 Mach-O）：`/Applications/DevEco-Studio.app/Contents/tools/emulator/Emulator`（`Emulator -help` 已确认支持 `-start <name> -noWindow -hdcPort <10000~16555>`、`-stop`、`-list -details`、`-screenshot`、`-uiLayout`、`-click`、`-slide`、`-foldedState`、`-rotation`、`-streamOutput`）；
  - 构建与调试工具（当前均未加入 `$PATH`）：
    - `/Applications/DevEco-Studio.app/Contents/tools/hvigor/bin/hvigorw`
    - `/Applications/DevEco-Studio.app/Contents/sdk/default/openharmony/toolchains/hdc`（arm64 Mach-O）
    - `/Applications/DevEco-Studio.app/Contents/sdk/default/openharmony/toolchains/lib/hap-sign-tool.jar`
  - `~/.Huawei/Emulator/deployed/` 已有 **5 台已部署 arm64 模拟器**：`Mate 90 Pro`（HarmonyOS `7.0.0` / API `26.0.1`，`1280x2832`）、`Mate X8`、`Mate XT2`、`MateBook Pro`、`Pura X Max`。
  ```bash
  /Applications/DevEco-Studio.app/Contents/tools/emulator/Emulator -start "Mate 90 Pro" -noWindow -hdcPort 10000
  /Applications/DevEco-Studio.app/Contents/tools/hvigor/bin/hvigorw assembleHap
  /Applications/DevEco-Studio.app/Contents/sdk/default/openharmony/toolchains/hdc install <path-to-hap>
  ```
- **Wave 17 无头 CLI E2E 实测结果（`Mate 90 Pro`）**：
  - 运行环境：`Emulator -start "Mate 90 Pro" -noWindow -hdcPort 10000`（`OpenHarmony-7.0.0.130`，`Linux 5.10.210 aarch64 Toybox`，API `26`，`model=emulator`）；
  - 构建与传输：`clang --target=aarch64-linux-ohos` + `lld`（`ld-musl-aarch64.so.1`）交叉编译，经 `hdc file send` 上传执行；
  - 测试结果：6 个二进制合计 **`324 passed, 0 failed`**：
    - `forma_design_ohos`：`107 passed; 0 failed`（`0.01s`）
    - `spec03_design_ohos`：`3 passed; 0 failed`（`0.00s`）
    - `forma_kernel_ohos`：`124 passed; 0 failed`（`0.06s`）
    - `forma_layout_ohos`：`14 passed; 0 failed`（`0.00s`）
    - `forma_ohos_napi_ohos`：`1 passed; 0 failed`（`0.00s`）
    - `forma_platform_ohos`：`75 passed; 0 failed`（`0.01s`，含 `13/13 harmonyos::*`）
  - 交互探针：`-screenshot` 输出 `392,894 B` PNG，`-uiLayout` 返回 `16` 行布局树；结束后确认全部 5 台模拟器已停止（`"isRunning": "false"`）。
- **Wave 18 开发/测试证书签名、Stage `.hap` 安装与冷启动实测（`verified-dev-cert` / `verified-emulator`，`Mate 90 Pro`）**：
  - Stripped `libforma_ohos_napi.so`（`aarch64-unknown-linux-ohos --release`）：**`393,312 B`**（`.text=226,580 B`，`.rodata=23,240 B`，`.gcc_except_table=83,568 B`，`.data=2,616 B`，`.bss=2,885 B`，`.note.ohos.ident=28 B`）；
  - `forma-ohos-bench`（`dims=1280x2832`，headless NAPI + `FUIC v2` + `FUEV v2` + `FHMC` + `320x240` `copy_rgba_rows_by_stride`，5 次冷启动）：`cold_first_frame_ms` = `0.509 / 0.204 / 59.883 / 0.179 / 0.764 ms`（**`min=0.179 ms / median=0.509 ms / max=59.883 ms < 100 ms`**），`p50_ms=0.006–0.009`，`p95_ms=0.006–0.020`，`max_rss_kb=6,124–6,260 (5.98–6.11 MiB)`（极简 headless NAPI 探针，非完整 ArkTS `UIAbility` GPU 启动）；
  - 真实 Stage `.hap`（DevEco `restool` + `app_packing_tool.jar`，`entry-unsigned.hap` = `395,908 B`）配合 `scripts/ohos-package-release.sh --gen-dev-certs`（OpenJDK `25.0.2`，外部临时目录，零入仓凭据）签出两版 UDID 绑定包（`UDID=454D5504D4143041524D048357FD96F5C4E56B1DB44BF1CCB955800000000000`）：
    - **`self-signed`**（`437,386 B`）：`verify-profile success`、`Digest verify result: true`、`verify-app success`、**`hdc install`: `msg:install bundle successfully.`**、`bm dump -n com.forma.demo`（`"appId": "com.forma.demo_"`、`"accessTokenId": 537123906`、`"apiCompatibleVersion": 12`、`"apiReleaseType": "Release"`）、**`hdc uninstall`: `msg:uninstall bundle successfully.`**；
    - **`openharmony-sdk`**（`439,085 B`，自 `UnsgnedDebugProfileTemplate.json` 提取 CA 签发叶证并经公钥匹配 + `openssl verify`）：`verify-profile success`、`Digest verify result: true`、`verify-app success`；在未先卸载 `self-signed` 同包名 `com.forma.demo` 时执行 `hdc install`，如实触发 BMS 签名校验 **`code:9568332 error: install sign info inconsistent.`**；
  - 结束后全部 5 台模拟器确认已停止（`"isRunning": "false"`）。
- **Wave 23B AppSpawn `.hap` 进程内 `dlopen` 实测（`ceb80a3`，`dc3077d` 加固，`verified-dev-cert` / `verified-emulator`，`Mate 90 Pro`）**：
  - 自动化脚本：`scripts/test-ohos-hap.sh`（`1,411` 行，零入仓证书/私钥，通过 `${DEVECO_STUDIO_HOME:-/Applications/DevEco-Studio.app/Contents}` 定位 DevEco，校验 `--bundle` 正则 `^[A-Za-z][A-Za-z0-9_]*(\.[A-Za-z0-9_]+)+$` 并以 exit `2` 拒绝非法值，传入 `--features ohos-selftest`，使用 `grep -F` 查询模拟器，并调用 `scripts/ohos-package-release.sh --gen-dev-certs --mode self-signed` 生成临时调试签名 `.hap`）。
  - 自检导出：`crates/forma-platform/Cargo.toml` 新增非默认 `ohos-selftest = []` feature（零新增外依）；`crates/forma-platform/src/harmonyos/ffi.rs` 将 5 个共享 `selftest_*` 辅助函数门控于 `any(test, feature = "ohos-selftest")`，并将 `#[unsafe(no_mangle)] pub extern "C" fn forma_ohos_run_ffi_selftest(index: u32) -> i32` 严格门控于 `all(target_os = "linux", target_env = "ohos", feature = "ohos-selftest")`（零裸指针，函数体以 `std::panic::catch_unwind(...).unwrap_or(-2)` 隔离 panic；默认 OHOS release `cdylib` 经 `llvm-nm -D` 验证含 **`0`** 个 `forma_ohos_run_ffi_selftest` 符号）。
  - 实测结论（API `26`，`OpenHarmony-7.0.0.130`，AppSpawn 上下文 `o:r:normal_hap:s0:...`）：
    - `dlopen`/`dlsym`：**`3/3` OK**（`OH_ArkUI_XComponent_GetNativeWindow`、`OH_NativeWindow_NativeWindowRequestBuffer`、`OH_InputMethodProxy_NotifyCursorUpdate`）；
    - 沙箱限制：`normal_hap` SELinux 明确拦截对包内 `libs/arm64/` 与 `cacheDir` 的 `execve`（`errno=13`），因此不能在 `normal_hap` 中直接运行独立测试二进制；
    - 进程内 `dlopen` 运行：**`22/22` `harmonyos::*` 测试通过**（`5/5` Wave 22 `ffi` + `5/5` Wave 22 `surface` + `12/12` 既有测试，`0 failed`）；`dc3077d` 加固后复测：`DLSYM_SUMMARY ok=3/3`、`FORMA_TEST_RESULT passed=22 failed=0 exec_rc=127 sym_ok=3/3`，并干净卸载。
  - 边界声明：模拟器与 VM 验证不替代物理实板签收（`pending-physical-board` 与 `pending-commercial-agc` 状态保持不变）。
- **Wave 24C AppSpawn `.hap` 26 项自检实测（`0778499` / `6f49db9`，`verified-dev-cert` / `verified-emulator`，`Mate 90 Pro`）**：
  - 符号链接核验（`0778499`）：`llvm-nm -u` 确认 `OH_CursorInfo_Create`、`OH_CursorInfo_Destroy` 与 `OH_ArkUI_AccessibilityElementInfoSetElementId` 干净链接。
  - AppSpawn 实测（`6f49db9`，API `26`，`OpenHarmony-7.0.0.130`）：`scripts/test-ohos-hap.sh` exit `0`（`1m24s`），**`DLSYM_SUMMARY ok=5/5`**（含 `OH_CursorInfo_Create` 与 `OH_CursorInfo_Destroy`），**`FORMA_TEST_RESULT passed=26 failed=0 exec_rc=127 sym_ok=5/5`**（全部 4 项新增 Wave 24B 测试 `ok`）；结束后经 JSON 校验确认全部 5 台模拟器干净关闭。
- **Wave 26 Stage `XComponent` 宿主与 PC `2in1` 实测（`8583506` / `8d2745b`，`verified-dev-cert` / `verified-emulator`，`Mate 90 Pro` & `MateBook Pro`）**：
  - `MateBook Pro` `scripts/test-ohos-hap.sh`（`8583506`）：exit `0`（`80s`），**`DLSYM_SUMMARY ok=5/5`**，**`FORMA_TEST_RESULT passed=26 failed=0 exec_rc=127 sym_ok=5/5`**，`JS_RUNPROBE rc=0`；`forma-runtime-ts` OHOS `rquickjs/bindgen` 探测 exit `0`（`19.60s`）。
  - `scripts/build-ohos-host.sh --sign-and-test`（`8d2745b`，打包 `libc++_shared.so` `1,262,504 B`，签名 `.hap` `~1.70 MB`）：`Mate 90 Pro`（`w=1280 h=2598 stride=5120 dark=0`）与 `MateBook Pro`（`w=2091 h=1324 stride=8364 dark=0`）均 exit `0`，输出 `FORMA_OHOS_HOST_READY rust_so=1`、`FORMA_OHOS_SURFACE_CREATED`、`FORMA_OHOS_FRAME_PRESENTED`、`FORMA_OHOS_XCOMPONENT_ONLOAD`（注：`forma_xcomponent_napi.cpp` 当前经 `OH_NativeWindow` 渲染首帧，待在 `DEPENDENCY-REGISTRY.md` 登记 `napi-ohos` 后接入完整 JS→Rust 渲染）。
- **开源补充**：OpenHarmony `arm64_virt` QEMU 镜像适合验证底层 NAPI 与 OS 适配层，但不包含商业 HarmonyOS NEXT 的 HMAF/AGC 能力。
- **待闭环与商业发布边界**：仍需将 `hvigorw` / `hdc` / `Emulator` 加入 `$PATH`；正式上架所需的商业 AGC 签名证书（`.p12` / `.p7b` / `.cer`）继续仅通过环境变量注入 `scripts/ohos-package-release.sh`（严禁入仓，**`pending-commercial-agc`**），物理 HarmonyOS 真机签收标记 **`pending-physical-board`**。

## 3. 推荐执行优先级

1. **原生 Wayland wire transport（已完成）**：已在 `localhost/forma-wayland-vm:trixie` (`weston 14.0.2-1`) 完成零外依 Unix socket + `wl_shm` 真实帧提交验收（`5/5` passed，`11.09 MiB` RSS，零 GTK/GLib/Pango 链接）。
2. **RPi `vkms` 120 帧 VBlank + `/dev/uinput` 热插拔（Wave 18 已闭环，`verified-vm-drm`）**：已归档 `60.00 FPS`、5x `< 33 ms` 冷启动与零掉帧热插拔证据（后续跟进 `examples/forma-embedded-rpi` 补字形 `'备'`）。
3. **QEMU `mps2-an505` PL022 SSP0 SSD1306 + RV32 `virt` ST7789（Wave 18–19 已闭环，`verified-qemu-spi`）**：已归档两套 CSV/VCD/波形 PNG（`crc32=0x6af62b04` / `0x826effc9`），并已在 Wave 19 (`0630d5b`) 通过二维 span 合并与条带流式化将堆峰值分别压降至 `15,168 B`（`-74.4%`）与 `31,584 B`（`-85.8%`，装入 `64 KiB` 堆且余量 `> 50%`）、整帧周期分别降低 `52.5%` / `70.2%`；后续可按需接入 `WOKWI_CLI_TOKEN` 或 `rp2350-emu` / `espressif/qemu`。
4. **DevEco Studio `26.0.1` 无头 CLI 模拟器 + 开发证书 Stage `.hap`（Wave 18 已闭环，`verified-dev-cert` / `verified-emulator`）**：已完成 `Mate 90 Pro` `324/0` 交叉测试、`self-signed` `.hap` 安装/dump/卸载闭环、`openharmony-sdk` 验签 + `9568332` 冲突校验与 `0.179–59.883 ms` 冷启动探针；后续待将工具加入 `$PATH`。
5. **物理实板与商业凭据最终签收（待办）**：完成树莓派 4B/5（冷启动 `< 100 ms` + HDMI VBlank）、RP2350 + SSD1306（列优先 GDDRAM 转置 + 实波）、ESP32-S3 + ST7789（`MADCTL` `MV` + 复位延时 + 实波）（均 `pending-physical-board`）、商业 AGC 签名（`pending-commercial-agc`）与 HarmonyOS NEXT 真机（`pending-physical-board`）的最终证据归档。

## 4. Parallels Desktop 27.1.0 本地三虚机实测矩阵

> **证据边界**：以下数据均为 Parallels Desktop `27.1.0` 本地虚拟机与指令转译（`RosettaLinux` / Windows Prism）实测结果，不替代 [`EMBEDDED-HARDWARE-PROOF.md`](./EMBEDDED-HARDWARE-PROOF.md) 第 5 节的物理实板签收（`pending-physical-board`）。全部 3 台虚机在测试完成后均已干净恢复为 `suspended` 状态。

### 4.1 宿主与虚机规格总览

| 虚机名称 | Guest OS / 内核 | 架构 / 规格 | 图形与运行环境 | 汇总结果 |
| --- | --- | --- | --- | --- |
| `Ubuntu 26.04 ARM64` | `Linux 7.0.0-48-generic` | `aarch64`，2 vCPU / 4 GiB | `virtio-pci` DRM `/dev/dri/card1` + live GNOME Wayland `/run/user/1000/wayland-0`；虚机内 `rustc 1.93.1` | `forma-embedded-rpi` exit `0`（`FbdevFallback`）；`forma-platform` `18/18`；`forma-inspect` headless OK + e2e `10/10`；`forma-hmi-twin` `console` `12/12` + `device` `15/15` |
| `Ubuntu 26.04 (with Rosetta)` | `Linux 7.0.0-29-generic` | `aarch64`（`dpkg foreign: amd64`），2 vCPU / 4 GiB | `/proc/sys/fs/binfmt_misc/RosettaLinux` 启用 | 6 个静态 `x86-64` PIE 测试二进制：**`276 passed, 0 failed`** |
| `Windows 11` | `Microsoft Windows NT 10.0.26300.0` | `ARM64` 宿主 + Prism `x86-64`，4 vCPU / 6 GiB | 系统自带 DLL（含 `dwrite.dll`、`combase.dll`、`KERNEL32.dll`、`ws2_32.dll`） | `C:\Temp\forma-win-test\` 实跑：**`225 passed, 0 failed`** + `forma-inspect` headless OK |

### 4.2 分虚机逐项实测明细

#### `Ubuntu 26.04 ARM64`

执行预构建的 `rust:1.99-trixie` Linux `aarch64` 二进制（拷入虚机 `/tmp/forma-arm64-test`）：

- `forma-embedded-rpi`：`mode=FbdevFallback dims=1024x768 font_flash=20086B strips=48 evdev=11 host_first_frame=76.84ms`（exit `0`；GNOME Wayland 占用 `/dev/dri/card1` DRM master，挂载 11 个真实 `/dev/input/event*` 设备）。
- `forma-platform`（`fbdev` + `wayland`，live `WAYLAND_DISPLAY=wayland-0`）：`18 passed; 0 failed`（`0.00s`）。
- `forma-inspect`（`3,806,776 B`）：`ldd` 零 `libgtk-4` / `libglib-2` / `libpango-1` 依赖；headless 输出 OK（`mode=Expanded | anchors=52 | tokens=1169 | ei_violations=47`），`max_rss_kb=12,756 (12.46 MiB)`；`forma_inspect_e2e`：`10 passed; 0 failed`（`0.20s`）。
- `forma-hmi-twin`：`console` `12 passed; 0 failed`（`0.11s`），`device` `15 passed; 0 failed`（`0.12s`）。

#### `Ubuntu 26.04 (with Rosetta)`

通过 `x86_64-unknown-linux-musl` + sysroot `rust-lld`（`ld.lld`）交叉编译生成 6 个真实的 `ELF 64-bit LSB pie executable, x86-64, static-pie linked` 测试二进制，在 `RosettaLinux` 下直接实跑，合计 **`276 passed, 0 failed`**：

| 测试二进制 | 结果 | 耗时 |
| --- | --- | --- |
| `forma_design_x86_64` | `107 passed; 0 failed` | — |
| `spec03_design_x86_64` | `3 passed; 0 failed` | — |
| `forma_kernel_x86_64` | `124 passed; 0 failed` | `0.10s` |
| `forma_layout_x86_64` | `14 passed; 0 failed` | `0.00s` |
| `forma_render_embedded_x86_64` | `8 passed; 0 failed` | `0.45s` |
| `forma_render_x86_64`（`vello_cpu`） | `20 passed; 0 failed` | `0.12s` |

#### `Windows 11`

在 macOS 宿主使用 `mingw-w64 14.0.0_3` / `x86_64-w64-mingw32-gcc 16.2.0` 交叉构建 `+crt-static` stripped PE32+ `x86-64` 控制台 EXE，仅依赖系统自带 DLL（含 `dwrite.dll`、`combase.dll`、`KERNEL32.dll`、`ws2_32.dll`），拷入 `C:\Temp\forma-win-test\` 在 Prism `x86-64` 下实跑，合计 **`225 passed, 0 failed` + `forma-inspect` headless OK**：

| 测试可执行文件 | 结果 | 耗时 |
| --- | --- | --- |
| `forma_kernel_test.exe` | `124 passed; 0 failed` | `0.24s` |
| `forma_platform_test.exe`（含 Win32 单元测试） | `75 passed; 0 failed` | `0.25s` |
| `forma_hmi_twin_test.exe`（`device`） | `15 passed; 0 failed` | `0.78s` |
| `forma_inspect_bin_test.exe` | `1 passed; 0 failed` | `0.01s` |
| `forma-inspect`（headless 二进制） | `forma-inspect headless OK \| mode=Expanded \| anchors=52 \| tokens=1169 \| ei_violations=47` | — |
| `forma_inspect_e2e_test.exe` | `10 passed; 0 failed` | `1.30s` |

> **已知说明**：
> - `forma-platform` 的 Windows 测试已包含在全量 75 项 `forma_platform_test.exe` 运行中并通过；后续按 `windows` 过滤重跑时触发了 Parallels CLI 的 `PrlJob_GetResult: Invalid argument` 怪癖。
> - `x86_64-pc-windows-gnu` 交叉编译发现的 `crates/forma-ax/src/live.rs:12` 未使用 `Path` 导入警告已在本分支（`feat/wave16-pd-vm-evidence`）通过 `#[cfg(unix)]` 门控修复。

## 5. Wave 24C 跨平台实测增量矩阵（`6f49db9`）

> **证据边界与独立审查**：提交链路 `d569306`（Wave 24A，6 文件，`+158/-4`）→ `0778499`（Wave 24B，24 文件，`+2775/-404`）→ `6f49db9`（Wave 24C-Fix，13 文件，`+754/-123`）；独立复审 `75f69d26` 结论 **`APPROVE`**（`0 Critical, 0 Important`，零生产 `unwrap`/`expect`，零个人绝对路径，根 `Cargo.lock` 未改动且 `uniffi == 0`）。虚拟机/模拟器结果不替代真实物理硅片签收（`pending-physical-board` / `pending-commercial-agc` 状态保持不变）。

| 目标 / 命令 | Commit | 结果 | 关键证据 |
| --- | --- | --- | --- |
| macOS `forma-render --features gpu` | `6f49db9` | **48 passed / 0 failed** | live GPU `Bgra8Unorm` WGSL blit 管线实测通过，`0 SKIPPED` |
| macOS `forma-platform --features gpu` | `6f49db9` | **123 passed / 0 failed** | 另 `backdrop` `2/2` |
| Windows `x86_64-pc-windows-gnu` `forma-render --features gpu` | `6f49db9` | `cargo check` exit `0`（0 warnings） | `Win32Hwnd` `wgpu::rwh` 分支编译通过 |
| iOS `27.2` Simulator（`iPhone 18 Pro`） | `6f49db9` | **106 passed / 0 failed** | `16/16` `ios::*`（含 `ios_surface_rejects_second_open_while_window_is_active` 与 `ios_surface_reopen_after_close_presents_to_new_window`），`0` warnings |
| HarmonyOS NEXT `Mate 90 Pro`（API `26`，`OpenHarmony-7.0.0.130`） | `6f49db9`（符号 `0778499`） | `scripts/test-ohos-hap.sh` exit `0`（`1m24s`） | `DLSYM_SUMMARY ok=5/5`（含 `OH_CursorInfo_Create` 与 `OH_CursorInfo_Destroy`）；`FORMA_TEST_RESULT passed=26 failed=0 exec_rc=127 sym_ok=5/5`（全部 4 项 Wave 24B 新增测试 `ok`，5 台模拟器 JSON 校验干净关闭）；`llvm-nm -u` 验证 `OH_CursorInfo_Create`/`Destroy` 与 `OH_ArkUI_AccessibilityElementInfoSetElementId` 链接（`0778499`） |
| Parallels `Windows 11` Prism `x86-64` | `6f49db9` | **101 passed / 0 failed** | `15/15` `win32::*`（`0.39s`，含 `win32_surface_ime_state_is_isolated_per_window_and_cleared_on_close`、`win32_surface_empty_preedit_followed_by_ime_end_emits_single_cancel`、`win32_surface_is_not_send_or_sync`） |
| 最终文档后双平台 HEAD 门禁 | pending | **pending final HEAD gate** | 待 24C-Docs 提交后执行 |

- **诚实顺延项**：`wgpu/dx12` 顺延至 Wave 25（离线 `Cargo.lock`/registry 缓存缺 `range-alloc`）；`forma-embedded-rpi` `'备'` 字形重生成干净顺延（`generated_font.rs` 不在 Wave 24B5 范围内）；`set_monotonic_clock_ns` 与 `web-sys/Performance` 已导出就绪，待 Wave 25 Web 宿主接线。

## 6. Wave 25 跨平台实测增量矩阵（`4dfc5d1`）

> **证据边界与独立审查**：提交链路 `5edc207`（Wave 25A，`8 files, +133/-11`）→ `c4819a3`（Wave 25B，`29 files, +5570/-929`）→ `4dfc5d1`（Wave 25C-Fix，`14 files, +571/-69`，关闭独立审查 `dc0f5110` 全部 `2 Critical + 6 Important + Nits`）；最终独立复审结论 **`APPROVE`**（`0 Critical, 0 Important`，根 `Cargo.lock` `uniffi == 0`）。虚拟机 / 模拟器 / `Windows 11` ARM64 Prism（转译 `x86_64`）验证**不替代**物理硅片与商业签名签收（`pending-physical-board` / `pending-commercial-agc` 不变）；下文已明确区分 debug 峰值 RSS 与 release 单窗口 RSS。

| 目标 / 命令 | Commit | 结果 | 关键证据 |
| --- | --- | --- | --- |
| Web `wasm32` `release-small`（`forma-shell-web-demo`） | `4dfc5d1` | **`< 1.5 MiB` 达成** | `rustc_wasm` `4,693,737 B`（`gz9 = 1,536,066 B`）；`raw_bindgen` `3,696,922 B`（**`gz9 = 1,313,706 B` / `1.25 MiB`**，低于 `1.5 MiB` `259,158 B` / `253.1 KiB`，较 Wave 24 `5,863,273 B` [`5.59 MiB`] **`-77.6%`**）；`opt_oz`（`wasm-opt -Oz`, binaryen 134）`3,280,033 B`（**`gz9 = 1,364,815 B` / `1.30 MiB`**，低于 `1.5 MiB` `208,049 B` / `203.2 KiB`） |
| Chrome CDP `tests/e2e/e2e.mjs` + `forma-text` + `packages/forma-ts` | `4dfc5d1` | **`E2E PASS`** / **`33/0`** / **`6/0 PASS`** | `console.error=0 pageerror=0`, `full=5 partial=0 skipped=10`, `wb:theme dark -> high-contrast`, dynamic local font `true`, cross-origin/`data:` rejected `false`, `#case=selection-controls` canonicalized (`+42 ticks / 0 rebuilds / +42 skipped`)；`FuicWebHost` 5 个 `#[wasm_bindgen]` 导出就绪；`forma-text` `33/0`（default & `--no-default-features`）；`packages/forma-ts` `npm test` `6/0 PASS`（零 npm 依赖，`node --test`） |
| `Ubuntu 26.04 ARM64` Wayland（`wayland-0` GNOME Shell） | `4dfc5d1` | **`114/0`** + workbench exit `0` | `forma-platform --features linux-wayland,fbdev --lib` **`114/0`**（含 `wayland_live_compositor_shm_roundtrip_when_display_available ... ok`）；live `forma-workbench --features linux-wayland` 输出 `1120x700` RGBA PNG（`76,099 B`），**debug 构建**峰值 RSS `182,156 kB`（`~177.9 MiB`，非 release 单窗口 RSS） |
| macOS `forma-platform`（default & `--features gpu`） | `4dfc5d1` | **`36/0`** / **`36/0`** | VoiceOver `accessibilityParent` 经主线程 `Weak` 探针验证弱引用/零循环引用、`Role::Tab` 省略 `"0"`/`"1"`、通知与销毁清空子节点、Retina `image_size_points` 修复、`MacShellBridge::sync_window_chrome` + `drain_into` 与 `forma-workbench` 脏帧循环/`FORMA_GPU=1` 显式回退日志 |
| Windows `x86_64-pc-windows-gnu` 交叉编译 | `4dfc5d1` | exit `0`（0 warnings） | `forma-render --features gpu`（`wgpu/dx12` + `range-alloc v0.1.5`）与 `forma-platform --features gpu` 均零警告通过；根 `Cargo.lock` `uniffi == 0` |
| `Windows 11` `10.0.26300` **ARM64 Prism 转译 `x86_64`** | `4dfc5d1` | **`120/0`**（`0.93s`） | `win32::*` **`27/0`**（含 `win32_surface_new_authorizes_clipboard_and_denies_file_dialog`、6 `bridge`、9 `decode`、12 `surface`）；注：Prism 为 ARM64 转译 `x86_64`，不等同于独显 DX12 真机签收 |
| `Ubuntu 26.04 ARM64` `forma-embedded-rpi` | `4dfc5d1` | **`9/0`** + `--frames 5 --dump-ppm` | `1024x768`（`strips=48`, `evdev=11`, `font_flash=20222B`, `'备'` 重烘焙 `200/200` `missing=0` `+136 B`, debug `sustained_fps=31.40`, `2,359,312 B` P6 PPM）；`DirectBackendSink` 省 `600 KiB` @ `320x240`、`6.0 MiB` @ `1024x768` |
| `forma-design --no-default-features --lib` & `HarmonyosSurface` | `4dfc5d1` | **`107/0`** & **`15/0`** | `use alloc::format;` 修复 `no_std` 单测；`HarmonyosSurface` 旁路队列 256 FIFO 上限 + `is_finite()` 守卫（macOS `15/0`，OHOS 测试编译通过） |
| 最终双平台门禁（`gate.sh` + Podman Linux） | pending | **pending next step** | 将于 Wave 25 文档提交后立即执行 |

- **诚实顺延至 Wave 26**：移动与鸿蒙原生宿主工程（ArkTS `XComponent` + `hvigor`、`MateBook Pro` PC `2in1`、Android Kotlin/JNI `SurfaceView` + live `rquickjs`/UniFFI、iOS SwiftPM/`UIWindowScene`/`XCFramework`/Metal `SceneDirect`）、Win32 UIA 实时树、Wayland `SceneDirect`（受限于零 `unsafe` 规则与纯 Rust `wayland-backend` 缺少 `display_ptr`/`as_ptr`）及 `WorkbenchApp` `RecordedSceneFrame`/`set_scale_factor`、`examples/forma-shell-web-demo` 可选内嵌字体资源（避免默认 404 控制台告警），以及物理 RPi/桌面/移动端硅片签收。

## 7. Wave 26 移动端与 HarmonyOS 原生壳层实测增量矩阵（`8583506` / `8d2745b`）

> **证据边界与独立审查**：提交链路 `fa6aa14`（Wave 26A）→ `33f8f3e`（Wave 26B，`54 files, +7648/-592`）→ `8583506`（Wave 26C-Fix，`10 files, +233/-66`，关闭审查 `966c431f` 的 `2 Critical + 7 Important` 与 `arch-lint` `[pub-raw-pointer]`）→ `8d2745b`（Wave 26C-OHOS，`scripts/build-ohos-host.sh` `+13/-0`）；最终独立复审结论 **`APPROVE`**（`0 Critical / 0 Important`，根 `Cargo.lock` `uniffi == 0`）。模拟器/仿真器结果**不替代**物理硅片与商业 AGC 签收（`pending-physical-board` / `pending-commercial-agc` 不变）。

| 目标 / 命令 | Commit | 结果 | 关键证据 |
| --- | --- | --- | --- |
| iOS `27.2` Simulator（`iPhone 18 Pro` / Xcode `27.3` / Swift `6.4.4`） | `8583506` | **`135/0`**（`ios::*` `22/22`） | `2.30s`，0 ignored；`examples/forma-ios-host` `swift test` **`7/7`**、`iphonesimulator` Swift 6 `-typecheck` 0 warnings；Metal `SceneDirect`（`gpu_backend` drop-first）、`UITextInput`、`IosSafeInsets`、`set_scale_factor`、VoiceOver AccessKit、256 FIFO 队列 |
| `scripts/check-ios-rquickjs.sh` & `scripts/build-ios-xcframework.sh --sim-only` | `8583506` | exit **`0`** / exit **`0`** | `forma-runtime-ts` `rquickjs/bindgen`（`aarch64-apple-ios-sim`）；`FormaUniffi.xcframework`（`libforma_uniffi.a` `42M`、`Headers/FormaUniFFIFFI.h`、`Headers/module.modulemap`、`swift/FormaUniFFI.swift`） |
| Android 15 `pixel7_api35`（NDK `27.2.12479018`） | `8583506` | **`124/0`**（`android::*` `23/23`） | `0.48s`，0 ignored；`scripts/check-android.sh` exit **`0`**（`rquickjs/bindgen` on `aarch64-linux-android`） |
| `scripts/check-android-run.sh`（`pixel7_api35`） | `8583506` | exit **`0`**（`1m19s`） | **10 步交互式移动 Workbench v2 PASS**；`libforma_android_e2e.so` `3,982,328 B`、`classes.dex` `14,892 B`、**`forma-e2e.apk` `4,006,416 B`（`~3.82 MiB`，`< 7 MB` 预算余 `3,333,616 B`）**、全部 4 个 `PT_LOAD` 段 `0x4000`（16 KiB）对齐、`e2e_env dark=false hc=false reduced=false accent=Some([96, 118, 172, 255])`、`e2e_safe_area top=51.8 right=0.0 bottom=24.0 left=0.0`（注：自动化运行未注入 `e2e_back`） |
| HarmonyOS `MateBook Pro` `scripts/test-ohos-hap.sh`（API `26`） | `8583506` | exit **`0`**（`80s`） | **`DLSYM_SUMMARY ok=5/5`**、**`FORMA_TEST_RESULT passed=26 failed=0 exec_rc=127 sym_ok=5/5`**、`JS_RUNPROBE rc=0`；`forma-ohos-napi` **`5/0`**、`forma-runtime-ts` OHOS `rquickjs/bindgen` exit **`0`**（`19.60s`） |
| HarmonyOS `scripts/build-ohos-host.sh --sign-and-test`（`Mate 90 Pro` & `MateBook Pro`） | `8d2745b` | 双端 exit **`0`** | 打包 `libc++_shared.so` `1,262,504 B`，签名 `.hap` `~1.70 MB`；`Mate 90 Pro`：`FORMA_OHOS_HOST_READY rust_so=1`、`w=1280 h=2598 stride=5120 dark=0`、`FORMA_OHOS_XCOMPONENT_ONLOAD`；`MateBook Pro`：`FORMA_OHOS_HOST_READY rust_so=1`、`w=2091 h=1324 stride=8364 dark=0`、`FORMA_OHOS_XCOMPONENT_ONLOAD`（`forma_xcomponent_napi.cpp` 当前经 `OH_NativeWindow` 渲染首帧，待登记 `napi-ohos`） |
| UniFFI v0.33.0 & 证据清单对齐 | `8583506` | **`29/0`** & **`20/0`** | `gen-uniffi-bindings.sh` / `build-ios-xcframework.sh` 在 `bindings/forma-uniffi` 内执行（`uniffi.toml` 生效，零宿主符号链接）；Swift `FormaUniFFI` typecheck OK、Python import OK、根 `Cargo.lock` `uniffi == 0`；8/8 `manifest.json` 标记 `historical-stage6c-snapshot` + `superseded_by`；`spec04_workbench.rs` **`20/0`** |
| Final Dual Gate（`gate.sh` + Podman Linux） | pending | **pending next step** | 将于 Wave 26 docs 提交后立即执行 |

- **Post-Wave 26 诚实遗留边界**：物理移动/桌面/RPi 硅片签收（`pending-physical-board`）、商业 AGC 正式签名（`pending-commercial-agc`）、在 `DEPENDENCY-REGISTRY.md` 登记 `napi-ohos`/`napi-derive-ohos` 以接入完整 JS→Rust HarmonyOS 渲染、Win32 UIA 实时树、Wayland GPU `SceneDirect` + `WorkbenchApp` `RecordedSceneFrame`/`set_scale_factor`、`check-android-run.sh` 自动化 `e2e_back` 注入与 `preview.case_id` 打印修复、可选 `forma-shell-web-demo` 内嵌字体资源，以及可选 `libforma_ohos_host.so` `-static-libstdc++`。

## 8. Wave 27 跨平台实测增量矩阵（`796905d`）

> **证据边界与独立审查**：提交链路 `f10caa4`（Wave 27A：`windows-sys` COM 特性 + 计划，`Cargo.lock` 未改动）→ `9b2df5a`（Wave 27B，`24 files, +3523/-333`）→ `796905d`（Wave 27C-Fix，`3 files, +61/-10`，关闭审查 `1548e4ea` 全部 `2 Important + 1 Nit`）；最终独立复审 **`APPROVE`**（`0 Critical / 0 Important`）。虚拟机 / 模拟器 / ARM64 Prism 转译结果**不替代**物理硅片与商业 AGC 签收（`pending-physical-board` / `pending-commercial-agc`）。

| 目标 / 命令 | Commit | 结果 | 关键证据 |
| --- | --- | --- | --- |
| HarmonyOS `Mate 90 Pro`（API `26` 模拟器） | `796905d` | exit **`0`**（`41s`） | 签名 `.hap` `10,626,858 B`（含 `forma-platform` 默认特性嵌入 `libforma_ohos_napi.so` `10,044,256 B` [`~10.0 MB` / `9.58 MiB`] 的 Latin+CJK 字体；`-static-libstdc++` 无 `libc++_shared.so`，`libforma_ohos_host.so` 省 `845 KiB`）；**`FORMA_OHOS_FRAME_PRESENTED source=rust_cpu_backend w=1280 h=2598 stride=5120 dark=0 ax=3`** |
| HarmonyOS `MateBook Pro`（API `26` `2in1` 模拟器） | `796905d` | exit **`0`**（`56s`，重试 1 次） | 第 1 次遭遇瞬态模拟器/`hdc` 掉线，重试通过；签名 `.hap` `10,626,893 B`；**`FORMA_OHOS_FRAME_PRESENTED source=rust_cpu_backend w=2090 h=1324 stride=8360 dark=0 ax=3`**；`forma-ohos-napi` 宿主机单测 **`6/0`** |
| Windows `x86_64-pc-windows-gnu` 交叉编译 | `796905d` | exit **`0`**（0 warnings） | `forma-render --features gpu`、`forma-platform --features gpu` 均 exit `0` / 0 warnings；`forma-workbench` `x86_64-pc-windows-gnu` exit `0` |
| `Windows 11` `10.0.26300` **ARM64 Prism 转译 `x86_64`** | `796905d` | **`140/0`**（`0.72s`） | **`win32::*` `36/0`**（`0.09s`），全部 6 个目标 COM `IRawElementProviderSimple`/AccessKit/`Win32ShellBridge` 测试 `ok`（macOS `win32` **`20/0`**）；注：Prism 为 ARM64 转译 `x86_64`，不等同于物理 x64/DX12 真机签收 |
| macOS `forma-workbench` `SceneDirect` + HiDPI | `796905d` | **`6/0`** / **`20/0`** / PNG exit `0` | `forma-workbench --features gpu` **`6/0`**、`spec04_workbench` **`20/0`**；live `FORMA_GPU=1` exit `0`，`1120×700` PNG（`82,502 B`）；Metal `CAMetalLayer` 已挂载，因后台/无头窗口返回 `acquire failed: Occluded` 优雅回退至 `CpuPixels`（不宣称非遮挡 swapchain 直呈成功） |
| Android 15 `pixel7_api35`（`scripts/check-android-run.sh`） | `796905d` | exit **`0`**（`74s`） | **`e2e_back count=1`**、`extracted ax-tree.json: 27 shell nodes, case=ergonomic-form-card`、**`forma-e2e.apk` `4,010,512 B`（低于 `< 7 MB` 预算 `3,329,520 B`）**、4× `0x4000` 16 KiB `PT_LOAD`、`[android-e2e] PASS: e2e_input=9` |
| Web `scripts/check-web-e2e.sh` & `packages/forma-ts` | `796905d` | exit **`0`**（`30s`） & **`6/0`** | `raw_gz9 = 1,313,699 B`（余量 `259,165 B`）、`opt_gz9 = 1,364,810 B`（余量 `208,054 B`）、`E2E PASS`、裸 `/` 0 errors/404s、`formaLoadFont` 加固、`#case=selection-controls` `rebuilds_700ms=0` |
| iOS & 跨平台脚本基础设施 | `796905d` | 0 warnings / **`8/8`** | `surface_core.rs` 全 5 目标零警告（含 `aarch64-apple-ios-sim --features gpu` 0 warnings）；Swift `Int.min`/半代理对修复（`swift test` **`8/8`**）；`scripts/cross-check.sh` 统一 Podman `-v forma-cc-target:/target -e CARGO_TARGET_DIR=/target`；`scripts/check-ios-rquickjs.sh` POSIX `shlex` 单引号转义 |
| Final Dual Gate（`gate.sh` + Podman） | pending | **pending next step** | 将于 Wave 27 docs 提交后立即执行 |

- **Post-Wave 27 诚实遗留边界**：物理移动/桌面/RPi 硅片签收（`pending-physical-board`）、商业 AGC 正式签名（`pending-commercial-agc`）、`napi-ohos`/`napi-derive-ohos` 登记以打通 JS→Rust 直接 NAPI 绑定（及可选默认特性解耦将 `forma-ohos-napi` `.hap` 由 ~10 MB 缩至 `<2 MB`）、`gpu_window.rs` 将 `Occluded` 视为瞬态而非永久回退 CPU、Wayland GPU `SceneDirect`，以及非遮挡原生桌面 GPU 交互验收。
