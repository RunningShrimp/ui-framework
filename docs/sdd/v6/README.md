# FormaUI SDD v6 索引（Waves 48–53：安全治理闭环、鸿蒙对等、桌面/移动壳收敛与代差超越）

> **日期**：2026-12-31 · **代码基线**：`main` `c6825fc`（`c6825fcf4e435f291164cc17e4366d6d9b98b169`） / `dev` `dc62f18`（PR `#10`/`#11` 合入 SDD v5；PR `#12` 合入第三轮复审报告）  
> **上游审计真相源**：[FINAL_AUDIT_REPORT.md](../../../.audit/FINAL_AUDIT_REPORT.md) · [repo_map.json](../../../.audit/repo_map.json) · [cross_redteam.json](../../../.audit/cross_redteam.json)  
> **总任务书**：[TASK-CHARTER.md](./TASK-CHARTER.md)  
> **架构约束**：[ADR-011](../../adr/ADR-011-GPU-BACKEND-WGPU-VELLO.md) · [ADR-017](../../adr/ADR-017-CODE-IS-A-LIABILITY.md) · [ADR-018](../../adr/ADR-018-RADICAL-REFACTOR-AND-BOUNDARY-CONSOLIDATION.md) · [ADR-020](../../adr/ADR-020-RENDER-ENGINE-PERFORMANCE-ARCHITECTURE.md) · [ADR-024](../../adr/ADR-024-ERGONOMIC-V2-RADICAL-REDESIGN.md) · [ADR-025](../../adr/ADR-025-V1-API-STABILITY-CONTRACT.md) · [ADR-026](../../adr/ADR-026-WEB-WASM-SLIM-RUNTIME-AND-FONT-PACK-BUDGET.md)

SDD v6 基于 **2026-12-31 SDD v5 合入后第三轮四阶段双轨终审**（`round3_post_sdd_v5` @ `c6825fc`：80 格终审 `66/80` `L2`、`12/80` `L1`、`2/80` 全域 `L1-FakeGreen`；`118` 项子项抽检 `7 VERIFIED_L3 / 44 WITH_CAVEAT / 65 DOWNGRADED_TO_L2 / 2 DOWNGRADED_TO_L1_FAKEGREEN`；残余 **`17`** 项虚假的绿 `FG-01..17`、**`10`** 项空转能力 `IC-01..10`、**`14`** 项平台断层 `PG-01..14`），按 **“安全与 CI 真值止血 → 渲染/Web/鸿蒙/桌面移动壳并行补齐 → 布局/金图/协议闭环 → 超越项与 Round 4 复审包”** 拆分为 **1 份总任务书 + 6 份规范规格（`SPEC-V6-01..06`）+ 6 份可执行 TDD 计划（Waves 48–53，共 38 项任务）**。

---

## 1. 波次依赖拓扑（Waves 48–53）

```mermaid
flowchart LR
    B["Baseline dev dc62f18 / main c6825fc (round3_post_sdd_v5)"]
    W48["Wave 48: Security Governance, CI Truth & Safety Hygiene (SPEC-V6-01 / P0-2, P0-5, P0-6)"]
    W49["Wave 49: GpuWindowBackend Ext/HDR & Web Pipeline (SPEC-V6-02 / P0-1, P0-4, P1-2)"]
    W50["Wave 50: HarmonyOS Parity, SceneDirect & Multi-Window (SPEC-V6-03 / P0-3, P2-5 OHOS)"]
    W51["Wave 51: Desktop/Mobile Shell, Themes & Live UIA (SPEC-V6-04 / P1-3, P1-6)"]
    W52["Wave 52: Layout Perf, Goldens 38/51, Text & Protocols (SPEC-V6-05 / P1-1, P1-4, P1-5)"]
    W53["Wave 53: OP_GRID, RichEditor, Remote AX, Multimodal & R4 Packet (SPEC-V6-06 / P2-1..4, P2-5 GTK4)"]

    B --> W48
    W48 --> W49
    W48 --> W50
    W48 --> W51
    W49 -. "gpu_window.rs OHOS 分支协调" .-> W50
    W49 --> W52
    W50 --> W52
    W51 --> W52
    W48 -. "GovernanceGate / AuditJournal" .-> W53
    W52 --> W53
```

> **依赖说明**：
> - `W48` 为全仓安全与 CI 真值前置（收口 `dev/reload_script` 审计破窗、`x11/ffi.rs:268-272` `dlclose`、Wave 46 延后 3 项安全细项、`android-e2e` 28 处 `// SAFETY:`、`arch-lint` 守卫与 CI 孤儿测试/锁版）。
> - `W49` / `W50` / `W51` 在 `W48` 之后可按模块并行推进，但 `W49` 与 `W50` 同触 `crates/forma-render/src/gpu_window.rs`（`W49` 接通桌面外部纹理/HDR，`W50` 补充 `OhosNativeWindow` `cfg(ohos)` 分支），须按 SSOT 矩阵串行合并该文件。
> - `W52` 强依赖 `W49` 收回的 `full_demo` WASM 余量（`<= 1,228,800 B`）以安全恢复 `wasm32` BiDi `CaretAffinity`，并承接 `W50` 在 `manifest.json` 注册的 `harmonyos-pc`/`harmonyos-mobile` 槽位（OHOS 条目维持 `PENDING-CI-REMOTE` 至自托管 runner 接入；`W52-T7` 仅断言 5 个非 OHOS 远端平台 `PENDING-CI-REMOTE == 0`）与 `W48`/`W51` 对 `win32`/`macos`/`linux` 宿主及 `live_ax_attach_e2e.rs` 的收敛。
> - `W53` 依赖 `W48` 治理门与 `W52` 协议/黄金矩阵闭环，最终产出 `wave-53-reaudit-packet.md` 触发 Round 4 四阶段双轨终审。

---

## 2. 规格与可执行计划矩阵

| 波次 | 路线图映射 | 规范文档（Spec） | 执行计划（Superpowers Plan） | 需求 ID | 验收项 | 任务数 | 核心交付产物 |
| :---: | :---: | --- | --- | :---: | :---: | :---: | --- |
| 总纲 | 全量 | [TASK-CHARTER.md](./TASK-CHARTER.md) | — | 38 Tasks | M1–M4 | 38 | 100% 零漏项追踪矩阵（`P0-1..6`/`P1-1..6`/`P2-1..5`、`FG-01..17`、`IC-01..10`、`PG-01..14` 与全部遗留项） |
| **Wave 48** | `P0-2`, `P0-5`, `P0-6` | [SPEC-V6-01](./SPEC-V6-01-SECURITY-CI-TRUTH-AND-SAFETY-HYGIENE.md) | [wave-48-security-ci-truth-and-safety-hygiene.md](../../superpowers/plans/2026-12-31-wave-48-security-ci-truth-and-safety-hygiene.md) | `R1..R7` | `AC1..AC8` | 6 | `dev/reload_script` 显式 dev profile + `AuditJournal` SHA-256 链、跨平台 `dev_reload_fuic` E2E、2 孤儿测试入 CI、锁 `@master` 40 位 SHA、去 `--allow-skip-podman`、加固 `e2e-cron.yml`、`lsan-gpu.supp` 宽泛守卫、Android 宿主 28 处 `// SAFETY:` + `arch-lint` 门禁、Wave 46 3 细项 + X11 `dlclose`、Wave 47 3 文档微瑕修正 |
| **Wave 49** | `P0-1`, `P0-4`, `P1-2` | [SPEC-V6-02](./SPEC-V6-02-GPU-WINDOW-EXT-TEXTURES-HDR-AND-WEB-PIPELINE.md) | [wave-49-gpu-window-ext-textures-hdr-and-web-pipeline.md](../../superpowers/plans/2026-12-31-wave-49-gpu-window-ext-textures-hdr-and-web-pipeline.md) | `R1..R6` | `AC1..AC8` | 6 | `GpuWindowBackend` 接通 `ExternalTextureTable`/`WideColorPipeline` 与非 Apple HDR/P3 动态协商、墓碑 `retired_floor_generation` 自动回收、iOS `potentialEDRHeadroom`、Web `negotiate_backend` 回退防锁死、`damage`/`BackdropBlur`/`WideRect` 遥测、`full_demo <= 1,228,800 B` + CI `wasm-size-report.json` 归档、Rust WASM Worker + `SharedArrayBuffer`/`Atomics` 环形缓冲 + 消除 3 处 `Closure::once_into_js` 泄漏、`BoundedImageCache` 超限拒插、`ShelfAtlasPacker` LRU |
| **Wave 50** | `P0-3`, `P2-5`（OHOS） | [SPEC-V6-03](./SPEC-V6-03-HARMONYOS-PARITY-SCENEDIRECT-AND-MULTIWINDOW.md) | [wave-50-harmonyos-parity-scenedirect-and-multiwindow.md](../../superpowers/plans/2026-12-31-wave-50-harmonyos-parity-scenedirect-and-multiwindow.md) | `R1..R6` | `AC1..AC7` | 7 | `ControlSkinSpec::HarmonyDesktop`/`HarmonyCapsule` 分立、`EntryAbility.ets` 外观探测/多折痕/动态 DPI/`onBackPress`、收口 `Pc2In1` `UDMF_DRAG_DROP`、Axis/Hover/多点/全量键值/`image_rgba` 剪贴板、`i18n`/IMEKit/`AccessibilityProvider`/可选字体矩阵、每窗口 `HostState` 表 + `node_content_register`、`OhosNativeWindow` `wgpu` 桥 + `FG-16` 重命名、`manifest.json` 双端槽位 + 条件 SDK CI、`ADR-029`（`.so <= 2,500,000 B`） |
| **Wave 51** | `P1-3`, `P1-6` | [SPEC-V6-04](./SPEC-V6-04-DESKTOP-MOBILE-SHELL-THEMES-AND-LIVE-A11Y.md) | [wave-51-desktop-mobile-shell-themes-and-live-a11y.md](../../superpowers/plans/2026-12-31-wave-51-desktop-mobile-shell-themes-and-live-a11y.md) | `R1..R6` | `AC1..AC7` | 6 | macOS `NSStatusItem` 全量/`NSVisualEffectView` 缩放/交通灯显隐/`NSTextInputClient`/`NSAccessibility`、iOS `set_appearance` + `UIAccessibilityCustomAction`/`UITextInput` + XCFramework 体积 JSON 门禁、Android 动态强调色/`reduced_motion`/能力位/多点压感 JNI/动态密度、Linux Workbench `explicit_theme`/Wayland `SceneDirect`/Portal `reduced-motion`/桌面 `OsShell`、`ADR-030` + Win32 `IFileOpenDialog`/DWM/托盘/TSF/活体 UIA 探测、7 非 Web 端 `OsShell` 权限与深链契约 |
| **Wave 52** | `P1-1`, `P1-4`, `P1-5` | [SPEC-V6-05](./SPEC-V6-05-LAYOUT-PERF-GOLDENS-TEXT-AND-PROTOCOLS.md) | [wave-52-layout-perf-goldens-text-and-protocols.md](../../superpowers/plans/2026-12-31-wave-52-layout-perf-goldens-text-and-protocols.md) | `R1..R5` | `AC1..AC10` | 7 | `ADR-027` 常量对账、去 `StyleTable` 全表克隆与全缓存清空、完整 `editor`/`state_store` 回滚快照、粘滞表头消费、TS 可变 `rowHeights` + Fenwick/缓存前缀和、真实 100k 渲染基准 + `collection-view` `VmHWM <= 48 MiB` + `ADR-018` 增补/`arch_lint` 放行后 macOS/Windows `peak_resident_bytes()`、`GlyphCacheKey` `direction`/`locale`、`wasm32` BiDi `CaretAffinity`、`subpixel.rs` 接线、Web 路由/退订/`ResizeObserver`+`matchMedia`、X11 入站 `INCR`/XIM/`popup`/`resize`/RandR DPI、Wayland `wp_viewporter`/Hz VSync/`text_input_v3`/AT-SPI2 `Socket.Embed`、严格 manifest v2 + `android-emu.arch="arm64-v8a"` + 原生 CI 采集 5 个非 OHOS 远端平台 `38/51` 金图 |
| **Wave 53** | `P2-1..P2-4`, `P2-5`（GTK4） | [SPEC-V6-06](./SPEC-V6-06-TRANSCEND-RICH-TEXT-GRID-REMOTE-AX-AND-MULTIMODAL.md) | [wave-53-transcend-rich-text-grid-remote-ax-and-multimodal.md](../../superpowers/plans/2026-12-31-wave-53-transcend-rich-text-grid-remote-ax-and-multimodal.md) | `R1..R5` | `AC1..AC8` | 6 | `ADR-025` 修订 + `OP_GRID`（`minmax`/`fit-content`/`repeat`/areas/spans）、实时 `ContainerQueryBox`、真多格式 `RichEditor` + 行为防空壳门禁、受治理远程 `LiveAxBridge`（Web/Android/iOS/OHOS）+ `forma-inspect --attach` + ARIA 反向监听、多模态压感/手势/`CADisplayLink`/`onTrimMemory`/`onMemoryWarning`/`cold_ttff_ms` 门禁/GPU 故障注入、L0 `forma-kernel::i18n` 复数统一 + 离线 Arabic/CJK/Emoji font-pack 零豆腐块 + 体积趋势追踪、`ADR-028` Linux GTK4 范围决策、`wave-53-reaudit-packet.md` |

---

## 3. 预留 ADR 与现有 ADR 修订清单

| 编号 | 状态 / 动作 | 拟定路径 | 归属波次 / 规格 | 核心决策内容 |
| :---: | :---: | --- | :---: | --- |
| **`ADR-018`** | 增量修订（Addendum） | `docs/adr/ADR-018-RADICAL-REFACTOR-AND-BOUNDARY-CONSOLIDATION.md` | W52 Task 3（`SPEC-V6-05-R2`） | 比照 `ADR-018:27` `forma-ax` Windows 增补，允许 `forma-cli` 在 `macOS`/`Windows` 目标依赖 `forma-platform`（`default-features = false`）以承载安全 RSS helper，同步更新 `crates/forma-cli/src/arch_lint.rs:51-55` `CRATE_RULES`。 |
| **`ADR-025`** | 增量修订（Amendment） | `docs/adr/ADR-025-V1-API-STABILITY-CONTRACT.md` | W53 Task 1（`SPEC-V6-06-R1`） | 为 `OP_GRID = 0x0F` 增加向后兼容扩展尾标（`minmax`/`fit-content`/`repeat`/命名区域/跨行列），确保旧 v2 字节流无损解码，严守平扁零 `<'a>` 公共 API 契约。 |
| **`ADR-027`** | 预留新增 | `docs/adr/ADR-027-LAYOUT-PASS-CAP-AND-TEXT-RESETTLE.md` | W52 Task 1（`SPEC-V6-05-R1`） | 正式对账 `composite_layout_cap() = 8` 与 `MAX_LAYOUT_PASSES = 4`，登记派生常量 `MAX_TEXT_SETTLE_ROUNDS = 1`，同步修订 `docs/architecture/`（必要时仅微调 `AGENTS.md` 描述且保 `<= 3,000` 字符）。 |
| **`ADR-028`** | 预留新增 | `docs/adr/ADR-028-LINUX-GTK4-BACKEND-SCOPE.md` | W53 Task 6（`SPEC-V6-06-R5`） | `P2-5 (Linux GTK4 ADR)`：裁决 GTK4 升格完整桌面后端（补 `OsShell`/DPI/GPU/popup）或正式收敛为极简嵌入式/辅助窗口后端，并对齐能力位与 CI 断言。 |
| **`ADR-029`** | 预留新增 | `docs/adr/ADR-029-OHOS-PANIC-CONTAINMENT-STRATEGY.md` | W50 Task 7（`SPEC-V6-03-R6`） | `P2-5`（OHOS）：量化对比 `panic=unwind`（基线 `2,961,960 B`）与 Branch B `B-abort`（基线 `2,376,664 B`），锁定 stripped `libforma_ohos_napi.so <= 2,500,000 B` 硬门禁下的隔离策略与后续缩减路线。 |
| **`ADR-030`** | 预留新增 | `docs/adr/ADR-030-WIN32-WEBVIEW2-SCOPE.md` | W51 Task 5（`SPEC-V6-04-R5`） | `FG-04`：在完整封装 `ICoreWebView2Controller` 与诚实收敛为 `HWND + DirectComposition`（移除裸 `LoadLibraryW`+`FreeLibrary` 探测）间拍板并锁定实施分支。 |

---

## 4. 跨波次 SSOT 归属矩阵（防止并发合并冲突）

| 目录 / 文件 / Crate | 主要归属波次 | 协波次最小改动与合并顺序 |
| --- | :---: | --- |
| `.github/workflows/{ci,platform-matrix,e2e-cron}.yml`, `scripts/cross-check.sh` | **W48**（孤儿测试/`@master` 锁 SHA/去 `--allow-skip-podman`/`e2e-cron` 加固） | **W49**（归档 `wasm-size-report.json`）、**W50**（`OHOS_NDK_HOME` 条件检查）、**W52**（38/51 金图采集）、**W53**（`cold_ttff_ms`/内存/JS-heap `exit 1` 门禁 + GPU 故障注入） |
| `crates/forma-ax/src/{live,transport}.rs`, `apps/forma-inspect/` | **W48**（`with_dev_reload` 显式 dev profile + `AuditJournal` SHA-256 链） | **W53**（远程 Web/Android/iOS/OHOS `LiveAxBridge` + `forma-inspect --attach`，严复用 W48 治理门） |
| `crates/forma-cli/src/arch_lint.rs`, `scripts/lsan-gpu.supp`, `examples/android-e2e/src/host.rs` | **W48**（28 处 `// SAFETY:`、`arch-lint` 4 行守卫与 `lsan-gpu.supp` 校验） | **W51**（Android 动态强调色/`reduced_motion`，新增 `unsafe` 须带 4 行内 `// SAFETY:`）、**W52**（仅更新 `arch_lint.rs:51-55` `CRATE_RULES` 放行 target-gated `forma-cli` → `forma-platform`）、**W53**（Android `onTrimMemory`/压感） |
| `crates/forma-render/src/gpu_window.rs`, `crates/forma-render/src/gpu.rs` | **W49**（外部纹理/`WideColorPipeline`/非 Apple HDR 协商/墓碑回收） | **W50**（仅在 `gpu_window.rs:1055` 前加 `OhosNativeWindow` `cfg(ohos)` 分支，须与 W49 串行合入）、**W53**（`vk_device_lost`/`DualKawase` 故障注入测试） |
| `crates/forma-platform/src/web/{canvas,scene_gpu,worker}.rs`, `examples/forma-shell-web-demo/`, `scripts/check-web-e2e.sh` | **W49**（回退/遥测/Rust WASM Worker/`Atomics`/闭包/缓存 LRU/`full_demo <= 1,228,800 B`） | **W52**（`web/navigation.rs`、`web/web_surface.rs`、`check-web-e2e.sh` 增 `wasm32` BiDi 冒烟）、**W53**（`web/aria_mirror.rs`、离线 font-pack 零豆腐块断言、`scripts/track-footprint.sh`） |
| `crates/forma-platform/src/harmonyos/`, `bindings/forma-ohos-napi/`, `examples/forma-ohos-host/` | **W50**（双形态/多窗口/ABI 导出/`node_content_register`/可选字体/`ADR-029`） | **W48**（仅 `harmonyos/ffi.rs:2084` `GetData` 失败指针清理前置）、**W51**（`harmonyos/surface.rs` `OsShell` 权限/深链） |
| `crates/forma-platform/src/win32/ffi.rs`, `crates/forma-platform/src/macos/ffi.rs`, `crates/forma-platform/src/ios/ffi.rs` | **W51**（macOS 托盘/毛玻璃/IME/A11y；Win32 `ADR-030`/`IFileOpenDialog`/DWM/TSF） | **W48**（前置 `win32/ffi.rs:2659,3389`）、**W49**（前置 `ios/ffi.rs:220` EDR 查询）、**W52**（`{macos,win32}/ffi.rs` 增 RSS helper + `set_subpixel_order`）、**W53**（`WM_POINTER*`/触控板手势/`CADisplayLink`） |
| `crates/forma-platform/src/linux/x11/`, `crates/forma-platform/src/linux/wayland/`, `crates/forma-platform/src/linux/atspi_dbus.rs` | **W52**（X11 入站 `INCR`/XIM/`popup`/`resize`/RandR；Wayland `wp_viewporter`/Hz/`text_input_v3`；AT-SPI2 `Socket.Embed`） | **W48**（前置 `x11/ffi.rs:268-272` `DlCloseGuard`，W52 仅保留/验证不重复改写）、**W51**（`linux/portal.rs` `reduced-motion` + `linux/surface.rs` 权限/深链）、**W53**（Wayland `zwp_tablet_manager_v2`/gestures/`ScrollPhase` + `ADR-028`） |
| `crates/forma-kernel/`, `crates/forma-design/src/{theme,i18n}.rs`, `crates/forma-text/src/intl.rs` | **W50**（`theme.rs` PC/Mobile 拆分）、**W53**（`forma-kernel::i18n` `< 60` LOC + 复数统一） | **W52**（`collections.rs` 粘滞表头辅助） |
| `crates/forma-runtime/`, `crates/forma-rust-dsl/`, `packages/forma-ts/`, `crates/forma-cli/src/{bench,capture,codegen_ir}.rs` | **W52**（布局热路径/回滚/粘滞表头/TS 可变行高/100k 基准/RSS/manifest v2） | **W48**（`dev_reload_e2e.rs`）、**W49**（`compute.rs` `WaitMode`）、**W53**（`OP_GRID`/真 `RichEditor`/防空壳门禁） |
| `crates/forma-cli/tests/live_ax_attach_e2e.rs`, `tests/goldens/manifest.json` | **W51**（Win32 活体 UIA 探测）、**W52**（`android-emu.arch` + `38/51` 基线闭合） | **W50**（前置在 `manifest.json` 注册 `harmonyos-pc`/`harmonyos-mobile` 槽位）、**W53**（新增 Web/Android/iOS/OHOS 远程传输测试） |
| `docs/adr/`, `docs/acceptance/` | 各波次仅新增对应独立 ADR/验收日志 | **W48**（修正 `wave-47-reaudit-packet.md` 3 微瑕并写 `wave-48` 日志） |

---

## 5. 统一双端 + 反假绿波次退出门禁（Dual-OS + Anti-FakeGreen Wave Exit Gate）

每一波次（Wave 48–53）合入 `dev` 前 **MUST** 全绿通过（无例外、禁 `continue-on-error`）：

```bash
# 1. 格式、静态 lint、全仓单测、no_std 与跨端编译
cargo fmt --all --check
cargo clippy --workspace --all-targets --all-features -- -D warnings
cargo test --workspace
cargo build -p forma-kernel --no-default-features
cargo test -p forma-kernel --no-default-features --lib --no-run
cargo test -p forma-layout --no-default-features --lib --no-run
cargo test -p forma-design --no-default-features --lib --no-run
cargo check -p forma-render --features gpu
cargo build -p forma-platform --target wasm32-unknown-unknown
cargo run -q -p forma-cli -- arch-lint
cargo run -q -p forma-cli -- codegen-ir --check

# 2. 规模与仓库契约红线（ADR-018 / AGENTS.md）
test $(find crates/forma-kernel -name '*.rs' | xargs cat | wc -l) -lt 15000
test $(wc -m < AGENTS.md) -le 3000

# 3. 4 行回看 SAFETY_AUDIT（覆盖 crates/ + bindings/ + packages/ + examples/，零缺失）
#    Wave 48 Task 4 后同步由 `forma-cli arch-lint` 强制执行
python3 - <<'PY'
import pathlib, re
pat = re.compile(r'\bunsafe\s*(?:\{|fn\b|impl\b|/\*.*?\*/\s*\{)')
missing = []
for root in ("crates", "bindings", "packages", "examples"):
    p = pathlib.Path(root)
    if not p.exists():
        continue
    for f in sorted(p.rglob("*.rs")):
        lines = f.read_text(encoding="utf-8", errors="ignore").splitlines()
        for i, line in enumerate(lines):
            if "#[cfg(test)]" in line:
                break
            nxt = lines[i + 1].lstrip() if i + 1 < len(lines) else ""
            if pat.search(line) or (re.search(r'\bunsafe\s*$', line) and nxt.startswith("{")):
                if line.lstrip().startswith("//"):
                    continue
                window = "\n".join(lines[max(0, i - 4):i + 1])
                if "// SAFETY:" not in window:
                    missing.append(f"{f}:{i+1}")
print(f"SAFETY_AUDIT missing={len(missing)}")
if missing:
    print("\n".join(missing[:40]))
    raise SystemExit(1)
PY

# 4. 反假绿 CI 供应链守卫（Wave 48+ 永久生效）
! grep -rn "dtolnay/rust-toolchain@master" .github/workflows/
! grep -rn "allow-skip-podman" .github/workflows/ci.yml
! grep -rnE "continue-on-error:\s*true" .github/workflows/
actionlint .github/workflows/*.yml

# 5. Web CDP 与 ADR-026 WASM 体积门禁（Wave 49+ 强制 full_demo <= 1,228,800 B，恢复 >= 29,491 B (28.80 KiB) 余量；30 KiB = 30,720 B 参考 1,227,571 B）
bash scripts/check-web-e2e.sh
jq -e '(.full_demo.total_gz9 | type == "number") and (.web_slim.total_gz9 | type == "number") and .full_demo.total_gz9 <= 1228800 and .web_slim.total_gz9 <= 1192755' target/wasm-size-report.json

# 6. Podman Linux + Lavapipe GPU 双端复跑
podman run --rm -v "$PWD:/work" -w /work docker.io/library/rust:1.99-trixie \
  bash -c 'cargo test --workspace && cargo test -p forma-render --features gpu && cargo test -p forma-platform --features gpu'
```

> **说明**：在无自托管 OHOS runner（`harmonyos-mobile` 端口 `10002`、`harmonyos-pc` 端口 `10003`）或无 DevEco SDK 的环境中，`platform-matrix.yml` 对应 job **MUST** 维持诚实 `exit 2`（严禁静默 `exit 0`）；`38/51` `PENDING-CI-REMOTE` 黄金图 **MUST** 在匹配原生 OS runner 上采集（严禁本地跨平台伪造 PNG）。
