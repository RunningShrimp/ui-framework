# ADR-018 激进式重构、边界收敛与治理重置

> **状态**：Accepted（已签核执行） · **日期**：2026-12-26  
> **依据**：[FORMAUI-ENGINEERING-REVIEW.md](../research/FORMAUI-ENGINEERING-REVIEW.md) · [FORMAUI-CRITICAL-ARCHITECTURE-REVIEW.md](../research/FORMAUI-CRITICAL-ARCHITECTURE-REVIEW.md) · [ADR-017](./ADR-017-CODE-IS-A-LIABILITY.md)  
> **替代/修订范围**：部分替代 [ADR-006](./ADR-006-forma-ax-l1-mcp-tool-surface.md)、[ADR-012](./ADR-012-TEST-GUARD-AND-BASELINE-IN-REPO.md)、[ADR-014](./ADR-014-METRICS-EXIT-CODE-DERIVATION.md)、[ADR-015](./ADR-015-DEPENDENCY-SURFACE-ENUMERATION.md)；统一解释 [ADR-005](./ADR-005-frame-loop-engine-crate.md)、[ADR-008](./ADR-008-native-window-backend-and-unsafe-boundary.md)、[ADR-011](./ADR-011-GPU-BACKEND-WGPU-VELLO.md)。

## 背景

全仓审查证明 FormaUI 陷入「治理过重、运行时空心」倒挂：`forma-cli`/`forma-ax`/`forma-harness` 占全仓 43.6%（`38,376` 行），却伴生假 `FormaBench-50`、`/tmp` 自写自读截图门禁、`test-baseline.json` 子串误报与 0 使用 trailer 遥测；与此同时，`forma-kernel` 54.8% 生产代码被非核心协议污染，`FrameEngine` 暴露 29 个 `pub` 字段导致 8 crate 直写内部表与 5 路坐标分裂，Linux/鸿蒙无法提交真实像素，`forma-design` 90% 数据未接线且存在双 Trait 分裂，4 套文档对层级编号、crate 数量、OS 最低版本自相矛盾。

遵循 [ADR-017](./ADR-017-CODE-IS-A-LIABILITY.md)「每一行代码都是负担」，局部修补不足以根治结构性熵增，必须通过一项统一的架构决策完成边界收敛与治理重置。

## 决策

### 1. 统一 L0–L4 分层与 23 → 11 核心 Crate 收敛

全仓废除冲突的 L1–L6 多套编号，唯一采用 **L0–L4 向内单向依赖**：

| 层级 | Crate | 允许的生产内部依赖 | 说明 |
| --- | --- | --- | --- |
| **L0** | `forma-kernel` | 无（零外依，`no_std`） | 仅保留树/脏标志/响应式/调度/事件/核心错误/纯端口 Trait |
| **L1** | `forma-layout`、`forma-text`、`forma-render` | 仅 `forma-kernel`（彼此禁依赖） | Taffy / Parley / vello_cpu+wgpu 子系统 |
| **L2** | `forma-design` | 仅 `forma-kernel` | 统一 `DesignLanguagePack` 实现、DLP 注册表、DTCG、无头状态机 |
| **L3** | `forma-runtime` | `kernel`/`layout`/`text`/`design` | 合并 `forma-engine` + `forma-shell` + `forma-shell-native`，对外提供 `AppRunner`、`WindowSession`、`FrameEngine` 门面 |
| **L3** | `forma-platform` | `kernel`/`layout`（必要时 `render`） | 收敛 7 端适配为 `cfg`/feature 门控模块；**严禁依赖 `forma-rust-dsl`/`forma-design`/`forma-runtime`** |
| **L3** | `forma-rust-dsl`、`forma-runtime-ts` | `kernel`/`design`/`runtime` | 对等前端，统一发射 `UiCommand` IR，移除 `runtime-ts` 对 `render`/`text` 的直连 |
| **L4** | `forma-ax` | `kernel`/`design`/`runtime`/`render`（Windows 目标追加 `forma-platform`，`default-features = false`，承载安全命名管道封装，保持 `#![forbid(unsafe_code)]`） | 吸收 `compact`/`hitl`/`transaction`；拆分 `Transport`/`UseCases`/`Governance` |
| **L4** | `forma-cli` | `kernel`/`design`/`runtime`/`render`/`ax`（macOS/Windows 目标追加 `forma-platform`，`default-features = false`，承载安全进程 RSS/peak RSS helper，保持 `unsafe` 严格隔离于 `<os>/ffi.rs`；零新增外部 crate） | 收敛为 6 个真命令 + `cargo metadata` `arch-lint`，替代 `forma-harness` |

- `forma-parity` 迁出 `crates/` 至 `tests/parity/`；`forma-acceptance-app` 与 `forma-shell-web-demo` 迁至 `examples/`。
- 若 Android `cdylib` 或 Web `wasm32` 打包需要独立 crate type，可在 `examples/` 或薄打包壳中依赖 `forma-platform`，但 `forma-platform` 自身保持纯 `rlib`。
- 彻底切断 `shell-native-{android,win32} → forma-rust-dsl`、`shell → forma-design`、`forma-ax ↔ forma-rust-dsl` dev-dep 环。

### 2. 治理重置并替代 ADR-012 字符串水位门禁

- **退役**：`forma-harness` 整包（同步移除外部依赖 `syn`）、`forma-cli` 的 18 个治理剧场模块、假 `FormaBench-50`、`bench-cron.yml`/`hce-cron.yml`、unused trailer/HCE 遥测与 `.forma/test-baseline.json` 子串计数棘轮。
- **替代 ADR-012**：保留「禁无故删除真实行为测试、禁静默加 `#[ignore]`」的人工代码评审约束与 CI 真实测试执行；取消按原始字符串统计 `#[test]`/`assert!(` 的 exit 6 阻塞，避免阻碍按 ADR-017 删除废弃代码及其伴生测试。
- **升级 `arch-lint`**：弃用 `ADR-015` 手写文本解析与事后追认白名单，改为解析 `cargo metadata --format-version 1` JSON，严格分离 `[dependencies]` 与 `[dev-dependencies]`、校验 `package` 别名、并对未登记 workspace 成员直接报错退出。
- **替代 ADR-014**：仅保留简洁确定的 CLI 退出码表 `0..6`（定义于 [SPEC-01](../sdd/SPEC-01-WORKSPACE-AND-GOVERNANCE-RESET.md)），取消指标派生退出码矩阵。

### 3. 微内核纯化与单一契约真源

- 从 `forma-kernel` 迁出 `compact.rs`、`hitl.rs`、`transaction.rs`、`PayloadValue`、`AgentToolProvider` → `forma-ax`；迁出 `AccessKit` 二进制线编码 → `forma-platform`（合并为单份版本化编码器）；迁出 `telemetry.rs` → `forma-runtime`。
- 删除全仓 0 调用死抽象：`ExtensionRegistry`、`ServicePlugin`、`CustomElement`（待至少出现 2 个真实外部插件后再引入）。
- 删除 `forma-design` 中重复的 `DesignLanguagePack` 与 `SurfaceRole`，全仓唯一实现 `forma_kernel` 契约，并以运行时 `DlpRegistry` + W3C DTCG 2025.10 JSON 加载器替代封闭静态 `match id`。

### 4. 聚合根封装、单一几何真源与双前端统一 `UiCommand` IR

- `FrameEngine` 私有化全部 29 个 `pub` 内部字段，由 `SceneGraph` 聚合根保证所有变更原子维护不变量与 `DirtyFlags`，强制提供 `unmount_subtree(NodeId)` 清理全部旁表。
- 建立每帧单次计算的世界坐标 `GeometryIndex`，供绘制、逆序命中测试、HitSlop、AccessKit 增量同步、MCP `@eN` 共同只读消费。
- `Forma-Rust` 与 `Forma-TS` 统一发射 `UiCommand` IR 给共享 `UiCommandExecutor`；QuickJS 直接绑定 Rust `forma-kernel::ReactiveGraph` 与 `ActionId(u32)` 回调，移除独立泄漏的 JS 响应式副本与 `pollActions()` 轮询。

### 5. 事件驱动 PAL 与严格 `unsafe` 隔离（修订 ADR-008 / ADR-011）

- 反转控制权：`AppRunner` 驱动实现 `PlatformHost` 的各端适配器，废除 `ShellRuntime` 私吞 `FrameEngine` 与 `poll() + sleep(8ms)`。
- `PresentTarget::present` 必须显式携带 `WindowId`；每窗独立持有呈现目标、`PresentPlanner`、AX 增量树与 IME 状态。
- 平台必须声明 `PlatformCapabilities` 位；未实现能力返回显式 `Err(CapabilityDenied)`，**严禁空操作返回 `Ok(())`**。
- `unsafe` 严禁放开 crate 级 `allow(unsafe_code)`：仅允许存在于 `forma-platform/src/<os>/ffi.rs`（以及 [ADR-011](./ADR-011-GPU-BACKEND-WGPU-VELLO.md) 登记的 `forma-render/src/gpu_window.rs::create_surface_unsafe` 单点）；**所有 `pub fn` 严禁接收或返回裸指针 `*mut c_void`**。
- **Wave 27 补充（2026-12-30）**：`crates/forma-cli/src/arch_lint.rs` 为 HarmonyOS C ABI 垫片新增单文件 `bindings/forma-ohos-napi/src/capi.rs` 破例（`is_unsafe_exempt` / `is_ffi_raw_exempt`，封装 12 个 `unsafe extern "C"` 符号并经 `catch_unwind` 隔离），`bindings/forma-ohos-napi/src/lib.rs` 继续严格保持 `#![deny(unsafe_code)]`。
- **Wave 43 补充（2026-12-31，Branch B — `panic = "abort"`）**：在包含 ABI v3 的 `HEAD` (`d70349c`) 上实测 `panic = "unwind"`（移除 `discard-eh.lds`、`-C force-unwind-tables=no` 与 `-Wl,--no-eh-frame-hdr`）后，stripped `libforma_ohos_napi.so` 为 **`2,961,960 B`**（超出 `2,500,000 B` 预算 **`461,960 B`**；`DT_NEEDED` 仍仅 `[libc.so]`，但 `.eh_frame` = `364,268 B`、`.eh_frame_hdr` = `97,388 B`、`.gcc_except_table` = `55,180 B`、`.text` = `1,859,884 B`）。据此保留 `release` / `release-small` 的 `panic = "abort"` 与 `discard-eh.lds`（重建 stripped `.so` 为 **`2,376,664 B`**，余量 `123,336 B`，零 `.eh_frame`/`.gcc_except_table`，导出 **`25`** 个符号：`2` 个安全 `extern "C"` + `23` 个 `unsafe extern "C"`，修正 Wave 27 过期的 `12` 个计数），移除 `capi.rs` 中全部 24 处无效 `catch_unwind` / `AssertUnwindSafe` / `catch_i32` / `catch_i64` / `ERR_PANIC` 包装（错误码 `-6` 退役，保持 `ERR_INVALID_UTF8 = -7` 与 `FORMA_OHOS_ERR_ABI_MISMATCH = -10` 不重排），并在 `bindings/forma-ohos-napi/Cargo.toml` 启用 `clippy::panic = "deny"`（连同 `unwrap_used`/`expect_used = "deny"`）。**诚实声明**：传递依赖（`std`/OOM、`parley`、`vello_cpu` 等）并非数学意义上零 panic；`release`/`release-small` 中若发生非预期 panic，进程将按 `panic = "abort"` 干净中止，而不会跨 `extern "C"` 展开栈。
- **Wave 52 补充（2027-01-02，`SPEC-V6-05-R2` — target-gated RSS helper）**：比照 `forma-ax` 的 Windows `forma-platform` 增补，允许 `forma-cli` 在 `macOS`/`Windows` 目标将 `forma-platform`（`default-features = false`）纳入生产依赖（同步更新 `crates/forma-cli/src/arch_lint.rs` `CRATE_RULES`；Linux 维持 `dev-dependencies` 不变），仅用于调用隔离在 `crates/forma-platform/src/{macos,win32}/ffi.rs` 内的安全 `resident_bytes()` / `peak_resident_bytes()` 封装（macOS `mach task_info(TASK_VM_INFO)` + `getrusage` 回退、Windows `K32GetProcessMemoryInfo`；零新增外部 Cargo crate，`crates/forma-cli/src/bench.rs` 维持零 `unsafe`）。

### 6. 唯一 OS 最低版本与验证矩阵

统一消除 [验收计划](../acceptance/FORMAUI-8-PLATFORM-ACCEPTANCE-PLAN.md)、[E10](../acceptance/E10-READINESS.md) 与 [platform-dlp](../architecture/platform-design-languages-and-adaptive-architecture.md) 冲突，锁定：

| 目标端 | 最低系统版本 | 关键硬约束 |
| --- | --- | --- |
| macOS | macOS 15+ (Apple Silicon/x86_64) | Metal 直呈（禁逐帧 PNG）、VoiceOver 增量、Cmd 快捷键 |
| Windows | Windows 11 23H2+ (x64) | Per-Monitor v2 DPI、UTF-16 代理对、有符号坐标、UIA |
| Linux GNOME | Ubuntu 24.04 / GNOME 46+ (GTK4) | 禁 `gtk_main`、真实纹理呈现、Portal 强调色、AT-SPI2 |
| iOS | iOS 18+ (arm64) | Zero-JIT、`IOSurface` + 成对释放、安全区、VoiceOver |
| Android | Android 15 / API 35 (arm64-v8a) | ELF `PT_LOAD` ≥ 16 KiB、恢复周期重建、`AInputQueue`、TalkBack |
| HarmonyOS Mobile | HarmonyOS 5+ (arm64) | 按 stride 真写像素、闭环 `fence_fd`、折叠避让、读屏 |
| HarmonyOS PC | HarmonyOS 5+ `2in1` (arm64) | 独立于 Mobile 验自由多窗、标题栏避让、键鼠焦点 |
| Web | Evergreen Chrome / Safari / Firefox | DOM/ARIA 镜像、EditContext/隐藏输入 IME、DPR 缩放 |

## 后果与迁入门禁

- **正向收益**：生产代码可降至约 `20k` 行（−50.7%）、消除全部 5 个 P0 与 5 处 FFI UB/泄漏的根因、释放工程带宽集中交付渲染原语/真实控件与八端 Widgetbook。
- **代价与破坏性**：属破坏性重构，将改变 `forma-kernel`/`forma-engine`/`forma-shell`/`forma-cli` 公共 API；必须在 [IMPLEMENTATION-PLAN.md](../sdd/IMPLEMENTATION-PLAN.md) 的 Wave 0–4 分波落地，每波次独立可回退。
- **签核后必须同步的规范文件**：`AGENTS.md`（更新 crate 拓扑、门禁命令与移除 `test-baseline.json` 说明）、`docs/architecture/FORMAUI-ARCHITECTURE-MASTER.md`（统一 L0–L4 与 11 crate 图）、`docs/design/DEPENDENCY-REGISTRY.md`（移除 `syn`）。
