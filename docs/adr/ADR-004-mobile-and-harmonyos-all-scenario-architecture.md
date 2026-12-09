# ADR-004：移动端（iOS / Android）与鸿蒙全场景（HarmonyOS Mobile / HarmonyOS PC）运行时、渲染与双协议架构决策

- **状态**：已采纳（Accepted）
- **日期**：2026-12-09
- **关联文档**：
  - [FormaUI 总体架构蓝图](../architecture/FORMAUI-ARCHITECTURE-MASTER.md)
  - [FormaUI 移动端与鸿蒙全场景深度架构设计规范](../architecture/mobile-and-harmonyos-architecture.md)
  - [ADR-001](./ADR-001-microkernel-and-dual-isomorphic-languages.md) / [ADR-002](./ADR-002-semantic-primitives-and-platform-dlp.md) / [ADR-003](./ADR-003-ai-native-harness-and-behavior-first-verification.md)

---

## 1. 背景与决策驱动（Context & Decision Drivers）

在将 FormaUI 延伸至 **iOS 27**、**Android 16/17**、**鸿蒙移动端（HarmonyOS 5.1 / 6.0+）**与 **鸿蒙 PC 端（HarmonyOS PC / `2in1`）**时，面临四项紧迫的现实约束与战略机遇：

1. **严格的商店审核与底层合规红线**：Apple App Store（DPLA 3.3.1(B) 与审核指南 2.5.2）禁普通 App 使用 `MAP_JIT` 并限制热下发业务代码；Google Play 将于 **2027-02-01** 强制拒收非 16 KB 页对齐的 64 位更新，且 Android 17 移除大屏/折叠屏 opt-out 并强制 `.so` 只读 DCL；华为 AppGallery 要求纯 64 位 `arm64-v8a`、`.app` 统一签名与权限 `reason` 完整声明。
2. **鸿蒙原生生态蓝海与“移动 + PC”双形态分化**：`skills.sh` 实测与竞品调研表明，当前除 Qt 6.12 LTS 商业闭源外，绝大多数跨平台框架缺乏鸿蒙移动与鸿蒙 PC 的一等原生支持；同时鸿蒙 PC（MateBook Pro / 擎云 HM650 / MateBook Fold 18"）已形成自由多窗、Desktop Extension Kit 状态栏/Dock、点光源悬停（`hdsEffect`）、UDMF 键鼠穿越拖拽与双屏虚拟键盘等独立桌面范式，无法简单套用手机端样式。
3. **鸿蒙 NDK 渲染基线更新**：华为官方不再推荐新项目仅用旧式 `OH_NativeXComponent`，已转向 **`OH_ArkUI_SurfaceHolder` + `OH_ArkUI_SurfaceCallback` + `ArkUI_NodeHandle`** 并支持 Vulkan (`VK_OHOS_SURFACE`) 与 Rust Tier 2 (`aarch64-unknown-linux-ohos` + `ohos-rs`)。
4. **AI 生态跨协议割裂**：开发期 AI Agent 使用 MCP，而鸿蒙系统级 AI 生态使用 **Intents Kit（小艺意图框架）** 与 **Agent Framework Kit（HMAF）**；若要求开发者维护两套描述与实现，必然导致严重协议漂移与维护负担。

---

## 2. 架构决策（Decision）

1. **移动端零 JIT 合规运行时与硬合规门禁**：
   - `Forma-TS` 在 iOS/Android/HarmonyOS 统一采用预编译字节码解释执行引擎 **`QuickJS-NG`（零 JIT、零 `MAP_JIT`、严格 W^X）**，原生合规通过三大应用商店审核；`Forma-Rust` 全量 AOT 静态编译分发。
   - 在 `forma build` 与 `forma check` 内置平台合规硬门禁：`FORMA-IOS-001`（强制 `UIScene`、ProMotion `CADisableMinimumFrameDurationOnPhone`、零 `MAP_JIT` 符号）、`FORMA-AND-001`（NDK r28+ 与 `readelf -l` 校验 16 KB `PT_LOAD` 页对齐）、`FORMA-OHOS-001` / `FORMA-OHOS-PC-001`（纯 `arm64-v8a`、`"2in1"` 自由窗、禁止废弃 `OH_NativeXComponent` 与 `moveWindowTo` 模拟拖动）。
2. **鸿蒙统一底座 `forma-shell-ohos`（极薄 ArkTS Stage 壳 + Rust Native 核心）**：
   - 采用 CLI 自动生成的极薄 ArkTS 入口壳（`<300` 行，负责 `UIAbility` / `WindowStage` / 系统 Kit 桥接）+ `ohos-rs` (`napi-ohos`) + Rust 核心 `libforma_ohos.so`（`aarch64-unknown-linux-ohos` Tier 2 + musl）。
   - 渲染管线强制基于新基线 **`OH_ArkUI_SurfaceHolder` + `OHNativeWindow` + `wgpu` Vulkan (`VK_OHOS_SURFACE`)**（GLES3 兜底）；无障碍直连 **`OH_ArkUI_AccessibilityProvider`**（支持多实例以服务 PC 自由多窗）；输入法直连 **`OH_InputMethod`**（强制 `OH_TextEditorProxy_SetCallbackInMainThread` 收敛主线程）。
3. **官方设计语言包从 5 套扩充至 7 套（新增 `harmonyos-mobile` 与 `harmonyos-pc`）**：
   - 共享底层 `forma-shell-ohos`，但在 L5 拆分两套独立 DLP：**`harmonyos-mobile`**（2026 HDC 沉浸光感 5 级材质、一多 15 格二维断点、三折叠 Mate XT 9 态与悬浮 `HdsTabs`、阔折叠 Pura X 外内屏）与 **`harmonyos-pc`**（沉浸标题栏五步链 + `window.startMoving()`、Desktop Extension Kit 托盘/Dock、`hdsEffect` 点光源悬停、三次键盘分发与 `Ctrl` 快捷键、UDMF 键鼠穿越拖拽、持久化 `FileShare` 懒激活与 MateBook Fold 双屏/八指虚拟键盘避让）。
4. **复用内核能力实现分布式流转与 AI 双协议自动投影**：
   - **分布式接续**：复用 `forma-kernel` 的确定性 `CheckpointSnapshot` 对接鸿蒙 `async onContinue`（`<100KB` 走 `wantParam`，`≥100KB` 自动走 `distributedDataObject` 并严格 `await save()`，附件走 `distributedFilesDir`）。
   - **AI 意图一次声明三路投影**：业务代码编写一次 Forma `@action`，编译期同时投影至 **全平台内嵌 MCP Server**、**鸿蒙 Intents Kit（自动生成 `insight_intent.json`）**与 **HarmonyOS 6+ Agent Framework Kit（HMAF）**，且三路统一受 `forma-kernel` 不可绕过 HITL 审批盾保护。

---

## 3. 演进后果与验证闭环（Consequences & Verification）

- **正面收益**：FormaUI 升级为真正覆盖 **macOS / Windows / Linux / Web / iOS / Android / 鸿蒙移动 / 鸿蒙 PC** 的 **8 端 7 DLP 全场景框架**，并凭借鸿蒙双端原生美学、零代码键鼠穿越拖拽与 MCP × HMAF 双协议互通，在所有主流跨平台框架中建立显著代际优势。
- **验证闭环**：单台 Linux CI 机器可通过 `forma test --matrix-dlp=all --json` 毫秒级跑通全部 7 套 DLP × 折叠/自由窗/虚拟键盘 × `EI-01~08` 无头矩阵测试；结合 `hvigorw --no-daemon`、`Emulator -noWindow` 与 `hdc fport` 转发应用内嵌 `forma-mcp`，打通零人工干预的鸿蒙真机/模拟器端到端自治验证闭环。
