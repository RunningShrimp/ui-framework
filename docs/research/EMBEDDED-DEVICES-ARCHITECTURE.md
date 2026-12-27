# FormaUI 主流嵌入式设备架构调研与低资源图形渲染设计报告

> **阶段**：Wave 9A（Step 1：架构调研 · 竞品对标 · 数学预算 · 演进路线图）  
> **日期**：2026-12-27  
> **关联决策**：[ADR-022](../adr/ADR-022-EMBEDDED-LOW-RESOURCE-GRAPHICS.md) · [ADR-017](../adr/ADR-017-CODE-IS-A-LIABILITY.md) · [ADR-018](../adr/ADR-018-RADICAL-REFACTOR-AND-BOUNDARY-CONSOLIDATION.md) · [ADR-020](../adr/ADR-020-RENDER-ENGINE-PERFORMANCE-ARCHITECTURE.md) · [ADR-021](../adr/ADR-021-COMPONENT-ECOSYSTEM-FOUNDATIONS.md)  
> **依赖登记**：[DEPENDENCY-REGISTRY.md](../design/DEPENDENCY-REGISTRY.md)  
> **数据口径声明**：本文所有 FormaUI 源码行数为当前仓库实测值（`find crates/<c>/src -name '*.rs' | xargs wc -l`）；所有帧缓冲/条带/带宽/字库字节数均为精确解析公式推演值（已给出公式）；外部竞品数据基于各框架公开文档与典型配置量级，**不包含任何虚构实测基准数值**。

---

## 1. 执行摘要与设计哲学

FormaUI 的核心命题是在**极小的代码与依赖表面**内，提供一套统一跨桌面、移动、Web 与嵌入式设备的声明式/响应式 UI 栈。面向主流嵌入式设备（从 64 KB SRAM 的 Cortex-M/ESP32/RP2350 MCU 到 512 MB+ RAM 的车载座舱与工业 HMI），我们的设计哲学遵循三条硬约束：

1. **严守 ADR-018 的 11 核心 Crate 边界**：不新建第 12 个核心 crate，不引入 `embedded-graphics`、`lvgl-sys`、`libm`、`libc` 或任何新外部依赖；所有嵌入式能力收敛在既有 `forma-kernel`（L0）、`forma-layout`/`forma-render`（L1）、`forma-design`（L2）和 `forma-platform`（L3）的 `cfg`/feature 门控模块中。
2. **复用同一套语义树与 `SceneItem` 契约，仅按预算切换后端与缓冲策略**：业务代码继续使用相同的保留树、响应式图、无头状态机（`forma-design::state`）、设计令牌（`forma-design`）与 `RecordedSceneFrame` / `SceneItem` 场景表示。在 MCU 上以 `no_std + alloc` + **条带/行缓冲（Strip/Line-Buffer）光栅化器**替代 `vello_cpu` 全帧画布，在 Embedded Linux 上直连 `/dev/fb0`（`fbdev`）+ `evdev` 跳过 X11/Wayland/GTK4 协议栈，在车载/富 HMI 上无痛升级回 `wgpu` + `vello` 或 `vello_cpu`（`parallel`）。
3. **数学诚实优先（ADR-017）**：如第 4 节所示，当内部工作条带采用 RGBA8888 混色缓冲时，其字节开销（`width × strip_height × 4`）会显著影响总工作 RAM——尤其是 `128×64` Mono1bpp OLED 屏幕。本文完整披露输出条带与内部工作条带的合计 RAM，而非只展示更小的输出条带数字，并据此规划 Phase E2 的 RGB565/Mono1bpp 直出消除策略。

### 1.1 当前仓库代码基线（实测）

| Crate | 层级 | `src/` 总行数（含单元测试） | 外部依赖 | 当前 `no_std` 就绪度审计 |
| --- | --- | ---: | --- | --- |
| `forma-kernel` | L0 | `7,001` | **0** | **已就绪**：`std = []`，默认外可 `--no-default-features` 编译 |
| `forma-layout` | L1 | `1,116` | `taffy 0.9` | 仅 `11` 处 `std::` 引用（集中在 `cache.rs`/`leaf.rs`/`world.rs` 的集合与 `Vec`）；`taffy` 支持 `alloc` 特性 |
| `forma-text` | L1 | `3,032` | `parley 0.14.0`, `ttf-parser 0.25` | 宿主/Linux 用；`cjk-segmentation`（`parley/complex-scripts`）关闭可省 **3.08 MB**（见 `DEPENDENCY-REGISTRY.md`） |
| `forma-render` | L1 | `5,015` | `vello_cpu 0.5.0`, `png 0.17`；可选 `wgpu`/`vello`/`pollster` | `22` 处 `std::` 引用；需新增 `--no-default-features --features embedded` 纯 `core + alloc` 条带光栅模块 |
| `forma-design` | L2 | `8,127` | **0**（`#![forbid(unsafe_code)]`） | 仅 **`1` 处** `std::` 引用（`dlp.rs:12` `std::sync::OnceLock`）+ `style.rs`/`dtcg.rs`/`state/` 中的 `f32`/`f64` 方法（`powf`/`round`/`floor`/`abs`），需 `core` 浮点辅助函数 |
| `forma-platform` | L3 | `7,595` | 按目标 OS 门控 | `linux/` 现有 `876` LOC（`ffi.rs` 233、`surface.rs` 274、`mod.rs` 160、`keymap.rs` 70），`unsafe` 严格隔离于 `ffi.rs` |
| 其余 5 个 crate | L3–L4 | `50,099` | — | `forma-runtime`(17,712)、`forma-rust-dsl`(14,741)、`forma-runtime-ts`(3,308)、`forma-ax`(11,513)、`forma-cli`(2,825) |
| **11 核心 Crate 合计** | L0–L4 | **`81,985`** | — | — |

> 注：以上行数为仓库 `find crates/<c>/src -name '*.rs' | xargs wc -l` 实测汇总，其中包含模块内 `#[cfg(test)] mod tests` 单元测试代码。

---

## 2. 主流嵌入式 UI 框架横向对标矩阵

下表按公开架构文档与典型嵌入式配置对比 5 款主流方案与 FormaUI 嵌入式目标架构（所有外部框架数值为公开资料典型量级，非同机实测基准）：

| 维度 | Slint MCU / Embedded | LVGL 9 | Qt for MCUs / Embedded Linux | `embedded-graphics` | TouchGFX | **FormaUI Embedded (目标)** |
| --- | --- | --- | --- | --- | --- | --- |
| **典型 RAM 预算** | MCU 极简 ~10–100+ KB（行/部分渲染模式） | 64 KB 起（典型动态堆 48–256 KB + 行缓冲） | MCUs: 典型 100 KB–数 MB；Embedded Linux: 数十–数百 MB | 0–数 KB（栈上无堆可选，依赖用户缓冲） | 数十 KB–数 MB（常配外部 SDRAM 双缓冲） | Tier E1: **4–39 KB 渲染工作缓冲** + 场景/树 `alloc`；Tier E2: 16 MB+；Tier E3: 512 MB+ |
| **典型 Flash 预算** | ~300 KB 起（含静态编译 UI 与内置字体） | ~100–300+ KB（按组件/字体裁剪） | MCUs: ~300 KB–2 MB+；Linux: 数十 MB | 极小（数 KB–数十 KB，纯代码体积） | 数十 KB–数 MB（含位图资源） | Tier E1: 裁剪 `vello_cpu`/`parley`/`png` 后仅核心 + `475 B` 5×7 点阵字库（具体字节数待 Wave 9 实测门禁锁定） |
| **渲染架构** | 线缓冲（Line-by-line）或部分缓冲（Partial）软件渲染；可配硬件加速 | `PARTIAL`（条带/局部）、`DIRECT`、`FULL` 三模式 | MCUs: Qul 静态场景 + 局部脏区；Linux: Scene Graph / OpenGL ES / Vulkan | 即时绘制（Immediate Draw），直接向 `DrawTarget` 推像素 | 全帧/双缓冲或局部条带缓冲（Partial Framebuffer） | Tier E1: **Strip/Line-Buffer（8–16 行）+ 脏区条带裁剪**；Tier E2: `/dev/fb0`（DRM/KMS 演进）；Tier E3: `wgpu`+`vello` / `vello_cpu` |
| **GPU / DMA2D 加速** | 支持 STM32 DMA2D / NXP PXP / ESP32 PPA（可插拔 renderer） | 内置 Draw Unit 抽象（DMA2D、PXP、VG-Lite、SDL、DRM） | 强（MCUs 适配各家 2D 引擎；Linux 强 OpenGL ES/Vulkan） | 无内置（用户可在 `DrawTarget` 实现里自行接入 DMA） | 极强（深度绑定 STM32 Chrom-ART / NeoChrom GPU） | Phase E1: 纯 CPU 条带；Phase E2: `DisplaySink` 异步 flush + DMA2D/PPA 钩子；Tier E3: 复用 ADR-011/020 `wgpu` |
| **抗锯齿质量** | 良好（矢量/文字抗锯齿，支持整数/定点优化） | 良好（圆角/文字 4/8-bit AA；可选矢量库） | 优秀（MCUs 预设 AA；Linux 全矢量/亚像素） | 基础（主要为硬边几何原语与点阵字体） | 良好（预渲染位图 + Chrom-ART 混色） | Tier E1: 可选边缘覆盖率 AA（软件）/ 硬边 Mono1bpp；Tier E2/E3: `vello_cpu` / `vello` 全矢量高质量 AA |
| **字体与 i18n 体积** | 内置预光栅 bitmap/SDF 字体 + 静态翻译 | 内置 Montserrat 点阵/压缩字库，CJK 需子集化 | MCUs: 静态提取字模；Linux: FreeType/HarfBuzz/ICU | 极小等宽点阵字库（ASCII ~0.5–数 KB） | 静态生成字体表与多语言文本表 | Tier E1: **`475 B` 5×7 ASCII ROM 字库**；Tier E2: `forma-text` 可选关闭 `cjk-segmentation` 立省 **3.08 MB** |
| **输入模态** | 触摸、按键、焦点导航、编码器（可经事件适配） | 原生 `INDEV`：POINTER / KEYPAD / ENCODER / BUTTON | 完整触摸/键鼠/旋钮（QML FocusScope） | 不内置（用户自管理输入状态机） | 触摸、物理按键、旋钮（MVP 模式） | 统一 `forma-kernel::Key` + `InputRouter` 焦点/值语义；原生支持触摸、**旋转编码器（Rotary）与 D-pad** |
| **许可证** | GPLv3 / 商业 / Royalty-free（特定 MCU 条件） | MIT（极宽松） | GPL/LGPL 或商业（Qt for MCUs 需商业许可） | MIT / Apache-2.0 | STMicro 免费（**锁定 STM32 硬件**） | 仓库自有全栈可控，无厂商硬件锁定 |
| **Rust 生态人体工学** | 极佳（原生 Rust + `.slint` DSL，但独立于通用 Web/桌面 UI 体系） | 需 C 绑定（`lvgl-rs` / `unsafe` FFI 封装，升级滞后） | 较弱（C++ 主导，Rust 绑定维护成本高） | 极佳（`no_std` 事实标准，但**无布局引擎/无响应式/无组件库**） | 无原生 Rust（C++/TouchGFX Designer） | **原生 Rust**、`no_std` 微内核、响应式 DAG + Taffy 布局 + 无头 FSM + AI-native `forma-ax` 跨端同构 |

### 2.1 对 FormaUI 的关键启发

- **超越 `embedded-graphics`**：补齐 `no_std` 语义布局（Flexbox/Grid 子集）、响应式状态、无头组件 FSM（17 个）与 D-pad/旋钮焦点图，避免业务开发者手写绝对坐标。
- **区别于 `LVGL` / `TouchGFX`**：纯 Rust 零 C FFI 内核与条带光栅（除 Linux `fbdev`/`evdev` 的 `ffi.rs`），不绑定单一芯片厂商（非 STM32 专属）。
- **对齐并补充 `Slint MCU`**：复用同一套 `forma-design` 语义令牌与 `forma-kernel::SceneItem` 场景契约，在无 GPU MCU 上通过条带缓冲跑通轻量 UI，在桌面/移动/车载上共享同一套应用逻辑与 `forma-ax` 可观测工具链。

---

## 3. FormaUI 三层嵌入式目标矩阵（Tier E1 / E2 / E3）

| 层级 | 典型硬件与 OS | 资源包络（RAM / Flash） | Crate 与 Feature 组合 | 渲染与输入路径 | 目标启动/帧策略 |
| --- | --- | --- | --- | --- | --- |
| **Tier E1：MCU / RTOS** | STM32F4/H7、ESP32-S3/P4、RP2350、nRF5340、RISC-V ESP32-C6/GD32（Embassy / FreeRTOS / Zephyr） | `64–512 KB` RAM<br>`256 KB–4 MB` Flash | `forma-kernel --no-default-features`<br>`forma-design --no-default-features`<br>`forma-layout --no-default-features`<br>`forma-render --no-default-features --features embedded` | **Strip/Line-Buffer（8–16 行）** + `DisplaySink` 分块刷屏；`5×7` ROM 点阵字库；GPIO 旋钮/D-pad/I2C 触摸映射 | 零 OS 窗口栈、零动态重排抖动、脏区条带局部刷新 |
| **Tier E2：Embedded Linux / 工业 HMI / SBC** | Raspberry Pi、NXP i.MX8、Rockchip RK3566/RK3588、Allwinner、OpenHarmony Light | `16–512 MB` RAM<br>eMMC / SD / SPI-NOR | `forma-kernel` + `forma-layout` + `forma-design` + `forma-render`（CPU 或 `embedded`）+ `forma-platform`（**无 `gtk`/`gtk-ffi`**）+ `forma-text`（可选关 `cjk-segmentation` 省 **3.08 MB**） | 直连 **`/dev/fb0`（`fbdev`）+ `/dev/input/event*`（`evdev`）**，跳过 X11 / Wayland / GTK4 开销；预留 DRM/KMS 演进接口 | **< 100 ms 冷启动目标**（免桌面合成器与 GTK 初始化；待实机验收测量） |
| **Tier E3：车载座舱 / 富 HMI** | 高通骁龙座舱/车规 SoC、RK3588、NVIDIA Orin、x86_64 工控屏 | `512 MB+` RAM<br>GPU（Vulkan / OpenGL ES / Metal） | 完整 `forma-runtime` + `forma-render`（`gpu` 或 `vello_cpu` + `parallel`）+ `forma-design`（`embedded_hmi_pack()` 或高对比主题） | 复用 ADR-011/020 GPU / 稀疏条带多线程管线；APCA `|Lc| >= 75` 高对比、推荐 **`56dp` 最小触控热区**（规范指导，非 `PackSpec` 字段）、默认减弱动效（Reduced Motion） | 60–120 Hz VSync、分层合成与硬件局部呈现 |

---

## 4. 条带/行缓冲（Strip/Line-Buffer）精确 RAM 预算分析

### 4.1 精确解析公式

设屏幕宽为 $W$（像素）、高为 $H$（像素），目标像素格式每像素字节数为 $B_{\text{out}}$，条带高度为 $H_s$（典型值 `8` 或 `16` 行）：

- **全帧输出缓冲（Full FB）**：
  $$\text{RAM}_{\text{full}} = W \times H \times B_{\text{out}}$$
- **RGBA8888 全帧缓冲（对比基线）**：
  $$\text{RAM}_{\text{full,RGBA}} = W \times H \times 4$$
- **输出条带缓冲（Output Strip）**：
  $$\text{RAM}_{\text{strip,out}} = W \times H_s \times B_{\text{out}} \quad (\text{压缩比} = \frac{H}{H_s})$$
- **内部 RGBA8888 工作条带（Working Strip，支持 Alpha 混合与渐变/抗锯齿）**：
  $$\text{RAM}_{\text{strip,work}} = W \times H_s \times 4$$
- **总条带工作 RAM（Phase E1 诚实总账）**：
  $$\text{RAM}_{\text{strip,total}} = \text{RAM}_{\text{strip,out}} + \text{RAM}_{\text{strip,work}} = W \times H_s \times (B_{\text{out}} + 4)$$

### 4.2 主流嵌入式分辨率精确 RAM 对照表（`H_s = 8` 行）

| 分辨率与格式 | $B_{\text{out}}$ | 全帧 FB（目标格式） | 8 行输出条带 | 输出条带压缩比 | 内部 RGBA8888 工作条带 | **合计条带工作 RAM** | 相对目标全帧 FB 节省比 | 相对 RGBA8888 全帧 FB 节省比 |
| --- | ---: | ---: | ---: | ---: | ---: | ---: | ---: | ---: |
| `128×64` Mono1bpp | `0.125` B | `1,024 B` | `128 B` | **8×** | `4,096 B` | **`4,224 B`** | 0.24×（反大 4.125×） | 7.76×（vs `32,768 B`） |
| `320×240` RGB565 | `2` B | `153,600 B` | `5,120 B` | **30×** | `10,240 B` | **`15,360 B`** | **10×** | **20×**（vs `307,200 B`） |
| `400×300` Gray4 | `0.5` B | `60,000 B` | `1,600 B` | **37.5×** | `12,800 B` | **`14,400 B`** | **4.17×** | **33.33×**（vs `480,000 B`） |
| `480×320` RGB565 | `2` B | `307,200 B` | `7,680 B` | **40×** | `15,360 B` | **`23,040 B`** | **13.33×** | **26.67×**（vs `614,400 B`） |
| `800×480` RGB565 | `2` B | `768,000 B` | `12,800 B` | **60×** | `25,600 B` | **`38,400 B`** | **20×** | **40×**（vs `1,536,000 B`） |

> **关键工程洞察**：
> 1. 在 `320×240`、`480×320`、`800×480` 等主流彩色屏上，即使保守计入完整的 RGBA8888 内部混色工作条带，8 行条带的总 RAM（`15.36 KB` / `23.04 KB` / `38.40 KB`）仍比目标格式全帧 FB 分别小 **10× / 13.33× / 20×**，可以直接放进 STM32F4/H7、ESP32-S3 或 RP2350 的片内 SRAM，**无需外挂 SDRAM/PSRAM**。
> 2. 但在 `128×64` Mono1bpp OLED 上，RGBA8888 工作条带（`4,096 B`）反而达到整块 1bpp 全帧（`1,024 B`）的 4 倍。这清楚揭示了 **Phase E2 引入直出像素管线（Direct Mono1bpp / RGB565 Scanout，跳过 RGBA8888 工作条带）** 的量化收益：可再削减 `66.7%`（RGB565）至 `97.0%`（Mono1bpp）的条带工作 RAM。
> 3. **条带高度权衡（`H_s = 8` vs `16`）**：将 `H_s` 从 `8` 翻倍至 `16` 会使上述条带工作 RAM 精确乘以 `2`（例如 `320×240` RGB565 从 `15,360 B` 增至 `30,720 B`），但将整屏场景图遍历次数减半（`30` 遍 → `15` 遍），并减少一半的 SPI DMA 启动开销。框架应允许调用方按片内 SRAM 余量在 `8–16` 行之间参数化配置。

### 4.3 零热路径堆分配约束

- `StripRenderer` 在构造时一次性分配（或由调用方静态传入）工作条带与输出条带切片。
- 单帧条带循环（`for strip_y in (dirty_top..dirty_bottom).step_by(strip_h)`）内**禁止产生任何 `Vec`/堆分配**：与当前条带不相交的 `SceneItem` 在包围盒裁剪阶段直接跳过。
- `DisplaySink::flush_strip(x, y, width, height, bytes)` 以只读借用切片递交，驱动层可原地发起 SPI DMA 或拷贝至 `/dev/fb0` 对应行偏移。

---

## 5. 总线带宽、局部脏区刷屏与紧凑字库 ROM 数学

### 5.1 SPI / I2C 传输带宽精确公式

忽略协议握手损耗时的理论传输时间：
$$T_{\text{bus}} = \frac{\text{Bytes} \times b_{\text{per\_byte}}}{f_{\text{bus}}}$$
其中 SPI 为 $b_{\text{per\_byte}} = 8$ bits，I2C 含每字节 ACK 位为 $b_{\text{per\_byte}} = 9$ bits。实际工程有效吞吐率通常按 SPI 的 `~75–85%` 估算（受 `CASET`/`RASET`/`RAMWR` 命令切换与 CS 片选间隙影响）。

| 场景 / 刷屏区域 | 传输字节数 | 总线与时钟 | 理论传输耗时 | 理论帧率上限 | 备注 |
| --- | ---: | --- | ---: | ---: | --- |
| `320×240` RGB565 整屏 | `153,600 B` | SPI `40 MHz` | `30.72 ms` | `32.55 FPS` | `80%` 有效率时约 `38.4 ms`（`26.0 FPS`） |
| `320×240` RGB565 整屏 | `153,600 B` | SPI `80 MHz` | `15.36 ms` | `65.10 FPS` | ESP32-S3 高速 SPI 典型可达 60 FPS 上限 |
| `320×240` RGB565 脏区 `120×40`（`6.25%` 面积） | `9,600 B` | SPI `40 MHz` | **`1.92 ms`** | `520.8 FPS` | 局部更新将总线占用降低 **16×** |
| `480×320` RGB565 整屏 | `307,200 B` | SPI `40 MHz` | `61.44 ms` | `16.28 FPS` | 整屏动画明显受限于 SPI，**必须依赖脏区裁剪** |
| `480×320` RGB565 脏区 `160×48`（`5.0%` 面积） | `15,360 B` | SPI `40 MHz` | **`3.07 ms`** | `325.5 FPS` | 状态栏/仪表盘局部刷新轻松稳住 60 FPS |
| `128×64` Mono1bpp 整屏 | `1,024 B` | I2C `400 kHz` | `23.04 ms` | `43.40 FPS` | 按 9 bit/byte（含 ACK）计算 |
| `128×64` Mono1bpp 脏区 `128×16`（`25%` 面积） | `256 B` | I2C `400 kHz` | **`5.76 ms`** | `173.6 FPS` | 单行文本/进度条刷新低功耗 |

**设计结论**：对于 SPI/I2C 屏，**脏区驱动的条带裁剪（Dirty-Rect Strip Culling）** 不是可选优化，而是达成可用交互帧率的前提条件；`forma-kernel` 的 `DirtyFlags` 与布局包围盒已天然具备计算最小脏区的语义基础。

### 5.2 紧凑 `5×7` 点阵字库 ROM 数学

- 可打印 ASCII 字符集（`0x20..=0x7E`）：共 `126 - 32 + 1 = 95` 个字形。
- 采用列主序压缩（每字形 `5` 列 × `7` 行像素，每列低 7 位编码到 `1` 字节）：
  $$\text{ROM}_{\text{5x7}} = 95 \times 5 = \mathbf{475\text{ bytes}}$$
- 若采用行主序 `5×8` 字节对齐（每字形 `8` 字节）：`95 × 8 = 760 bytes`，仍不足 `1 KiB`。
- 对比宿主矢量字体动辄数百 KiB–数 MiB，以及 `parley/complex-scripts` CJK 分词表 **3.08 MB**（`DEPENDENCY-REGISTRY.md`），`475 B` 常量 ROM 字库**零 RAM 占用**、**零解析冷启动**，足以支撑 Tier E1 设备状态屏、诊断菜单、键值标签与数值仪表。
- 缩放渲染采用整数倍最近邻放大（`scale = 1, 2, 3, ...`），避免引入浮点双线性采样开销。

---

## 6. 硬件旋转编码器与 D-pad 焦点导航 UX 设计

工业面板、家电旋钮、手持仪表与车载中控普遍缺少精密指针设备，核心交互依赖 **旋转编码器（Rotary Encoder）**、**D-pad 方向键** 与 **确认/返回物理按键**。设计遵循三项一致原则：

1. **语义输入映射 `EmbeddedInputMapper`（不污染 `forma-kernel::Key`）**：
   - `forma-render::embedded` 中的 `EmbeddedInputMapper` 将 `RotaryEvent` 与 `KeypadKey` 翻译为语义动作 `EmbeddedAction::{FocusNext, FocusPrev, Activate, Cancel, Increment, Decrement, ToggleAdjustMode}`：
     - **焦点导航态（`FocusNavigation`）**：旋钮 `Cw`/`Ccw` → `FocusNext`/`FocusPrev`；方向键 `Up`/`Left` → `FocusPrev`、`Down`/`Right` → `FocusNext`；`RotaryEvent::Press` / `KeypadKey::Ok` → `Activate`；`KeypadKey::Back` → `Cancel`。
     - **值编辑态（`ValueAdjust`）**：`RotaryEvent::LongPress` 在 `FocusNavigation` ↔ `ValueAdjust` 之间切换并发出 `ToggleAdjustMode`；编辑态下旋钮 `Cw(n)`/`Ccw(n)` → `Increment(n)`/`Decrement(n)`，方向键 → `Increment(1)`/`Decrement(1)`，`KeypadKey::Back` 退出至 `FocusNavigation` 并发出 `Cancel`。
   - Linux `evdev` 平台层（`crates/forma-platform/src/linux/fbdev.rs`）将 `EV_REL`（`REL_DIAL`/`REL_WHEEL`）与 `EV_KEY` 翻译为标准 `PlatformEvent`；`FbdevSurface::open` 受 `#[cfg(all(target_os = "linux", feature = "fbdev"))]` 门控（仅 `FbdevSurface::set_title` 与非 Linux `LinuxSurface` 空壳返回 `Err(FormaError::CapabilityDenied)`）。
2. **明确可见的高对比焦点环**：无指针交互中，焦点环是用户唯一的位置反馈。`forma-design::embedded_hmi_pack()` 默认强制 `2px` 高对比外描边焦点环，满足 APCA `|Lc| >= 75` 且不依赖阴影/模糊材质（在 RGB565 与低灰阶屏上清晰锐利）。
3. **物理触控与防误触**：在车载/工业触摸屏场景，推荐 Tier E3/HMI 最小交互热区为 **`56dp`**（规范指导值，当前未作为 `PackSpec` 字段存储，亦不由 `embedded_hmi_pack_meets_contrast_and_reduced_motion` 断言）；`embedded_hmi_pack()` 默认开启 Reduced Motion（`standard_ms = emphasized_ms = 0`，减少低端 SoC/SPI 屏的无效重绘）。

---

## 7. ADR-018 架构与零新依赖合规性审计

| 审查维度 | 约束要求（AGENTS.md / ADR-018） | 本设计方案合规状态 |
| --- | --- | --- |
| 核心 crate 数量 | 锁定 **11** 个核心 crate | **合规**：不新增任何 crate；全部模块落入 `forma-design`、`forma-layout`、`forma-render`、`forma-platform` |
| L0–L4 依赖 DAG | `kernel` 零外依；L1（`layout`/`text`/`render`）彼此禁依；`design` 仅依 `kernel`；`platform` 禁依 `design`/`runtime`/`rust-dsl` | **合规**：无新增跨层依赖，无反向依赖 |
| 外部依赖增长 | 新外依须先登记 `DEPENDENCY-REGISTRY.md` | **合规**：**0 个新外部依赖**（不引 `libm`、`embedded-graphics`、`libc`、`nix`） |
| `forma-design` `no_std` | 仅移除 1 处 `OnceLock` + 提供 `core` 浮点辅助函数 | **合规**：维持 `#![forbid(unsafe_code)]` 与 0 外部依赖 |
| `unsafe` 边界 | 全仓 `unsafe_code = deny`；仅 `forma-platform/src/<os>/ffi.rs` 与 ADR-011 单点豁免；公有 API 禁裸指针 | **合规**：`forma-render` 嵌入式条带光栅器 **0 `unsafe`**；Linux `fbdev`/`evdev` 系统调用严格收口于 `crates/forma-platform/src/linux/ffi.rs` |
| `panic` / `unwrap` | 库代码禁 `unwrap`/`expect`，错误统一 `FormaError` | **合规**：所有越界、不支持像素格式、设备打开失败均返回显式 `Err(FormaError::...)` |
| 现有测试/契约兼容 | 保留 `builtin_specs()` 既定 `11` 个内置包长度 | **合规**：`forma-design::embedded_hmi_pack()` 作为独立构造函数提供，不改动 `builtin_specs()` 数组长度 |

---

## 8. 分阶段演进路线图（Phase E1 → Phase E2）

### Phase E1（Wave 9 近期交付）
1. **`no_std + alloc` 基础打通**：`forma-design`、`forma-layout`、`forma-render`（`--no-default-features --features embedded`）支持 `core + alloc` 构建。
2. **Strip/Line-Buffer 光栅器**：`StripRenderer`、`PixelFormat::{Rgb565Le, Rgb565Be, Mono1Bpp, Mono1BppDither, Gray4, Rgba8888}`、`DisplaySink` Trait、RGBA8888 工作条带 + 脏区条带裁剪、零热路径堆分配、`5×7` ASCII ROM 字库（`475 B`）。
3. **`forma-design::embedded_hmi_pack()`**：独立构造的高对比工业/车载 HMI 令牌包（APCA `|Lc| >= 75`、高可见焦点环、Reduced Motion；`56dp` 为推荐 Tier E3/HMI 热区规范，非 `PackSpec` 字段）。
4. **Linux `fbdev` + `evdev` 后端**：隔离于 `crates/forma-platform/src/linux/`（`FbdevSurface::open` 仅在 `#[cfg(all(target_os = "linux", feature = "fbdev"))]` 下可用；仅 `FbdevSurface::set_title` 与非 Linux `LinuxSurface` 空壳返回 `Err(FormaError::CapabilityDenied)`），零 X11/Wayland/GTK4 依赖，支撑树莓派/i.MX8/RK3566 等 Tier E2 工业屏与旋钮/按键输入。

### Phase E2（后续演进）
1. **直出像素管线（Direct Scanout）**：消除 RGB565 与 Mono1bpp 下的 RGBA8888 内部工作条带（预计将 `320×240` RGB565 工作 RAM 从 `15,360 B` 再降至 `5,120 B`，`128×64` Mono1bpp 从 `4,224 B` 降至 `128 B`）。
2. **硬件 2D 加速钩子**：在 `DisplaySink` 或可选特性中预留 STM32 DMA2D / NXP PXP / ESP32 PPA 矩形填充与混合卸载接口。
3. **DRM/KMS Atomic Modesetting**：在 `forma-platform/src/linux/` 增加可选无桌面 KMS/GBM 路径，补齐双缓冲垂直同步防撕裂。
4. **裸机体积与符号门禁**：在 CI 中引入 `thumbv7em-none-eabihf` 目标的 `cargo build` 与 `size` 静态门禁，量化监控 Flash/RAM 回归。
5. **精简子集字库与抗锯齿点阵**：在不依赖 `parley` 的前提下支持外部工具预烘焙 UTF-8/CJK 子集位图字库切片传入，满足多语言家电与仪表盘需求。
