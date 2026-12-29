# SPEC-V3-04: 嵌入式 Phase E2（真实 DRM/KMS、CJK 位图字体与 MCU 真机实证）

> **状态**：Draft · **日期**：2026-12-28  
> **代码基线**：`HEAD` `558a51a`（`origin/main` 同步）  
> **所属 Crate / 目录**：`crates/forma-platform`（L3 `linux/`）· `crates/forma-render`（L1 `embedded/`）· `crates/forma-cli`（L4 `bake-font`）· `.github/workflows/ci.yml` · `examples/forma-embedded-{rpi,mcu}/`  
> **分层检查**：保持 `ADR-018` 11 核心 crate 单向 DAG；嵌入式核心路径（`forma-kernel`, `forma-layout`, `forma-design`, `forma-render --no-default-features --features embedded`）MUST 保持 `no_std + alloc`、**0 `unsafe`**（除板级 HAL 外）  
> **关联文档**：[TASK-CHARTER.md](./TASK-CHARTER.md) · [ADR-017](../../adr/ADR-017-CODE-IS-A-LIABILITY.md) · [ADR-018](../../adr/ADR-018-RADICAL-REFACTOR-AND-BOUNDARY-CONSOLIDATION.md) · [ADR-022](../../adr/ADR-022-EMBEDDED-LOW-RESOURCE-GRAPHICS.md)

---

## 1. 现状审计（Grounded Current-State Audit）

核对自 `HEAD 558a51a`（已确认 `DirectStripRenderer`、`BitmapFont`、`DrmKmsPipeline` 纯安全模型均已落地）：

| 子系统 | 精确文件与符号定位 | 当前真实缺口 |
| --- | --- | --- |
| DRM/KMS 缺真实 `ioctl` | `crates/forma-platform/src/linux/fbdev.rs:615-793` `DrmKmsCapability`/`DrmKmsPipeline`；`linux/ffi.rs` | `fbdev.rs` 仅含纯安全状态机，**`linux/ffi.rs` 零 DRM/KMS `ioctl`/dumb buffer/VBlank 绑定** |
| `evdev` 缺热插拔重连 | `crates/forma-platform/src/linux/ffi.rs:788` `open_evdev`、`fbdev.rs:511` `EvdevDecoder` | 设备拔出后读返回 `ENODEV`/`EIO` 无法自动探测重连并保持旋钮/触控校准 |
| 缺离线 CJK 位图子集 | `crates/forma-render/src/embedded/font.rs:230-342` `BitmapFont`/`BuiltinFont5x7` | 仅内置 5×7 ASCII（475 B），无离线烘焙工具产出 12px/16px CJK+Latin 静态 `no_std` 表 |
| 缺裸机双架构 CI 门禁 | `.github/workflows/ci.yml` | 尚未对 `thumbv7em-none-eabihf` 与 `riscv32imac-unknown-none-elf` 执行自动编译与段体积校验 |
| 缺真机启动与帧率实证 | `examples/` | 尚无树莓派（DRM/KMS + 触控/旋钮）与 MCU（RP2350/ESP32-S3）实测 `< 100 ms` 冷启动证据文档 |

---

## 2. 破坏性变更与删除清单（ADR-017: Code is a Liability）

| 删除 / 替换目标 | 所在位置 | 替代方案 | ADR-017 理由 |
| --- | --- | --- | --- |
| `DrmKmsCapability::probe()` 纯静态占位探测 | `crates/forma-platform/src/linux/fbdev.rs:644` | Linux 下真实探测 `/dev/dri/card*` `ioctl`，无设备时安全返回不可用并回退 `FbdevSurface` | 消灭“有模型无驱动”的纸面状态 |
| MCU 示例引用大体积 OTF 字体风险 | 外部/示例配置 | 统一走 `forma-cli bake-font` 生成按字符集裁剪的 `no_std` `BakedBitmapFont` | 杜绝 `1.74 MiB` OTF 撑爆 MCU Flash |

---

## 3. 核心架构与精确 API 契约

### 3.1 真实 Linux DRM/KMS FFI（`crates/forma-platform/src/linux/ffi.rs`）

封装纯安全句柄 `DrmCardHandle`，仅内部调用 `libc::ioctl` / `mmap` / `poll`：
- `open_primary_card(path: &str) -> Result<DrmCardHandle, FormaError>`
- `query_preferred_mode(&self) -> Result<DrmMode, FormaError>`（`DRM_IOCTL_MODE_GETRESOURCES` / `GETCONNECTOR` / `GETCRTC`）
- `create_dumb_pair(&self, w: u32, h: u32, bpp: u32) -> Result<[DumbBuffer; 2], FormaError>`（`CREATE_DUMB` + `MAP_DUMB` + `ADDFB2`）
- `submit_flip(&mut self, commit: &DrmAtomicCommit) -> Result<(), FormaError>`（优先 `DRM_IOCTL_MODE_ATOMIC`，内核驱动不支持时自动降级 `DRM_IOCTL_MODE_PAGE_FLIP`）
- `wait_vblank(&self, timeout_ms: u32) -> Result<u64, FormaError>`（`poll` + `read` `DRM_EVENT_FLIP_COMPLETE`）
- 驱动层错误码或 `/dev/dri/card0` 不存在时，由 `EmbeddedDisplayBackend::open_best_effort()` 自动降级到 `FbdevSurface`。

### 3.2 `evdev` 热插拔管理器（`crates/forma-platform/src/linux/hotplug.rs`）

```rust
/// 零阻塞 `evdev` 设备热插拔监督器（保存触控校准与旋钮状态）。
pub struct EvdevHotplugManager {
    // 扫描目录、重试退避间隔、已挂载 fd 列表与校准表
}
```
- 单帧内最多耗费 `0` 阻塞时间（`O_NONBLOCK` + 按周期 `>= 500 ms` 扫目录或 `inotify`），支持设备热拔除安全关闭 fd 与重新插入恢复 `TouchAxisCalibration`。

### 3.3 离线烘焙 `BakedBitmapFont` 与 `forma-cli bake-font`

CLI 命令契约：
```bash
forma bake-font \
  --font <path.ttf|otf> \
  --charset <path.txt> \
  --size 16 \
  --bpp 1 \
  --name HMI_CJK_16 \
  --out <src/generated_font.rs>
```
生成的静态 Rust 文件实现 `forma_render::embedded::font::BitmapFont`（零 `std`、零堆分配、零外依）：
- 支持 `--bpp 1`（Mono1bpp OLED/电泳屏，极小 Flash）与 `--bpp 4`（灰度抗锯齿 TFT）。
- 自动去重并按 Unicode 码点排序，查表采用二分 `binary_search_by_key`（O(log N)）。
- 强制打印最终 Flash 占用字节数（`glyph_table + bitmap_data`）与缺字统计。

### 3.4 裸机 CI 与硬件实证目录

- `.github/workflows/ci.yml` 新增 `embedded-bare-metal` Job：
  - `rustup target add thumbv7em-none-eabihf riscv32imac-unknown-none-elf`
  - 逐 crate 编译 `forma-kernel`, `forma-layout`, `forma-design`, `forma-render --no-default-features --features embedded`
  - 检查无 warning、记录 `.text`/`.rodata`/`.bss` 报告。
- 示例与实证：
  - `examples/forma-embedded-rpi/`（DRM/KMS + 触控 + 旋钮 + `HMI_CJK_16`）
  - `examples/forma-embedded-mcu/`（`no_std` 目标 RP2350 / ESP32-S3，`DirectStripRenderer`）
  - `docs/acceptance/EMBEDDED-HARDWARE-PROOF.md`（板型、固件 commit、冷启动时间 `< 100 ms` 测法、帧率、条带 RAM、实拍/逻辑分析仪时间戳）。

---

## 4. 规范性需求（Normative Requirements）

- **SPEC-V3-04-R1**：`crates/forma-platform/src/linux/ffi.rs` MUST 实现真实 DRM/KMS `ioctl`（资源探测、双缓冲 dumb buffer、`ATOMIC` 翻页与 legacy `PAGE_FLIP` 降级、VBlank 事件等待）并接入 `DrmKmsPipeline`；无 DRM 设备或打开失败时 MUST 自动回退 `FbdevSurface`。
- **SPEC-V3-04-R2**：Linux 嵌入式后端 MUST 提供非阻塞 `evdev` 热插拔重连能力，在设备拔出（`ENODEV`/`EIO`）后不得 crash 或卡死 UI 帧，重插后 MUST 恢复既有 `TouchAxisCalibration`。
- **SPEC-V3-04-R3**：`forma-cli` MUST 新增 `bake-font` 子命令生成实现 `BitmapFont` 的静态 `no_std` CJK+Latin 12px/16px 字体表；`DirectStripRenderer` 在 `128×64` Mono1bpp 下的单条带工作缓冲 MUST `<= 128 B`，在 `320×240` RGB565 SPI TFT 下 strip 缓冲 `<= 8 KiB` 且宿主/基准吞吐 `>= 30 FPS`。
- **SPEC-V3-04-R4**：`.github/workflows/ci.yml` MUST 新增 `thumbv7em-none-eabihf` 与 `riscv32imac-unknown-none-elf` 裸机交叉编译门禁，覆盖 `forma-kernel`、`forma-layout`、`forma-design`、`forma-render --no-default-features --features embedded`。
- **SPEC-V3-04-R5**：MUST 交付 `examples/forma-embedded-rpi/`、`examples/forma-embedded-mcu/` 及诚实记录的 `docs/acceptance/EMBEDDED-HARDWARE-PROOF.md`，包含树莓派与 RP2350/ESP32-S3 实测首帧冷启动 `< 100 ms` 数据（无硬件时显式标记 `pending-hardware` 禁止伪造 ✅）。

---

## 5. 可证伪验收标准（Falsifiable Acceptance Criteria）

- **SPEC-V3-04-AC1**：`DrmKmsPipeline` 与 `DrmCardHandle` 在 mock/Linux 容器测试中验证 `ATOMIC` 不支持时自动降级 `PAGE_FLIP`、无 `/dev/dri/card0` 时自动降级 `FbdevSurface` 且零 panic。
- **SPEC-V3-04-AC2**：`EvdevHotplugManager` 注入 `ENODEV` 模拟拔出后立即卸载坏 fd，下一扫描周期重新挂载新节点后 `TouchAxisCalibration` 映射值与拔出前一致。
- **SPEC-V3-04-AC3**：执行 `forma bake-font --size 16 --bpp 1` 生成包含 ASCII + 常用 100 个中文字符的静态表后，文件可独立通过 `no_std` 编译，查询未收录字符返回 `None`/替代框且不 panic。
- **SPEC-V3-04-AC4**：`DirectStripRenderer` 单测断言：`128×64` Mono1bpp 条带缓冲 `size_of_or_len <= 128` 字节；`320×240` RGB565 10 行条带缓冲 `<= 6,400` 字节（`<= 8 KiB`）且 60 帧全渲染耗时折算 `>= 30 FPS`。
- **SPEC-V3-04-AC5**：`cargo build --target thumbv7em-none-eabihf` 与 `--target riscv32imac-unknown-none-elf` 对 4 个嵌入式核心 crate 全部退出码 `0`（0 warning）。
- **SPEC-V3-04-AC6**：`cargo run -q -p forma-cli -- arch-lint` 验证 `bake-font` 不引入新核心 crate，且 `forma-render/src/embedded/` 保持 `0 unsafe`。
- **SPEC-V3-04-AC7**：`docs/acceptance/EMBEDDED-HARDWARE-PROOF.md` 完整记录 RPi 与 MCU 构建命令、二进制体积及冷启动 `< 100 ms` 实测表（或如实记录待上板硬件项）。

---

## 6. 安全、性能与平台边界约束

- **`unsafe` 单点隔离**：全部 `libc::ioctl`/`mmap`/`munmap`/`poll` 仅限 `crates/forma-platform/src/linux/ffi.rs`；`forma-render/src/embedded/` 维持 `#![forbid(unsafe_code)]` 或零 `unsafe`。
- **无堆抖动**：`BakedBitmapFont` 查找与 `DirectStripRenderer` 渲染循环内严禁逐像素 `Vec` 分配。
- **诚实证据原则**：依据仓库门禁规范，在真机硬件接入前禁止用宿主模拟数据冒充 RP2350/ESP32-S3 或 RPi 真机 `< 100 ms` 实证。
