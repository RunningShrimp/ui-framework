# FormaUI SDD v5 索引（Waves 42–47：复审整改、全端真混合嵌入与超越路线）

> **日期**：2026-12-31 · **代码基线**：`main` `91798d6` / `dev` `1254fc3`（PR `#7`/`#8` 合入 SDD v4；PR `#9` 合入复审报告）  
> **上游审计真相源**：[FINAL_AUDIT_REPORT.md](../../../.audit/FINAL_AUDIT_REPORT.md) · [repo_map.json](../../../.audit/repo_map.json) · [cross_redteam.json](../../../.audit/cross_redteam.json)  
> **总任务书**：[TASK-CHARTER.md](./TASK-CHARTER.md)  
> **架构约束**：[ADR-011](../../adr/ADR-011-GPU-BACKEND-WGPU-VELLO.md) · [ADR-017](../../adr/ADR-017-CODE-IS-A-LIABILITY.md) · [ADR-018](../../adr/ADR-018-RADICAL-REFACTOR-AND-BOUNDARY-CONSOLIDATION.md) · [ADR-019](../../adr/ADR-019-UNIFFI-UNIFIED-MULTILANG-API.md) · [ADR-020](../../adr/ADR-020-RENDER-ENGINE-PERFORMANCE-ARCHITECTURE.md) · [ADR-024](../../adr/ADR-024-ERGONOMIC-V2-RADICAL-REDESIGN.md) · [ADR-025](../../adr/ADR-025-V1-API-STABILITY-CONTRACT.md)

SDD v5 基于 **2026-12-31 SDD v4 合入后四阶段双轨背靠背复审**（208 对跨轨锚点，26 条 `L3` 宣称 → `2 UPHELD / 24 DOWNGRADED_L2 / 0 DOWNGRADED_L1_FAKEGREEN`；残余 **`22`** 条虚假的绿 `FG-01..22`、**`12`** 条空转能力 `IC-01..12`、**`10`** 条平台断层 `PC-01..10`；以及基线仍 `OPEN` 的 4 项 `FG-05/10/21/22`），按 **“P0 止血 → 高返工成本 P1 补齐 → P2 代差超越”** 拆分为 **1 份总任务书 + 6 份规范规格（`SPEC-V5-01..06`）+ 6 份可执行 TDD 计划（Waves 42–47）**。

---

## 1. 波次依赖拓扑（Waves 42–47）

```mermaid
flowchart LR
    B["Baseline dev 1254fc3 (Re-Audit Merged)"]
    W42["Wave 42: no_std, CI Truth & Safety Hygiene (SPEC-V5-01 / P0-1..5)"]
    W43["Wave 43: HarmonyOS ABI v3 & SceneDirect (SPEC-V5-02 / P1-1)"]
    W44["Wave 44: 8-Platform HybridSurfaceHost (SPEC-V5-03 / P1-2)"]
    W45["Wave 45: Linux X11, Portal & Idle Harvest (SPEC-V5-04 / P1-3..4)"]
    W46["Wave 46: Device CI, OS Shell & Live A11y (SPEC-V5-05 / P1-5)"]
    W47["Wave 47: Web GPU, Ext Textures, Goldens & DX (SPEC-V5-06 / P2-1..4)"]

    B --> W42
    W42 --> W43
    W42 --> W45
    W43 --> W44
    W44 --> W46
    W45 --> W46
    W46 --> W47
```

---

## 2. 规格与可执行计划矩阵

| 波次 | 路线图映射 | 规范文档（Spec） | 执行计划（Superpowers Plan） | 需求 ID | 验收项 | 核心交付产物 |
| :---: | :---: | --- | --- | :---: | :---: | --- |
| 总纲 | 全量 | [TASK-CHARTER.md](./TASK-CHARTER.md) | — | 28 WPs | M1–M3 | 100% 追踪矩阵（复审 `FG-01..22`、`IC-01..12`、`PC-01..10`、基线 `OPEN FG-05/10/21/22`） |
| **Wave 42** | `P0-1..P0-5` | [SPEC-V5-01](./SPEC-V5-01-NO-STD-CI-TRUTH-AND-SAFETY-HYGIENE.md) | [wave-42-no-std-ci-truth-and-safety-hygiene.md](../../superpowers/plans/2026-12-31-wave-42-no-std-ci-truth-and-safety-hygiene.md) | `R1..R5` | `AC1..AC8` | 修复 `no_std` 编译断链与 `ci.yml:190`、`forma-inspect` E2E/APCA、`gpu.rs` 早退/`ComputePool` panic/`dep_depth`、OHOS 脚本/泄漏、CI 锁版与 34 处 `SAFETY:` |
| **Wave 43** | `P1-1` | [SPEC-V5-02](./SPEC-V5-02-HARMONYOS-ABI-V3-AND-SCENEDIRECT.md) | [wave-43-harmonyos-abi-v3-and-scenedirect.md](../../superpowers/plans/2026-12-31-wave-43-harmonyos-abi-v3-and-scenedirect.md) | `R1..R4` | `AC1..AC6` | `FORMA_OHOS_ABI_VERSION=3`、`NodeContent`/`Pc2In1`/`ContrastMode::High`/丰富 a11y+IME、`OH_Vulkan` `SceneDirect`、`panic=abort` 防护与 PC 多窗口 |
| **Wave 44** | `P1-2` | [SPEC-V5-03](./SPEC-V5-03-HYBRID-SURFACE-HOST-8-PLATFORM.md) | [wave-44-hybrid-surface-host-8-platform.md](../../superpowers/plans/2026-12-31-wave-44-hybrid-surface-host-8-platform.md) | `R1..R4` | `AC1..AC7` | 全 8 端真实 `HybridSurfaceHost::mount`（Win32/macOS/Wayland/Android/iOS/OHOS-PC/OHOS-Mobile/X11 SHAPE/Web DOM），消灭 `CapabilityDenied` 与纯 map 桩 |
| **Wave 45** | `P1-3..P1-4` | [SPEC-V5-04](./SPEC-V5-04-LINUX-X11-PORTAL-AND-IDLE-HARVEST.md) | [wave-45-linux-x11-portal-and-idle-harvest.md](../../superpowers/plans/2026-12-31-wave-45-linux-x11-portal-and-idle-harvest.md) | `R1..R4` | `AC1..AC8` | X11 对齐 Wayland（DPI/字体/多屏/XIM/XInput2/VSync/GPU CI）、`linux-portal` 入 CI、收割 S/M 级空转能力、`FenwickHeights` + `--variable-height`、行为级 `Forma-TS` 门禁 |
| **Wave 46** | `P1-5` | [SPEC-V5-05](./SPEC-V5-05-DEVICE-CI-OS-SHELL-AND-LIVE-A11Y.md) | [wave-46-device-ci-os-shell-and-live-a11y.md](../../superpowers/plans/2026-12-31-wave-46-device-ci-os-shell-and-live-a11y.md) | `R1..R4` | `AC1..AC7` | 点亮 3 个 `runner-pending` 消除 `exit 2`、`ios-simulator` 启用 `rquickjs`/goldens、OS 壳补齐（托盘/热键/Toast/剪贴板/IME/折叠屏）、跨端 `live_ax_attach_e2e` |
| **Wave 47** | `P2-1..P2-4` | [SPEC-V5-06](./SPEC-V5-06-WEB-GPU-EXT-TEXTURES-GOLDENS-AND-DX.md) | [wave-47-web-gpu-ext-textures-goldens-and-dx.md](../../superpowers/plans/2026-12-31-wave-47-web-gpu-ext-textures-goldens-and-dx.md) | `R1..R4` | `AC1..AC8` | `wasm32` GPU 矢量/字形图集与 Web Worker、真实零拷贝外部纹理绑定/`WideColor` 穿透、多 OS 黄金像素矩阵与 RSS/`ttff_ms` 门禁、Subpixel/BiDi/Emoji/出站拖拽/`.fuic` 热重载 |

---

## 3. 跨波次 SSOT 归属矩阵（避免并发合并冲突）

| 目录 / Crate | 主要归属波次 | 协波次仅允许的最小改动 |
| --- | :---: | --- |
| `.github/workflows/`, `scripts/{cross-check,build-ohos-host,test-ohos-hap}.sh` | W42 (CI 止血/锁版/OHOS 脚本) | W45 (`linux-x11` GPU/`linux-portal`/`--variable-height`), W46 (`runner-pending` 清零/iOS/AX), W47 (WASM 趋势/`ttff_ms`/RSS/ASan GPU) |
| `crates/forma-kernel/`, `crates/forma-layout/` | W42 (`no_std` 单测编译/`dep_depth` 上限) | W45 (`Display::Grid` DSL 接线), W47 (`WideColor` 穿透/RTL BiDi) |
| `crates/forma-design/` | W42 (`collections.rs:1121` `no_std`) | W45 (`FenwickHeights`/`Theme` 接线), W47 (`WideColor` 消费者) |
| `crates/forma-render/` | W42 (`gpu.rs` 早退清理) | W45 (`attach_with_config` 接线), W47 (真实外部纹理绑定/`WideColor`/确定性 GPU 图集/模糊脏区优化/`ImageBlobCache`) |
| `crates/forma-runtime/` | W42 (`ComputePool` panic 传播) | W45 (`FrameEngine` DPR+RTL/`Router`/VSync), W47 (Web Worker `ComputePool`) |
| `bindings/forma-ohos-napi/`, `examples/forma-ohos-host/`, `crates/forma-platform/src/harmonyos/` | W42 (`DlHandleGuard`/脚本/计数) | W43 (ABI v3/`SceneDirect`/`panic`/PC 多窗口), W44 (`NodeContent` 宿主接线), W46 (`OH_Pasteboard`/真机 CI) |
| `crates/forma-platform/src/{win32,macos,linux/wayland,android,ios}/` | W42 (34 处 `SAFETY:` 注释) | W44 (`HybridSurfaceHost::mount`), W45 (VSync/`linux-portal`), W46 (OS 壳/剪贴板/IME/真机 E2E), W47 (出站 DnD) |
| `crates/forma-platform/src/linux/x11/` | W45 (对齐 Wayland + XIM/XInput2/VSync) | W44 (`SHAPE` 扩展包) |
| `crates/forma-platform/src/web/`, `examples/forma-shell-web-demo/` | W42 (`pkg/`/`pkg12/` 清理) | W45 (`take_inputs()` 统一 drain), W47 (`SceneDirect` GPU 光栅器/Web Worker) |
| `packages/forma-ts/`, `crates/forma-cli/`, `apps/forma-inspect/`, `tests/goldens/` | W42 (`forma-inspect` E2E/APCA) | W45 (行为级目录门禁/Forma-TS 15+ 组件), W46 (跨 OS `live_ax_attach_e2e`), W47 (多 OS 金图矩阵/`.fuic` 热重载) |

---

## 4. 统一波次退出门禁（Dual-OS + Anti-FakeGreen Exit Gate）

每一波次合入 `dev` 前 MUST 全绿通过：

```bash
cargo fmt --all --check
cargo clippy --workspace --all-targets --all-features -- -D warnings
cargo test --workspace
cargo test -p forma-design --no-default-features --lib --no-run
cargo test -p forma-kernel --no-default-features --lib --no-run
cargo test -p forma-layout --no-default-features --lib --no-run
cargo build -p forma-kernel --no-default-features
cargo check -p forma-render --features gpu
cargo build -p forma-platform --target wasm32-unknown-unknown
cargo run -q -p forma-cli -- arch-lint
cargo run -q -p forma-cli -- codegen-ir --check
podman run --rm -v "$PWD:/work" -w /work docker.io/library/rust:1.99-trixie cargo test --workspace
test $(wc -m < AGENTS.md) -le 3000
# Wave 42+ 永久反假绿门禁
! rg -n "if !super::gpu_available\(\) \{ return" crates/forma-render/src/gpu.rs
! rg -n "APCA_PASS_RGBA" apps/forma-inspect/src/ui/overlay_pane.rs
! rg -n "continue-on-error:\s*true" .github/workflows/
! rg -n "dtolnay/rust-toolchain@nightly" .github/workflows/
```
