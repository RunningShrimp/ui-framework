# FormaUI 规格驱动开发（SDD）索引与执行协议

> **日期**：2026-12-26 · **上游依据**：[ADR-017](../adr/ADR-017-CODE-IS-A-LIABILITY.md) · [ADR-018（Proposed）](../adr/ADR-018-RADICAL-REFACTOR-AND-BOUNDARY-CONSOLIDATION.md) · [全面批判性架构审查](../research/FORMAUI-CRITICAL-ARCHITECTURE-REVIEW.md)

本目录定义 FormaUI 激进重构与八端 Widgetbook 交付的**唯一可执行规格集合**。它取代已泛滥至 244 份的历史碎片化 `docs/design/PHASE-*.md` 推进方式，回归“少量活规格、强契约测试、逐波收敛”。

---

## 1. SDD 闭环生命周期（对齐仓库 4 步契约）

每一项需求 ID（`SPEC-XX-Rn`）必须严格走完 5 步闭环，禁止跳步或先写代码后补文档：

1. **Spec Freeze（规格冻结）**：在对应 `SPEC-*.md` 锁定类型契约、不变量、错误边界与可证伪验收项 `SPEC-XX-ACn`。
2. **Red（红基线复现）**：先写失败的行为/契约测试（命名如 `unmount_subtree_returns_all_tables_to_baseline`），或运行复现命令确认红灯。
3. **Minimal Atomic Edit（最小原子实现）**：一次只修改一个限界上下文/行为，遵循 [ADR-017](../adr/ADR-017-CODE-IS-A-LIABILITY.md) 先删冗余再加代码。
4. **Green（全门禁验证）**：跑通该波次退出门禁（`cargo fmt --check`、`clippy -D warnings`、`cargo test --workspace`、新版 `cargo metadata` `arch-lint` 及双端/目标平台检查）。
5. **Evidence Sign-off（证据归档）**：非无头项必须附真实宿主机/设备运行证据（提交哈希、前后状态、像素、AX、RSS/延迟），禁止用占位文件或合成假测试翻转 ✅。

---

## 2. 规格矩阵与波次映射

| 文档 | 覆盖波次 | 所属限界上下文 | 核心目标 | 验收门禁数 |
| --- | --- | --- | --- | ---: |
| [IMPLEMENTATION-PLAN.md](./IMPLEMENTATION-PLAN.md) | Wave 0–4 | 全仓统筹 | 依赖顺序、工作包拆解、回退点、LOC 预算与风险登记 | 5 道波次门禁 |
| [SPEC-01-WORKSPACE-AND-GOVERNANCE-RESET.md](./SPEC-01-WORKSPACE-AND-GOVERNANCE-RESET.md) | Wave 0–1 | DevTools & Topology | 23 → 11 crate 拓扑、`cargo metadata` `arch-lint`、退役治理剧场与 6 命令 CLI、DDD `ChangeOrder` 修复只读审批 | `SPEC-01-AC1`..`AC8` |
| [SPEC-02-KERNEL-ENGINE-AND-UI-IR.md](./SPEC-02-KERNEL-ENGINE-AND-UI-IR.md) | Wave 2 | Core Engine & AX | 微内核纯化、`FrameEngine` 拆 6 聚合（0 `pub` 表）、`unmount_subtree`、`GeometryIndex`、真缓存、`forma-ax` 拆分、`UiCommand` IR 与双端真对拍 | `SPEC-02-AC1`..`AC10` |
| [SPEC-03-RENDER-TEXT-AND-DESIGN-SYSTEM.md](./SPEC-03-RENDER-TEXT-AND-DESIGN-SYSTEM.md) | Wave 3A | Render / Text / Design | 现代 2D `PaintCommand` IR、修 5 处 `gpu_window.rs` Bug、生产级 `forma-text`、动态 `DlpRegistry`/DTCG/三档品牌/`ControlStyleDelegate`、真实交互控件 | `SPEC-03-AC1`..`AC8` |
| [SPEC-04-8-PLATFORM-PAL-AND-WIDGETBOOK.md](./SPEC-04-8-PLATFORM-PAL-AND-WIDGETBOOK.md) | Wave 3B–4 | Platform & Product | 事件驱动 `PlatformHost` PAL、8 端内存/ABI/真像素修复、自举 8 端 Widgetbook（`forma-workbench`）、诚实发布证据规范 | `SPEC-04-AC1`..`AC9` |

### SDD v2（[ADR-024](../adr/ADR-024-ERGONOMIC-V2-RADICAL-REDESIGN.md)）— Wave 11A–11E 完成状态

总览见 [v2/README.md](./v2/README.md) 与 [v2/IMPLEMENTATION-ROADMAP.md](./v2/IMPLEMENTATION-ROADMAP.md)。

| 波次 | 对应规格 | 交付范围 | 状态 |
| --- | --- | --- | --- |
| Wave 11A | [SPEC-V2-01](./v2/SPEC-V2-01-KERNEL-ENVIRONMENT-AND-UNIFIED-HOST.md)、[SPEC-V2-03](./v2/SPEC-V2-03-COMPOUND-WIDGETS-SLOTS-AND-DTCG.md)、[SPEC-V2-04](./v2/SPEC-V2-04-FORMS-MOTION-AND-ESCAPE-HATCHES.md) | L0 `NodeTable`/`EnvKey`/`CommandRegistry`/`SpringSpec`/`AxRelation`、L1 `CustomLayout`、L2 `DTCG 2025.10`/`IconRegistry`/`PartStyle`/`FormSchema`/`ComponentMeta` | ✅ Completed (`b0eeaec`) |
| Wave 11B | [SPEC-V2-01](./v2/SPEC-V2-01-KERNEL-ENVIRONMENT-AND-UNIFIED-HOST.md)、[SPEC-V2-02](./v2/SPEC-V2-02-MODIFIER-PIPELINE-AND-VIEW-DSL-V2.md)、[SPEC-V2-04](./v2/SPEC-V2-04-FORMS-MOTION-AND-ESCAPE-HATCHES.md) | `UnifiedHostLoop<S, W>`、`NodeStateStore`、`Resource<T>`、`GestureArena`、`TransitionRuntime`、`Modifier`、`ir_schema` / `UiCommandV2` / `FUIC` v2 | ✅ Completed (`b82850b`) |
| Wave 11C | [SPEC-V2-02](./v2/SPEC-V2-02-MODIFIER-PIPELINE-AND-VIEW-DSL-V2.md)、[SPEC-V2-03](./v2/SPEC-V2-03-COMPOUND-WIDGETS-SLOTS-AND-DTCG.md)、[SPEC-V2-04](./v2/SPEC-V2-04-FORMS-MOTION-AND-ESCAPE-HATCHES.md) | 零 `<'a>` DSL v2、`Controllable`/`Slot`/`PartOverride`/`CORE_WIDGET_META`（7 项）、四大孤岛闭环、`FormController` + `AutoForm` | ✅ Completed (`ea67c5c`) |
| Wave 11D | [SPEC-V2-02](./v2/SPEC-V2-02-MODIFIER-PIPELINE-AND-VIEW-DSL-V2.md)、[SPEC-V2-04](./v2/SPEC-V2-04-FORMS-MOTION-AND-ESCAPE-HATCHES.md)、[SPEC-V2-05](./v2/SPEC-V2-05-CLI-RECIPES-WORKBENCH-AND-LIVE-AX.md) | `forma codegen-ir [--check]`、`Forma-TS` 原生 `FUIC` v2 + `SignalSnapshot` 热重载、无 `rquickjs` 的 `wasm32` 宿主、UniFFI `sync_tree`、删除旧 `ir.rs` v1 | ✅ Completed (`9acf57f`) |
| Wave 11E | [SPEC-V2-05](./v2/SPEC-V2-05-CLI-RECIPES-WORKBENCH-AND-LIVE-AX.md) | `LiveAxBridge`（Unix `0600` + `resources/subscribe` + 30 Hz SSE）、`CommandRegistry` 单源 `UiActionRegistry`、当时规划的 A2UI 1.0 路径（已于 Wave 22B 在 `crates/forma-ax/src/genui.rs` 精简重建）、`forma-cli`（当时 13 命令，现增至 **15** 命令）、`recipes/`（当时 6 份，现扩至 **8** 份）、Live DX Workbench | ✅ Completed (`966a027`; 见 Wave 22 对账) |

### SDD v3 与后续波次（Waves 12–26）— 实际合入与整改状态

总任务书见 [v3/TASK-CHARTER.md](./v3/TASK-CHARTER.md)，总览与波次拓扑见 [v3/README.md](./v3/README.md)。Waves 12–20 已通过 PR #1/#2 合入 `main`（`8d21dd2`），承接 Wave 23（`0fea54b` / `ceb80a3` / `dc3077d`）、Wave 24（`d569306` / `0778499` / `6f49db9` / `ccdf7c8`）与 Wave 25（`5edc207` / `c4819a3` / `4dfc5d1`）基线；当前分支 `feat/wave26-mobile-and-harmonyos-native-shells` 已完成 Wave 26A（`fa6aa14`）、Wave 26B（`33f8f3e`）、Wave 26C-Fix（`8583506`，关闭审查 `966c431f` 的 `2 Critical + 7 Important` + `[pub-raw-pointer]`，最终独立复审 **`APPROVE`**）与 Wave 26C-OHOS（`8d2745b`，打包 `libc++_shared.so` 与 `hilog` 诊断），最终双平台门禁（`gate.sh` + Podman）将于本次文档提交后立即执行（详见 [2026-12-29 审查报告](../research/FORMAUI-CRITICAL-ARCHITECTURE-REVIEW-2026-12-29.md)、[Wave 22 执行计划](../superpowers/plans/2026-12-29-wave-22-a1-to-a5-execution.md)、[Wave 23 执行计划](../superpowers/plans/2026-12-29-wave-23-convergence-and-v1-lock.md)、[Wave 24 执行计划](../superpowers/plans/2026-12-29-wave-24-8-platform-p0-hemostasis-and-capability-plan.md)、[Wave 25 执行计划](../superpowers/plans/2026-12-29-wave-25-desktop-web-embedded-capabilities.md) 与 [Wave 26 执行计划](../superpowers/plans/2026-12-29-wave-26-mobile-and-harmonyos-native-shells.md)）。

| 波次 | 对应规格 | 可执行计划 | 交付范围 | 状态 |
| --- | --- | --- | --- | --- |
| Wave 12 | [SPEC-V3-01](./v3/SPEC-V3-01-RENDER-GPU-GLYPHRUN-AND-ENGINE-MODULARIZATION.md) | [wave-12-render-gpu-glyphrun-and-engine-split.md](../superpowers/plans/2026-12-28-wave-12-render-gpu-glyphrun-and-engine-split.md) | `SceneItem::GlyphRun`、共享字体/彩色 Emoji、`glifo`/GPU `draw_glyphs`、跨端 `GpuSurfaceSource`、`PipelineCache`、Dual-Kawase、`engine.rs` 拆分 | ✅ Merged (`ccb53cd`；部分真机/GPU 细节在 Wave 21 加固) |
| Wave 13 | [SPEC-V3-02](./v3/SPEC-V3-02-DESKTOP-IME-A11Y-AND-WEB-SLIMMING.md) | [wave-13-desktop-ime-a11y-and-web-slimming.md](../superpowers/plans/2026-12-28-wave-13-desktop-ime-a11y-and-web-slimming.md) | 修饰键/剪贴板/文件框、桌面 IME、P7 AccessKit 同步、Wayland 后端、Web 瘦身 | ✅ Merged (`83b629c`；IME/A11Y 部分项仍为 preview) |
| Wave 14 | [SPEC-V3-03](./v3/SPEC-V3-03-HARMONYOS-NEXT-NATIVE-AND-MULTILANG-API.md) | [wave-14-harmonyos-next-native-and-multilang-api.md](../superpowers/plans/2026-12-28-wave-14-harmonyos-next-native-and-multilang-api.md) | HarmonyOS NEXT 适配、Python UniFFI `HilHarness`、ArkTS NAPI 门面（`bindings/forma-ohos-napi`） | ✅ Merged (`e0cfad0`；实机/AGC 仍 `pending-hardware`) |
| Wave 15 | [SPEC-V3-04](./v3/SPEC-V3-04-EMBEDDED-PHASE-E2-DRMKMS-AND-MCU-HARDWARE.md) | [wave-15-embedded-drmkms-cjk-font-and-mcu-ci.md](../superpowers/plans/2026-12-28-wave-15-embedded-drmkms-cjk-font-and-mcu-ci.md) | DRM/KMS `ioctl`、`evdev` 热插拔、离线 CJK 位图 `bake-font`、嵌入式预算与裸机 CI | ✅ Merged (`4f03122`) |
| Wave 16 | [SPEC-V3-05](./v3/SPEC-V3-05-FLAGSHIP-APPS-OSS-RELEASE-AND-V1-FREEZE.md) | [wave-16-flagship-apps-oss-release-and-v1.md](../superpowers/plans/2026-12-28-wave-16-flagship-apps-oss-release-and-v1.md) | `Forma-Inspect` & `Forma-HMI-Twin` 独立 `[workspace]` 应用、`LICENSE-*`、`llms.txt`/Skills、`ADR-025` `v1_contract_freeze.rs` | ✅ Merged (`3e69551` / `4bcabfd` / `8520da3`；`ADR-025` 已按 Wave 22 A1 延后至 Stage-3 收敛) |
| Waves 17–20 | — | 见 `git log`（`bfe69da`..`bfd5054`） | Wave 17 Wayland `wl_shm` + Cortex-M33/Wokwi；Wave 18 OHOS 调试签名 HAP + `vkms` VBlank + SPI `DisplaySink`；Wave 19 MCU 2D span-merge；Wave 20 Linux 1.99 clippy 与 Bash 3.2 CI 修复 | ✅ Merged (`5310e9b` / `8d21dd2`) |
| Wave 21 | [审查报告](../research/FORMAUI-CRITICAL-ARCHITECTURE-REVIEW-2026-12-29.md) | [wave-21-p0-remediation-and-slimming.md](../superpowers/plans/2026-12-29-wave-21-p0-remediation-and-slimming.md) | P0 安全/HITL/FFI/渲染/CLI 止血修复、CI 纳入 5 独立 workspace 与 iOS/OHOS 交叉检查、文档与能力诚实化、`15` CLI 命令 & `8` recipes 基线对账 | ✅ Completed (`4003c56` / `0ff6e98`) |
| Wave 22 | [ADR-025](../adr/ADR-025-V1-API-STABILITY-CONTRACT.md) | [wave-22-a1-to-a5-execution.md](../superpowers/plans/2026-12-29-wave-22-a1-to-a5-execution.md) | A1–A5：`ADR-025` 延后、Android `rquickjs/bindgen`、零 `unsafe` `wayland-client`/`wayland-protocols`、`forma-ax::genui` A2UI 1.0 重建、`bindings/forma-uniffi` 独立隔离（共 **6** 独立 workspace manifest）、10 个 `FoldedNode` 修饰符补齐、`EI-05`/`EI-07` 真实检查、`OH_ArkUI_XComponent_GetNativeWindow` 与 `IosSurface::close` 修复、8 端单测补齐、CI 与文档对账；Wave 22D 修复 3 Critical / 6 Important（`fb376e1`，独立审查 `APPROVE`）并修复 Windows `#[cfg(unix)]` 测试门控（`e5f5c80`） | 🚧 22A (`0de5bcf`) / 22B (`2b47a73`) / 22C (`3e0f7dc`) / 22D-Fix (`fb376e1`, `APPROVE`) / 22D-Win-Fix (`e5f5c80`)：6 standalone 96/96、Podman Linux 1362/1362 (`-j 1`) + wayland/fbdev 91/91、Android NDK PASS、iOS Sim 27.2 93/93、Ubuntu 26.04 live `wayland-0` 91/91、Win11 Prism 90/90；OHOS 交叉编译通过但 `hdc shell` 独立二进制被 SELinux 拦截（`REMOTE_RC=127`, 0/20）；VM/模拟器不等于真机签收；pending final HEAD gate；遗留：`wayland.rs` 拆分（3,356 行）、`forma-uniffi` `CommandNodeId` 审计、OHOS 签名 AppSpawn `.hap` 测试套、Stage-3 收敛后锁定 `ADR-025` `v1.0` |
| Wave 23 | [ADR-025](../adr/ADR-025-V1-API-STABILITY-CONTRACT.md) | [wave-23-convergence-and-v1-lock.md](../superpowers/plans/2026-12-29-wave-23-convergence-and-v1-lock.md) | 23A（`0fea54b`）：`wayland.rs`（3,356 行）拆为 `wayland/{mod,state,wire,tests}.rs`（`772`/`766`/`1,105`/`722` 行，零 `unsafe`/prod `unwrap`）；`forma-uniffi` `HistoricalNodeIds` FIFO 缓存（`4096`）修复 gen-0 碰撞（`29/0`）；`forma-design` 统一 `std`/`no_std` `builtin_specs()`/`pack_spec()`；`ADR-025` 锁定为 **`Accepted (v1.0 Locked — Wave 23)`**（`v1_contract_freeze.rs` `8/8`）。23B（`ceb80a3`，`dc3077d` 加固）：`scripts/test-ohos-hap.sh`（`1,411` 行，含 `--bundle` 正则校验与 `grep -F`）与 `ohos-selftest` feature 门控的 `forma_ohos_run_ffi_selftest`（`catch_unwind(...).unwrap_or(-2)`；默认 release `cdylib` 含 `0` 个符号）实测 `Mate 90 Pro` AppSpawn `dlopen`/`dlsym` `3/3` 与 `22/22` `harmonyos::*` 测试（`normal_hap` SELinux 拦截 `execve` `errno=13`）。 | 🚧 23A (`0fea54b`) / 23B (`ceb80a3`, 加固 `dc3077d`) 完成，独立审查 `7e32a878` `APPROVE`；23C 文档对账进行中；最终 `bash scripts/gate.sh` + Podman Linux + Ubuntu `wayland-0` smoke **pending**；VM/模拟器不等于真机签收（`pending-physical-board` / `pending-commercial-agc` 不变）；备注：`forma-design --no-default-features --lib` 测试受 `platform.rs` 缺 `use alloc::format;` 影响，`forma-uniffi` 留有 `apply_fuic` `Ok(0)` 与 `UiEvent` 携 `CommandNodeId` ABI 说明 |
| Wave 24 | [8 平台审计](../research/FORMAUI-8-PLATFORM-AUDIT-2026-12-29.md) | [wave-24-8-platform-p0-hemostasis-and-capability-plan.md](../superpowers/plans/2026-12-29-wave-24-8-platform-p0-hemostasis-and-capability-plan.md) | 24A（`d569306`，6 文件，`+158/-4`）：审计/路线图/Cargo 特性准备（`wgpu/dx12` 缺 `range-alloc` 顺延 Wave 25）。24B（`0778499`，24 文件，`+2775/-404`）：5 路并行修复 GPU 窗格式、macOS/Win32/OHOS/Android/iOS/Web P0 与 `forma-ohos-napi` 骨架（`llvm-nm -u` 确认 `OH_CursorInfo_Create`/`Destroy` 与 `OH_ArkUI_AccessibilityElementInfoSetElementId` 链接）。24C-Fix（`6f49db9`，13 文件，`+754/-123`）：关闭 2 Critical + 4 Important 审查发现并升级 `test-ohos-hap.sh` 至 26 项自检。 | 🚧 独立复审 `75f69d26` **`APPROVE`**（`0 Critical, 0 Important`，`uniffi == 0`）；`6f49db9` 实测：macOS `forma-render --features gpu` `48/0`、macOS `forma-platform --features gpu` `123/0` + `backdrop` `2/2`、Windows GNU `forma-render --features gpu` check `0`（0 warnings）、iOS `27.2` Sim `106/0`（`16/16` `ios::*`）、OHOS `Mate 90 Pro` `passed=26 failed=0 exec_rc=127 sym_ok=5/5`（`1m24s`）、Win11 Prism `101/0`（`15/15` `win32::*`，`0.39s`）；最终文档后双门禁 **pending final HEAD gate**；VM/模拟器不等于真机签收（`pending-physical-board` / `pending-commercial-agc` 不变）；顺延：`wgpu/dx12`、RPi `'备'` 字形重生成、`set_monotonic_clock_ns` Web 宿主接线 |
| Wave 25 | [8 平台审计 §6](../research/FORMAUI-8-PLATFORM-AUDIT-2026-12-29.md) | [wave-25-desktop-web-embedded-capabilities.md](../superpowers/plans/2026-12-29-wave-25-desktop-web-embedded-capabilities.md) | 25A（`5edc207`，8 文件，`+133/-11`）：清单解耦与 `wgpu/dx12`（`range-alloc v0.1.5`，`uniffi == 0`）。25B（`c4819a3`，29 文件，`+5570/-929`）：5 路并行完成 Web `<1.5 MiB` + `FuicWebHost` + `forma-ts` `npm test`、Wayland SSD/HiDPI/VSync + `forma-workbench` 启动、macOS VoiceOver 层级/脏帧循环/`MacShellBridge`、Win32 `SceneDirect`/OS 主题/菜单/`Win32ShellBridge`、RPi `'备'`/`embedded_hmi_pack()`/直连条带流与 `HarmonyosSurface` 有界队列。25C-Fix（`4dfc5d1`，14 文件，`+571/-69`）：关闭审查 `dc0f5110` 的 2 Critical + 6 Important + Nits。 | 🚧 最终独立复审 **`APPROVE`**（`0 Critical, 0 Important`）；`4dfc5d1` 实测：Web `raw_bindgen` `gz9 = 1,313,706 B`（`1.25 MiB`, `-77.6%`） / `opt_oz` `gz9 = 1,364,815 B`（`1.30 MiB`）+ Chrome CDP **`E2E PASS`** + `forma-text` `33/0` + `forma-ts` `6/0`、Wayland VM `114/0` + workbench `1120x700` debug RSS `182,156 kB`、macOS `36/0`（`--features gpu` `36/0`）、Win GNU check `0`（0 warnings）+ Prism `x86_64` 转译 `120/0`（`win32::*` `27/0`）、RPi VM `9/0`（`200/200` 字形，debug `31.40 FPS`）、`forma-design --no-default-features --lib` `107/0`、`HarmonyosSurface` `15/0`；最终双门禁（`gate.sh` + Podman）将于文档提交后立即运行；VM/模拟器不等于真机签收；Wave 26 遗留见计划与审计 §6 |
| Wave 26 | [8 平台审计 §7](../research/FORMAUI-8-PLATFORM-AUDIT-2026-12-29.md) | [wave-26-mobile-and-harmonyos-native-shells.md](../superpowers/plans/2026-12-29-wave-26-mobile-and-harmonyos-native-shells.md) | 26A（`fa6aa14`）：计划、清单、GPU 探测（`ios-sim`/`android` exit `0`）与 `evidence/` 审计。26B（`33f8f3e`，54 文件，`+7648/-592`）：5 路交付 iOS Swift 6 `UIWindowScene` + Metal `SceneDirect` + `XCFramework`、Android 15 `FormaActivity`/`FormaSurfaceView` 瘦身 `< 7 MB` APK + 16 KiB 对齐、HarmonyOS `forma-ohos-napi`（`CpuBackend`）+ Stage `XComponent`/`hvigor` `examples/forma-ohos-host`、UniFFI `uniffi.toml` 修复与 8 份 `manifest.json` 诚实标记。26C-Fix（`8583506`，10 文件，`+233/-66`）：关闭审查 `966c431f` 的 `2 Critical + 7 Important` + `[pub-raw-pointer]`。26C-OHOS（`8d2745b`，`+13/-0`）：打包 `libc++_shared.so`（`1,262,504 B`）与 `hilog` 诊断。 | 🚧 最终独立复审 **`APPROVE`**（`0 Critical / 0 Important`）；实测：iOS `27.2` Sim `135/0`（`ios::*` `22/22`）、Swift `7/7`、`check-ios-rquickjs.sh` `0`、`FormaUniffi.xcframework` `0`；Android 15 `pixel7_api35` `124/0`（`android::*` `23/23`）、`check-android.sh` `0`、`check-android-run.sh` 10 步 PASS（APK `4,006,416 B` ~`3.82 MiB`、4 `PT_LOAD` `0x4000`；未自动注入 `e2e_back`）；OHOS `forma-ohos-napi` `5/0`、`rquickjs` `0`、`MateBook Pro` `test-ohos-hap.sh` `26/0` + `sym_ok=5/5` + `JS_RUNPROBE rc=0`、`build-ohos-host.sh --sign-and-test` 双端（`Mate 90 Pro` `1280x2598`、`MateBook Pro` `2091x1324`）exit `0`（注：`forma_xcomponent_napi.cpp` 当前经 `OH_NativeWindow` 渲染首帧，待登记 `napi-ohos`）；UniFFI `29/0`（`uniffi == 0`）、8/8 `manifest.json` + `spec04_workbench.rs` `20/0`；Final Dual Gate（`gate.sh` + Podman）**pending**（紧随本 docs 提交执行）；模拟器不等于真机/商业 AGC 签收 |

---

## 3. 编号与措辞规范

- **`SPEC-XX-Rn`**：规范性需求条目，使用 RFC 2119 关键字：**`MUST`**（必须）、**`MUST NOT`**（严禁）、**`SHOULD`**（推荐）。
- **`SPEC-XX-ACn`**：可证伪验收标准，每条必须给出明确输入、操作、期望结果（或测试函数/命令），禁止使用“良好/完善/支持/正常”等模糊形容词。
- **`Wx-Ty`**：[IMPLEMENTATION-PLAN.md](./IMPLEMENTATION-PLAN.md) 中的可执行任务编号（如 `W1-T2`），须反向引用其实现的 `SPEC-XX-Rn`。

---

## 4. 非目标与反过度设计护栏

以下事项在 Wave 0–4 **明确不做**，违者按 [ADR-017](../adr/ADR-017-CODE-IS-A-LIABILITY.md) 驳回：

- **不做**通用插件市场/动态 ABI/`forma-extension.toml` VM（先以 `DlpRegistry` 验证真实第三方风格包）。
- **不做**鸿蒙 Intents Kit / HMAF 三路投影、`onContinue` 分布式接续、UDMF 键鼠穿越的纸面占位 API（待鸿蒙双端真像素与基础交互稳态后再单独立项）。
- **不做** Repository / AbstractFactory / DI 容器 / 跨子系统异步事件总线 / 宏代码生成体操。
- **不做**任何压行、删真实断言、隐藏错误诊断或将逻辑挪进脚本制造虚假减行的行为。
