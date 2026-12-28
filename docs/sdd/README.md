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
| Wave 11E | [SPEC-V2-05](./v2/SPEC-V2-05-CLI-RECIPES-WORKBENCH-AND-LIVE-AX.md) | `LiveAxBridge`（Unix `0600` + `resources/subscribe` + 30 Hz SSE）、`CommandRegistry` 单源 `UiActionRegistry`、零 iframe A2UI 1.0 → `UiCommandV2`（`EI-07` `implemented`）、13 命令 `forma-cli`（12 规格命令 + 保留 `attach`）、6 份 `recipes/`、Live DX Workbench（`CORE_WIDGET_META` / `EI-01..08` 叠层 / `Attach` 标签 / `--export-llms`） | ✅ Completed (`966a027` + 本次文档同步) |

### SDD v3（未来 18 个月演进路线图）— Wave 12–16 规划状态

总任务书见 [v3/TASK-CHARTER.md](./v3/TASK-CHARTER.md)，总览与波次拓扑见 [v3/README.md](./v3/README.md)。基线锚定 `HEAD 558a51a`，承接 [FUTURE-DIRECTION-AND-ROADMAP.md](../research/FUTURE-DIRECTION-AND-ROADMAP.md) §7 三锚战略（2026-12-27 拍板）。

| 波次 | 对应规格 | 可执行计划 | 交付范围 | 状态 |
| --- | --- | --- | --- | --- |
| Wave 12 | [SPEC-V3-01](./v3/SPEC-V3-01-RENDER-GPU-GLYPHRUN-AND-ENGINE-MODULARIZATION.md) | [wave-12-render-gpu-glyphrun-and-engine-split.md](../superpowers/plans/2026-12-28-wave-12-render-gpu-glyphrun-and-engine-split.md) | `SceneItem::GlyphRun`、共享字体/彩色 Emoji、`glifo`/GPU `draw_glyphs`、跨端 `GpuSurfaceSource`、`PipelineCache`、Dual-Kawase、120 Hz VSync、`engine.rs` 拆 6 子模块、DPR `round_layout` | 📋 Planned |
| Wave 13 | [SPEC-V3-02](./v3/SPEC-V3-02-DESKTOP-IME-A11Y-AND-WEB-SLIMMING.md) | [wave-13-desktop-ime-a11y-and-web-slimming.md](../superpowers/plans/2026-12-28-wave-13-desktop-ime-a11y-and-web-slimming.md) | 修饰键/右键/多指、桌面 CJK IME、剪贴板/文件框、P7 AccessKit v3 自动同步、UIA/AT-SPI2/VoiceOver 反向动作、Wayland `<40 MB` RSS、Web `matchMedia` / WebGPU / `<1.5 MB` gzip | 📋 Planned |
| Wave 14 | [SPEC-V3-03](./v3/SPEC-V3-03-HARMONYOS-NEXT-NATIVE-AND-MULTILANG-API.md) | [wave-14-harmonyos-next-native-and-multilang-api.md](../superpowers/plans/2026-12-28-wave-14-harmonyos-next-native-and-multilang-api.md) | `OH_ArkUI_SurfaceHolder`/`VK_OHOS_SURFACE`（含 CPU 回退）、`OH_InputMethod`、`OH_ArkUI_AccessibilityProvider`、PC `2in1`/UDMF/`onContinue`/HMAF/AGC、Python UniFFI wheel、ArkTS `ohos-rs` NAPI | 📋 Planned |
| Wave 15 | [SPEC-V3-04](./v3/SPEC-V3-04-EMBEDDED-PHASE-E2-DRMKMS-AND-MCU-HARDWARE.md) | [wave-15-embedded-drmkms-cjk-font-and-mcu-ci.md](../superpowers/plans/2026-12-28-wave-15-embedded-drmkms-cjk-font-and-mcu-ci.md) | 真实 DRM/KMS `ioctl` + 降级、`evdev` 热插拔、离线 CJK 位图 `bake-font`、裸机双架构 CI、RPi + RP2350/ESP32-S3 `<100 ms` 硬件实证 | 📋 Planned |
| Wave 16 | [SPEC-V3-05](./v3/SPEC-V3-05-FLAGSHIP-APPS-OSS-RELEASE-AND-V1-FREEZE.md) | [wave-16-flagship-apps-oss-release-and-v1.md](../superpowers/plans/2026-12-28-wave-16-flagship-apps-oss-release-and-v1.md) | `Forma-Inspect` & `Forma-HMI-Twin` 双旗舰、`INSTANCE.md`/过期治理文档清理、`llms.txt`/Skills、`LICENSE-*`、`crates.io`、`forma-test` Action、`ADR-025` `v1.0` 契约冻结 | 📋 Planned |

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
