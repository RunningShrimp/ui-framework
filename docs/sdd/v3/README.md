# FormaUI SDD v3 索引（Waves 12–16）

> **日期**：2026-12-28 · **代码基线**：`HEAD` `558a51a`（`origin/main` 同步）  
> **总任务书**：[TASK-CHARTER.md](./TASK-CHARTER.md) · **上游调研**：[FUTURE-DIRECTION-AND-ROADMAP.md](../../research/FUTURE-DIRECTION-AND-ROADMAP.md)  
> **架构约束**：[ADR-017](../../adr/ADR-017-CODE-IS-A-LIABILITY.md) · [ADR-018](../../adr/ADR-018-RADICAL-REFACTOR-AND-BOUNDARY-CONSOLIDATION.md) · [ADR-019](../../adr/ADR-019-UNIFFI-UNIFIED-MULTILANG-API.md) · [ADR-020](../../adr/ADR-020-RENDER-ENGINE-PERFORMANCE-ARCHITECTURE.md) · [ADR-022](../../adr/ADR-022-EMBEDDED-LOW-RESOURCE-GRAPHICS.md) · [ADR-024](../../adr/ADR-024-ERGONOMIC-V2-RADICAL-REDESIGN.md)

SDD v3 在 Waves 11A–11E（[SDD v2](../v2/README.md)）完成核心重构与 6 大孤岛清零之后，承接 **2026-12-27 已拍板三锚战略**（AI 可操作桌面/工具 + 宽松协议 Rust 嵌入式/边缘 HMI + 鸿蒙 NEXT Mobile/PC `2in1`），以 **1 份总任务书 + 5 份规范规格 + 5 份 TDD 可执行计划** 覆盖未来 18 个月（`v0.3` → `v1.0`）的全部工程闭环。

---

## 1. 波次依赖拓扑（Waves 12–16）

```mermaid
flowchart LR
    B["Baseline HEAD 558a51a (SDD v2 Done)"]
    W12["Wave 12: Render GPU, GlyphRun & Engine Split (SPEC-V3-01)"]
    W13["Wave 13: Desktop IME, A11y, Wayland & Web Slim (SPEC-V3-02)"]
    W14["Wave 14: HarmonyOS NEXT Native & Multi-Lang API (SPEC-V3-03)"]
    W15["Wave 15: Embedded DRM/KMS, CJK Font & MCU CI (SPEC-V3-04)"]
    W16["Wave 16: Flagship Apps, OSS Release & v1.0 Freeze (SPEC-V3-05)"]

    B --> W12
    B --> W15
    W12 --> W13
    W12 --> W14
    W12 --> W15
    W13 --> W14
    W13 --> W16
    W14 --> W16
    W15 --> W16
```

---

## 2. 规格与可执行计划矩阵

| 波次 | 规范文档（Spec） | 执行计划（Superpowers Plan） | 需求数 | 验收项 | 核心交付 |
| :---: | --- | --- | :---: | :---: | --- |
| 总纲 | [TASK-CHARTER.md](./TASK-CHARTER.md) | — | 25 WPs | M1–M4 | 三锚战略、`558a51a` 基线、WBS、预算红线、风险登记册 |
| **Wave 12** | [SPEC-V3-01](./SPEC-V3-01-RENDER-GPU-GLYPHRUN-AND-ENGINE-MODULARIZATION.md) | [wave-12-render-gpu-glyphrun-and-engine-split.md](../../superpowers/plans/2026-12-28-wave-12-render-gpu-glyphrun-and-engine-split.md) | `R1..R6` | `AC1..AC9` | `GlyphRun`、共享字体/彩色 Emoji、跨端 `GpuSurfaceSource`、Dual-Kawase、120 Hz VSync、`engine.rs` 拆分、DPR `round_layout` |
| **Wave 13** | [SPEC-V3-02](./SPEC-V3-02-DESKTOP-IME-A11Y-AND-WEB-SLIMMING.md) | [wave-13-desktop-ime-a11y-and-web-slimming.md](../../superpowers/plans/2026-12-28-wave-13-desktop-ime-a11y-and-web-slimming.md) | `R1..R6` | `AC1..AC9` | 全修饰键/右键/多指、桌面 CJK IME、剪贴板/文件框、P7 AX v3/UIA/AT-SPI2/VoiceOver、Wayland `<40 MB` RSS、Web `<1.5 MB` gzip |
| **Wave 14** | [SPEC-V3-03](./SPEC-V3-03-HARMONYOS-NEXT-NATIVE-AND-MULTILANG-API.md) | [wave-14-harmonyos-next-native-and-multilang-api.md](../../superpowers/plans/2026-12-28-wave-14-harmonyos-next-native-and-multilang-api.md) | `R1..R6` | `AC1..AC8` | `OH_ArkUI_SurfaceHolder`、`VK_OHOS_SURFACE`、`OH_InputMethod`、`OH_ArkUI_AccessibilityProvider`、PC `2in1`/UDMF/`onContinue`/HMAF、Python wheel、ArkTS NAPI |
| **Wave 15** | [SPEC-V3-04](./SPEC-V3-04-EMBEDDED-PHASE-E2-DRMKMS-AND-MCU-HARDWARE.md) | [wave-15-embedded-drmkms-cjk-font-and-mcu-ci.md](../../superpowers/plans/2026-12-28-wave-15-embedded-drmkms-cjk-font-and-mcu-ci.md) | `R1..R5` | `AC1..AC7` | 真实 DRM/KMS `ioctl`、`evdev` 热插拔、离线 CJK 位图生成器、裸机双架构 CI、RPi + MCU `<100 ms` 实证 |
| **Wave 16** | [SPEC-V3-05](./SPEC-V3-05-FLAGSHIP-APPS-OSS-RELEASE-AND-V1-FREEZE.md) | [wave-16-flagship-apps-oss-release-and-v1.md](../../superpowers/plans/2026-12-28-wave-16-flagship-apps-oss-release-and-v1.md) | `R1..R6` | `AC1..AC9` | `Forma-Inspect`、`Forma-HMI-Twin`、`INSTANCE.md`/过期文档清理、`llms.txt`/Skills、`crates.io`、`forma-test` Action、`v1.0` 契约冻结 |

> **双旗舰详细产品与技术设计**：见 [docs/design/flagship-apps/README.md](../../design/flagship-apps/README.md)（含 `Forma-Inspect` 与 `Forma-HMI-Twin` 的功能域/非功能域拆分、交互线框、模块拓扑与容错时序）。

---

## 3. 跨波次 SSOT 归属矩阵（避免合并冲突）

| 目录 / Crate | 主要归属波次 | 协波次仅允许的最小改动 |
| --- | :---: | --- |
| `crates/forma-kernel/src/extension.rs` | W12 (`GlyphRun`), W13 (剪贴板/修饰键) | W16 仅冻结黄金契约测试 |
| `crates/forma-text/` | W12 (共享字体/彩色 Emoji) | — |
| `crates/forma-layout/` | W12 (DPR `round_layout`) | — |
| `crates/forma-render/` | W12 (GPU/Dual-Kawase/VSync) | W15 (`embedded/` 烘焙字体集成与条带验证) |
| `crates/forma-runtime/src/engine*` | W12 (子模块拆分 + `GlyphRun` 录制) | W13 (P7 AX v3 矩形自动同步 + 修饰键路由) |
| `crates/forma-platform/src/{macos,win32,web}/` | W13 (IME/剪贴板/A11y/Web 瘦身) | W12 (`CVDisplayLink`/DXGI/Wayland VSync 钩子) |
| `crates/forma-platform/src/linux/` | W13 (Wayland/GTK4 IME/AT-SPI2) | W15 (`ffi.rs` DRM/KMS `ioctl` + `evdev` 热插拔) |
| `crates/forma-platform/src/harmonyos/` | W14 (全量 OHOS CAPI/PC `2in1`/HMAF) | — |
| `bindings/forma-uniffi/` & `bindings/forma-ohos-napi/` | W14 (Python wheel + ArkTS NAPI) | W13 (`dispatch_key_modifiers`), W16 (`publish = false` 移除) |
| `crates/forma-cli/` | W15 (`bake-font`), W14 (HMAF 导出) | W16 (`forma-test` Action 封装) |
| `apps/`, `examples/forma-embedded-*`, `docs/` | W15 (硬件示例), W16 (双旗舰应用 + 文档治理) | — |

---

## 4. 统一波次退出门禁（Dual-OS Exit Gate）

每完成一个波次，合入前必须全绿通过以下门禁（依据 [AGENTS.md](../../../AGENTS.md) 与 `ADR-018`）：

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
```

> 各波次专属附加门禁（如 `vello_hybrid` 评估、Linux Wayland RSS、WASM gzip、裸机 `thumbv7em`/`riscv32imac` 编译、OHOS 打包、硬件实测与 `cargo publish --dry-run`）定义在对应 `SPEC-V3-XX` 第 5 节与计划文档末尾 `Wave Exit Gate`。
