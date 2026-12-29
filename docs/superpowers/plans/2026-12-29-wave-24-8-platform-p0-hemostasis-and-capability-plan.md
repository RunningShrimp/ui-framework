# Wave 24–26 实施计划：8 平台 P0 止血与能力解封

> **基线**: `7cbc80d`（分支 `feat/wave24-8-platform-p0-and-capabilities`）
> **审计依据**: [`docs/research/FORMAUI-8-PLATFORM-AUDIT-2026-12-29.md`](../../research/FORMAUI-8-PLATFORM-AUDIT-2026-12-29.md)
> **硬约束**: 遵循 `AGENTS.md` 四步工作流与 L0–L4 DAG（`ADR-018`）、`ADR-025` v1.0 契约冻结（`tests/parity/tests/v1_contract_freeze.rs`）；零 `unwrap`/`expect`、零未批准 `unsafe`、根 `Cargo.lock` 中 `uniffi` 计数恒为 `0`。

---

## Wave 24：P0 止血、ABI/安全修复与能力门解封（当前波次）

### 阶段结构

```mermaid
flowchart LR
    W24A["24A: 审计文档 / Cargo 特性与 bindgen 目标 / RELEASE 横幅"]
    W24B1["24B1: GPU 窗格式修复 (forma-render)"]
    W24B2["24B2: macOS 生命周期与快捷键 / 主题 (macos/*)"]
    W24B3["24B3: Win32 安全与 DWM / 键位 / IME (win32/*)"]
    W24B4["24B4: HarmonyOS NDK ABI & 多窗 + NAPI 骨架"]
    W24B5["24B5: Android / iOS / Web / AX P0 止血"]
    W24C["24C: 独立审查 + iOS/OHOS/Win11 实测 + 双平台门禁"]

    W24A --> W24B1 & W24B2 & W24B3 & W24B4 & W24B5
    W24B1 & W24B2 & W24B3 & W24B4 & W24B5 --> W24C
```

### 文件所有权矩阵（严格并行隔离，禁跨界修改）

| Worker | 负责范围（严格 Ownership） | 核心交付任务 | 验收标准 |
| --- | --- | --- | --- |
| **24A** | `docs/research/FORMAUI-8-PLATFORM-AUDIT-2026-12-29.md`、`docs/superpowers/plans/2026-12-29-wave-24-8-platform-p0-hemostasis-and-capability-plan.md`、`docs/acceptance/RELEASE-SIGN-OFF.md`、`docs/design/DEPENDENCY-REGISTRY.md`、`crates/forma-platform/Cargo.toml`、`crates/forma-runtime-ts/Cargo.toml`、`crates/forma-render/Cargo.toml`（评估 `dx12`） | 12 维度审计报告与计划；`RELEASE-SIGN-OFF.md` 取代横幅；启用 `NSAppearance`、`Win32_Graphics_Dwm`、`Performance` 特性；扩展 `rquickjs/bindgen` 至 Android/iOS/OHOS/Win ARM64；离线评估 `dx12`（因缺 `range-alloc` 已回退并记录） | `cargo check --workspace`、`arch-lint`、`wasm32` check、Podman Linux check 全绿，`uniffi == 0` |
| **24B1** | `crates/forma-render/src/gpu_window.rs` | 修复 `attach_apple` 硬编码 `Rgba8Unorm` 必败缺陷：优先协商 `Bgra8Unorm` / `Bgra8UnormSrgb` / `Rgba8Unorm` 并与 `vello` blit/surface format 对齐；明确非 Apple 平台 `CapabilityDenied` 诊断与格式协商单测 | `cargo test -p forma-render --features gpu` 与 macOS Metal `CAMetalLayer` 真实 surface 创建通过 |
| **24B2** | `crates/forma-platform/src/macos/*` | ① `ffi.rs:351-362` 补 `setReleasedWhenClosed(false)` 消除 double-free/UAF；② `surface.rs:506-520` 区分最小化/隐藏与真实关窗，不再误杀 `gpu_backend`；③ `MacSurface` Drop 安全解绑菜单 target 防悬垂；④ 修复 `Cmd+S` 漏 `'s'` 与大写 `setKeyEquivalent` 误变 `⇧⌘S`；⑤ 利用 `NSAppearance` 接入深色/浅色检测；⑥ 接入 `MacShellBridge::drain_into` 或明确生命周期契约 | `cargo test -p forma-platform` + macOS 最小化/关窗/重开/`Cmd+S`/深浅色单测全绿 |
| **24B3** | `crates/forma-platform/src/win32/*` | ① 引入 `PhantomData<Rc<()>>`（或等价 `!Send + !Sync` 标记）禁止 `Win32Surface` 跨线程；② 修复 `WM_CLOSE` 与 `open` 状态同步防双重销毁；③ 用 `Once`/`OnceLock` 消除 `CLASS_REGISTERED` 竞态；④ 提供受控 `file_dialog_authorized` 开关并修复 IMM32 `WM_IME_ENDCOMPOSITION` 误发 `Cancel` 与空 preedit；⑤ 基于 `Win32_Graphics_Dwm` 预留/接入深色标题栏辅助函数；⑥ 补齐常用 VK 与 Ctrl/Alt/Meta 修饰键映射 | Podman/host 单测覆盖状态机、VK/修饰键与 `!Send` 静态断言；Win11 ARM64 实机 smoke 待 24C |
| **24B4** | `crates/forma-platform/src/harmonyos/*`、`bindings/forma-ohos-napi/*` | ① 修复 3 个 API 26 NDK ABI 缺陷：`OH_CursorInfo_Create`/`Destroy` 替换伪造栈 `OhosCursorInfo`、`element_id` 改 `i32` 对齐 `int32_t`、`a11y_action_code` 修正为 `0x10..0x4000` 真实掩码；② 消除 `HarmonyosSurface` 单例 `adapter` 与 `resize_all()`，按 `WindowId` 隔离 PC `2in1` 多窗；③ 为 `forma-ohos-napi` 补齐真实可编译接口骨架与状态边界（保持独立工作区隔离） | `harmonyos::*` 宿主单测全绿；`forma-ohos-napi` `--offline` 单测绿；OHOS 交叉编译通过 |
| **24B5** | `crates/forma-platform/src/android/*`、`crates/forma-platform/src/ios/*`、`crates/forma-platform/src/web/*`、`crates/forma-design/src/platform.rs`、`crates/forma-ax/src/use_cases/query.rs` | ① Android：修复 `IDENT_INPUT` 与 `LOOPER_ID_MAIN` 碰撞、检查 `setBuffersGeometry` `i32` 转换、补 `APP_CMD_*` 生命周期保护；② iOS：修复 `WindowId(2)` 关窗重开死锁、`pixel_buffer()` 所有权安全、`create_iosurface_properties()` null 显式报错；③ `forma-design/src/platform.rs:97-101` 将 `Platform::Ios.profile()` 迁至 `"dlp-apple-hig-ios"`（同时确认不破坏 `v1_contract_freeze.rs`）；④ Web：用 `web-sys/Performance` 修复 `monotonic_now_ns()`、修复 `Role::Text => "text"` 为合法语义或移除非法 role、修复重复 `open()` 返回 `CapabilityDenied`；⑤ `forma-ax/src/use_cases/query.rs:275` 将 RSS 采样条件扩至 `any(target_os = "linux", target_os = "android")` | `wasm32` check + `forma-platform`/`forma-design`/`forma-ax` 单测 + `v1_contract_freeze` 全绿 |
| **24C** | 只读审查 + 验证证据（`docs/acceptance/` 按需更新） | 独立代码审查（聚焦 unsafe/ABI/契约冻结）；执行 iOS Simulator、HarmonyOS 模拟器与 Win11 ARM64 实测 smoke；跑完 macOS + Podman `rust:1.99-trixie` 双平台全量 `fmt`/`clippy`/`test`/`arch-lint`/`codegen-ir --check` | 零阻断项，双平台门禁全绿，诚实记录 `pending-physical-board` |

### 24A 已知阻断记录
- `crates/forma-render/Cargo.toml` 的 `wgpu/dx12` 特性在离线 `cargo check -p forma-render --features gpu --offline` 中失败（缺未入锁的 `range-alloc`），已干净回退，待 Wave 25 经 `DEPENDENCY-REGISTRY.md` 评审与联网锁包后单独引入。
- `crates/forma-runtime-ts` 对 Android/iOS/OHOS/Windows ARM64 开启 `rquickjs/bindgen` 后，各交叉构建环境须具备 `libclang` 与对应 `BINDGEN_EXTRA_CLANG_ARGS`。

---

## Wave 25：桌面 GPU/Wayland/IME/A11Y 与 Web `<1.5 MB` 收敛

1. **桌面 GPU 全面打通**：评审并锁入 `dx12` 依赖（`range-alloc` 等），实现 Windows DX12、Linux Vulkan、Web WebGPU/WebGL 真实 `GpuSurfaceSource` 桥接，消除 `gpu_window.rs` 非 Apple 占位报错；接入原生 Retina/HiDPI 缩放与 VSync。
2. **Wayland 主力化**：将 `WaylandWindowSurface` 接入应用启动路径，补齐 `libxkbcommon` keymap/repeat、SSD/CSD、剪贴板、`xdg-desktop-portal`、`text-input-v3` IME 与 AT-SPI2；收敛或标记 GTK4 为维护冻结；评估 X11 兼容路线。
3. **macOS 与 Win32 体验补齐**：恢复并重构 macOS `NSTextInputClient`、完善 VoiceOver `accessibilityParent`/状态/通知、接入 `MacShellBridge::drain_into`；Win32 补齐 UIA (`WM_GETOBJECT`)、原生菜单/Mica/Acrylic、真实 Win32 OS 测试矩阵与 MSI/MSIX 打包。
4. **Web `<1.5 MB` 达标**：拆分 `examples/forma-workbench` 默认字体特性与 `cjk-segmentation`，实现异步动态 Web 字体按需加载，清零 4 个未消费旁路队列，补齐 `FuicWebHost` 渲染/输入/`check_write_guard` 与 `requestApproval`，接入 `npm test` 与 PR CI 浏览器 E2E。
5. **旗舰工具 GUI 化**：将 `forma-inspect` 与 `forma-hmi-twin` 从纯 headless CLI 迁移至桌面/Web 可视化宿主。

---

## Wave 26：移动与鸿蒙原生宿主工程 + 真机硅片签收

1. **HarmonyOS Next 原生闭环**：在仓内落地 ArkTS `XComponent` + `hvigor` 工程，补齐 `forma-ohos-napi` 的 `tick`/`render`/input/`set_continuity_state` 与 `VK_OHOS_SURFACE` GPU 呈现；复测 `MateBook Pro` PC `2in1` 多窗并完成真机 + 商业 AGC 签名评估。
2. **Android 现代化宿主**：引入 Kotlin/JNI + `SurfaceView` + `Choreographer` + `InputConnection` + TalkBack + `WindowInsets` + Predictive Back + Material You 动态色，替换纯 `NativeActivity`；将 `rquickjs` 与新鲜 UniFFI Kotlin 绑定联调上机，将 APK 压入 `<7 MB` 预算并补齐真机 `#[cfg(target_os = "android")]` 测试。
3. **iOS 现代化宿主**：在仓内落地 SwiftPM/`UIWindowScene`/`XCFramework` 工程，打通 `CALayer`/`CAMetalLayer`、`CADisplayLink`、`UITextInput`、VoiceOver、SafeArea 与 iPad 多窗，接通 iOS `rquickjs` `bindgen` 并纳入 Simulator CI 与真机签名。
4. **嵌入式 Linux 收敛**：完成物理树莓派签收、补齐 `forma-embedded-rpi` `'备'` 字形与多点触控/直连条带流式渲染，解决 `musl` 静态链接 `fontconfig` 阻断；同期清理归档 `docs/acceptance/evidence/*/manifest.json` 过期 `"8/8 GA"` 字段。
