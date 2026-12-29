# Apple Silicon (`arm64`) 虚拟机与仿真器方案指南

> **范围与原则**：本文档基于本机已核验环境与上游工具能力整理，覆盖当前 5 个 `pending-hardware` / `pending-sdk` 目标。虚拟化、内核虚拟设备（`vkms` / `uinput`）与仿真器验证均不替代物理实板冷启动、HDMI VBlank 或商业签名签收。配套实测记录见 [`EMBEDDED-HARDWARE-PROOF.md`](./EMBEDDED-HARDWARE-PROOF.md)。

## 1. 总览对比

| 目标平台 | 本机 (`macOS arm64`) 当前状态 | 推荐 VM / 仿真方案 | 仍需真实硬件 / 外部凭据的边界 |
| --- | --- | --- | --- |
| 原生 Linux Wayland socket 传输 | **已闭环并实测通过**（`weston 14.0.2-1` live socket，`5/5` tests in `0.01s`，`11.09 MiB` RSS，零 `libgtk-4`/`libglib-2`/`libpango-1` 链接） | 零外依 Unix socket + `wl_shm`（`memfd_create` + `SCM_RIGHTS` + `xdg-shell` + `wl_buffer.release`）已落地 `crates/forma-platform/src/linux/{ffi,wayland}.rs` | 无硬件阻塞；实机 GPU/DMA-BUF 合成、多显示器分数缩放与物理输入法候选窗仍属桌面后续实测 |
| Raspberry Pi 4B / 5 (`DRM/KMS` + `evdev`) | **层级 1 已运行**（`podman-machine-default` Linux `7.2.7` + `vkms` + `/dev/uinput`） | 层级 2：UTM 或 `qemu-system-aarch64 -M virt,accel=hvf -cpu host -device virtio-gpu-pci` | 物理树莓派冷启动 `< 100 ms`、真实 `vc4-kms-v3d` HDMI VBlank 与 USB/I2C 触摸面板 |
| RP2350 (Cortex-M33 / Hazard3 + SSD1306 SPI OLED) | **层级 1 已实测通过**（`mps2-an505` Cortex-M33 `thumbv8m.main-none-eabihf`，`ELF=143,988 B`，`crc32=0x6af62b04`；CI 已接线 `thumbv8m.main-none-eabihf`） | Wokwi 配置已落仓 `examples/forma-embedded-mcu/wokwi/rp2350-ssd1306/`（`board-pi-pico-2` + `board-ssd1306`）；进阶可接 `rp2350-emu` / `rp2350js` 或 Renode SPI OLED | 真实 SPI 时钟/上电复位至首帧 CS-low 波形与 OLED 物理面板对比度（`pending-hardware`） |
| ESP32-S3 (Xtensa LX7 + ST7789 SPI TFT) | 上游 `qemu-system-xtensa` (QEMU `11.1.4`) **不含 `esp32s3` 机型**；Wokwi 配置已落仓 | 官方 Espressif QEMU fork (`espressif/qemu`, `esp_lcd_qemu_rgb`)；Wokwi `examples/forma-embedded-mcu/wokwi/esp32s3-st7789/`（`board-esp32-s3-devkitc-1` + `wokwi-ili9341` SPI TFT 替代；Wokwi 无内置 `board-st7789`）或 Renode | 物理 ESP32-S3 SPI DMA 吞吐、ST7789 初始化时序与实板冷启动耗时（`pending-hardware`） |
| HarmonyOS NEXT (API 12+ / Stage / NAPI / AGC) | **`Mate 90 Pro` headless CLI 已实测通过**（`OpenHarmony-7.0.0.130` / API `26`，`324 passed, 0 failed` 含 `forma_ohos_napi` `1/0` 与 `13/13 harmonyos::*`，`-screenshot` `392,894 B` PNG，`-uiLayout` `16` 行） | 直接调用 `/Applications/DevEco-Studio.app/Contents/tools/emulator/Emulator -noWindow -hdcPort 10000` + `clang --target=aarch64-linux-ohos` + `hvigorw` + `hdc` + `hap-sign-tool.jar` | 将工具加入 `$PATH`、商业 AGC `.p12`/`.p7b`/`.cer` 签名证书（`pending-sdk`，注入 `scripts/ohos-package-release.sh`）、真机 NAPI/HMAF/AGC 验收（`pending-hardware`） |

## 2. 分目标方案说明

### 2.1 原生 Linux Wayland socket 传输（已闭环并实测通过）

- **现状**：Wave 17 已在 `crates/forma-platform/src/linux/{ffi,wayland}.rs` 实现**零新增外依**的原生 Unix socket + `wl_shm` 线协议传输（`wl_display` / `wl_registry` / `wl_compositor` / `wl_shm` / `xdg_wm_base`，配合 `memfd_create` 与 `SCM_RIGHTS` 传递共享内存 fd、`xdg-shell` configure 往返及 `wl_buffer.release` 生命周期管理）。
- **安全与边界**：`unsafe` 严格隔离在 `crates/forma-platform/src/linux/ffi.rs`；socket 路径执行目录穿越校验；仅在收到 compositor `wl_buffer.release` 后才发送 `wl_buffer.destroy`；无任何 `libgtk-4` / `libglib-2` / `libpango-1` 动态链接。
- **实测验收**：直连 `localhost/forma-wayland-vm:trixie` 容器内 `weston 14.0.2-1 --backend=headless-backend.so --socket=wayland-0` 实跑通过：
  - Wayland 测试：**`5/5` 通过**（`0.01s`，含真实 SHM 往返测试 `wayland_live_compositor_shm_roundtrip_when_display_available`）；
  - 编译与依赖：`RUSTFLAGS="-D warnings"` 零警告；`ldd` 确认 **0** GTK/GLib/Pango 链接；
  - 内存占用：测试进程 `wayland_test_max_rss_kb=11360`（**`11.09 MiB`**，远低于 `40 MB` 阈值；`weston` `15.4 MiB`）。
- **后续桌面/硬件项**：GPU/DMA-BUF 零拷贝合成、多显示器分数缩放与物理输入法候选窗留作桌面后续跟进。

### 2.2 Raspberry Pi 4B / 5 (`DRM/KMS` + `evdev`)

- **层级 1（已运行）**：`podman-machine-default`（Linux `7.2.7` AppleHV VM）挂载 `vkms`（`/dev/dri/card0`，支持 `DRM_IOCTL_MODE_ATOMIC`）及 `/dev/uinput` 虚拟触摸设备热插拔，已用于验证 `DrmKmsPipeline` 原子翻页与 `EvdevHotplugManager` `ENODEV` 摘除/重连校准保留。
- **层级 2（完整 ARM64 Linux 桌面 / 多核 VM）**：使用 UTM 或 `qemu-system-aarch64 -M virt,accel=hvf -cpu host -device virtio-gpu-pci`，提供标准 `virtio-gpu` DRM/KMS 与完整 systemd/udev 环境，适合验证启动服务、权限组（`video` / `input`）与多核调度。
- **已确认限制**：上游 `qemu-system-aarch64 -M raspi4b` 仅支持串口无头引导（`ttyAMA0`），**不模拟 VideoCore VI（`vc4-kms-v3d`）图形管线**。物理树莓派冷启动 `< 100 ms` 与真实 HDMI VBlank 仍需实板最终签收。

### 2.3 RP2350 (ARM Cortex-M33 / Hazard3 + SSD1306 SPI OLED)

- **层级 1（已实测通过 + CI 已接线）**：已通过 `qemu-system-arm -M mps2-an386`（Cortex-M4，`ELF=144,320 B`）、**`qemu-system-arm -M mps2-an505`（Cortex-M33，`thumbv8m.main-none-eabihf`，`ELF=143,988 B`）** 与 `qemu-system-riscv32 -M virt`（`ELF=99,692 B`）完成三架构 `Mono1Bpp` 条带光栅一致性验证，**三方逐字节 `crc32=0x6af62b04` 完全一致**；`.github/workflows/ci.yml` 已接线 `thumbv8m.main-none-eabihf` 裸机交叉构建检查。
- **层级 2（RP2350 专用外设仿真）**：
  - `rp2350-emu`：纯 Rust 实现，包含双核 M33 / Bootrom / XIP / PIO / DMA / SPI0-1 外设；
  - `rp2350js`：覆盖 M33 + Hazard3、GDB 调试桩与 SPI hook。
- **层级 3（可视化 SPI OLED / CI 自动化）**：
  - `wokwi-cli`：已落仓 `examples/forma-embedded-mcu/wokwi/rp2350-ssd1306/`（严格 `{version, firmware, elf}` `wokwi.toml` schema，使用 `board-pi-pico-2` + `board-ssd1306` 部件与 `scenario.yml`，用法见 `examples/forma-embedded-mcu/README.md`；CI 实跑需 `WOKWI_CLI_TOKEN`）；
  - **Renode**：支持 macOS arm64 原生运行，可通过 `.repl` / `.resc` 描述硬件并挂载 SPI OLED analyzer 做 CI 断言。

### 2.4 ESP32-S3 (Xtensa LX7 + ST7789 SPI TFT)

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
- **开源补充**：OpenHarmony `arm64_virt` QEMU 镜像适合验证底层 NAPI 与 OS 适配层，但不包含商业 HarmonyOS NEXT 的 HMAF/AGC 能力。
- **待闭环与商业发布边界**：仍需将 `hvigorw` / `hdc` / `Emulator` 加入 `$PATH`；正式上架所需的商业 AGC 签名证书（`.p12` / `.p7b` / `.cer`）继续仅通过环境变量注入 `scripts/ohos-package-release.sh`（严禁入仓，`pending-sdk`），物理 HarmonyOS 真机签收标记 `pending-hardware`。

## 3. 推荐执行优先级

1. **原生 Wayland wire transport（已完成）**：已在 `localhost/forma-wayland-vm:trixie` (`weston 14.0.2-1`) 完成零外依 Unix socket + `wl_shm` 真实帧提交验收（`5/5` passed，`11.09 MiB` RSS，零 GTK/GLib/Pango 链接）。
2. **QEMU `mps2-an505` Cortex-M33 + CI + Wokwi（部分完成）**：已完成 `mps2-an505` 实测（`ELF=143,988 B`，三方 `crc32=0x6af62b04`）、`.github/workflows/ci.yml` `thumbv8m.main-none-eabihf` 接线及 `rp2350-ssd1306` Wokwi 配置；后续可按需接入 `rp2350-emu` 验证 Bootrom/XIP/DMA/SPI 行为及 CI `WOKWI_CLI_TOKEN` 实跑。
3. **`wokwi-cli` / Espressif QEMU (`ESP32-S3` + SPI TFT)（Wokwi 配置已就绪）**：已落仓 `examples/forma-embedded-mcu/wokwi/esp32s3-st7789/`（`board-esp32-s3-devkitc-1` + `wokwi-ili9341`）；后续可接入 `WOKWI_CLI_TOKEN` 与本地 `espressif/qemu` + `esp_lcd_qemu_rgb` 进一步覆盖显示与协议时序。
4. **DevEco Studio `26.0.1` 无头 CLI 模拟器（E2E 实测已通过）**：已完成 `Mate 90 Pro` `-noWindow -hdcPort 10000` 全量交叉测试（`324 passed, 0 failed`）及截图/布局探针；后续待将 `hvigorw` / `hdc` / `Emulator` 加入 `$PATH` 并由环境变量注入商业 AGC 签名证书（`pending-sdk`）。
5. **物理实板与商业凭据最终签收（待办）**：完成树莓派 4B/5（冷启动 `< 100 ms` + HDMI VBlank）、RP2350 + SSD1306、ESP32-S3 + ST7789、商业 AGC 签名（`pending-sdk`）与 HarmonyOS NEXT 真机（`pending-hardware`）的最终证据归档。

## 4. Parallels Desktop 27.1.0 本地三虚机实测矩阵

> **证据边界**：以下数据均为 Parallels Desktop `27.1.0` 本地虚拟机与指令转译（`RosettaLinux` / Windows Prism）实测结果，不替代 [`EMBEDDED-HARDWARE-PROOF.md`](./EMBEDDED-HARDWARE-PROOF.md) 第 5 节的物理实板签收（`pending-hardware`）。全部 3 台虚机在测试完成后均已干净恢复为 `suspended` 状态。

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
