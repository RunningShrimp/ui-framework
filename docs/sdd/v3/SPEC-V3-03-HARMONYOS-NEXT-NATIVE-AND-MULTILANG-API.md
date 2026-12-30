# SPEC-V3-03: HarmonyOS NEXT 原生 CAPI/NAPI 与统一多语言 API

> **状态**：Draft · **日期**：2026-12-28  
> **代码基线**：`HEAD` `558a51a`（`origin/main` 同步）  
> **所属 Crate / 目录**：`crates/forma-platform`（L3 `harmonyos/`）· `crates/forma-cli`（L4 HMAF 导出）· `bindings/forma-uniffi/`（外围 Python）· `bindings/forma-ohos-napi/`（外围 ArkTS NAPI）  
> **分层检查**：严格维持 `ADR-018` 11 核心 crate 上限（NAPI 与 Python 绑定置于 `bindings/`）；Rust 微内核保持唯一真相源，严禁在 ArkTS/Python 侧复制响应式图  
> **关联文档**：[TASK-CHARTER.md](./TASK-CHARTER.md) · [SPEC-V3-01](./SPEC-V3-01-RENDER-GPU-GLYPHRUN-AND-ENGINE-MODULARIZATION.md) · [SPEC-V3-02](./SPEC-V3-02-DESKTOP-IME-A11Y-AND-WEB-SLIMMING.md) · [ADR-004](../../adr/ADR-004-mobile-and-harmonyos-all-scenario-architecture.md) · [ADR-019](../../adr/ADR-019-UNIFFI-UNIFIED-MULTILANG-API.md)

---

## 1. 现状审计（Grounded Current-State Audit）

核对自 `HEAD 558a51a`：

| 子系统 | 精确文件与符号定位 | 当前真实缺口 |
| --- | --- | --- |
| OHOS FFI 仅旧软拷贝 | `crates/forma-platform/src/harmonyos/ffi.rs`（`302` LOC） | 仅绑定 `OH_NativeWindow_NativeWindowRequestBuffer` + POSIX `mmap`/`munmap`，**无 `OH_ArkUI_*` 与 `OH_InputMethod` 调用** |
| 纯安全状态机未接线 | `crates/forma-platform/src/harmonyos/stage.rs`（`856` LOC）：`HarmonySurfaceHolder`、`HarmonyAvoidArea`、`TitlebarAvoidRect` | 状态机与单测完善，但未绑定到真实 OHOS CAPI 事件回调 |
| 无 `VK_OHOS_SURFACE` GPU 直通 | `crates/forma-platform/src/harmonyos/surface.rs` | 每帧仍 CPU `mmap` 软拷；未接入 `SPEC-V3-01` `GpuSurfaceSource::OhosNativeWindow` |
| 缺 PC `2in1` 与生态能力 | `crates/forma-platform/src/harmonyos/` | 缺沉浸式 5 步标题栏实装、UDMF 拖拽、`onContinue` `FHMC` `wantParam` 序列化、HMAF `insight_intent.json` 导出与 AGC 签名脚本 |
| Python 绑定未产品化 | `bindings/forma-uniffi/`（`5,247` LOC，含 `sync_tree`/`apply_fuic_v2`/`drain_events_v2`/`set_action_handler`） | 无 `pyproject.toml`/wheel 构建管线与 HIL 自动化辅助层；`dispatch_key` 仍缺完整修饰键 |
| ArkTS NAPI 缺失 | 仓内无 `bindings/forma-ohos-napi/` | 尚未建立基于 `ohos-rs` 的 ArkTS 薄壳门面以统一接入 `FUIC` v2 / `FUEV` v2 |

---

## 2. 破坏性变更与删除清单（ADR-017: Code is a Liability）

| 删除 / 替换目标 | 所在位置 | 替代方案 | ADR-017 理由 |
| --- | --- | --- | --- |
| 旧 `OH_NativeXComponent` 作为默认入口 | `crates/forma-platform/src/harmonyos/ffi.rs` | `OH_ArkUI_SurfaceHolder` 为默认（旧路径仅留 `legacy-xcomponent` 兼容） | 对齐 HarmonyOS NEXT 最新稳定 CAPI 与多实例窗口模型 |
| 每帧无条件 `mmap` CPU 软拷 | `crates/forma-platform/src/harmonyos/surface.rs` | `VK_OHOS_SURFACE` GPU 直通首选，`OH_NativeWindow` 自动回退 | 释放 Mobile / PC `2in1` 帧率并降低功耗 |
| 手写分散的 ArkTS/Python 状态桥 | 外部示例胶水 | 统一消费 Rust SSOT（`FUIC` v2 / `FUEV` v2 + `CommandRegistry`） | 贯彻 2026-12-27 拍板的决策 2（单一内核、统一 API） |

---

## 3. 核心架构与精确 API 契约

### 3.1 HarmonyOS 原生 CAPI 适配边界（`crates/forma-platform/src/harmonyos/`）

1. **Surface & GPU (`ffi.rs` + `surface.rs`)**：
   - 绑定 `OH_ArkUI_SurfaceHolder_Create` / `AddSurfaceCallback` / `GetNativeWindow` 并驱动 `stage.rs::HarmonySurfaceHolder` 生命周期状态迁移。
   - GPU 模式构造 `GpuSurfaceSource::OhosNativeWindow { native_window_ptr }`（`VK_OHOS_SURFACE`）；Vulkan 设备不可用或驱动报错时经 `PresentPlanner::decide` 自动回退 `OH_NativeWindow` CPU 拷贝。
2. **IME & 无障碍 (`ffi.rs` + `ime_a11y.rs`)**：
   - 绑定 `OH_InputMethod`：同步 `ImeCursorRect`、派发 `EngineInput::ImePreedit` / `ImeCommit` / `DeleteSurrounding`。
   - 绑定 `OH_ArkUI_AccessibilityProvider`：将 P7 `AccessKitV3Update` 投射为 `ArkUI_AccessibilityElementInfo`，反向将朗读点击/焦点/滚动映射至 `EngineInput::SemanticAction`。
3. **AvoidArea、PC `2in1` 5 步沉浸式标题栏与 UDMF**：
   - `AvoidArea` 实时回调（刘海/软键盘/导航条/标题栏）写入 `HarmonyAvoidArea` 并更新内核 `EnvironmentSignal::SafeArea`。
   - PC `2in1` 5 步链严格顺序执行：① `setWindowDecorVisible(false)` → ② `setWindowDecorHeight(h)` → ③ 上报 `TitlebarAvoidRect` → ④ 绑定标题栏拖拽热区 → ⑤ 内容顶部应用安全 padding（严禁遮挡右上角系统控制钮）。
   - UDMF 拖拽：`UdmfDropPayload { mime_types: Vec<String>, text: Option<String>, uri_list: Vec<String>, point: (f32, f32) }` 转为 `EngineInput::DragDrop`。

### 3.2 `onContinue` 连续性（`FHMC`）与 HMAF `insight_intent.json`

```rust
/// 分布式接续序列化信封（魔数 `b"FHMC"`, 版本 1, 默认上限 `128 KiB`）。
pub struct ContinuityEnvelope {
    pub version: u16,
    pub route: String,
    pub state_json: Vec<u8>,
}
```
- `forma-cli export-ohos-intents --manifest <path> --out <dir>`：读取应用 `CommandRegistry` 导出符合 HMAF 规范的 `insight_intent.json`，每条 Intent 强绑定 `command_id` 与风险等级（高风险强制 `require_hitl: true`）。
- AGC 发布签名：`scripts/ohos-package-release.sh`（读取环境变量中的签名路径与口令，严禁提交私钥/证书至 Git）。

### 3.3 Python UniFFI 绑定与 HIL 自动化（`bindings/forma-uniffi/`）

- 产出 `bindings/forma-uniffi/pyproject.toml` 与纯 Python 包装模块 `python/forma_ui/`（基于 UniFFI bindgen，附 `HilHarness` 便捷封装）：
  - `HilHarness.step_frames(n)`, `click_role(role, name)`, `send_key(name, modifiers)`, `assert_ax_contains(text)`, `apply_a2ui_jsonl(payload)`, `export_png(path)`。
- 扩展 `FormaSession` 支持 `dispatch_key_modifiers`（`SPEC-V3-02-R1`）与 `inject_ime(preedit, commit)`，底层 100% 委托 Rust `FrameEngine`。

### 3.4 HarmonyOS ArkTS NAPI（`bindings/forma-ohos-napi/`）

- 使用 `ohos-rs`（登记于 `DEPENDENCY-REGISTRY.md`）提供极薄 NAPI 导出：
  - `createSession(width: number, height: number, surfacePtr: bigint): number`
  - `submitFuicV2(sessionId: number, bytes: ArrayBuffer): number`
  - `drainEventsV2(sessionId: number): ArrayBuffer`
  - `onAvoidArea(sessionId: number, rectJson: string): void`
  - `exportContinuityFhmc(sessionId: number): ArrayBuffer`
  - `restoreContinuityFhmc(sessionId: number, bytes: ArrayBuffer): void`
- ArkTS 侧仅保留 `XComponent`/`NodeContent` 宿主持有、事件透传与系统能力桥接，**严禁维护第二套信号图或布局树**。

---

## 4. 规范性需求（Normative Requirements）

- **SPEC-V3-03-R1**：`harmonyos/stage.rs` 的 `HarmonySurfaceHolder` MUST 接入真实 `OH_ArkUI_SurfaceHolder` CAPI 回调（经 `#[cfg(target_env = "ohos")]` 隔离），并优先使用 `VK_OHOS_SURFACE` GPU 直通；Vulkan 初始化失败 MUST 自动回退至 `OH_NativeWindow` CPU 路径。
- **SPEC-V3-03-R2**：`harmonyos/ffi.rs` MUST 实现 `OH_InputMethod` 与 `OH_ArkUI_AccessibilityProvider` CAPI 桥接，打通双向 IME 预编辑/提交/光标矩形以及 AccessKit v3 语义树与反向动作。
- **SPEC-V3-03-R3**：HarmonyOS 适配器 MUST 实时监听 `Window.AvoidArea`、按 5 步契约执行 PC `2in1` 沉浸式标题栏配置（保证系统控制钮零遮挡），并支持 UDMF 拖拽投递至 `EngineInput::DragDrop`。
- **SPEC-V3-03-R4**：MUST 提供有界 `FHMC` `onContinue` `wantParam` 编解码（魔数/版本校验，上限 `128 KiB`）、基于 `CommandRegistry` 的 HMAF `insight_intent.json` 生成命令，以及无密钥泄露的 AGC 发布打包脚本。
- **SPEC-V3-03-R5**：`bindings/forma-uniffi` MUST 提供可安装的 Python 包（`pyproject.toml` + `maturin`/UniFFI 脚本 + `HilHarness`），完整复用 Rust SSOT 且支持修饰键、IME、AX JSON 与 A2UI 校验。
- **SPEC-V3-03-R6**：MUST 在 `bindings/forma-ohos-napi/` 提供基于 `ohos-rs` 的极薄 ArkTS NAPI 门面（不计入 `crates/` 核心 11 crate），仅透传 `FUIC` v2 / `FUEV` v2 / `FHMC` / `AvoidArea` 与表面生命周期。

---

## 5. 可证伪验收标准（Falsifiable Acceptance Criteria）

- **SPEC-V3-03-AC1**：无 OHOS SDK 宿主上，`cargo test -p forma-platform harmonyos` 通过全部 `HarmonySurfaceHolder` 生命周期迁移、GPU 失败自动回退 CPU 路径的桩测试（0 panic）。
- **SPEC-V3-03-AC2**：OHOS CAPI ABI 桩测试验证 `OH_InputMethod` preedit/commit/cursor_rect 与 `OH_ArkUI_AccessibilityProvider` 反向 `Click` 动作精确映射至 `EngineInput`。
- **SPEC-V3-03-AC3**：PC `2in1` 5 步标题栏状态机测试验证缺步/乱序触发错误诊断，且在 1920×1080 与 2560×1600 窗口下右上角系统控制钮避让区与内容零重叠。
- **SPEC-V3-03-AC4**：`FHMC` `onContinue` 编解码往返一致；错误魔数、未知版本或载荷 `> 128 KiB` 均返回 `FormaError` 拒收。
- **SPEC-V3-03-AC5**：`forma-cli export-ohos-intents` 输出的 `insight_intent.json` 为合法 JSON，包含注册命令 ID 且高风险命令带 `"require_hitl": true`。
- **SPEC-V3-03-AC6**：AGC 签名脚本检查仓库内 `git grep -E "(BEGIN.*PRIVATE KEY|\.p12|\.cer)"` 零明文凭据；缺环境变量时以非 0 退出并给出清晰提示。
- **SPEC-V3-03-AC7**：Python `pytest bindings/forma-uniffi/python/tests` 通过 `HilHarness` 建树、点击、修饰键、AX 快照断言与 PNG 导出测试。
- **SPEC-V3-03-AC8**：`bindings/forma-ohos-napi` 在宿主无 SDK 模式下通过协议/类型检查单测（并附 `ohos` target 构建命令验证脚本）；`forma-cli arch-lint` 确认核心 `crates/` 数量仍为 `11`。

---

## 6. 安全、性能与平台边界约束

- **密钥红线**：AGC 签名 `.p12`/`.cer`/`.p7b`/API Token 严禁入仓，仅通过 CI/本地环境变量注入。
- **CAPI 隔离与降级**：全部 `OH_*` `extern "C"` 与 `#[cfg(target_env = "ohos")]` 严格收敛在 `harmonyos/ffi.rs` 与 `bindings/forma-ohos-napi/`；无真机/SDK 的 CI 环境通过纯安全桩验证逻辑，真机证据单独归档，禁止伪造 ✅。
- **分布式接续安全**：`FHMC` 恢复时 MUST 对 `route` 做白名单校验并对 `state_json` 限长 `128 KiB`，防止跨设备恶意 `wantParam` 注入。
