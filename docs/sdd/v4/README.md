# FormaUI SDD v4 索引（Waves 36–41：全仓红队审计整改与超越路线）

> **日期**：2026-12-30 · **代码基线**：`HEAD` `44aef71`  
> **上游审计真相源**：[FINAL_AUDIT_REPORT.md](../../../.audit/FINAL_AUDIT_REPORT.md) · [repo_map.json](../../../.audit/repo_map.json) · [cross_redteam.json](../../../.audit/cross_redteam.json)  
> **总任务书**：[TASK-CHARTER.md](./TASK-CHARTER.md)  
> **架构约束**：[ADR-017](../../adr/ADR-017-CODE-IS-A-LIABILITY.md) · [ADR-018](../../adr/ADR-018-RADICAL-REFACTOR-AND-BOUNDARY-CONSOLIDATION.md) · [ADR-019](../../adr/ADR-019-UNIFFI-UNIFIED-MULTILANG-API.md) · [ADR-020](../../adr/ADR-020-RENDER-ENGINE-PERFORMANCE-ARCHITECTURE.md) · [ADR-024](../../adr/ADR-024-ERGONOMIC-V2-RADICAL-REDESIGN.md) · [ADR-025](../../adr/ADR-025-V1-API-STABILITY-CONTRACT.md)

SDD v4 基于 **2026-12-30 四阶段双轨背靠背全仓架构审计与交叉红队终审**（核对 208 对跨轨锚点，核验 15 条 `L3` 宣称 → `3 UPHELD / 12 DOWNGRADED_TO_L2`，抓出 `28` 条虚假的绿、`54` 条空转能力、`11` 条平台断层），按 **“架构返工成本最高 → 最低”** 原则拆分为 **1 份总任务书 + 6 份规范规格（`SPEC-V4-01..06`）+ 6 份 TDD 可执行计划（Waves 36–41）**，覆盖 P0 止血、P1 补齐与 P2 超越三个阶段。

---

## 1. 波次依赖拓扑（Waves 36–41）

```mermaid
flowchart LR
    B["Baseline HEAD 44aef71 (Audit Complete)"]
    W36["Wave 36: CI Truth, GPU Resilience & Kernel Sched (SPEC-V4-01 / P0-1..3)"]
    W37["Wave 37: Mobile, OHOS-PC Split & A11y Fixes (SPEC-V4-02 / P0-4..5)"]
    W38["Wave 38: Linux Wayland/X11, Zero-Copy & Footprint (SPEC-V4-03 / P1-1..2)"]
    W39["Wave 39: Multimodal Input, Text, i18n & OS Shell (SPEC-V4-04 / P1-3..4)"]
    W40["Wave 40: Idle Capability Harvest & DevEx Reality (SPEC-V4-05 / P1-5)"]
    W41["Wave 41: Hybrid Embed, HDR/Goldens & AI A11y (SPEC-V4-06 / P2-1..3)"]

    B --> W36
    W36 --> W37
    W37 --> W38
    W37 --> W39
    W38 --> W40
    W39 --> W40
    W40 --> W41
```

---

## 2. 规格与可执行计划矩阵

| 波次 | 路线图映射 | 规范文档（Spec） | 执行计划（Superpowers Plan） | 需求 ID | 验收项 | 核心交付产物 |
| :---: | :---: | --- | --- | :---: | :---: | --- |
| 总纲 | 全量 | [TASK-CHARTER.md](./TASK-CHARTER.md) | — | 30 WPs | M1–M3 | 100% 审计追踪矩阵（`FG-01..28`、`PC-01..11`、`54` 空转能力）、预算红线、风险登记 |
| **Wave 36** | `P0-1..P0-3` | [SPEC-V4-01](./SPEC-V4-01-CI-TRUTH-GPU-RESILIENCE-AND-KERNEL-SCHED.md) | [wave-36-ci-truth-gpu-resilience-and-kernel-sched.md](../../superpowers/plans/2026-12-30-wave-36-ci-truth-gpu-resilience-and-kernel-sched.md) | `R1..R4` | `AC1..AC10` | 反假绿 CI 门禁、GPU 失面重建与真实探测、OHOS ABI 版本符号、`Owner::drop` + 迭代脏传播、原生 VSync 锁相 |
| **Wave 37** | `P0-4..P0-5` | [SPEC-V4-02](./SPEC-V4-02-MOBILE-OHOS-HOST-PARITY-AND-A11Y-FIXES.md) | [wave-37-mobile-ohos-host-parity-and-a11y-fixes.md](../../superpowers/plans/2026-12-30-wave-37-mobile-ohos-host-parity-and-a11y-fixes.md) | `R1..R5` | `AC1..AC9` | iOS 宿主接线 `FormaUniffi`/`IosSurface`、鸿蒙 PC/Mobile 真分流、失面状态保全、Win32 UIA Pattern/文件错码、Linux AT-SPI2 DBus、Web 导航抽象 |
| **Wave 38** | `P1-1..P1-2` | [SPEC-V4-03](./SPEC-V4-03-LINUX-WAYLAND-X11-ZEROCOPY-AND-FOOTPRINT.md) | [wave-38-linux-wayland-x11-zerocopy-and-footprint.md](../../superpowers/plans/2026-12-30-wave-38-linux-wayland-x11-zerocopy-and-footprint.md) | `R1..R5` | `AC1..AC9` | Wayland `SceneDirect` + 分数缩放、独立 Linux `X11` 后端、Web WebGPU/WebGL2、OHOS Vulkan 探测、WASM `<=1.2 MiB` / NAPI `<=2.4 MiB`、字节 LRU + Miri/ASan CI |
| **Wave 39** | `P1-3..P1-4` | [SPEC-V4-04](./SPEC-V4-04-MULTIMODAL-INPUT-TEXT-I18N-AND-OS-SHELL.md) | [wave-39-multimodal-input-text-i18n-and-os-shell.md](../../superpowers/plans/2026-12-30-wave-39-multimodal-input-text-i18n-and-os-shell.md) | `R1..R5` | `AC1..AC10` | 完整 `NativeEvent`、OS 光标/DnD/富剪贴板、富文本编辑与 Web 候选窗、8 端 Locale/Fluent/RTL/Emoji 字体、桌面 Shell/托盘/热键/移动安全区与折叠屏 |
| **Wave 40** | `P1-5` | [SPEC-V4-05](./SPEC-V4-05-IDLE-CAPABILITY-HARVEST-AND-DEVEX-REALITY.md) | [wave-40-idle-capability-harvest-and-devex-reality.md](../../superpowers/plans/2026-12-30-wave-40-idle-capability-harvest-and-devex-reality.md) | `R1..R5` | `AC1..AC8` | 批量收割 `54` 项空转能力（18 锚点）、`Forma-TS` 零差集目录、Fenwick 树 `O(log N)` 虚拟列表、真有状态 `forma dev` RPC、真实 `forma-inspect` 探针 |
| **Wave 41** | `P2-1..P2-3` | [SPEC-V4-06](./SPEC-V4-06-HYBRID-EMBED-HDR-PIXEL-GOLDENS-AND-AI-A11Y.md) | [wave-41-hybrid-embed-hdr-pixel-goldens-and-ai-a11y.md](../../superpowers/plans/2026-12-30-wave-41-hybrid-embed-hdr-pixel-goldens-and-ai-a11y.md) | `R1..R5` | `AC1..AC9` | 8 端原生混合视图合成、Display P3/HDR 交换链与单 Encoder 模糊、跨 GPU/CPU 金图矩阵、`LiveRegion` 全链路 AI 语义树与 8 端真机/模拟器矩阵 |

---

## 3. 跨波次 SSOT 归属矩阵（避免并发合并冲突）

| 目录 / Crate | 主要归属波次 | 协波次仅允许的最小改动 |
| --- | :---: | --- |
| `.github/workflows/`, `scripts/check-android.sh` | W36 (反假绿/GPU/CDP) | W38 (Miri/ASan/体积门), W41 (8 端真机/金图矩阵) |
| `crates/forma-kernel/src/{reactive.rs,events.rs,accesskit.rs,extension.rs}` | W36 (`Owner::drop`, 迭代传播), W39 (`NativeEvent`), W41 (`NativeViewSlot`, `LiveRegion`) | W40 仅引用既有导出 |
| `crates/forma-runtime/src/{host.rs,compute.rs,input.rs,text_edit.rs,collections.rs}` | W36 (调度/Worker), W39 (输入/编辑/路由), W40 (Fenwick 虚拟列表) | W41 (混合视图命中透传) |
| `crates/forma-render/src/{gpu.rs,gpu_window.rs,lib.rs}` | W36 (失面重建/真探测), W38 (Wayland/X11/WebGPU/LRU) | W41 (HDR/P3, 单 Encoder 模糊, `NativeViewSlot`) |
| `crates/forma-text/` & `crates/forma-layout/` | W38 (`ShapeCache` 优化), W39 (非拉丁/Emoji 字体, 富省略, RTL 镜像) | W41 (确定性图集消除 ±1-LSB 漂移) |
| `crates/forma-platform/src/{win32,macos}/` | W36 (去假测/VSync), W37 (UIA Pattern/文件错码), W39 (托盘/热键/DnD/NSSavePanel) | W41 (`ICoreWebView2`/`WKWebView` 合成) |
| `crates/forma-platform/src/linux/` | W37 (`atspi_dbus.rs`), W38 (`SceneDirect`, `x11/`, 分数缩放) | W39 (Portal/深色/Locale), W41 (`wl_subcompositor`/`XReparentWindow`) |
| `crates/forma-platform/src/harmonyos/`, `bindings/forma-ohos-napi/`, `examples/forma-ohos-host/` | W36 (ABI/AbortBuffer/VSync), W37 (PC/Mobile 分流/键鼠/失面保全) | W38 (Vulkan 探测/包体瘦身), W41 (`OH_ArkUI_NodeContent`/读屏) |
| `crates/forma-platform/src/{android,ios,web}/`, `examples/{android-e2e,forma-ios-host,forma-shell-web-demo}/` | W36 (`webglcontextlost`/探测), W37 (iOS 接线/Android 失面/Web 导航) | W38 (WebGPU/WASM 瘦身), W39 (安全区/IME), W40 (空转收割), W41 (混合视图/金图) |
| `crates/forma-rust-dsl/`, `packages/forma-ts/`, `crates/forma-cli/`, `apps/forma-inspect/` | W40 (空转收割/TS 目录对齐/`forma dev` RPC/`forma-inspect` 真实化) | W41 (`forma capture --check` 跨后端金图) |

---

## 4. 统一波次退出门禁（Dual-OS + Anti-FakeGreen Exit Gate）

每一波次合入主干前 MUST 全绿通过以下门禁（对齐 [AGENTS.md](../../../AGENTS.md)、`ADR-018` 与 [FINAL_AUDIT_REPORT.md](../../../.audit/FINAL_AUDIT_REPORT.md) §6）：

```bash
cargo fmt --all --check
cargo clippy --workspace --all-targets --all-features -- -D warnings
cargo test --workspace
cargo build -p forma-kernel --no-default-features
cargo check -p forma-render --features gpu
cargo build -p forma-platform --target wasm32-unknown-unknown
cargo run -q -p forma-cli -- arch-lint
cargo run -q -p forma-cli -- codegen-ir --check
podman run --rm -v "$PWD:/work" -w /work docker.io/library/rust:1.99-trixie cargo test --workspace
test $(wc -m < AGENTS.md) -le 3000
# Wave 36+ 新增反假绿硬检查（执行 Wave 36 后永久阻塞）
! rg -n "SKIPPED \(no GPU adapter\)" crates/
! rg -n "MainThreadMarker::new\(\) else \{ return;" crates/forma-platform/src/macos/
! rg -n "gpu_available:\s*true" crates/forma-platform/src/
```

> 各波次专属附加门禁（如 Miri、WASM `gzip-9 <= 1,258,291 B`、`libforma_ohos_napi.so <= 2,500,000 B`、`100k` Memo / 虚拟列表基准、`SSIM >= 0.995` 与 8 端设备矩阵）定义在对应 `SPEC-V4-XX` 第 5 节与计划文档末尾 `Wave Exit Gate`。
