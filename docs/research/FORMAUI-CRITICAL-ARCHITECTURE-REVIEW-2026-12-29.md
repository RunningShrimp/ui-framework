# FormaUI 全面批判性架构审查报告（2026-12-29）

> **审查日期**：2026-12-29 · **审查基线**：`c4f837a`（合并 Waves 12–20；审查基线相对旧 `origin/main` 领先 83 个提交，随后合入 `5310e9b`/`8d21dd2` 且树内容与 `c4f837a` 完全一致）  
> **代码规模口径**：11 个核心 crate 合计 **`139,182` RS LOC**（`92,851` 生产 / `46,331` 测试）；全仓 Rust 合计 **`188,257` RS LOC**（`130,839` 生产 / `57,418` 测试）；非 Rust JS/TS/Py 约 **`~5.8k` LOC**（含 `packages/forma-ts` `5,386` LOC）；本地生成的 UniFFI 胶水代码约 **`~16.5k` LOC**。  
> **前序审查**：[FORMAUI-CRITICAL-ARCHITECTURE-REVIEW.md](./FORMAUI-CRITICAL-ARCHITECTURE-REVIEW.md)（2026-12-26，`7ce1ce9` 基线） · **配套执行计划**：[Wave 21 P0 修复与瘦身计划](../superpowers/plans/2026-12-29-wave-21-p0-remediation-and-slimming.md)  
> **治理基准**：[ADR-017](../adr/ADR-017-CODE-IS-A-LIABILITY.md) · [ADR-018](../adr/ADR-018-RADICAL-REFACTOR-AND-BOUNDARY-CONSOLIDATION.md) · [ADR-024](../adr/ADR-024-ERGONOMIC-V2-RADICAL-REDESIGN.md) · [ADR-025](../adr/ADR-025-V1-API-STABILITY-CONTRACT.md) · [AGENTS.md](../../AGENTS.md)

---

## 1. 基线总览（`HEAD c4f837a`）

| 指标 | 数值 | 说明 |
| --- | ---: | --- |
| 核心 workspace（11 crates）RS 总行 | `139,182` | `92,851` 生产 + `46,331` 测试 |
| 全仓 RS 总行（含独立 workspace / tests / examples / recipes） | `188,257` | `130,839` 生产 + `57,418` 测试 |
| 核心外 RS 总行 | `49,075` | `37,988` 生产 + `11,087` 测试 |
| 5 个独立 `[workspace]` 子仓 RS 总行 | `14,361` | 对根 CI 与 `forma arch-lint` 完全隐形 |
| 非 Rust 代码（JS/TS/Py） | `~5,800` | 其中 `packages/forma-ts` 占 `5,386` LOC，对根 CI 隐形 |
| 本地生成 UniFFI 绑定（非手写） | `~16,500` | Swift / Kotlin / Python 等生成产物 |
| 对比 2026-12-26（`7ce1ce9`，`87,946` 物理行） | **`+114%`** | 11 合并仓阶段反而较 23 仓时期膨胀超一倍 |
| 已合入波次 | Waves 12–20 | 含 GPU 窗口、桌面 IME/A11Y、HarmonyOS、DRM/fbdev、MCU、Wave 20 本地 CI 修复 |

独立 `[workspace]` 清单（脱离根 `Cargo.toml` 成员检查）：
- [apps/forma-inspect/Cargo.toml](../../apps/forma-inspect/Cargo.toml)
- [apps/forma-hmi-twin/Cargo.toml](../../apps/forma-hmi-twin/Cargo.toml)
- [bindings/forma-ohos-napi/Cargo.toml](../../bindings/forma-ohos-napi/Cargo.toml)
- [examples/forma-embedded-mcu/Cargo.toml](../../examples/forma-embedded-mcu/Cargo.toml)
- [examples/forma-embedded-rpi/Cargo.toml](../../examples/forma-embedded-rpi/Cargo.toml)

---

## 2. 审查裁决：`BLOCK`

**裁决结论：`BLOCK`（禁止发布 / 禁止宣布 v1.0 就绪 / 禁止继续叠加新特性 Wave）。**

虽然 Waves 12–20 将旧版 23 crate 收敛为 11 核心 crate 并补充了大量平台壳、测试和演示材料，但本轮 16 维度批判性审查确认仓库存在 **8 组 P0 阻断缺陷**：

1. **AI 安全防线全线失守**：MCP 协议线剥离 `"boundary": "ui-state-not-instructions"`、HITL/`GovernanceGate` 存在 **4 条完整绕过链**、`LiveAxBridge::poll_once` 暴露 **6.4s/帧** UI 线程 Slowloris DoS 与 HTTP `Content-Length: 0` 走私。
2. **多端 FFI 存在未定义行为（UB）、越界与跨 FFI Panic 展开**：Android / OHOS / Linux Wayland+DRM+fbdev / macOS 均命中内存安全红线，无头 Apple GPU 单测解引用 `0xDEAD` 崩溃。
3. **微内核 Panic 与槽位泄漏**：`Owner::dispose()` 自释放触发 `RefCell` 双重借用 panic 且泄漏槽位。
4. **核心管线断链与静默丢数据**：`SceneDirect` GPU 窗口文本不可见、`FUIC v2` 静默丢弃 13 个 `Modifier` 字段并错误映射事件、UniFFI 混淆 `CommandNodeId` 与打包 `NodeId`、`forma-ohos-napi` 会话泄漏且无 tick/render。
5. **能力申报失真与文档造假**：4 个端壳在 `PlatformCapabilities` 虚报已实现能力；`ADR-024` 与 `audit.rs` 宣称 `genui.rs` / `EI-05` / `EI-07` 已实现但 `crates/forma-ax/src/genui.rs` 不存在；`apps/forma-inspect` 中的 A2UI 校验器为可轻易绕过的玩具实现。
6. **CLI、配方与 CI 全链路失配**：`forma attach` / `audit` / `inspect` / `dev` 与服务端协议不匹配；全部 **8 份** `recipes/*/behavior_test.rs` 弹射即编译/运行失败；`ci.yml` `portable-cross-check` 漏编 iOS/OHOS 目标、`e2e.mjs` 调用已删除导出、11 个 GPU 测试未真跑/假绿；**5 个独立 workspace（`14,361` RS LOC）与 `packages/forma-ts`（`5,386` LOC）完全脱离 CI 与 `arch-lint`**。

在修复全部 P0 阻断并建立真 CI 覆盖前，任何继续扩写功能或对外宣称生产可用的行为都会加速技术债与安全风险复利。

---

## 3. 原则对齐与行业对标差距表

| 原则 / 对标对象 | 期望标准 | FormaUI 当前实证（`c4f837a`） | 差距等级 |
| --- | --- | --- | --- |
| **ADR-017**「每一行代码都是负担」 | 减冗余、合并重复实现、高信噪比核心 | 11 核心仓反涨至 `139,182` RS LOC（`92.8k` prod）；`forma-text` >55% 死代码、`extension.rs` 杂物抽屉、3 套 span 结构体、2 套 `VsyncScheduler`、`forma-rust-dsl` 双轨并行 | **严重违背** |
| **ADR-018** L0–L4 DAG & OS SSOT | 严格单向 DAG、`no_std` 内核、`arch-lint` 零漏网 | `forma-platform -> forma-runtime` 反向/跨层违例；`arch_lint.rs` 存在 4 个绕过漏洞；5 个独立 workspace 完全不被扫描 | **违背** |
| **ADR-024** 人体工学 v2 | 统一 IR v2、`UnifiedHostLoop`、真实 A2UI 1.0 `genui.rs`、真实热重载 | `FUIC v2` 丢 13 个 `Modifier` 字段；`UnifiedHostLoop` 0 生产调用；`genui.rs` 根本不存在；`forma dev` 热重载协议失配 | **部分落地 / 虚报** |
| **ADR-025** v1 稳定契约冻结 | 契约真实可靠且冻结合理边界 | `v1_contract_freeze.rs` 把部分冗余/缺陷 API 一并冻结，阻碍 Stage-3 瘦身；需人类重新决策解冻范围 | **治理僵化** |
| **AGENTS.md** 硬红线 | 零 `unwrap`/`expect`、零未批准 `unsafe`、统一 `FormaError`、无借用生命周期 API | 多处 FFI UB/panic 泄漏；`dispatch_key_v2`、`accesskit::entries()` RPIT 借用、`TextBridgeAdapter<'a>`、`AxContext<'a>` 违背无借用 API 原则；34 行（6 文件）硬编码 `/Users/<user>/` 个人绝对路径 | **多项违背** |
| **Flutter / Impeller & GPUI** | 单一场景图、GPU 原生字形缓存、swapchain 正确脏区/重配置、60/120Hz 零回读 | `SceneDirect` 窗口文本不可见；GPU 每帧 `upload_tex`、`Image::Blob` 缓存失效、Dual-Kawase 双重混合、CPU/GPU alpha 不一致、macOS resize 缺陷；`StripRenderer` 跳过 `GlyphRun` | **代际差距** |
| **Slint** | 轻量嵌入式、零堆/确定性、严格多语言绑定一致性 | MCU/RPi 例程带入静态 `generated_font.rs` 且为独立 workspace；UniFFI 三端（Swift/Kotlin/Python）零对拍、且混淆 `CommandNodeId`/`NodeId` | **明显落后** |
| **Tauri v2 & Iced / Xilem** | 真实 OS WebView/原生壳层、权限最小化、严格类型边界与低摩擦 DX | 4 个原生后端虚报 `PlatformCapabilities`；QuickJS 无内存/执行中断/时间片限制；8 个配方弹射即挂；旗舰应用实为无头 CLI | **明显落后** |
| **SwiftUI / Compose** | 完整状态机控件、表单校验、焦点/无障碍与高可靠生命周期 | `Owner::dispose()` 自释放 panic；`auto_form.rs:106` 破坏性按钮禁用逻辑取反；Slider/Select/Menu/overlay anchor 未接线；`Display::None` 残留子节点 | **明显落后** |
| **MCP Apps / A2UI 1.0 / Playwright QA** | 强信任边界标记、不可伪造 HITL、抗 Slowloris/走私、强白名单 A2UI 编译器、真 E2E 门禁 | 线协议剥离 `boundary`；4 重 HITL 绕过链；6.4s/帧阻塞 DoS；`genui.rs` 缺失、`log_pane.rs` 玩具校验器；`e2e.mjs` 调已删导出、11 个 GPU 测试假绿 | **严重失守** |

---

## 4. 分级问题清单（P0 → P1 → P2 → P3）

> 置信度标记：**High**（源码/配置直证）、**Med**（需特定平台/运行时触发但静态路径确定）、**Low**（架构异味或统计估算需运行时复测）。

### 4.1 P0：阻断级安全、UB、崩溃与核心断链（8 组）

#### P0-1：MCP 线协议剥离信任边界标记 + 紧凑树名称转义缺失换行符（High）
- **位置**：
  - [crates/forma-ax/src/transport.rs](../../crates/forma-ax/src/transport.rs#L747-L766)（`tool_result`）
  - [crates/forma-ax/src/compact.rs](../../crates/forma-ax/src/compact.rs#L124-L133)（`escape_name`）
- **实证**：
  - `tool_result` 将 `PayloadValue::Map` 中的 `untrusted_text` 解包为裸 `{"type": "text", "text": s}`，**完全丢弃** `"boundary": "ui-state-not-instructions"` 字段（对比 `resources/read` 路径在 `transport.rs:691` 保留了该字段）。
  - `query_telemetry`、`capture_frame`、`audit_ergonomics`、`invoke_agent_action` 四个工具返回路径同样缺失信任边界标记，Agent 无法在统一信封层区分不可信 UI 文本与系统指令。
  - `escape_name` 仅转义 `"` 和 `\`，未转义 `\n` 与 `\r`，恶意 UI 节点名称可直接注入换行符伪造 `@eN` YAML 树条目（Prompt Injection）。
- **违反原则**：`ADR-006` / 治理规范 §2.2 / MCP 安全隔离红线。
- **目标修复**：在 `tool_result` 与上述 4 个工具返回结构中统一注入 `"boundary": "ui-state-not-instructions"`（含结构化 `_meta` 或顶层信封），`escape_name` 补充转义 `\n`、`\r`（及控制字符）。

#### P0-2：HITL / `GovernanceGate` 四重绕过链（High）
- **位置**：
  - [crates/forma-ax/src/governance.rs](../../crates/forma-ax/src/governance.rs#L163-L173)（`register_tool` / `register_specs`）
  - [crates/forma-runtime/src/hitl.rs](../../crates/forma-runtime/src/hitl.rs#L30-L35)（`HitlApprovalProof`）
  - [crates/forma-runtime/src/command.rs](../../crates/forma-runtime/src/command.rs#L171-L180)（`CommandRegistry::invoke`）
  - [crates/forma-runtime-ts/src/bridge.rs](../../crates/forma-runtime-ts/src/bridge.rs#L451-L462) 与 [bridge.rs:868-875](../../crates/forma-runtime-ts/src/bridge.rs#L868-L875)（JS `confirmApproval`）
- **实证（完整绕过链）**：
  1. **外部降级风险等级**：`GovernanceGate::register_tool` 注释明确「重复登记以最后一次为准」，外部可覆盖高危工具 `RiskTier` 将 `Destructive` 降级为低风险。
  2. **审批证明未强绑定且可克隆**：`HitlApprovalProof` 仅含 `{ serial: u64, tool: String }` 且派生 `Clone`，既未绑定动作参数摘要（params digest）、签发台账实例（ledger id），也无 TTL 过期窗口。
  3. **默认 `invoke` 绕过核销**：`CommandRegistry::invoke` 传 `None` 跳过 `HitlLedger::redeem`，允许无限重放审批或绕过台账核销。
  4. **JS 伪造人类源**：`forma.confirmApproval` 暴露给 QuickJS 脚本，并在 Rust 侧直接硬编码 `self.hitl.confirm(id, InputSource::Human)` 且当场 `redeem`，不可信 TS/JS 代码即可自签自核人类审批！
  5. **双台账与换账漏洞**：系统存在双份 `HitlLedger` 实例且引入易误用的 `LedgerSwapGuard`，无法建立单一权威审批源。
- **违反原则**：`core-engine §6.3`、`EI-07`、零信任防伪造红线。
- **目标修复**：`RiskTier` 仅允许单调提升（禁止降级）；`HitlApprovalProof` 移除 `Clone` 并绑定 `(ledger_id, tool, params_digest, expires_at_ns)`；封禁非测试路径的裸 `invoke`（破坏性命令强制 `invoke_with_ledger`）；彻底删除 `forma.confirmApproval` 的 `InputSource::Human` 硬编码（确认仅能由原生 OS 硬件输入事件触发）；收敛为单一 `HitlLedger`。

#### P0-3：`LiveAxBridge::poll_once` 6.4s/帧 Slowloris DoS、HTTP 走私与 Unix Socket 隐患（High）
- **位置**：
  - [crates/forma-ax/src/live.rs](../../crates/forma-ax/src/live.rs#L34-L39)（`MAX_REQUESTS_PER_POLL=16`、`IO_TIMEOUT=200ms`）
  - [crates/forma-ax/src/live.rs](../../crates/forma-ax/src/live.rs#L480-L496)（`check_request_guards`）
  - [crates/forma-ax/src/live.rs](../../crates/forma-ax/src/live.rs#L574-L666)（`handle_connection` 同步读写与无界 NDJSON 批处理）
  - [crates/forma-ax/src/http.rs](../../crates/forma-ax/src/http.rs#L76-L81)（`Content-Length` 重复头校验）
- **实证**：
  - **UI 线程阻塞 DoS**：`poll_once` 在 UI 主线程同步处理最多 `16` 个连接，每连接设读超时 `200ms` + 写超时 `200ms` = 最坏 **`16 × 400ms = 6.4s/帧`**（完全冻结渲染循环）。
  - **无界 NDJSON 批处理**：`body_str.lines()` 对 1 MiB 请求体逐行同步执行 `handle_request`，无单批请求条数上限，可放大 CPU 阻塞。
  - **HTTP `Content-Length: 0` 走私**：`if length != 0 && length != parsed` 将首个 `Content-Length: 0` 当作「未设置」，放行后续 `Content-Length: N` 冲突头，造成请求走私语义分歧。
  - **Unix Socket 竞态与残留**：依赖 `umask`/建后设权窗口、符号链接竞态以及 `Drop` 盲删路径时可能误删被替换的新 inode。
- **违反原则**：帧预算不变量、本地守护进程安全红线。
- **目标修复**：将 HTTP/SSE I/O 迁至独立有界工作线程并通过有界非阻塞通道投递请求至主线程（单帧处理时间预算 ≤ 2ms）；单批 NDJSON 设硬上限（如 16 条）；`http.rs` 用 `Option<usize>` 追踪首个 `Content-Length` 严拒重复头；Unix socket 用 `O_NOFOLLOW` + 目录 `0700` + `inode` 比对后 unlink。

#### P0-4：7 处 FFI UB / 越界 / 跨边界 Unwind 崩溃（High）
- **位置与明细**：
  1. **Android 缓冲格式未校验 + acquire/release 配对错误**：`crates/forma-platform/src/android/` 未校验 `buffer.format` 步长/像素格式且存在 `acquire/release` 生命周期错位风险。
  2. **Android E2E 宿主缺失 `catch_unwind`**：[examples/android-e2e/src/host.rs](../../examples/android-e2e/src/host.rs) 跨 JNI/FFI 边界回调未包裹 `std::panic::catch_unwind`，Rust panic 会直接触发跨 C ABI unwind UB/进程中止。
  3. **OHOS `mmap` 偏移类型错误**：`crates/forma-platform/src/harmonyos/ffi.rs` 中 `mmap` offset 声明为 `isize` 而非标准 `i64`（`off_t` 在 32 位/不同 ABI 下截断或签名不符）。
  4. **Linux `wayland_ffi` musl ABI 不匹配**：`crates/forma-platform/src/linux/ffi.rs` 存在 glibc/musl 结构体/常量 ABI 差异隐患。
  5. **Linux `FbdevDevice` / `DumbBuffer` 映射长度未守卫**：`crates/forma-platform/src/linux/fbdev.rs` 缺乏 `map_len <= isize::MAX` 校验，违背 `slice::from_raw_parts` 前置条件（UB）。
  6. **macOS `show_rgba` 忽略 `bytesPerRow`**：`crates/forma-platform/src/macos/surface.rs` 假定紧密排布拷贝，遇步长对齐缓冲会错位或越界读。
  7. **无头 Apple GPU 单测解引用 `0xDEAD`**：[crates/forma-render/src/gpu_window.rs](../../crates/forma-render/src/gpu_window.rs#L1071-L1081) 在 `gpu_available()` 为真但处于无头/无 WindowServer Apple 环境下仍将伪造指针 `0xDEAD` 传给 `from_apple_calayer`，导致测试进程直接段错误崩溃。
- **违反原则**：`AGENTS.md` 零未批准 `unsafe` 与 no-panic 红线、ADR-008/011/018 FFI 安全契约。
- **目标修复**：逐项补齐 ABI 签名对齐（`libc::off_t` / `i64`）、格式与 `map_len <= isize::MAX` 校验、`bytesPerRow` 逐行拷贝、`catch_unwind` 包裹、移除伪造 `0xDEAD` 活指针单测路径。

#### P0-5：`Owner::dispose()` 自释放 `RefCell` Panic 与槽位泄漏（High）
- **位置**：[crates/forma-kernel/src/reactive.rs](../../crates/forma-kernel/src/reactive.rs#L608) 与 [reactive.rs:1145-1186](../../crates/forma-kernel/src/reactive.rs#L1145-L1186)
- **实证**：
  - 当 Effect/Memo 计算函数（L608 已持 `rc.try_borrow_mut()`）内部触发所属 `Owner::dispose()`（L1162–L1164 对 `nodes` 执行 `rc.borrow()` 与 `rc.borrow_mut()`）时，必触发 **`RefCell` already mutably borrowed panic**。
  - 若中途 panic 或已处于借用状态，后续 `core.free_slot(key)` 与 `env_slots.clear()` 无法执行，导致响应式槽位与闭包永久泄漏。
- **违反原则**：`forma-kernel` no-panic 与确定性资源回收红线。
- **目标修复**：引入延迟释放队列或全部采用 `try_borrow_mut()` 标记待释放节点并在当前 `run_compute` 栈退出后统一回收槽位与清空 `env_slots`。

#### P0-6：四大核心管线断链与静默数据丢失（High）
- **位置与明细**：
  1. **`SceneDirect` GPU 窗口文本不可见**：[crates/forma-render/src/gpu_window.rs](../../crates/forma-render/src/gpu_window.rs#L588) 的 `register_font_bytes` 在全仓生产代码中 **0 调用者**，窗口 GPU 管线收到 `SceneItem::GlyphRun` 时全部因缺字跳过，导致文字完全不可见。
  2. **`FUIC v2` 静默丢弃 13 个 `Modifier` 字段并错映事件**：[crates/forma-runtime/src/ir.rs](../../crates/forma-runtime/src/ir.rs#L2070-L2081)（`callback_event_to_engine_event` 把 `DoubleClick`/`LongPress` 折叠为 `Click`、把 `HoverEnter`/`HoverLeave`/`Drag` 折叠为 `PointerMove`、把 `Focus`/`Blur` 丢弃为 `None`）及 `ir.rs:2975-3330`（编译/应用路径静默丢弃 13 个 `Modifier` 字段）。
  3. **UniFFI `CommandNodeId` 与打包 `NodeId` 混淆**：[bindings/forma-uniffi/src/session.rs](../../bindings/forma-uniffi/src/session.rs#L961-L965) 直接将打包的 `NodeId`（含 generation 高位）按 `node.0` 抛给宿主 `on_drag` / `on_overlay_closed`，与上层 `CommandNodeId` 句柄空间错位。
  4. **`forma-ohos-napi` 会话泄漏且无渲染驱动**：[bindings/forma-ohos-napi/src/lib.rs](../../bindings/forma-ohos-napi/src/lib.rs) 缺乏 `closeSession` 释放出口、未驱动 `tick`/`render`，且硬编码 `DEFAULT_ROUTES`。
- **违反原则**：`ADR-024` 统一 IR v2、`SPEC-V3-01` GPU 文本完整性、多语言契约正确性。
- **目标修复**：在 `FrameEngine` 初始化/字体表更新时向 `GpuWindowBackend` 自动同步注册字体字节；补全 `FUIC v2` 全部 13 个 `Modifier` 字段与独立事件映射（或显式返回错误禁止静默吞没）；在 UniFFI 边界维护 `NodeId <-> CommandNodeId` 双向表；为 `forma-ohos-napi` 补齐 `closeSession`、`tick`/`render` 周期与路由注入接口。

#### P0-7：能力申报失真、`genui.rs` 幽灵实现与玩具 A2UI 校验器（High）
- **位置与明细**：
  1. **4 个后端虚报 `PlatformCapabilities`**：Wayland 断连/大量桩实现、GTK4 IME/A11Y 未通、Win32 UIA 未接线、macOS IME 缺失，却在能力声明中报支持。
  2. **`genui.rs` 不存在但文档/审计宣称已实现**：[docs/adr/ADR-024-ERGONOMIC-V2-RADICAL-REDESIGN.md](../../docs/adr/ADR-024-ERGONOMIC-V2-RADICAL-REDESIGN.md#L55) 与 [docs/architecture/FORMAUI-ARCHITECTURE-MASTER.md](../../docs/architecture/FORMAUI-ARCHITECTURE-MASTER.md#L281-L282) 均声称 `crates/forma-ax/src/genui.rs` 已存在，且 [crates/forma-ax/src/audit.rs](../../crates/forma-ax/src/audit.rs#L212-L224) 将 `EI-05`/`EI-07` 硬编码为 `implemented`——但 `crates/forma-ax/src/` 目录中并无 `genui.rs`。
  3. **可绕过的玩具 A2UI 校验器**：[apps/forma-inspect/src/ui/log_pane.rs](../../apps/forma-inspect/src/ui/log_pane.rs#L44-L102) 仅检查顶层 `type` 是否在 `TRUST_CATALOG`、嵌套深度与 `destructive` 布尔标志；**不递归校验子节点、不校验属性白名单、不拒绝 `<script`/`<iframe`、且仅追加诊断字符串仍将节点计入 `accepted_nodes`**。
- **违反原则**：`ADR-003`/`ADR-024` 诚实报告原则、A2UI 1.0 默认拒绝沙箱原则。
- **目标修复**：实事求是下调 4 端 `PlatformCapabilities` 至真实已测能力；`audit.rs` 改为按真实能力降级状态（或实装 `genui.rs` 并在人类决策后更新 ADR）；重写或隔离 `log_pane.rs` 校验逻辑，严格默认拒绝且零放行危险节点。

#### P0-8：CLI 协议断裂、8/8 配方失败、CI 盲区与假绿测试（High）
- **位置与明细**：
  1. **`forma-cli` 五命令协议失配**：
     - [crates/forma-cli/src/attach.rs](../../crates/forma-cli/src/attach.rs#L724-L756)（TCP 分支直接拒绝并提示改用 HTTP，Unix/HTTP 连接契约分裂）
     - [crates/forma-cli/src/audit.rs](../../crates/forma-cli/src/audit.rs#L150-L167)（期望 `violations` 字段形制与实际返回不一致）
     - [crates/forma-cli/src/test_cmd.rs](../../crates/forma-cli/src/test_cmd.rs#L444-L455)（matrix cell `set_adaptive_env` 参数键与服务端不一致）
     - [crates/forma-cli/src/inspect.rs](../../crates/forma-cli/src/inspect.rs#L240-L245)（`diff_since` 协议方法与信封字段读取失配）
     - [crates/forma-cli/src/dev.rs](../../crates/forma-cli/src/dev.rs#L290-L349)（调用 `hot_reload.snapshot_signals` / `hot_reload.reload` / `hot_reload.restore_signals`，服务端未实现对应 RPC）
  2. **8/8 配方弹射即挂**：全部 8 份 `recipes/*/behavior_test.rs`（`ai-chat-stream`、`auth-form`、`charts`、`crud-table`、`dashboard-kpi`、`markdown`、`master-detail`、`settings-shell`）在弹射后均失败。
  3. **CI 漏网与假绿**：
     - [.github/workflows/ci.yml](../../.github/workflows/ci.yml) 的 `portable-cross-check` 缺失 iOS 与 OHOS 编译目标。
     - [tests/e2e/e2e.mjs](../../tests/e2e/e2e.mjs) 调用已删除的旧导出，无法真正跑通。
     - 11 个 GPU 测试在默认 CI 无真实 GPU 上跳过/未真跑，呈现假绿。
     - 5 个独立 `[workspace]`（`14,361` RS LOC）与 `packages/forma-ts`（`5,386` LOC）完全不在根 CI 与 `forma arch-lint` 扫描范围内。
- **违反原则**：行为优先验证（`ADR-H04`）、端到端门禁可信度。
- **目标修复**：统一 `forma-cli` 与 `forma-ax` 的 MCP JSON-RPC 契约并添加回环契约集成测试；修复 8 个配方至独立弹射编译运行全绿；在 CI 中纳入全部 5 个独立 workspace 清单、`packages/forma-ts` 检查与 iOS/OHOS 目标交叉编译，区分 `skipped` 与 `passed`。

---

### 4.2 P1：高优先级架构违例、性能/内存缺陷与安全加固（14 类）

1. **DAG 逆向依赖与 `arch_lint` 四漏洞（High）**：[crates/forma-platform/Cargo.toml](../../crates/forma-platform/Cargo.toml#L40) 引入 `forma-runtime`，破坏 `ADR-018` L3 边界收敛；[crates/forma-cli/src/arch_lint.rs](../../crates/forma-cli/src/arch_lint.rs) 存在 4 个静态检查绕过漏洞（未覆盖独立 workspace、`dev-dependencies` 与 feature 透传漏检等）。
2. **`UnifiedHostLoop` 空转与忙等待（High）**：`UnifiedHostLoop` 在生产路径 **0 调用者**，且使用固定 `POLL_INTERVAL` 忙睡而非事件驱动唤醒。
3. **运行时生命周期与并发隐患（High）**：`create_node` 漏掉 P3–P7 帧相位写守卫；`unmount_subtree` 存在状态泄漏且呈 `O(N²)` 复杂度；`ComputePool` 工作线程 panic 后永久死亡且缺少 epoch/有序提交保护；缺失 `ErrorBoundary` 与 `Resource<T>` 异步边界原语。
4. **排版几何与 NaN 防护缺陷（High）**：`round_layout_scaled` 存在 1px 接缝误差；`Display::None` 子树残留旧几何/命中矩形；未拦截 `NaN` / 负尺寸输入；`child_cursor` 退化为 `O(N²)`。
5. **GPU 渲染性能与混合正确性（High）**：swapchain 脏帧处理缺陷；每帧重复执行 `upload_tex`；`Image::Blob` 缓存键失效（每帧重建）；`dual_kawase.rs` 存在双重 alpha 混合；CPU/GPU alpha 混合公式不一致；macOS 窗口 resize 同步瑕疵。
6. **热路径性能退化（Med–High）**：`IconRegistry::with_builtins()` 每图标每帧重复解析；`forma-text` 省略号缓存与 span 处理低效；`reactive.rs` 存在双重 flush；[crates/forma-ax/src/compact.rs](../../crates/forma-ax/src/compact.rs) 中 `render_diff` 仍为 `O(n²)`。
7. **软件 `StripRenderer` 渲染错漏（High）**：跳过 `GlyphRun` 绘制，且 `blend_px` 混合公式存在 Bug（影响无 GPU/嵌入式/离线捕获一致性）。
8. **`forma-syntax` 越界 Panic 与高亮重置（High）**：解析边界存在越界切片 panic；遇到空行会重置跨行词法状态（如多行注释/代码块）。
9. **表单与控件接线缺陷（High）**：[crates/forma-rust-dsl/src/widgets/auto_form.rs](../../crates/forma-rust-dsl/src/widgets/auto_form.rs#L106) 写成 `.disabled(!meta.submit_allowed && schema.submit_intent != ActionIntent::Destructive)`——导致破坏性提交按钮在确认短语未匹配时**反向启用**！此外 `Slider`、`Select`、`Menu` 与 overlay anchor 均未完成事件/几何接线。
10. **QuickJS 沙箱无资源限制（High）**：[crates/forma-runtime-ts/src/bridge.rs](../../crates/forma-runtime-ts/src/bridge.rs) 创建 `rquickjs::Runtime` 时未设置内存上限、栈上限与中断处理器（死循环或爆内存可直崩宿主），且多处直接 `borrow_mut()` 而非 `try_borrow_mut()` 易在 JS 重入时 panic。
11. **六端壳层资源与事件缺陷（Med–High）**：
    - **Wayland**（`crates/forma-platform/src/linux/wayland.rs`）：每帧泄漏 `memfd` 与对象 ID、阻塞 `recv()`、目录遍历风险。
    - **Linux**（`linux/fbdev.rs` / `linux/hotplug.rs`）：缺失 `O_CLOEXEC` 与 DRM `wait_vblank` 健全处理。
    - **Win32**（`win32/surface.rs`）：`class_registered` 竞态、文件对话框缺 `OFN_NOCHANGEDIR`、剪贴板操作缺 RAII 释放守卫。
    - **macOS**（`macos/bridge.rs` / `macos/surface.rs`）：`MENU_TABLE` 泄漏、事件路由错误、`RefCell` 重入借用风险。
    - **Android**（`android/surface.rs` / `lifecycle.rs`）：缺 `detachLooper`、缺 `preDispatchEvent`。
    - **HarmonyOS**（`harmonyos/surface.rs` / `ime_a11y.rs`）：缺 `wait_fence_fd`、吞掉 a11y 错误。
12. **MSRV 与许可证披露失真（Med）**：根 [Cargo.toml](../../Cargo.toml#L19) 声明 `rust-version = "1.92"`，但实际编译依赖要求 **`1.96`**；`uniffi` 引入的 9 个 `MPL-2.0` 传递依赖未在合规清单中披露。
13. **旗舰应用空心与审计日志链脆弱（Med）**：所谓旗舰应用实为无头 CLI 演示；`AuditJournal`（`crates/forma-ax/src/journal.rs`）重开时存在 `seq` 重置与 `GENESIS_HASH` 断点问题。
14. **测试脆弱性与三端对拍空白（Med）**：仓内散落 **20 处** `thread::sleep` 时序脆弱测试；UniFFI（Swift / Kotlin / Python）三端行为对拍覆盖率为 **0**。

---

### 4.3 P2：代码膨胀、重复中心、API 规范与文档漂移

1. **膨胀与重复代码中心**：
   - `forma-text`：`>55%` 代码为死代码/未接线抽象。
   - [crates/forma-kernel/src/extension.rs](../../crates/forma-kernel/src/extension.rs)：杂物抽屉（混合 IR、OS 弹窗、WCAG 算术、自定义 AST、ACL、HITL 契约）。
   - `crates/forma-design/src/dlp.rs` 与 `theme.rs` 职责分裂，且 `builtin_specs()` 随 Cargo feature 改变返回集合/形态（违反可组合 feature 语义）。
   - `forma-rust-dsl`：v1（41 字段兼容轨道）与 v2 双轨并行维持庞大体积（`21,169` LOC）。
   - [crates/forma-cli/src/bake_font.rs](../../crates/forma-cli/src/bake_font.rs)、[mcp_serve.rs](../../crates/forma-cli/src/mcp_serve.rs)、[ohos_intents.rs](../../crates/forma-cli/src/ohos_intents.rs) 过度膨胀。
   - **3 套重复的 span 结构体**；**2 套 `VsyncScheduler`**。
   - 两个嵌入式例程直接签入生成的静态字体源码：[examples/forma-embedded-mcu/src/generated_font.rs](../../examples/forma-embedded-mcu/src/generated_font.rs) 与 [examples/forma-embedded-rpi/src/generated_font.rs](../../examples/forma-embedded-rpi/src/generated_font.rs)。
2. **违背扁平无借用 API 原则**：
   - `dispatch_key_v2` 签名与行为不一致。
   - `accesskit::entries()` 返回带借用生命周期的 RPIT。
   - `TextBridgeAdapter<'a>` 与 `AxContext<'a>`（[crates/forma-ax/src/lib.rs](../../crates/forma-ax/src/lib.rs#L80)）向公共 API 暴露借用生命周期 `<'a>`。
3. **文档与工程卫生漂移**：
   - **12 处文档互相矛盾**（含 `ADR-024` / `MASTER` 宣称不存在的 `genui.rs`、旧 23-crate 描述残留、MSRV 不一致、配方数量 6 vs 8 等）。
   - [docs/project/INSTANCE.md](../../docs/project/INSTANCE.md) 保留个人绝对路径与初始化草稿元数据。
   - 全仓追踪文件存在 **34 行（6 文件，按审查口径约 35 处匹配）** 硬编码 `/Users/<user>/` 个人绝对路径。
   - `Cargo.lock` 存在 **12 个重复版本 crate**。
   - 部分独立 crate/manifest 缺失 `license` 或 `publish = false`。

---

### 4.4 P3：低优先级代码整洁项

- `crates/forma-kernel/src/tree.rs`：命名与局部防御性细节瑕疵。
- `crates/forma-kernel/src/schedule.rs`：未严防负时间戳差值回绕/钳制歧义。
- `TreeUpdate.focus`：`Option<NodeId>` 语义在「保持不变」与「清除焦点」之间存在歧义。
- [crates/forma-runtime/src/engine_tests.rs](../../crates/forma-runtime/src/engine_tests.rs)：**`6,384` LOC** 单体巨型测试文件，维护与定位成本极高。
- `packages/forma-ts`：`package.json` 仓库 URL 指向错误或占位地址。
- `.gitignore`：对 `.well-known` 目录的忽略规则与相关规格/文档自相矛盾。
- `.github/workflows/`：部分 Action 使用可变 `@master` 引用而非锁定 SHA / 稳定 tag。

---

## 5. 「削减 50% 代码」量化拆解方案

### 5.1 精确代码量基线（`c4f837a`）

#### A. 11 个核心 workspace crates（`139,182` RS LOC）

| Crate | 分层 | 总 LOC | 生产 LOC | 测试 LOC | 占比（核心 prod） |
| --- | --- | ---: | ---: | ---: | ---: |
| `forma-runtime` | L3 | 29,746 | 17,186 | 12,560 | 18.5% |
| `forma-platform` | L3 | 20,212 | 16,476 | 3,736 | 17.7% |
| `forma-rust-dsl` | L3 | 21,169 | 15,633 | 5,536 | 16.8% |
| `forma-cli` | L4 | 15,497 | 11,292 | 4,205 | 12.2% |
| `forma-design` | L2 | 12,701 | 9,179 | 3,522 | 9.9% |
| `forma-ax` | L4 | 15,526 | 7,852 | 7,674 | 8.5% |
| `forma-kernel` | L0 | 8,201 | 5,385 | 2,816 | 5.8% |
| `forma-render` | L1 | 6,808 | 4,626 | 2,182 | 5.0% |
| `forma-text` | L1 | 4,003 | 2,896 | 1,107 | 3.1% |
| `forma-runtime-ts` | L3 | 3,604 | 1,458 | 2,146 | 1.6% |
| `forma-layout` | L1 | 1,715 | 868 | 847 | 0.9% |
| **合计（11 核心仓）** | **L0–L4** | **139,182** | **92,851** | **46,331** | **100.0%** |

#### B. 核心仓外资产（`49,075` RS LOC + 非 Rust + 生成物）

| 目录 / 资产 | 口径 | 规模 |
| --- | --- | ---: |
| `apps/` + `bindings/` + `examples/` + `tests/` + `recipes/` | Rust 源码（含 5 个独立 workspace 的 `14,361` LOC） | `49,075` RS LOC（`37,988` p / `11,087` t） |
| **全仓 Rust 总计** | 核心 + 核心外 | **`188,257` RS LOC（`130,839` p / `57,418` t）** |
| `packages/forma-ts` 等非 Rust | JS / TS / Py 手写代码 | `~5,800` LOC（`forma-ts` 占 `5,386`） |
| 本地生成 UniFFI 产物 | 自动生成绑定（不计手写削减目标） | `~16,500` LOC |

> 观察：真正决定核心渲染与排版的 `forma-layout` + `forma-text` + `forma-render` 仅占核心 prod 的 **9.0%**（`8,390` LOC）；而 `forma-cli` + `forma-ax` + `forma-rust-dsl` 占了 **37.5%**（`34,777` LOC）。

### 5.2 可削减清单（目标净减 **`~31.6k–43k` 核心生产 LOC**，约占核心 prod 的 **34%–46%**）

| 削减项 | 目标归属 | 估算净减 prod LOC | 风险/前置条件 |
| --- | --- | ---: | --- |
| 删除 `forma-rust-dsl` v1 41 字段兼容轨与冗余构建器 | `forma-rust-dsl` | `8,000–11,000` | 需人类决策解冻 `ADR-025`（Stage 3） |
| 抽离 DRM/fbdev 为独立驱动/例程并收敛 Wayland 死桩 | `forma-platform` | `6,000–8,500` | Stage 3；替换为最小成熟协议栈 |
| 清理 `forma-runtime` 中 `ir.rs` 冗余编码与 `UnifiedHostLoop` 死路径 | `forma-runtime` | `5,500–7,500` | 需同步验证 `FUIC v2` & UniFFI |
| 精简 `forma-cli` 内 `bake_font.rs`/`mcp_serve.rs`/`ohos_intents.rs` 与重复协议封装 | `forma-cli` | `4,000–5,500` | Stage 2–3，保持 12 命令最小契约 |
| 合并 `forma-design` 中 `dlp.rs`/`theme.rs` 重复表与死状态机 | `forma-design` | `3,000–4,000` | 修复 `builtin_specs()` feature 分裂 |
| 拆解 `forma-kernel/src/extension.rs` 并去除 0 调用抽象 | `forma-kernel` | `1,800–2,400` | 严守 `no_std` 与 `ADR-018` |
| 清理 `forma-text` >55% 死代码与合并 3 套 span 结构体 | `forma-text` | `1,600–1,800` | 保留排版/编辑/缓存回归测试 |
| 合并双套 `VsyncScheduler`、消除 `forma-ax` 重复序列化胶水 | `forma-ax` / `forma-render` | `1,700–2,300` | Stage 2 可低风险直接执行 |
| **合计核心 prod 削减潜力** | **11 核心仓** | **`~31,600–43,000`** | 目标将核心 prod 压回 **`~50k–61k`** |

> 说明：此外可将 `generated_font.rs` 改为 `build.rs`/产物生成（减少仓库噪音），并将 `forma-uniffi`（含 9 个 `MPL-2.0` 传递依赖）隔离开根核心发布面。

### 5.3 目标最小核心骨架（Target Minimal Skeleton）

```text
L0  forma-kernel      (~3.2k p)  no_std: Id/Tree/Dirty/Reactive/Schedule/Events/Error/Math
L1  forma-layout      (~0.9k p)  Taffy 适配 + 单一几何权威(零 NaN、零滞留 Display::None)
L1  forma-text        (~1.2k p)  Parley 整形/Grapheme 编辑/单 span/有界缓存
L1  forma-render      (~3.8k p)  统一 SceneItem -> GPU(wgpu+GlyphRun) / CPU Strip(同公式)
L2  forma-design      (~5.2k p)  单一 DLP/Theme 注册表 + WCAG/APCA + 统一图标缓存
L3  forma-runtime     (~10k  p)  FrameEngine + 单一 HitlLedger + FUIC v2 完整编码 + HostLoop
L3  forma-platform    (~8.5k p)  真实能力的原生窗口/IME/A11Y 适配（无虚报、无反向依赖 runtime）
L3  forma-rust-dsl    (~6.0k p)  单一 v2 DSL + 已接线控件 + 修复后 AutoForm
L3  forma-runtime-ts  (~1.4k p)  受限 QuickJS(内存/中断上限) + 无伪造审批通道
L4  forma-ax          (~5.8k p)  非阻塞 LiveAxBridge + 完整信任边界 + 单一 GovernanceGate
L4  forma-cli         (~6.0k p)  对齐 MCP 的 attach/inspect/audit/dev/test/arch-lint
```

### 5.4 硬红线：绝不可削减（Hard Lines NOT to Cut）

1. **安全检查与边界校验**：信任边界标记、`HitlLedger` 强绑定核销、HTTP 解析防走私、Unix socket 权限/inode 校验、FFI 步长/长度/`catch_unwind` 防护。
2. **有效行为测试与回归断言**：仅删重复/假绿测试，不得为凑 LOC 指标删除真实行为测试、安全负例测试或契约测试。
3. **诊断与错误上下文**：统一 `forma_kernel::FormaError` 与可追踪错误码，禁止以吞错换取短代码。
4. **帧循环核心不变量**：`MAX_REACTIVE_DEPTH=64`、`MAX_LAYOUT_PASSES=4`、`LAYOUT_HYSTERESIS_DP=4.0`、P3–P7 写守卫与菱形单次求值语义。

---

## 6. 三阶段演进路线图、非目标与 5 项人类决策

### 6.1 三阶段路线图

| 阶段 | 目标 | 核心交付 | 退出门禁 |
| --- | --- | --- | --- |
| **Stage 1（Wave 21A–21B，止血与真实化）** | 消除全部 P0 安全/UB/断链/假绿 | P0-1 ~ P0-8 全清；`bash scripts/gate.sh` + 5 独立 workspace + `packages/forma-ts` 全入 CI；8/8 配方可弹射运行；真实能力下调 | 0 个 P0、0 个跨 FFI 未捕获 panic、0 个伪造审批通道、0 个假绿门禁 |
| **Stage 2（Wave 21C，加固与低风险瘦身）** | 清偿 P1 与无破坏性 P2/P3 | 封堵 `arch_lint` 4 漏洞与 DAG 违例；修复 `auto_form`/QuickJS/`StripRenderer`/`forma-syntax`/GPU 纹理与混合；清理 `forma-text` 死代码、重复 span、双 `VsyncScheduler`、34 行 `/Users/<user>/` 个人绝对路径、MSRV/许可证声明 | `arch-lint` 全绿、核心 prod 减 ~5k–8k LOC、20 个 `thread::sleep` 测试治理、文档 0 矛盾 |
| **Stage 3（Wave 22+，破坏性重构）** | 冲刺 `-50%` 核心瘦身与产品化 | 待人类拍板 5 项决策后执行：DSL v1 退场、DRM/fbdev 拆出 + Wayland 重写、`UnifiedHostLoop` 替换、UniFFI `MPL-2.0` 隔离、真实 A2UI `genui.rs` 或移除 | 核心 prod ≤ `60k` LOC、真旗舰 GUI 应用落地、UniFFI 三端对拍全绿 |

### 6.2 明确非目标（Non-Goals）

- 本轮不新增第 12 个核心 crate、不新增实验性端壳、不引入新渲染后端。
- 本轮不宣称「8/8 端生产可用」或「v1.0.0 GA」。
- 本轮不在未经人类批准的前提下直接破坏 `ADR-025` 冻结契约或擅自引入新外依（如 `wayland-client`）。

### 6.3 需人类决策的 5 项权衡

1. **`ADR-025` v1.0 冻结范围**：是否解冻以移除 `forma-rust-dsl` v1 41 字段兼容层及清理 `extension.rs`？
2. **Wayland / DRM / fbdev 策略**：是拆出嵌入式 DRM/fbdev 为独立仓库/非核心 crate 并引入成熟 `wayland-client`（需外依登记），还是维持零外依手写 FFI 并大幅裁剪功能面？
3. **`forma-uniffi` 与 `MPL-2.0` 合规**：是否将 `forma-uniffi` 隔离开根发布 workspace（并在根目录明确披露 9 个 `MPL-2.0` 传递依赖）？
4. **A2UI 1.0 `genui.rs` 取舍**：是按 `ADR-024` 实装完整的递归白名单 `genui.rs` 编译器，还是诚实从文档与 `audit.rs` 撤回并降级 `EI-05`/`EI-07`？
5. **旗舰应用与产品聚焦**：优先打磨 2–3 个真实 GUI 桌面/移动宿主，还是继续维持无头 CLI + MCU + 8 端全铺开？

---

## 7. 十六维度审查总矩阵

| # | 审查维度 | 评级 | 关键证据 / 关联问题 |
| --- | --- | --- | --- |
| 1 | 分层与依赖 DAG（`ADR-018`） | **FAIL** | `forma-platform -> forma-runtime` 越界；`arch_lint` 4 漏洞；5 独立 workspace 隐形（P0-8, P1） |
| 2 | 微内核纯度与生命周期（`forma-kernel`） | **FAIL** | `Owner::dispose()` 自释放 panic + 槽位泄漏（P0-5）；`extension.rs` 杂物抽屉（P2） |
| 3 | 响应式与并发模型 | **WARN** | `reactive.rs` 双重 flush；`ComputePool` worker panic 死亡与 epoch/排序缺陷；缺 `ErrorBoundary`/`Resource<T>`（P1） |
| 4 | 排版引擎与几何权威 | **WARN** | `round_layout_scaled` 1px 接缝、`Display::None` 滞留、NaN/负尺寸、`child_cursor` `O(N²)`（P1） |
| 5 | 渲染管线（GPU & CPU） | **FAIL** | `SceneDirect` 文本不可见（P0-6）；swapchain/upload_tex/Blob/Dual-Kawase/alpha 不一致；`StripRenderer` 跳 `GlyphRun`（P1） |
| 6 | 文本、字体与语法高亮 | **WARN** | `forma-text` >55% 死代码（P2）；`forma-syntax` 越界 panic 与空行重置（P1）；静态 `generated_font.rs` 签入（P2） |
| 7 | 设计系统与组件控件 | **FAIL** | `auto_form.rs:106` 禁用逻辑取反；Slider/Select/Menu/overlay anchor 未接线（P1）；`dlp`/`theme` 分裂与 `builtin_specs()` 随 feature 变形（P2） |
| 8 | 统一 IR 与双前端同构（Rust/TS） | **FAIL** | `FUIC v2` 丢 13 个 `Modifier` 字段与事件错映（P0-6）；QuickJS 无限制/易重入 panic（P1）；`forma-ts` 脱离 CI（P0-8） |
| 9 | 多语言绑定（UniFFI & OHOS N-API） | **FAIL** | UniFFI 混淆 `CommandNodeId`/`NodeId`；OHOS N-API 泄漏会话且无 tick/render（P0-6）；三端零对拍；9 个 `MPL-2.0` 未披露（P1） |
| 10 | 跨平台壳层与能力诚实度 | **FAIL** | 4 端虚报 `PlatformCapabilities`（P0-7）；6 端资源泄漏/并发/事件缺陷（P1） |
| 11 | FFI 安全、内存安全与 `unsafe` | **FAIL** | 7 处 UB/越界/缺失 `catch_unwind`/`0xDEAD` 崩溃（P0-4） |
| 12 | AI 原生安全（MCP / HITL / A2UI） | **FAIL** | 线协议剥离 `boundary` + `\n\r` 注入（P0-1）；4 重 HITL 绕过链（P0-2）；6.4s Slowloris DoS + HTTP 走私（P0-3）；`genui.rs` 缺失 + 玩具校验器（P0-7） |
| 13 | CLI 工具链与配方 DX | **FAIL** | `attach`/`audit`/`test_cmd`/`inspect`/`dev` 协议断裂；8/8 配方弹射即挂（P0-8） |
| 14 | CI、门禁与测试可信度 | **FAIL** | `portable-cross-check` 漏 iOS/OHOS；`e2e.mjs` 调已删导出；11 GPU 测试假绿；5 独立仓隐形（P0-8）；20 个 `thread::sleep`（P1） |
| 15 | 性能与复杂度预算 | **WARN** | `UnifiedHostLoop` 空转/忙睡、`compact.rs` `O(n²)`、`IconRegistry::with_builtins()` 重复解析、`unmount_subtree` `O(N²)`、`child_cursor` `O(N²)`（P1） |
| 16 | 合规、API 规范与文档一致性 | **WARN** | MSRV `1.92` vs `1.96`；12 处文档矛盾；34 行 `/Users/<user>/`；12 重复依赖版本；RPIT/借用生命周期 API；缺失 `license`/`publish=false`（P1–P3） |

---

*本报告仅记录审查事实与可执行修复建议；实施排期、文件所有权矩阵与门禁见 [2026-12-29-wave-21-p0-remediation-and-slimming.md](../superpowers/plans/2026-12-29-wave-21-p0-remediation-and-slimming.md)。*
