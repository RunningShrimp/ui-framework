# FormaUI SDD v5 总任务书（Task Charter：复审整改、全端混合嵌入与超越）

> **日期**：2026-12-31 · **状态**：Approved for Review  
> **代码基线**：`main` `91798d6` / `dev` `1254fc3`（PR `#7`/`#8`/`#9` 已合入）  
> **上游依据**：[FINAL_AUDIT_REPORT.md](../../../.audit/FINAL_AUDIT_REPORT.md) · [repo_map.json](../../../.audit/repo_map.json) · [cross_redteam.json](../../../.audit/cross_redteam.json) · [ADR-017](../../adr/ADR-017-CODE-IS-A-LIABILITY.md) · [ADR-018](../../adr/ADR-018-RADICAL-REFACTOR-AND-BOUNDARY-CONSOLIDATION.md) · [ADR-020](../../adr/ADR-020-RENDER-ENGINE-PERFORMANCE-ARCHITECTURE.md) · [ADR-025](../../adr/ADR-025-V1-API-STABILITY-CONTRACT.md)

---

## 1. 复审基线摘要（`91798d6`）

- **仓库规模**：11 核心 crate（L0–L4 DAG，25 manifest：`19` workspace + `6` standalone），约 `285,217` Rust LOC（`crates/` `223,742` LOC、`420` `.rs` 文件），`forma-kernel` = **`11,010 / 15,000` LOC**。
- **双轨评级变化（`6d1b4ff → 91798d6`）**：
  - Track A（功能域 `F1..F5`）：`L2` 从 `14/40 → 28/40`（`+14`）；严格跨轨失配仅剩 `FG-18`（Linux `linux-portal`）与 `FG-19`（Android `runner-pending`）。
  - Track B（技术域 `T1..T5`）：`L2` 从 `28/40 → 32/40`（`+4`）；红队核准维持 2 项 `L3` 子项（`T2-01` Win/Linux/macOS/Web、`T5-05` macOS）。
- **基线核销**：`FG` `11/28 CLOSED`（`13 PARTIAL` / `4 OPEN`: `FG-05/10/21/22`）；`IC` `45/54 CLOSED`（`1 PARTIAL` / `8 OPEN`）；`PC` `1/11 CLOSED`（`7 PARTIAL` / `3 OPEN`）。
- **复审新编清单**：`22` 条残余假绿（`FG-01..22`：`1 critical` / `11 high` / `9 medium` / `1 low`）、`12` 条空转能力（`IC-01..12`）、`10` 条平台断层（`PC-01..10`）。
- **反作弊清洁度**：`continue-on-error: true = 0`、`exit 0` CI 跳过 = `0`、`mock/fake = 0`、`#[ignore] = 4`、`runner-pending (exit 2) = 3`、`CapabilityDenied = 336`、`34/519` prod `unsafe {` 缺 `SAFETY:`。

---

## 2. 100% 追踪矩阵（Zero-Drop Traceability）

### 2.1 路线图阶段映射（`P0-1..P2-4`）

| 路线图编号 | 阶段 | 标题 | 波次 | 归属 Spec | 返工成本 |
| :---: | :---: | --- | :---: | --- | :---: |
| `P0-1..P0-5` | P0 止血 | `no_std` 编译断链、`forma-inspect`/APCA、`gpu.rs` 早退/`ComputePool`/`dep_depth`、OHOS 脚本与 `dlopen` 泄漏、CI 锁版与 34 处 `SAFETY:` | Wave 42 | [SPEC-V5-01](./SPEC-V5-01-NO-STD-CI-TRUTH-AND-SAFETY-HYGIENE.md) | 低–中（全局阻断） |
| `P1-1` | P1 补齐 | HarmonyOS C-ABI v3、`OH_Vulkan`/`SceneDirect`、`panic=abort` 防护与 PC 多窗口 | Wave 43 | [SPEC-V5-02](./SPEC-V5-02-HARMONYOS-ABI-V3-AND-SCENEDIRECT.md) | 极高 |
| `P1-2` | P1 补齐 | 全 8 端真实 `HybridSurfaceHost::mount` 混合原生视图合成 | Wave 44 | [SPEC-V5-03](./SPEC-V5-03-HYBRID-SURFACE-HOST-8-PLATFORM.md) | 极高 |
| `P1-3..P1-4` | P1 补齐 | Linux X11 对齐 Wayland + `linux-portal` CI + 高性价比空转能力收割 + 行为级 `Forma-TS` 门禁 | Wave 45 | [SPEC-V5-04](./SPEC-V5-04-LINUX-X11-PORTAL-AND-IDLE-HARVEST.md) | 高 |
| `P1-5` | P1 补齐 | 点亮 3 个 `runner-pending` 真机/模拟器 CI + OS 壳补齐 + 跨端 `live_ax_attach_e2e` | Wave 46 | [SPEC-V5-05](./SPEC-V5-05-DEVICE-CI-OS-SHELL-AND-LIVE-A11Y.md) | 高 |
| `P2-1..P2-4` | P2 超越 | Web `wasm32` 原生 GPU 光栅与 Worker、真实零拷贝外部纹理/`WideColor`、多 OS 金图矩阵与 RSS/`ttff_ms`、文本/BiDi/Emoji/出站拖拽/`.fuic` 热重载 | Wave 47 | [SPEC-V5-06](./SPEC-V5-06-WEB-GPU-EXT-TEXTURES-GOLDENS-AND-DX.md) | 高–极高 |

### 2.2 复审残余假绿闭环映射（`FG-01..22`，22/22）

| 新编 FG ID | 严重度 | 归属 Spec / Req | 对应计划任务 |
| :---: | :---: | :---: | --- |
| `FG-01` | high | `SPEC-V5-01-R5` | W42 Task 5 |
| `FG-02` | **critical** | `SPEC-V5-01-R1` | W42 Task 1 |
| `FG-03` | high | `SPEC-V5-01-R2` | W42 Task 2 |
| `FG-04` | medium | `SPEC-V5-01-R2` | W42 Task 2 |
| `FG-05` | high | `SPEC-V5-04-R4` | W45 Task 5 |
| `FG-06` | high | `SPEC-V5-06-R2` | W47 Task 2 |
| `FG-07` | medium | `SPEC-V5-01-R3` | W42 Task 3 |
| `FG-08` | high | `SPEC-V5-04-R1` | W45 Task 1 |
| `FG-09` | medium | `SPEC-V5-04-R3` | W45 Task 3 |
| `FG-10` | high | `SPEC-V5-03-R1` | W44 Task 1 |
| `FG-11` | high | `SPEC-V5-03-R2` | W44 Task 2 |
| `FG-12` | high | `SPEC-V5-02-R1`, `SPEC-V5-03-R3` | W43 Task 1, W44 Task 3 |
| `FG-13` | high | `SPEC-V5-03-R2` | W44 Task 2 |
| `FG-14` | high | `SPEC-V5-03-R3` | W44 Task 3 |
| `FG-15` | medium | `SPEC-V5-01-R4` | W42 Task 4 |
| `FG-16` | medium | `SPEC-V5-01-R4` | W42 Task 4 |
| `FG-17` | medium | `SPEC-V5-01-R4` | W42 Task 4 |
| `FG-18` | medium | `SPEC-V5-04-R2` | W45 Task 2 |
| `FG-19` | medium | `SPEC-V5-05-R1` | W46 Task 1 |
| `FG-20` | low | `SPEC-V5-01-R5` | W42 Task 5 |
| `FG-21` | medium | `SPEC-V5-01-R3` | W42 Task 3 |
| `FG-22` | high | `SPEC-V5-02-R2` | W43 Task 2 |

*(注：旧基线 `6d1b4ff` 遗留 `OPEN` 4 项均纳入：基线 `FG-05` → W46 Task 1；基线 `FG-10` → W43 Task 2；基线 `FG-21`/`FG-22` → W47 Task 1。)*

### 2.3 复审空转能力闭环映射（`IC-01..12`，12/12）

| IC ID | 工作量 | 归属 Spec / Req | 对应计划任务 |
| :---: | :---: | :---: | --- |
| `IC-01` (`Display::Grid` DSL) | S | `SPEC-V5-04-R3` | W45 Task 4 |
| `IC-02` (`FenwickHeights` + `--variable-height`) | M | `SPEC-V5-04-R3` | W45 Task 4 |
| `IC-03` (`run_layout_with_text_dpr_dir`) | S | `SPEC-V5-04-R3` | W45 Task 3 |
| `IC-04` (`query_system_locale`) | S | `SPEC-V5-04-R3` | W45 Task 3 |
| `IC-05` (`VsyncDriver` 生产轮询) | M | `SPEC-V5-04-R3` | W45 Task 3 |
| `IC-06` (`WideColor` 全管线穿透) | L | `SPEC-V5-06-R2` | W47 Task 2 |
| `IC-07` (`attach_with_config` DisplayP3/HDR) | S | `SPEC-V5-04-R3` | W45 Task 3 |
| `IC-08` (`forma_runtime::Router` 入应用) | S | `SPEC-V5-04-R3` | W45 Task 3 |
| `IC-09` (`linux-portal` 入 CI + 接线) | M | `SPEC-V5-04-R2` | W45 Task 2 |
| `IC-10` (Web `take_inputs()` 统一 drain) | S | `SPEC-V5-04-R3` | W45 Task 3 |
| `IC-11` (OHOS ABI v3 `Pc2In1`/`ContrastMode::High`) | M | `SPEC-V5-02-R1` | W43 Task 1 |
| `IC-12` (OHOS ABI v3 丰富 a11y + 读屏 E2E) | L | `SPEC-V5-02-R1`, `SPEC-V5-05-R4` | W43 Task 1, W46 Task 4 |

### 2.4 复审平台断层闭环映射（`PC-01..10`，10/10）

| PC ID | 断层内容 | 归属 Spec | 说明 |
| :---: | --- | :---: | --- |
| `PC-01` | `HybridSurfaceHost::mount` | `SPEC-V5-03` | 7/9 后端 fail-closed/map-only 清零 |
| `PC-02` | `PresentFrame::SceneDirect` | `SPEC-V5-02`, `SPEC-V5-04`, `SPEC-V5-06` | OHOS、X11、Web 全打通 |
| `PC-03` | 剪贴板与 DnD | `SPEC-V5-02`, `SPEC-V5-05`, `SPEC-V5-06` | OHOS/Android 剪贴板 + 全桌面出站 DnD |
| `PC-04` | IME 预编辑与候选窗 | `SPEC-V5-02`, `SPEC-V5-04`, `SPEC-V5-05` | X11 `XOpenIM`/`XCreateIC`、OHOS v3、Win32 TSF、iOS/Android |
| `PC-05` | 托盘/菜单/全局热键 | `SPEC-V5-05` | Linux StatusNotifier/热键、macOS 热键/通知、Win32 托盘/Toast/SaveDialog |
| `PC-06` | 安全区/折叠屏/PC 窗饰 | `SPEC-V5-01`, `SPEC-V5-02`, `SPEC-V5-05` | `EntryAbility.js` 对齐、OHOS-PC `createWindow`、Android `FoldingFeature` |
| `PC-07` | CI 执行与黄金像素矩阵 | `SPEC-V5-04`, `SPEC-V5-05`, `SPEC-V5-06` | X11 GPU/iOS rquickjs/3 runner-pending/多 OS 金图 |
| `PC-08` | 深色模式/高对比度监听 | `SPEC-V5-02`, `SPEC-V5-04` | `linux-portal` + OHOS `ContrastMode::High` |
| `PC-09` | `VsyncDriver` 帧节奏 | `SPEC-V5-04` | Win/macOS/OHOS 轮询 + X11 VSync |
| `PC-10` | 原生无障碍提供者与附着验证 | `SPEC-V5-02`, `SPEC-V5-05` | OHOS v3 a11y + Linux `at-spi2-bus` / macOS `live_ax_attach_e2e` |

---

## 3. 28 工作包 WBS 总表（Waves 42–47）

| 工作包 | 波次 | 规格 / 需求 | 目标路径 | 依赖 | 交付产物 | 机检退出证据 |
| --- | :---: | --- | --- | :---: | --- | --- |
| `W42-WP1` | W42 | `V5-01-R1` | `forma-design/src/state/collections.rs`, `forma-kernel/src/accesskit.rs`, `forma-layout/src/world.rs` | `1254fc3` | `no_std` 单测编译修复 | 3 个 `--no-default-features --lib --no-run` 全退出 `0` |
| `W42-WP2` | W42 | `V5-01-R2` | `apps/forma-inspect/` | `W42-WP1` | E2E 修复 + 真 APCA 计算 | `forma-inspect --no-default-features` 退出 `0`；无硬编码 `APCA_PASS_RGBA` |
| `W42-WP3` | W42 | `V5-01-R3` | `forma-render/src/gpu.rs`, `forma-runtime/src/compute.rs`, `forma-kernel/src/reactive.rs` | `W42-WP1` | 去 3 早退、panic 传回、`dep_depth` 上限 | 零 `gpu_available() { return`；panic 与深链单测绿 |
| `W42-WP4` | W42 | `V5-01-R4` | `forma-platform/src/harmonyos/ffi.rs`, `scripts/{build-ohos-host,test-ohos-hap}.sh` | `1254fc3` | `DlHandleGuard`、`EntryAbility.js` 对齐、动态计数 | 无 `passed=26`；脚本含 `setFormFactor`/`applyPcWindowChrome` |
| `W42-WP5` | W42 | `V5-01-R5` | `.github/workflows/{ci,e2e-cron}.yml`, `scripts/cross-check.sh`, `forma-platform/src/*/ffi.rs` | `W42-WP1` | 锁 `nightly`/动态 `wasm-bindgen`/去静默跳过/34 处 `SAFETY:` | 无未锁 `@nightly`；`SAFETY:` 检查脚本退出 `0` |
| `W43-WP1` | W43 | `V5-02-R1` | `bindings/forma-ohos-napi/`, `forma-platform/src/harmonyos/` | `W42-WP4` | `FORMA_OHOS_ABI_VERSION == 3` + 扩展结构 | `dlsym`/ABI 单测断言 version `== 3` 与全部字段 |
| `W43-WP2` | W43 | `V5-02-R2` | `forma-platform/src/harmonyos/{surface,ffi}.rs` | `W43-WP1` | `OH_Vulkan` → `SceneDirect` 接线 | `present_frame(SceneDirect)` 不再无条件 `CapabilityDenied` |
| `W43-WP3` | W43 | `V5-02-R3` | `bindings/forma-ohos-napi/{Cargo.toml,src/capi.rs}`, `discard-eh.lds` | `W43-WP1` | 消除 `panic=abort` 中和 `catch_unwind` | 错误码边界或 `panic=unwind` 回归通过 |
| `W43-WP4` | W43 | `V5-02-R4` | `examples/forma-ohos-host/`, `forma-platform/src/harmonyos/desktop_2in1.rs` | `W43-WP1` | `HarmonyOS-PC` `window.createWindow` 多窗口契约 | PC 多窗口测试通过且 Mobile 拒绝PC专属能力 |
| `W44-WP1` | W44 | `V5-03-R1` | `forma-platform/src/win32/hybrid.rs`, `win32/ffi.rs` | `W42-WP5` | Win32 `IDCompositionVisual`/`ICoreWebView2` 挂载 | 挂载/裁剪/Z-order/卸载测试不返回 `CapabilityDenied` |
| `W44-WP2` | W44 | `V5-03-R2` | `forma-platform/src/macos/hybrid.rs`, `linux/wayland/hybrid.rs` | `W42-WP5` | macOS `NSView`/`WKWebView` & Wayland 子 `wl_surface` | 真实挂载与生命周期测试通过 |
| `W44-WP3` | W44 | `V5-03-R3` | `forma-platform/src/{harmonyos,android,ios}/hybrid.rs` | `W43-WP1` | OHOS `NodeContent`、Android `SurfaceView`、iOS `UIView` | 不再仅写 Rust map 或无条件拒绝 |
| `W44-WP4` | W44 | `V5-03-R4` | `forma-platform/src/linux/x11/hybrid.rs`, `forma-render/`, `forma-runtime/` | `W44-WP1..3` | X11 `SHAPE` 包与 8 端命中穿透统一验收套 | 遮挡裁剪/点击穿透契约测试 8/8 通过 |
| `W45-WP1` | W45 | `V5-04-R1` | `forma-platform/src/linux/x11/`, `.github/workflows/platform-matrix.yml` | `W42-WP5` | X11 对齐 Wayland（字体/DPI/多屏/XIM/XInput2/VSync） | `linux-x11` CI 跑 `--features gpu` + `capture --check` |
| `W45-WP2` | W45 | `V5-04-R2` | `forma-platform/src/linux/portal.rs`, `wayland/mod.rs`, `x11/mod.rs`, CI | `W45-WP1` | `linux-portal` 入 CI 并接线深色/高对比监听 | `org.freedesktop.appearance` 测试与 CI 绿 |
| `W45-WP3` | W45 | `V5-04-R3` | `forma-runtime/`, `forma-render/src/gpu_window.rs`, `forma-platform/src/web/` | `W42-WP3` | 收割 `IC-03,04,05,07,08,10` + `FG-09` | 生产调用命中 grep 退出 `0` |
| `W45-WP4` | W45 | `V5-04-R3` | `forma-rust-dsl/`, `forma-design/`, `.github/workflows/ci.yml` | `W42-WP1` | `Display::Grid` DSL + `FenwickHeights` 接线 + `--variable-height` | `ci.yml:503` 含 `--variable-height` 且 bench 绿 |
| `W45-WP5` | W45 | `V5-04-R4` | `packages/forma-ts/src/forma.js`, `crates/forma-cli/src/codegen_ir.rs` | `W45-WP4` | 替换 15+ 空壳组件 + 行为级 `codegen-ir --check-widget-catalog` | 行为契约测试全过，空壳扫描为 `0` |
| `W46-WP1` | W46 | `V5-05-R1` | `.github/workflows/platform-matrix.yml`, `scripts/check-ios-sim.sh` | `W44`, `W45` | 点亮 3 个 `runner-pending`；iOS Sim 启 `rquickjs`/goldens | `! grep -n 'runner-pending' .github/workflows/platform-matrix.yml` |
| `W46-WP2` | W46 | `V5-05-R2` | `forma-platform/src/{linux,macos,win32}/` | `W45-WP2` | Linux 托盘/热键、macOS 热键/通知、Win32 Toast/托盘/`IFileSaveDialog`/UIA | 各端 OS 壳测试绿 |
| `W46-WP3` | W46 | `V5-05-R3` | `forma-platform/src/{harmonyos,android,ios}/` | `W43`, `W46-WP1` | OHOS/Android 剪贴板、Android `InputConnection`/`FoldingFeature`、iOS 键盘/Pencil/IME | 移动/鸿蒙输入与剪贴板契约通过 |
| `W46-WP4` | W46 | `V5-05-R4` | `crates/forma-cli/tests/live_ax_attach_e2e.rs`, `.github/workflows/platform-matrix.yml` | `W46-WP1..3` | `live_ax_attach_e2e` 扩至 Linux `at-spi2-bus` 与 macOS (+ OHOS/iOS 校验) | 桌面三端真实 AX 附着 CI 绿 |
| `W47-WP1` | W47 | `V5-06-R1` | `forma-platform/src/web/canvas.rs`, `forma-runtime/src/compute.rs`, CI | `W46` | `wasm32` GPU 矢量/字形图集 `SceneDirect` + Web Worker + 体积趋势门禁 | Web `SceneDirect` 通；`< 1.2 MiB` 且余量 `>= 64 KiB` |
| `W47-WP2` | W47 | `V5-06-R2` | `forma-render/src/gpu.rs`, `forma-design/src/color.rs` | `W45-WP3` | 真实外部纹理绑定/合成 + `WideColor` 穿透 + `ImageBlobCache`/模糊脏区优化 | 硬件 GPU 零回读测试通过；`WideColor` 跨 crate 消费 |
| `W47-WP3` | W47 | `V5-06-R3` | `tests/goldens/`, `crates/forma-cli/src/capture.rs`, CI | `W46`, `W47-WP2` | 多 OS 黄金像素矩阵（含 `BackdropBlur`/HDR/DPR>1）+ `ttff_ms`/RSS + GPU ASan/LSan | 跨后端金图与性能预算 CI 绿 |
| `W47-WP4` | W47 | `V5-06-R4` | `forma-text/`, `forma-layout/`, `forma-platform/`, `forma-cli/src/dev.rs` | `W46` | RGB 子像素 AA、CJK/Arabic/Emoji/BiDi、ICU/CLDR、出站 DnD、`.fuic` 热重载 | 视觉光标/Emoji/DnD/`.fuic` E2E 通过 |
| `W47-WP5` | W47 | 全量 | `docs/acceptance/wave-47-reaudit-packet.md` | `W47-WP1..4` | SDD v5 验收归档并触发第三轮双轨终审 | 8 端矩阵全绿、零 `P0/P1` 阻断 |
