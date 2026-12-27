# ADR-022 嵌入式低资源图形栈与条带渲染契约

> **状态**：Accepted（Wave 9 实施） · **日期**：2026-12-27  
> **依据**：[EMBEDDED-DEVICES-ARCHITECTURE.md](../research/EMBEDDED-DEVICES-ARCHITECTURE.md) · [ADR-008](./ADR-008-native-window-backend-and-unsafe-boundary.md) · [ADR-011](./ADR-011-GPU-BACKEND-WGPU-VELLO.md) · [ADR-017](./ADR-017-CODE-IS-A-LIABILITY.md) · [ADR-018](./ADR-018-RADICAL-REFACTOR-AND-BOUNDARY-CONSOLIDATION.md) · [ADR-020](./ADR-020-RENDER-ENGINE-PERFORMANCE-ARCHITECTURE.md)

## 背景

在完成 ADR-018（11 核心 crate 单向 DAG 收敛）、ADR-020（渲染性能优化路线）与 ADR-021（组件生态语义底座）后，FormaUI 已具备桌面、移动与 Web 的同构基础，但尚缺乏面向**主流嵌入式设备**的一等架构契约：

1. **MCU / RTOS（64–512 KB RAM，256 KB–4 MB Flash）**：当前仅 `forma-kernel` 验证了 `no_std`，`forma-design` 仍含 1 处 `std::sync::OnceLock` 及若干依赖 `std` 的浮点方法；`forma-layout` 与 `forma-render` 默认强制依赖 `std`、`vello_cpu` 全帧画布与 `png`，无法在无操作系统与无 SDRAM 的 Cortex-M / ESP32 / RP2350 / RISC-V MCU 上运行。
2. **Embedded Linux / 工业 HMI（16–512 MB RAM）**：现有 `crates/forma-platform/src/linux/` 仅覆盖 GNOME/GTK4 桌面后端，引入了桌面协议栈依赖与冷启动开销，缺少直连 `/dev/fb0`（`fbdev`）与 `/dev/input/event*`（`evdev`）的轻量路径。
3. **嵌入式交互与高对比 HMI**：缺少面向无指针旋钮/D-pad 的标准输入映射契约，以及面向工业/车载高对比场景的独立设计语言包（需满足 APCA `|Lc| >= 75` 与 Reduced Motion，并遵循推荐 `56dp` 最小触控热区准则，且不破坏既有内置包列表长度）。

## 决策

### 1. `no_std + alloc` 分层契约（零新核心 Crate、零新外部依赖）

在不突破 ADR-018 的 **11 核心 crate** 边界、且**不新增任何外部依赖**（不引入 `libm`、`embedded-graphics`、`libc` 或 `nix`）的前提下，锁定以下核心层的 `--no-default-features` 契约：

- **`forma-kernel`（L0）**：维持现有零外依、`std = []` 的 `no_std + alloc` 契约。
- **`forma-design`（L2）**：新增 `default = ["std"]` 特性隔离 `std::sync::OnceLock`；对 `powf`/`round`/`floor`/`abs` 等浮点运算提供内部 `core`-only 辅助函数（`#[cfg(not(feature = "std"))]`），**不引入 `libm` 外部依赖**，保持 `#![forbid(unsafe_code)]` 与 0 外部依赖。
- **`forma-layout`（L1）**：新增 `default = ["std"]` 特性，非 `std` 路径启用 `taffy` 的 `alloc` 特性（`default-features = false`），并将 `cache.rs`/`leaf.rs`/`world.rs` 中仅 `11` 处 `std::` 集合/容器引用迁移至 `alloc::`。
- **`forma-render`（L1）**：新增 `embedded` 特性，与 `std`、`gpu`、`parallel` 解耦；`--no-default-features --features embedded` 仅编译纯 `core + alloc` 的条带光栅化器与紧凑字库模块，完全剔除 `vello_cpu`、`png`、`wgpu`、`vello` 与 `pollster`；全模块 **0 `unsafe`**。

### 2. Strip/Line-Buffer 条带渲染契约（`forma-render` `embedded` 模块）

在 `forma-render` 中定义统一的嵌入式低内存光栅契约：

- **像素格式 `PixelFormat`**：显式枚举 6 个变体 `PixelFormat::{Rgb565Le, Rgb565Be, Mono1Bpp, Mono1BppDither, Gray4, Rgba8888}`，提供精确的行字节跨度计算与格式转换函数（基于整型位移与查表，无 `unsafe`）。
- **条带渲染器 `StripRenderer` 与显示输出端口 `DisplaySink`**：`DisplaySink` 为由 MCU/RTOS/Linux 驱动实现的轻量 Trait，接收 `(x, y, width, height, bytes: &[u8])` 分块刷屏，支持同步写入或底层 DMA 异步提交，失败时返回显式 `Result<(), FormaError>`。
- **脏区条带裁剪与零热路径堆分配**：
  - 工作条带（内部 RGBA8888，用于 Alpha 混色）与输出条带（目标 `PixelFormat`）在渲染器初始化时一次性分配（或复用外部静态切片），默认条带高度 `8–16` 行可配置。
  - 每次条带扫描循环**严禁产生任何堆分配**（禁止循环内 `Vec::new()`/扩容）；仅光栅化与当前脏区和条带包围盒相交的 `SceneItem`。
  - **数学诚实基线**（8 行条带，包含 RGBA8888 内部工作条带总账）：`320×240` RGB565 合计 `15,360 B`（比 RGB565 全帧 `153,600 B` 小 `10×`），`480×320` RGB565 合计 `23,040 B`（小 `13.33×`），`800×480` RGB565 合计 `38,400 B`（小 `20×`）。Phase E2 可选引入直出管线以消除内部 RGBA 工作条带（特别是 `128×64` Mono1bpp 场景）。
- **内置 `5×7` ASCII 点阵字库**：可打印 ASCII（`0x20..=0x7E`）95 个字形按列主序编码为 `95 × 5 = 475 bytes` 常量 ROM 表（0 RAM 占用），支持整数倍缩放。

### 3. 独立 `forma-design::embedded_hmi_pack()` 构造函数

- 在 `forma-design` 中以独立公有构造函数提供 `embedded_hmi_pack() -> PackSpec`（或对应 `DesignLanguagePack` 实现），预设工业/车载 HMI 规范：
  - APCA 对比度 `|Lc| >= 75` 高对比配色（避免半透明毛玻璃与细微灰阶在 RGB565/强光屏下失真）；
  - 推荐最小触控热区 `56dp`（Tier E3/HMI 指导规范；当前未作为 `PackSpec` 字段存储，亦不由 `embedded_hmi_pack_meets_contrast_and_reduced_motion` 断言）；
  - `2–3px` 高可见实体焦点环（适配无指针旋钮/D-pad 操作）；
  - 默认 Reduced Motion（抑制弹性过冲与高频过渡重绘）。
- **兼容性红线**：**不修改** `builtin_specs()` 的现有 `11` 个内置包清单（对应既有文档/契约所称的 11 个内置包集合），确保既有按内置包数量或 ID 集合断言的调用方零破坏。

### 4. Linux `fbdev` + `evdev` 后端隔离契约（`forma-platform`）

- 在 `crates/forma-platform/src/linux/` 内以独立 feature 门控增加无桌面嵌入式 Linux 后端（直连 `/dev/fb0` 与 `/dev/input/event*`），完全绕过 X11、Wayland 与 GTK4 协议栈，为 Tier E2 工业屏提供 `< 100 ms` 冷启动架构基础（实机数字待真机测试验收）。
- **严格 `unsafe` 与依赖隔离（修订/对齐 ADR-008 与 ADR-018）**：
  - 全部 `ioctl`/`mmap`/`munmap`/`open`/`read`/`close` 系统调用与裸指针操作**严格限制在 `crates/forma-platform/src/linux/ffi.rs` 内**；
  - **禁止引入 `libc` 或 `nix` 新外部 crate**；
  - 所有对外 `pub fn` 签名**严禁接收或返回裸指针**；
  - `FbdevSurface::open` 仅在 `#[cfg(all(target_os = "linux", feature = "fbdev"))]` 下编译（其余平台/特性使用内存后备 `FbdevSurface::from_memory`）；`FbdevSurface::set_title` 与非 Linux 的 `LinuxSurface` 空壳返回显式 `Err(FormaError::CapabilityDenied)`（严禁静默返回 `Ok(())`）。
  - 保留未来在同一目录增量演进 DRM/KMS 原子模式设置的路径。

### 5. 硬件旋转编码器与 D-pad 输入映射契约

在 `forma-render::embedded` 中提供 `EmbeddedInputMapper`，将 `RotaryEvent` 与 `KeypadKey` 映射为语义动作 `EmbeddedAction::{FocusNext, FocusPrev, Activate, Cancel, Increment, Decrement, ToggleAdjustMode}`，不污染 `forma-kernel` 核心枚举：

- **焦点导航态（`FocusNavigation`）**：旋钮 `Cw`/`Ccw` 分别映射为 `FocusNext`/`FocusPrev`，方向键 `Up`/`Left` → `FocusPrev`、`Down`/`Right` → `FocusNext`，`RotaryEvent::Press` / `KeypadKey::Ok` → `Activate`，`KeypadKey::Back` → `Cancel`。
- **值编辑态（`ValueAdjust`）**：`RotaryEvent::LongPress` 在 `FocusNavigation` ↔ `ValueAdjust` 间切换并发出 `ToggleAdjustMode`；编辑态下旋钮 `Cw(n)`/`Ccw(n)` 分别映射为 `Increment(n)`/`Decrement(n)`，方向键映射为 `Increment(1)`/`Decrement(1)`，`KeypadKey::Back` 退出至 `FocusNavigation` 并发出 `Cancel`。

## 权衡与后果

- **正向收益**：
  - 打通 `no_std + alloc` 全链路（`kernel` + `design` + `layout` + `render`），使 FormaUI 成为原生 Rust、零厂商锁定、可同时覆盖 64 KB MCU 与车载座舱的同构 UI 框架；
  - 零新核心 crate、零新外部依赖，完整维持 ADR-017/ADR-018 架构纪律与 `arch-lint` 绿色基线；
  - `fbdev` + `evdev` 与条带光栅使 Tier E1/E2 无需依赖 GTK4、X11 或外挂 SDRAM。
- **代价与风险及缓解**：
  - *`core` 浮点近似精度*：无 `libm` 时 `powf` 需使用紧凑多项式/对数指数近似（仅用于 APCA 对比度计算），须在单元测试中与 `std` 实现校验最大误差上界；
  - *Phase E1 工作条带内存开销*：RGBA8888 内部工作条带在 `128×64` Mono1bpp 上高于全帧 FB（`4,224 B` vs `1,024 B`），通过明确文档披露并在 Phase E2 落地直出管线消除；
  - *无 GPU/无矢量字体质量折中*：Tier E1 默认 `5×7` ROM 字库仅覆盖 ASCII 字符集，复杂文字与 CJK 由 Tier E2（可选关闭 `cjk-segmentation` 省 `3.08 MB`）或 Phase E2 预烘焙子集位图字库承接。

## 验收与门禁标准

1. **宿主 `no_std` 与特性矩阵**：
   - `cargo build -p forma-kernel --no-default-features` 通过；
   - `cargo build -p forma-design --no-default-features` 通过；
   - `cargo build -p forma-layout --no-default-features` 通过；
   - `cargo build -p forma-render --no-default-features --features embedded` 通过。
2. **全仓不变量**：
   - `cargo fmt --all --check`
   - `cargo clippy --workspace --all-targets --all-features -- -D warnings`
   - `cargo test --workspace`（macOS + Podman Linux 双跑）
   - `cargo run -q -p forma-cli -- arch-lint`（11 核心 crate、零未登记外依、零非法跨层依赖）
3. **行为级测试**：
   - `StripRenderer` 在 `PixelFormat::{Rgb565Le, Rgb565Be, Mono1Bpp, Mono1BppDither, Gray4, Rgba8888}` 下逐条带输出与整帧参考像素一致，且脏区裁剪仅触发相交条带的 `DisplaySink::flush_strip`；
   - `embedded_hmi_pack()` 校验 APCA `|Lc| >= 75`、Reduced Motion（`standard_ms = emphasized_ms = 0`）与 `builtin_specs().len() == 11` 不变（`56dp` 为 Tier E3/HMI 推荐热区规范，非 `PackSpec` 字段）；
   - `EmbeddedInputMapper`（`FocusNavigation` ↔ `ValueAdjust`、`EmbeddedAction`）与 `evdev` 键码/旋钮映射纯函数覆盖导航态、编辑态与未知码显式忽略；
   - `forma-render` `embedded` 模块无 `unsafe`、无库内 `unwrap`/`expect`；Linux `fbdev`/`evdev` `unsafe` 仅存在于 `crates/forma-platform/src/linux/ffi.rs`。
