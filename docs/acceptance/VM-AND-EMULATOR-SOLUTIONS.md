# Apple Silicon (`arm64`) 虚拟机与仿真器方案指南

> **范围与原则**：本文档基于本机已核验环境与上游工具能力整理，覆盖当前 5 个 `pending-hardware` / `pending-sdk` 目标。虚拟化、内核虚拟设备（`vkms` / `uinput`）与仿真器验证均不替代物理实板冷启动、HDMI VBlank 或商业签名签收。配套实测记录见 [`EMBEDDED-HARDWARE-PROOF.md`](./EMBEDDED-HARDWARE-PROOF.md)。

## 1. 总览对比

| 目标平台 | 本机 (`macOS arm64`) 当前状态 | 推荐 VM / 仿真方案 | 仍需真实硬件 / 外部凭据的边界 |
| --- | --- | --- | --- |
| 原生 Linux Wayland socket 传输 | **100% 本地可闭环**（已建 `localhost/forma-wayland-vm:trixie`） | 在 `crates/forma-platform/src/linux/wayland.rs` 补齐 Unix socket + Wayland wire protocol，直连容器内 `weston 14.0.2-1` headless socket | 无硬件阻塞；实机 GPU 合成、多显示器分数缩放与真输入法候选窗仍建议桌面实测 |
| Raspberry Pi 4B / 5 (`DRM/KMS` + `evdev`) | **层级 1 已运行**（`podman-machine-default` Linux `7.2.7` + `vkms` + `/dev/uinput`） | 层级 2：UTM 或 `qemu-system-aarch64 -M virt,accel=hvf -cpu host -device virtio-gpu-pci` | 物理树莓派冷启动 `< 100 ms`、真实 `vc4-kms-v3d` HDMI VBlank 与 USB/I2C 触摸面板 |
| RP2350 (Cortex-M33 / Hazard3 + SSD1306 SPI OLED) | **层级 1 已运行**（`mps2-an386` Cortex-M4 + RISC-V `virt`；本机已装 `mps2-an505`） | `mps2-an505` (Cortex-M33) -> `rp2350-emu` / `rp2350js` -> `wokwi-cli` 或 Renode SPI OLED | 真实 SPI 时钟/上电复位至首帧 CS-low 波形与 OLED 物理面板对比度 |
| ESP32-S3 (Xtensa LX7 + ST7789 SPI TFT) | 上游 `qemu-system-xtensa` (QEMU `11.1.4`) **不含 `esp32s3` 机型** | 官方 Espressif QEMU fork (`espressif/qemu`, `esp_lcd_qemu_rgb`)；真 SPI ST7789 走 `wokwi-cli` 或 Renode | 物理 ESP32-S3 SPI DMA 吞吐、ST7789 初始化时序与实板冷启动耗时 |
| HarmonyOS NEXT (API 12+ / Stage / NAPI / AGC) | **DevEco Studio `26.0.1` 已安装**（含 5 台已部署 arm64 模拟器；`hvigorw`/`hdc`/`Emulator` 未加入 `$PATH`） | 直接调用 `/Applications/DevEco-Studio.app/Contents/tools/emulator/Emulator -noWindow` + `hvigorw` + `hdc` + `hap-sign-tool.jar`；开源补充 OpenHarmony `arm64_virt` QEMU | 将工具加入 `$PATH`、商业 AGC `.p12`/`.p7b`/`.cer` 签名证书（注入 `scripts/ohos-package-release.sh`）、真机 NAPI/HMAF/AGC 验收（`pending-hardware`） |

## 2. 分目标方案说明

### 2.1 原生 Linux Wayland socket 传输（非硬件阻塞）

- **现状**：本地已构建 `localhost/forma-wayland-vm:trixie`，内含 `weston 14.0.2-1 --backend=headless-backend.so --socket=wayland-0`。
- **闭环路径**：当前 `crates/forma-platform/src/linux/wayland.rs` 仅含协议状态机骨架，尚未接入真实 Unix socket 传输。补齐真实 Unix socket 与 Wayland wire protocol 即可 100% 本地闭环，支持以下两条实现路线之一：
  1. 零新增外依：实现最小 `wl_display` / `wl_registry` / `wl_compositor` / `wl_shm` / `xdg_wm_base` 线协议，配合 `memfd_create` 与 `SCM_RIGHTS` `sendmsg` 传递共享内存缓冲 fd；
  2. 先在 `docs/design/DEPENDENCY-REGISTRY.md` 登记 `wayland-client` 后接入官方客户端库。
- **验收目标**：直连 `weston` headless 容器完成真实帧提交、`xdg_surface` configure 往返，并实测客户端 `VmRSS < 40 MB`。

### 2.2 Raspberry Pi 4B / 5 (`DRM/KMS` + `evdev`)

- **层级 1（已运行）**：`podman-machine-default`（Linux `7.2.7` AppleHV VM）挂载 `vkms`（`/dev/dri/card0`，支持 `DRM_IOCTL_MODE_ATOMIC`）及 `/dev/uinput` 虚拟触摸设备热插拔，已用于验证 `DrmKmsPipeline` 原子翻页与 `EvdevHotplugManager` `ENODEV` 摘除/重连校准保留。
- **层级 2（完整 ARM64 Linux 桌面 / 多核 VM）**：使用 UTM 或 `qemu-system-aarch64 -M virt,accel=hvf -cpu host -device virtio-gpu-pci`，提供标准 `virtio-gpu` DRM/KMS 与完整 systemd/udev 环境，适合验证启动服务、权限组（`video` / `input`）与多核调度。
- **已确认限制**：上游 `qemu-system-aarch64 -M raspi4b` 仅支持串口无头引导（`ttyAMA0`），**不模拟 VideoCore VI（`vc4-kms-v3d`）图形管线**。物理树莓派冷启动 `< 100 ms` 与真实 HDMI VBlank 仍需实板最终签收。

### 2.3 RP2350 (ARM Cortex-M33 / Hazard3 + SSD1306 SPI OLED)

- **层级 1（已运行）**：当前通过 `qemu-system-arm -M mps2-an386`（Cortex-M4）与 `qemu-system-riscv32 -M virt` 验证 `Mono1Bpp` 条带光栅一致性（双架构 `crc32=0x6af62b04`）。可直接升级至本机已安装的 `qemu-system-arm -M mps2-an505`（Cortex-M33，`thumbv8m.main-none-eabihf`），贴近 RP2350 的 ARMv8-M 指令集。
- **层级 2（RP2350 专用外设仿真）**：
  - `rp2350-emu`：纯 Rust 实现，包含双核 M33 / Bootrom / XIP / PIO / DMA / SPI0-1 外设；
  - `rp2350js`：覆盖 M33 + Hazard3、GDB 调试桩与 SPI hook。
- **层级 3（可视化 SPI OLED / CI 自动化）**：
  - `wokwi-cli`：原生支持 `target = "rp2350"` + `board-ssd1306` 与 YAML 自动化场景脚本（需要 `WOKWI_CLI_TOKEN`）；
  - **Renode**：支持 macOS arm64 原生运行，可通过 `.repl` / `.resc` 描述硬件并挂载 SPI OLED analyzer 做 CI 断言。

### 2.4 ESP32-S3 (Xtensa LX7 + ST7789 SPI TFT)

- **本机已核验事实**：Homebrew 上游 `qemu-system-xtensa`（QEMU `11.1.4`）机型列表仅含 `kc705` / `lx200` / `lx60` / `ml605` / `sim` / `virt` / `none`，**不含 `esp32s3` 机型**，无法直接跑 ESP32-S3 固件。
- **官方本地仿真**：使用 Espressif QEMU fork（`espressif/qemu`），通过 ESP-IDF 的 `idf_tools.py install qemu-xtensa` 安装 macOS arm64 预编译版。该 fork 不模拟物理 ST7789 SPI 芯片，显示验证需走 `esp_lcd_qemu_rgb` 虚拟帧缓冲，并在无头 CI 中配合 `SDL_VIDEODRIVER=dummy`。
- **真 ST7789 SPI 仿真 / CI 方案**：
  - `wokwi-cli`：原生支持 `board-esp32-s3-devkit-1` + `board-st7789` SPI 连线，支持 `--expect-text` / `--scenario` 自动化校验（需要 `WOKWI_CLI_TOKEN`）；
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
- **开源补充**：OpenHarmony `arm64_virt` QEMU 镜像适合验证底层 NAPI 与 OS 适配层，但不包含商业 HarmonyOS NEXT 的 HMAF/AGC 能力。
- **待闭环与商业发布边界**：仍需将 `hvigorw` / `hdc` / `Emulator` 加入 `$PATH`；正式上架所需的商业 AGC 签名证书（`.p12` / `.p7b` / `.cer`）继续仅通过环境变量注入 `scripts/ohos-package-release.sh`（严禁入仓），物理 HarmonyOS 真机签收标记 `pending-hardware`。

## 3. 推荐执行优先级

1. **原生 Wayland wire transport**：在现有 `localhost/forma-wayland-vm:trixie` (`weston`) 容器上直接完成真实 socket 帧提交与 `VmRSS < 40 MB` 验收（投入产出比最高，零外部依赖/硬件依赖）。
2. **QEMU `mps2-an505` Cortex-M33 + `rp2350-emu`**：先将 ARM 裸机验证从 `mps2-an386` 升级到 Cortex-M33，再接入 `rp2350-emu` 验证 Bootrom/XIP/DMA/SPI 行为。
3. **`wokwi-cli` / Espressif QEMU (`ESP32-S3` + `ST7789`)**：本地用 `espressif/qemu` + `esp_lcd_qemu_rgb` 验证渲染管线，CI 用 `wokwi-cli` 覆盖真实 SPI ST7789/SSD1306 协议时序。
4. **DevEco Studio `26.0.1` 无头 CLI 模拟器**：本机已就绪 5 台 arm64 模拟器（如 `Mate 90 Pro`），将 `hvigorw` / `hdc` / `Emulator` 加入 `$PATH` 后即可接入 `Emulator -noWindow` + `hvigorw` + `hdc` + `hap-sign-tool.jar` 自动安装与冒烟脚本（商业 AGC 签名证书仍由环境变量注入）。
5. **物理实板最终签收**：完成树莓派 4B/5（冷启动 `< 100 ms` + HDMI VBlank）、RP2350 + SSD1306、ESP32-S3 + ST7789 与 HarmonyOS NEXT 真机/签名上架的最终证据归档。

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
