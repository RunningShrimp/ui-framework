# `forma-embedded-mcu` 裸机交叉编译与仿真指南

面向 RP2350（ARM Cortex-M33 / Hazard3 + SSD1306 `128x64` OLED）与 ESP32-S3（Xtensa LX7 + ST7789 SPI TFT）的 `no_std` `StripRenderer` 与 1bpp 内置 CJK 子集字库（`HMI_CJK_16`，`7,980 B`）参考示例。

> **证据边界**：本目录中的宿主冒烟、QEMU 裸机仿真、Espressif QEMU 与 Wokwi 自动化配置均属于**仿真 / CI 验证**，不替代物理实板的上电复位至首帧 CS-low 时序、SPI DMA 吞吐与冷启动 `< 100 ms` 验收。实板状态保持 **`pending-hardware`**（详见 [`docs/acceptance/EMBEDDED-HARDWARE-PROOF.md`](../../docs/acceptance/EMBEDDED-HARDWARE-PROOF.md) 与 [`docs/acceptance/VM-AND-EMULATOR-SOLUTIONS.md`](../../docs/acceptance/VM-AND-EMULATOR-SOLUTIONS.md)）。

## 1. 宿主冒烟

```bash
cargo run --manifest-path examples/forma-embedded-mcu/Cargo.toml
# 输出示例（host simulation）:
# forma-embedded-mcu (host simulation): strip=128B font_flash=7980B strips=8 flushed=1024B
```

## 2. 裸机 `no_std` 交叉编译

CI（`.github/workflows/ci.yml` 的 `embedded-bare-metal` 任务）覆盖以下 3 个目标架构：

- `thumbv8m.main-none-eabihf`（ARM Cortex-M33，对应 RP2350）
- `thumbv7em-none-eabihf`（ARM Cortex-M4F）
- `riscv32imac-unknown-none-elf`（RISC-V 32IMAC）

```bash
rustup target add \
  thumbv8m.main-none-eabihf \
  thumbv7em-none-eabihf \
  riscv32imac-unknown-none-elf

for target in thumbv8m.main-none-eabihf thumbv7em-none-eabihf riscv32imac-unknown-none-elf; do
  echo "=== target: ${target} ==="
  RUSTFLAGS="-D warnings" cargo build --target "${target}" --release \
    -p forma-kernel -p forma-layout -p forma-design --no-default-features
  RUSTFLAGS="-D warnings" cargo build --target "${target}" --release \
    --manifest-path packages/forma-render-embedded/Cargo.toml --no-default-features
done
```

## 3. 本地 QEMU 裸机仿真

本机若已安装 QEMU，可按架构执行裸机 ELF（需配合带启动代码 / 向量表与 `64 KiB` bump heap 的 board-HAL 链接产物）：

```bash
# ARM Cortex-M33 (RP2350 同系 ARMv8-M 指令集)
qemu-system-arm -M mps2-an505 -nographic -semihosting \
  -kernel <path-to-thumbv8m-cortex-m33.elf>

# ARM Cortex-M4 (历史基线: crc32=0x6af62b04, strip=128B, font_flash=7980B)
qemu-system-arm -M mps2-an386 -nographic -semihosting \
  -kernel <path-to-thumbv7em-cortex-m4.elf>

# RISC-V 32 (历史基线: 与 Cortex-M4 逐字节一致 crc32=0x6af62b04)
qemu-system-riscv32 -M virt -bios none -nographic \
  -kernel <path-to-riscv32imac.elf>
```

上述 QEMU 输出均标注为**仿真验证**；物理 RP2350 与 ESP32-S3 实板冷启动与面板时序仍为 **`pending-hardware`**。

## 4. `wokwi-cli` 自动化仿真配置

`wokwi/` 目录包含两套无头场景配置（**严禁向仓库提交任何 token，仅通过环境变量 `WOKWI_CLI_TOKEN` 注入**）：

| 目录 | 目标板与外设 | 串口断言 |
| --- | --- | --- |
| `wokwi/rp2350-ssd1306/` | `board-pi-pico-2`（Target: `rp2350`）+ `board-ssd1306`（`128x64` I2C `Mono1Bpp`） | `strip=128B`、`crc32=0x6af62b04` |
| `wokwi/esp32s3-st7789/` | `board-esp32-s3-devkitc-1`（Target: `esp32-s3`）+ `wokwi-ili9341`（SPI `320x240` `Rgb565Le` 仿真替身） | `strip=6400B`、`flushed=` |

运行命令：

```bash
export WOKWI_CLI_TOKEN="<your-token-from-secret-store>"

# RP2350 + SSD1306 OLED
wokwi-cli examples/forma-embedded-mcu/wokwi/rp2350-ssd1306 \
  --scenario scenario.yml \
  --timeout 30000

# ESP32-S3 + SPI TFT (wokwi-ili9341 stand-in for ST7789)
wokwi-cli examples/forma-embedded-mcu/wokwi/esp32s3-st7789 \
  --scenario scenario.yml \
  --timeout 30000
```

说明：
- `wokwi.toml` 严格遵循官方 `[wokwi]` schema（`version`、`firmware`、`elf`），`firmware` 与 `elf` 指向 board-HAL / ESP-IDF 构建输出占位路径；接入具体板级 HAL 固件后可直接驱动上述场景。
- Wokwi 官方内置器件库目前不含 `ST7789`，因此 `esp32s3-st7789/diagram.json` 采用内置 `wokwi-ili9341` 作为 SPI TFT 仿真替身（标准引脚 `VCC`/`GND`/`CS`/`RST`/`D/C`/`MOSI`/`SCK`）；如需精确校验 ST7789 初始化命令序列，需接入自定义 `chip-st7789` 模型或在物理实板上验证。
- `strip=128B` 对应 `128x64 Mono1Bpp`（`strip_height=8`），`strip=6400B` 对应 `320x240 Rgb565Le`（`strip_height=10`）。
- 未配置 `WOKWI_CLI_TOKEN` 时仅做本地 JSON/TOML/YAML 语法校验；Wokwi 云端/CLI 实跑与物理板实测均待凭据/硬件就绪（`pending-hardware`）。

## 5. Espressif QEMU（ESP32-S3）

上游 Homebrew `qemu-system-xtensa`（例如 QEMU `11.1.4`）机型列表仅包含 `kc705` / `lx200` / `lx60` / `ml605` / `sim` / `virt` / `none`，**不含 `esp32s3` 机型**，无法直接仿真 ESP32-S3 固件。

需使用官方 Espressif QEMU fork（`espressif/qemu`）配合 `esp_lcd_qemu_rgb` 虚拟帧缓冲（无头 CI 设置 `SDL_VIDEODRIVER=dummy`）：

```bash
# 通过 ESP-IDF 安装预编译 qemu-xtensa（espressif/qemu）
idf_tools.py install qemu-xtensa

# 构建并在虚拟帧缓冲中启动 ESP32-S3 QEMU（无头环境加 SDL_VIDEODRIVER=dummy）
SDL_VIDEODRIVER=dummy idf.py qemu --graphics monitor
```

`espressif/qemu` 不模拟物理 ST7789 SPI 芯片，真实 ST7789 SPI 协议与初始化时序请使用 `wokwi-cli` 或物理实板（**`pending-hardware`**）。
