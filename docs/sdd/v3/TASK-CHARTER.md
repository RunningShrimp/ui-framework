# FormaUI SDD v3 总任务书（Task Charter）

> **日期**：2026-12-28 · **状态**：Approved for Execution Planning  
> **代码基线**：`HEAD` `558a51a`（`origin/main` 同步）  
> **上游依据**：[FUTURE-DIRECTION-AND-ROADMAP.md](../../research/FUTURE-DIRECTION-AND-ROADMAP.md) §7 已拍板战略决策（2026-12-27） · [ADR-017](../../adr/ADR-017-CODE-IS-A-LIABILITY.md) · [ADR-018](../../adr/ADR-018-RADICAL-REFACTOR-AND-BOUNDARY-CONSOLIDATION.md) · [ADR-019](../../adr/ADR-019-UNIFFI-UNIFIED-MULTILANG-API.md) · [ADR-020](../../adr/ADR-020-RENDER-ENGINE-PERFORMANCE-ARCHITECTURE.md) · [ADR-021](../../adr/ADR-021-COMPONENT-ECOSYSTEM-FOUNDATIONS.md) · [ADR-022](../../adr/ADR-022-EMBEDDED-LOW-RESOURCE-GRAPHICS.md) · [ADR-023](../../adr/ADR-023-SIZE-RESPONSIVE-REACTOR-COMPUTE-HIGHLIGHT.md) · [ADR-024](../../adr/ADR-024-ERGONOMIC-V2-RADICAL-REDESIGN.md) · [SDD v2 路线图](../v2/IMPLEMENTATION-ROADMAP.md)

---

## 1. 战略锚点与拍板决议（Locked Strategic Decisions）

根据 2026-12-27 项目负责人正式拍板的三项战略决策，SDD v3（Waves 12–16）不再平均发力 7 条产品线，而是严格围绕以下三条铁律推进：

1. **三锚并行主航道（Three-Anchor Mainlane）**
   - **锚点 A — AI 可操作桌面与开发者工具运行时**：以零 WebView、确定性无头验证、内核级 MCP/HITL 与 `< 30–40 MB` RSS 直击 Electron/Playwright 沉重脆弱的痛点。
   - **锚点 B — 宽松开源（`MIT OR Apache-2.0`）Rust 嵌入式/边缘 HMI**：对标替代 Qt 商业许可与 Slint 嵌入式出货版税，一套 Rust 代码覆盖设备屏 + 桌面伴侣台 + 无头/HIL 自动化测试。
   - **锚点 C — 鸿蒙 NEXT（Mobile + PC `2in1`）差异化突破**：聚焦 `OH_ArkUI_SurfaceHolder`、`VK_OHOS_SURFACE`、`OH_InputMethod`、`OH_ArkUI_AccessibilityProvider`、PC `2in1` 沉浸式标题栏、UDMF 拖拽、`onContinue` 接续与 HMAF Intent 投射。
   - *分级降维*：**iOS 与 Android 维持 Tier-2 Preview**（保持现有适配器编译与基础运行通过，不参与与 Flutter/RN 的消费级移动红海消耗战）。

2. **Rust 微内核单一真相源 + 统一多语言 API（One Kernel, Unified API）**
   - Rust 引擎是**唯一真相源（Single Source of Truth）**，停止在 `Forma-TS` 侧维护重复响应式/运行时逻辑。
   - 围绕 `ADR-019` 输出一致多语言表面：**Python UniFFI wheel**（AI / 机器人 / HIL 自动化）、**HarmonyOS ArkTS NAPI (`ohos-rs`)** 薄壳、**Web `wasm-bindgen`** 宿主桥与 **`codegen-ir` `FUIC` v2 / `FUEV` v2** 协议。

3. **旗舰应用自举铁律（Dogfooding Iron Law）**
   - 每个大阶段必须交付**真实可用、可公开传播的旗舰应用**，禁止仅堆砌组件画廊或无生产调用方的孤岛代码：
     - 旗舰 #1：**`Forma-Inspect`**（轻量级 MCP Server & Agent 桌面调试器，Self-Inspectable）
     - 旗舰 #2：**`Forma-HMI-Twin`**（边缘设备 DRM/KMS HMI + 桌面/鸿蒙伴侣控制台）

---

## 2. `HEAD 558a51a` 真相基线盘点（已完成 vs 待建矩阵）

> 原始调研报告（[FUTURE-DIRECTION-AND-ROADMAP.md](../../research/FUTURE-DIRECTION-AND-ROADMAP.md)）编写于 `00dd255`；此后 Waves 11A–11E 与 `ADR-024` 已合入主干（`HEAD = 558a51a`）。本任务书**严格从 `558a51a` 出发**，杜绝将已落地能力重新规划为从零构建。

### 2.1 当前代码规模（`HEAD 558a51a`，合计 `146,341` LOC）

| Crate / 成员 | 层级 | LOC | 关键状态与备注 |
| --- | :---: | ---: | --- |
| `crates/forma-kernel` | L0 | 9,280 | `no_std + alloc` 零外依；`NodeTable<T>`（`table.rs:16`）、`ImageBuffer`（`Arc<[u8]>` + `content_id`）已落地 |
| `crates/forma-layout` | L1 | 1,485 | `measure_baseline` 已落地；`world.rs:411` `round_layout` 未感知 DPR |
| `crates/forma-text` | L1 | 5,173 | 增量高亮持久化已接线；`editing.rs:20` 仍含 `thread_local! EDIT_ENGINE`；彩色字体仅检测未绘制 |
| `crates/forma-render` | L1 | 8,290 | `DirectStripRenderer`（`raster.rs:603`）、`BitmapFont`（`font.rs:230`）已落地；`gpu_window.rs`（1,183 LOC）仅限 Apple |
| `crates/forma-design` | L2 | 13,417 | `no_std + alloc` 零外依；DTCG 2025.10、`ExtendedColors.info`、7 档 `TextRole`、25 图标 `IconRegistry`、`RouterState`/`FormState` 已落地 |
| `crates/forma-runtime` | L3 | 32,534 | `UnifiedHostLoop`、`PresentFrame::SceneDirect`、`GestureArena`、`TransitionRuntime` 已落地；**`engine.rs` 膨胀至 `3,850` LOC** |
| `crates/forma-platform` | L3 | 11,402 | GTK4 输入控制器、纯安全 `DrmKmsPipeline`、`harmonyos/stage.rs`（856 LOC）已落地；**`harmonyos/ffi.rs`（302 LOC）仅旧 `OH_NativeWindow`** |
| `crates/forma-rust-dsl` | L3 | 24,854 | 零 `<'a>` DSL v2、`Modifier`/`Controllable`/`Slot`/`PartOverride`/`CORE_WIDGET_META`/`AutoForm` 已落地 |
| `crates/forma-runtime-ts` | L3 | 3,640 | 原生 `FUIC` v2 + `SignalSnapshot` 热重载已落地；`wasm32` 宿主已剥离 `rquickjs` |
| `crates/forma-ax` | L4 | 18,078 | `server.rs` 已瘦身至 **376 LOC**；零 iframe A2UI 1.0/AG-UI/`ui://`、`EI-07`/`EI-08`、MCP `resources/*` + SSE、5 协议投影已落地 |
| `crates/forma-cli` | L4 | 12,941 | 已具备 **13** 命令：`mcp`/`attach`/`inspect`/`audit`/`capture`/`bench`/`arch-lint`/`size-report`/`new`/`dev`/`add`/`test`/`codegen-ir` |
| `bindings/forma-uniffi` | 外围 | 5,247 | `sync_tree`/`apply_fuic_v2`/`drain_events_v2`/`set_action_handler` 已落地；`dispatch_key` 仍仅收 `shift: bool` |
| **合计** | — | **146,341** | `[workspace.package]` 已设 `license = "MIT OR Apache-2.0"`、`edition = "2024"`、`rust-version = "1.96"`（Wave 21 按实测 MSRV 上调） |

### 2.2 调研报告 P0–P2 完成度核对

| 调研报告项 | `558a51a` 状态 | SDD v3 处置 |
| --- | :---: | --- |
| P0-1 消灭 6 大代码孤岛（Reactor/Compute/高亮/Overlay/Drag/Live MCP/GTK4 输入） | ✅ **已落地** | 不重做；仅在 Wave 13 补齐 Wayland 轻量后端以压降 Linux RSS |
| P0-2 `ImageBuffer` `Arc<[u8]>` + `content_id`、增量 `refresh_glyphs`、`PresentFrame::SceneDirect`、`draw_damaged` 局部回退 | ✅ **已落地** | 不重做；Wave 12 补齐未完成项 |
| P0-2 `SceneItem::GlyphRun`、`glifo`/GPU `draw_glyphs`、共享字体缓存、彩色字体、`GpuSurfaceSource` 跨端、`PipelineCache`、`vello_hybrid`、Dual-Kawase 模糊、120 Hz VSync | ⏳ **未建** | **归入 Wave 12 (`SPEC-V3-01`)** |
| P0-3 完整修饰键/右键/多指、桌面 CJK IME、系统剪贴板/文件对话框、P7 AccessKit v3 自动同步、Win32 UIA、Linux AT-SPI2、VoiceOver 回调 | ⏳ **未建** | **归入 Wave 13 (`SPEC-V3-02`)** |
| P0-4 `MIT OR Apache-2.0` Cargo 声明、`forma new/dev/add/test/attach/codegen-ir`、6 `recipes/`、DSL v2 | ✅ **已落地** | 不重做；Wave 16 补齐 `LICENSE-*` 文件、治理文档清理、`.well-known/skills/index.json`、`llms.txt`、`crates.io` |
| P1-5 零 iframe A2UI 1.0/AG-UI/`ui://`、`EI-07`/`EI-08`、MCP `resources/*` + SSE、5 协议投影 | ✅ **已落地** | 不重做；Wave 16 由旗舰应用验证实战闭环 |
| P1-6 `NodeTable<T>`（29 表迁移）、`first_child`、`measure_baseline`、`TransitionRuntime`、`server.rs` 拆分 | ✅ **已落地** | 不重做；Wave 12 拆分 `engine.rs`（`3,850` LOC）并补齐 DPR 感知 `round_layout` |
| P1-7 DTCG 2025.10、`ExtendedColors.info`、7 档 `TextRole`、25 图标 `IconRegistry`、`RouterState`/`FormState`、`MarkdownView` 行内解析 | ✅ **已落地** | 不重做 |
| P1-7 真实 Linux DRM/KMS `ioctl`、`evdev` 热插拔、离线 CJK 位图子集、裸机 CI、树莓派 + MCU 真机实证 | ⏳ **未建** | **归入 Wave 15 (`SPEC-V3-04`)** |
| P2-8 Web `aria_mirror.rs` 增量 diff、`wasm32` 去 `rquickjs` | ✅ **已落地** | 不重做 |
| P2-8 Web `matchMedia` 实时监听、`wasm-opt -Oz` `<1.5 MB` gzip、WebGPU、图标 tofu 修复 | ⏳ **未建** | **归入 Wave 13 (`SPEC-V3-02`)** |
| P2-8 HarmonyOS NEXT 原生 CAPI/NAPI + PC `2in1` + Python UniFFI wheel | ⏳ **未建** | **归入 Wave 14 (`SPEC-V3-03`)** |
| 旗舰应用 `Forma-Inspect` / `Forma-HMI-Twin`、`forma-test` GitHub Action、`crates.io`、`v1.0` 契约冻结 | ⏳ **未建** | **归入 Wave 16 (`SPEC-V3-05`)** |

---

## 3. 25 工作包 WBS 总表（Waves 12–16）

| 工作包 | 波次 | 规格 | 需求 ID | 目标 Crate / 路径 | 前置依赖 | 负责角色 | 退出证据 |
| --- | :---: | :---: | --- | --- | --- | --- | --- |
| `W12-WP1` | W12 | `SPEC-V3-01` | `R1` | `forma-kernel`, `forma-text` | `558a51a` | Text/Kernel Eng | `GlyphRun` `no_std` 构建通过 + 共享字体缓存消除 `EDIT_ENGINE` + `COLR`/`sbix` 彩色测试绿 |
| `W12-WP2` | W12 | `SPEC-V3-01` | `R2` | `forma-render`, `forma-runtime` | `W12-WP1` | Render Eng | `glifo`/GPU `draw_glyphs` 生效 + Workbench 脏帧 `< 3.5 ms` 基准 JSON |
| `W12-WP3` | W12 | `SPEC-V3-01` | `R3` | `forma-render`, `forma-runtime`, `DEPENDENCY-REGISTRY.md` | `W12-WP2` | GPU Eng | 跨端 `GpuSurfaceSource` + `PipelineCache` + `vello_hybrid` 评估/特性开关 + `PresentPlanner::decide` 接线 |
| `W12-WP4` | W12 | `SPEC-V3-01` | `R4` | `forma-render`, `forma-platform` | `W12-WP3` | GPU/Platform Eng | Dual-Kawase 模糊像素单测 + macOS/Win32/Wayland 120 Hz VSync 节拍单测 |
| `W12-WP5` | W12 | `SPEC-V3-01` | `R5`, `R6` | `forma-runtime/src/engine/*`, `forma-layout` | `558a51a` | Core Eng | `engine/*.rs` 单文件均 `<= 900` LOC + DPR 感知 `round_layout` 物理像素断言通过 |
| `W13-WP1` | W13 | `SPEC-V3-02` | `R1` | `forma-kernel`, `forma-runtime`, `forma-platform`, `forma-uniffi` | `W12-WP5` | Input Eng | `KeyModifiers`/右键/多指单测 + `FormaSession::dispatch_key_modifiers` 绿 |
| `W13-WP2` | W13 | `SPEC-V3-02` | `R2` | `forma-platform/{macos,win32,linux}` | `W13-WP1` | Platform Eng | `NSTextInputClient` / `WM_IME_COMPOSITION` / `GtkIMContext`+`text-input-v3` 组合与候选框测试 |
| `W13-WP3` | W13 | `SPEC-V3-02` | `R3` | `forma-kernel`, `forma-platform/{macos,win32,linux}` | `W13-WP1` | Platform Eng | 剪贴板往返 + 文件对话框桥接与能力门禁测试绿 |
| `W13-WP4` | W13 | `SPEC-V3-02` | `R4` | `forma-runtime`, `forma-platform/{macos,win32,linux}` | `W12-WP5` | A11y Eng | P7 AccessKit v3 矩形同步 + UIA / AT-SPI2 / VoiceOver 反向动作测试绿 |
| `W13-WP5` | W13 | `SPEC-V3-02` | `R5`, `R6` | `forma-platform/{linux,web}`, `forma-render` | `W12-WP3` | Linux/Web Eng | Wayland 实测 RSS `< 40 MB` + Web `matchMedia` 实时监听 + WASM gzip `< 1.5 MB` + WebGPU/图标绿 |
| `W14-WP1` | W14 | `SPEC-V3-03` | `R1` | `forma-platform/src/harmonyos/` | `W12-WP3` | OHOS Eng | `OH_ArkUI_SurfaceHolder` + `VK_OHOS_SURFACE`（含 CPU 回退）接线测试与构建证据 |
| `W14-WP2` | W14 | `SPEC-V3-03` | `R2` | `forma-platform/src/harmonyos/ffi.rs` | `W13-WP2`, `W13-WP4` | OHOS Eng | `OH_InputMethod` + `OH_ArkUI_AccessibilityProvider` FFI 映射测试绿 |
| `W14-WP3` | W14 | `SPEC-V3-03` | `R3` | `forma-platform/src/harmonyos/` | `W14-WP1` | OHOS Eng | `Window.AvoidArea` + PC `2in1` 5 步沉浸标题栏 + UDMF 拖拽测试绿 |
| `W14-WP4` | W14 | `SPEC-V3-03` | `R4` | `forma-platform/src/harmonyos/`, `forma-cli` | `W14-WP2` | OHOS/CLI Eng | `FHMC` `onContinue` `wantParam` 往返 + HMAF `insight_intent.json` 导出 + AGC 签名流水线 |
| `W14-WP5` | W14 | `SPEC-V3-03` | `R5`, `R6` | `bindings/forma-uniffi/`, `bindings/forma-ohos-napi/` | `W13-WP1`, `W14-WP1` | Bindings Eng | Python wheel 构建与 HIL 脚本冒烟 + ArkTS NAPI `FUIC` v2 薄壳编译绿 |
| `W15-WP1` | W15 | `SPEC-V3-04` | `R1` | `forma-platform/src/linux/{ffi,fbdev}.rs` | `558a51a` | Embedded Eng | 真实 DRM/KMS `ioctl` + 原子翻页/VBlank 接线（无 DRM 回退 `FbdevSurface`） |
| `W15-WP2` | W15 | `SPEC-V3-04` | `R2` | `forma-platform/src/linux/` | `W15-WP1` | Embedded Eng | `evdev` 热插拔重连状态机与模拟节点测试绿 |
| `W15-WP3` | W15 | `SPEC-V3-04` | `R3` | `forma-cli`, `forma-render/src/embedded/` | `558a51a` | Embedded Eng | 离线 CJK+Latin 12/16px `BakedBitmapFont` 生成 + `128×64` 条带 `<=128 B` & `320×240` `>=30 FPS` |
| `W15-WP4` | W15 | `SPEC-V3-04` | `R4` | `.github/workflows/ci.yml` | `W15-WP3` | DevOps Eng | `thumbv7em-none-eabihf` + `riscv32imac-unknown-none-elf` 编译门禁与段体积报告 |
| `W15-WP5` | W15 | `SPEC-V3-04` | `R5` | `examples/forma-embedded-{rpi,mcu}/`, `docs/acceptance/` | `W15-WP1`, `W15-WP3` | Hardware Eng | RPi + RP2350/ESP32-S3 真机 `< 100 ms` 冷启动实测证据文档 |
| `W16-WP1` | W16 | `SPEC-V3-05` | `R1` | `apps/forma-inspect/` | `W13-WP5`, `W14-WP3` | Product Eng | `< 8 MB` strip 二进制、`< 30 MB` RSS、自审查 `LiveAxBridge` 绿 |
| `W16-WP2` | W16 | `SPEC-V3-05` | `R2` | `apps/forma-hmi-twin/` | `W14-WP5`, `W15-WP5` | Product Eng | 单仓双端（RPi DRM/KMS + 桌面/鸿蒙台）+ HITL 校准 + Python HIL 绿 |
| `W16-WP3` | W16 | `SPEC-V3-05` | `R3` | `docs/project/`, `docs/architecture/`, `docs/adr/` | `558a51a` | Tech Lead | `INSTANCE.md` 回填 + 清理 `forma-harness` 过期引用 + `ADR-H01..H06` 标记被取代 |
| `W16-WP4` | W16 | `SPEC-V3-05` | `R4`, `R5` | 根目录许可/文档、`.well-known/skills/`, `.github/actions/forma-test/`, `Cargo.toml` | `W16-WP1`, `W16-WP2` | DX/Release Eng | `LICENSE-MIT`/`APACHE`/`llms.txt` + `cargo publish --dry-run` 拓扑绿 + `forma-test` 基准对比 |
| `W16-WP5` | W16 | `SPEC-V3-05` | `R6` | `forma-kernel`/`forma-design`/`forma-ax`/`FUIC v2` 契约测试、`docs/adr/` | `W16-WP4` | Architect | `ADR-025` `v1.0` 稳定性契约 + SemVer 黄金快照测试绿 |

---

## 4. 18 个月里程碑与发版节奏（M1–M4）

| 里程碑 | 目标版本 | 时间窗口 | 覆盖波次 | 核心发布物与可证伪退出门槛 |
| --- | :---: | :---: | :---: | --- |
| **M1** | `v0.3` | Month 0–4 | Wave 12 + Wave 13 + `Forma-Inspect` Alpha | `GlyphRun` + GPU 跨端交换链 + `engine.rs` 拆分；桌面完整 IME/剪贴板/UIA/AT-SPI2/VoiceOver；Linux Wayland RSS `< 40 MB`；Web WASM gzip `< 1.5 MB` |
| **M2** | `v0.5` | Month 5–7 | Wave 14 + `Forma-Inspect` GA | 鸿蒙 NEXT 原生 `OH_ArkUI_SurfaceHolder`/`VK_OHOS_SURFACE`/`OH_InputMethod`/`OH_ArkUI_AccessibilityProvider`/PC `2in1`/UDMF/`onContinue`/HMAF；Python UniFFI wheel 与 ArkTS NAPI；`Forma-Inspect` `< 8 MB` / `< 30 MB` RSS |
| **M3** | `v0.8` | Month 8–11 | Wave 15 + `Forma-HMI-Twin` GA | 真实 DRM/KMS + `evdev` 热插拔 + CJK 烘焙位图 + 裸机双架构 CI + RPi/MCU `< 100 ms` 真机证据；`Forma-HMI-Twin` 双端与 Python HIL；`crates.io` 预发与 `forma-test` GitHub Action |
| **M4** | `v1.0` | Month 12–18 | Wave 16 全量收口 | `forma-kernel`/`forma-design`/`forma-ax`/`FUIC v2` 1.0 API 冻结；过期治理文档归档；生态目标：3,000–5,000+ GitHub Stars、≥5 外部生产应用/设备、≥15 持续贡献者 |

---

## 5. 硬性预算门禁与架构红线（Budgets & Redlines）

| 类别 | 预算 / 红线阈值 | 验证方式 |
| --- | --- | --- |
| 核心 Crate 数量 | 严格锁定 **`11`** 个（`ADR-018`）；新应用/绑定置于 `crates/` 外 | `cargo run -q -p forma-cli -- arch-lint` |
| 微内核纯净度 | `forma-kernel` 与 `forma-design` 保持 `no_std + alloc`、**0 外部依赖** | `cargo build -p forma-kernel --no-default-features` |
| 单模块体积上限 | `crates/forma-runtime/src/engine/*.rs` 每文件 **`<= 900` LOC** | `wc -l crates/forma-runtime/src/engine/*.rs` |
| 渲染性能 | Workbench 脏帧 **`< 3.5 ms`**（较 `10.02 ms` 降幅 `>= 65%`） | `cargo run -q -p forma-cli -- bench` |
| Linux 桌面内存 | Wayland 路径空闲/Workbench RSS **`< 40 MB`**（较 GTK4 `215.9 MB`） | Linux 实测 `/proc/<pid>/status` `VmRSS` |
| Web 包体 | `web-slim` profile `wasm-opt -Oz` 后 gzip **`< 1.5 MB`** | `gzip -c *.wasm \| wc -c` |
| 嵌入式内存与启动 | `128×64` Mono1bpp 条带 **`<= 128 B`**；`320×240` RGB565 **`<= 8 KiB`** & **`>= 30 FPS`**；真机冷启动 **`< 100 ms`** | 单测断言 + 硬件实测文档 |
| 旗舰应用体积/内存 | `Forma-Inspect` stripped release **`< 8 MB`**、RSS **`< 30 MB`** | `size` / `VmRSS` 实测 |
| 安全性与 API 纪律 | `unsafe_code = deny`（仅单点 FFI/`gpu_window.rs`）；库代码 0 `unwrap`/`expect`；公共 Rust API 0 返回 `<'a>` 借用生命周期 | `cargo clippy --workspace --all-targets --all-features -- -D warnings` |
| 外依登记纪律 | 任何新外依必须先写入 [DEPENDENCY-REGISTRY.md](../../design/DEPENDENCY-REGISTRY.md) | `forma-cli arch-lint` |
| Agent 契约预算 | `AGENTS.md` 严格 **`<= 3000` 字符**（当前 `2708`） | `test $(wc -m < AGENTS.md) -le 3000` |

---

## 6. 风险登记册与回退机制（Risk Register）

| ID | 风险描述 | 概率 | 影响 | 缓解策略 | 触发条件与回退动作 |
| --- | --- | :---: | :---: | --- | --- |
| `RSK-01` | `vello_hybrid` 上游 API 变更频繁或与 `wgpu 29` 版本冲突 | 高 | 中 | 置于可选 feature `vello-hybrid` 后，默认保留 `vello` + `vello_cpu` | 若 2 次尝试内无法对齐依赖图，冻结在评估记录，优先交付 `vello::Scene::draw_glyphs` + `PipelineCache` |
| `RSK-02` | Wayland 合成器协议碎片化（`zwp_text_input_v3` / Portal 行为差异） | 高 | 中 | 抽象 `LinuxDisplayBackend` trait，保留 GTK4 作为可选回退 feature | 特定桌面缺失 `text-input-v3` 时自动退回 GTK4 IM / 纯键位输入并记录诊断 |
| `RSK-03` | HarmonyOS NEXT SDK NDK 版本漂移或缺少 AGC 真机签名凭据 | 中 | 高 | 纯安全状态机（`stage.rs`）与 CAPI 隔离；CI 运行无 SDK 宿主桩测试，真机流水线独立触发 | 缺 AGC 凭据时仅交付本地调试签名 HAP + 完整签名脚本，不伪造 ✅ 证据 |
| `RSK-04` | DRM/KMS 原子翻页在不同 SoC 驱动（VC4/Panfrost/i.MX）表现差异 | 中 | 中 | 先做 `DrmKmsCapability::probe()`，原子失败回退 legacy `PAGE_FLIP` 再回退 `FbdevSurface` | 若硬件驱动拒绝 `ATOMIC`，自动降级并保留 VBlank 单帧一致性校验 |
| `RSK-05` | MCU（RP2350/ESP32-S3）Flash/SRAM 吃紧，CJK 全字库无法放入 | 高 | 中 | 使用离线 `bake-font` 工具按应用文案提取子集（默认 12/16px 1bpp/4bpp），禁止打包 1.74 MiB OTF | 子集超过项目 Flash 配额（如 `256 KiB`）时强制缩减字符表或移至外部 SPI Flash 分区 |
| `RSK-06` | `crates.io` 发布后过早锁定不稳定 API，限制演进 | 中 | 高 | 分层发布：先 `dry-run` 与 `0.x` 预发，待 Wave 16 黄金快照测试通过后再冻结 `v1.0` | 若发现破坏性设计缺陷，在 `0.x` 窗口通过 minor 版本完成修正 |
| `RSK-07` | Python UniFFI wheel 跨平台编译矩阵（Linux glibc/musl、macOS arm64/x86_64、Windows）复杂 | 中 | 中 | 优先产出 macOS arm64 + Linux x86_64 manylinux + Windows x86_64 核心矩阵 | 非核心架构提供 `sdist` + CI 构建指引 |
| `RSK-08` | 新增特性导致代码量再度无节制反弹（违背 `ADR-017`） | 高 | 中 | 每波先填「破坏性变更与删除清单」；旗舰应用以外拒绝在核心 crate 加业务组件 | 任一波净增生产 LOC 超过任务书估算 30% 时触发专项评审与下沉到 `recipes/`/`apps/` |

---

## 7. `ADR-017` 非目标与裁剪清单（Explicit Non-Goals）

在 Waves 12–16 期间，以下事项**明确不做**，任何 PR 越界一律按 [ADR-017](../../adr/ADR-017-CODE-IS-A-LIABILITY.md) 驳回：

- **不做** iOS / Android 与 Flutter、React Native 的 Tier-1 全功能追赶竞赛（维持 Tier-2 Preview 可编译可用）。
- **不做** 在 `Forma-TS` 侧恢复或新增独立的响应式图 / 状态管理运行时（唯一真相源始终是 Rust 微内核）。
- **不做** 在 `crates/forma-rust-dsl` 核心 crate 内继续堆叠行业业务组件（一律下沉至 `recipes/` 或 `apps/`）。
- **不做** 7 套 OS 皮肤像素级仿冒（坚持 W3C DTCG 2025.10 + APCA/热区/高对比人因不变量）。
- **不做** 突破 `ADR-018` 的 11 个核心 crate 数量上限（新应用放 `apps/`，新绑定放 `bindings/`，新硬件示例放 `examples/`）。
- **不做** 未在 `docs/design/DEPENDENCY-REGISTRY.md` 登记即合入的第三方依赖，以及跳过 `unsafe` 边界审计的 FFI 代码。
