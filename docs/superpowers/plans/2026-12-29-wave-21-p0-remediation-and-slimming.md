# Wave 21 实施计划：P0 止血修复、CI 真实化与第一阶段瘦身

> **创建日期**：2026-12-29 · **基线**：`c4f837a`（与合并提交 `8d21dd2` 树内容一致） · **依据报告**：[FORMAUI-CRITICAL-ARCHITECTURE-REVIEW-2026-12-29.md](../../research/FORMAUI-CRITICAL-ARCHITECTURE-REVIEW-2026-12-29.md)  
> **目标**：清除全部 8 组 P0 阻断缺陷、合拢 CI 与 `arch-lint` 盲区、修复高优先级 P1 并完成不破 `ADR-025` 契约的 Stage 1–2 瘦身；Stage 3 破坏性重写严格挂起等待人类拍板。  
> **前置约束**：遵守 [AGENTS.md](../../../AGENTS.md) 四步法（红基线复现 → 结构定位 → 最小原子编辑 → 全量验证）；库代码零 `unwrap`/`expect`、零未批准 `unsafe`、错误统一 `forma_kernel::FormaError`。

---

## 1. 严格角色分离（Role Separation）

| 角色 | 职责 | 严禁行为 |
| --- | --- | --- |
| **Orchestrator（主控）** | 拆解批次、维护文件所有权边界、执行门禁与跨仓验收、负责分支集成与 commit | 不直接并发编辑 implementer 持有文件；不跳过红基线与 gate 校验；不私自变更 `ADR-025` 冻结契约 |
| **Implementer（分域执行者）** | 严格在分配的路径白名单内按 4 步法实现修复与行为命名单测，汇报精确测试数、净 LOC 变化与阻塞项 | 不得修改白名单外文件；不得执行 `git commit`/`checkout`/`reset`；不得改动根 `Cargo.toml`/`Cargo.lock`（除非该波次显式授权）；不得派发子代理 |
| **Reviewer（Wave 21D 只读审计）** | 对全改动执行只读代码审查、对照 16 维报告逐条核销、确认零新隐患 | 禁止写入任何文件或直接修补 |

---

## 2. 波次依赖拓扑

```text
Wave 21A (串行基线冻结与红测试)
   │
   ├──▶ Wave 21B (5 路互斥并行，全 P0 清零)
   │       ├── B1: AI 安全（P0-1 / P0-3 / P0-7 audit&genui 文档对齐）
   │       ├── B2: 审批链、微内核与 JS 桥（P0-2 / P0-5）
   │       ├── B3: FFI UB & 原生壳层能力诚实化（P0-4 / P0-7 4 端能力）
   │       ├── B4: 渲染/IR v2/UniFFI/OHOS 断链（P0-6 / P0-4 #7）
   │       └── B5: CLI 协议、8 配方、A2UI 沙箱与 CI 盲区（P0-7 #3 / P0-8）
   │
   ▼
Wave 21C (3 路互斥并行，P1 加固 + 低风险瘦身)
   ├── C1: DAG / arch-lint / Core 运行时与排版性能
   ├── C2: GPU/CPU 渲染一致、文本/语法高亮/表单控件与 QuickJS 沙箱
   └── C3: 平台 P1、MSRV/许可披露、重复中心瘦身与文档真值化
   │
   ▼
Wave 21D (只读终审 + 全量门禁 + 提交)
```

---

## 3. Wave 21A：基线冻结与红基线复现

- **执行者**：Orchestrator
- **任务清单**：
  - [ ] 冻结 `c4f837a` 基线指标快照（11 核心仓 `139,182` LOC = `92,851` prod + `46,331` test；全仓 `188,257` LOC）。
  - [ ] 复现并记录每组 P0 的红基线命令或最小失败单测：
    - `tool_result` 丢失 `boundary`、`escape_name` 放行 `\n`/`\r`；
    - `confirmApproval` 绕过人类输入、`GovernanceGate::register_tool` 降级 `RiskTier`、`CommandRegistry::invoke` 跳过核销；
    - `LiveAxBridge::poll_once` 慢连接阻塞与 `Content-Length: 0` 重复头；
    - `Owner::dispose()` 在 Compute 回调中自释放 panic；
    - `FUIC v2` 丢 `Modifier` 与事件错映、UniFFI `NodeId`/`CommandNodeId` 混淆；
    - `recipes/*/behavior_test.rs` 8/8 失败、`tests/e2e/e2e.mjs` 调用已删导出、`apps/forma-inspect` 玩具校验器放行非法子节点；
    - `forma-cli` 5 个子命令 attach 协议失配。
  - [ ] 将 5 项 Stage-3 人类决策写入跟踪单，未获批准前禁止进入 §7 所列破坏性重构。

---

## 4. Wave 21B：P0 全面清零（5 路互斥并行）

### 4.1 文件所有权矩阵（严格互斥）

| 子包 | 独占修改路径 | 覆盖问题 | 禁碰路径 |
| --- | --- | --- | --- |
| **B1** | `crates/forma-ax/src/transport.rs`, `compact.rs`, `live.rs`, `http.rs`, `governance.rs`, `audit.rs`, `use_cases/**` | P0-1, P0-2(governance), P0-3, P0-7(audit) | `forma-runtime`, `forma-kernel`, `forma-cli`, `forma-platform` |
| **B2** | `crates/forma-kernel/src/reactive.rs`, `crates/forma-runtime/src/hitl.rs`, `command.rs`, `crates/forma-runtime-ts/src/bridge.rs` | P0-2(hitl/command/JS), P0-5 | `forma-ax`, `forma-render`, `ir.rs`, `forma-platform` |
| **B3** | `crates/forma-platform/src/**`, `examples/android-e2e/src/host.rs`, `bindings/forma-ohos-napi/src/lib.rs` | P0-4(#1–#6), P0-6(#4), P0-7(4 端能力) | `forma-render`, `forma-ax`, `forma-cli`, 根 `Cargo.toml` |
| **B4** | `crates/forma-render/src/gpu_window.rs`, `crates/forma-runtime/src/ir.rs`, `bindings/forma-uniffi/src/session.rs` | P0-4(#7), P0-6(#1–#3) | `forma-platform`, `forma-ax`, `hitl.rs`, `command.rs` |
| **B5** | `crates/forma-cli/src/{attach,audit,test_cmd,inspect,dev}.rs`, `recipes/*/behavior_test.rs`, `apps/forma-inspect/src/ui/log_pane.rs`, `.github/workflows/ci.yml`, `tests/e2e/e2e.mjs` | P0-7(#3), P0-8 | `crates/forma-ax/src/**`, `crates/forma-kernel/**`, `crates/forma-render/**` |

> 若 **B1** 与 **B5** 需对齐 MCP JSON-RPC 信封格式，由 Orchestrator 在 21A 末冻结契约表（工具返回统一带 `"boundary": "ui-state-not-instructions"`，错误/方法名保持单一常量来源），禁止各自猜测。

### 4.2 B1 任务清单（`forma-ax` 安全与传输）
- [ ] **P0-1**：`transport.rs:747-766` 的 `tool_result` 与 `query_telemetry`/`capture_frame`/`audit_ergonomics`/`invoke_agent_action` 全量保留/注入 `"boundary": "ui-state-not-instructions"`。
- [ ] **P0-1**：`compact.rs:124-133` 的 `escape_name` 转义 `\n`、`\r` 与控制字符；补回归测试验证伪造 YAML 条目注入失败。
- [ ] **P0-2a**：`governance.rs:163-173` 的 `register_tool`/`register_specs` 改为风险等级只升不降（降级返回 `FormaError::CapabilityDenied` 或忽略并记录审计告警，按冻结契约选定单一明确行为）。
- [ ] **P0-3**：将 `live.rs` 同步读写与 `poll_once` 拆离 UI 主线程（I/O 线程 + 有界通道，UI 单帧预算上限 ≤ 2ms）；为 `body_str.lines()` 批处理加硬条数上限（如 16）。
- [ ] **P0-3**：`http.rs:76-81` 将 `length: usize` 改为 `Option<usize>`，严拒首个为 `0` 后跟非 `0` 的重复 `Content-Length` 头。
- [ ] **P0-3**：Unix socket 创建使用目录 `0700`、`O_NOFOLLOW` / 拒绝符号链接，并在 `Drop` 中校验 `(dev, ino)` 匹配后才 unlink。
- [ ] **P0-7a**：修正 `audit.rs` 中虚报的 `EI-05`/`EI-07` `implemented` 状态与证据描述（与真实实现对齐，不留虚假声明）。**（Wave 21 对账：`crates/forma-ax/src/audit.rs` 中 `EI_STATUS_TABLE` 的 `EI-05`/`EI-07` 状态位翻转已刻意延期，待人类就 `ADR-025` / `tests/parity/tests/v1_contract_freeze.rs` 作出决策。）**

### 4.3 B2 任务清单（`forma-kernel` + `forma-runtime` + `forma-runtime-ts`）
- [ ] **P0-5**：修复 `reactive.rs:608,1145-1186` `Owner::dispose()` 自释放 panic（计算中标记延迟释放，出栈后回收 `core.free_slot(key)` 并清空 `env_slots`）；补行为测试验证零 panic、槽位完全回收。
- [ ] **P0-2b**：`hitl.rs:30-35` 移除 `HitlApprovalProof` 的 `Clone`，绑定 `ledger_id`、`params_digest` 与过期时间戳（TTL），统一单一 `HitlLedger` 实例并淘汰危险的 `LedgerSwapGuard` 路径。
- [ ] **P0-2c**：`command.rs:171-180` 阻止破坏性命令走无台账 `invoke`（统一走 `invoke_with_ledger`；非测试调用缺台账直接返回 `FormaError::HitlApprovalRequired`）。
- [ ] **P0-2d**：删除 `forma-runtime-ts/src/bridge.rs:451-462,868-875` JS 侧直签 `InputSource::Human` 的伪造能力（`confirmApproval` 拒绝或转为仅排队等待宿主硬件事件确认）。

### 4.4 B3 任务清单（FFI UB、OHOS N-API 与能力诚实化）
- [ ] **P0-4a**：Android 补全 `buffer.format`/步长校验与 `acquire/release` 配对修复。
- [ ] **P0-4b**：`examples/android-e2e/src/host.rs` 全量 FFI 导出函数包裹 `std::panic::catch_unwind`，杜绝跨边界 unwind。
- [ ] **P0-4c**：OHOS `mmap` 偏移参数统一改为 `i64` / `libc::off_t`。
- [ ] **P0-4d**：修复 Linux `wayland_ffi` 在 musl 目标上的结构体/类型 ABI 匹配。
- [ ] **P0-4e**：`FbdevDevice` / `DumbBuffer` 增加 `map_len <= isize::MAX` 与溢出校验后再建切片。
- [ ] **P0-4f**：macOS `show_rgba` 按源/目标 `bytesPerRow` 逐行拷贝，修复对齐缓冲越界与撕裂。
- [ ] **P0-6d**：`bindings/forma-ohos-napi/src/lib.rs` 补齐 `closeSession`、接通 `tick`/`render` 周期、消除硬编码 `DEFAULT_ROUTES` 并加释放回归测试。
- [ ] **P0-7b**：下调 Wayland / GTK4 / Win32 / macOS 四个后端的 `PlatformCapabilities` 至真实已验证集合，并在文档/单测中锁定诚实能力表。

### 4.5 B4 任务清单（GPU 文本、IR v2 与 UniFFI 句柄）
- [ ] **P0-4g**：修复 `gpu_window.rs:1071-1081` 无头 Apple 环境下伪造 `0xDEAD` 指针崩溃的问题（以安全空指针或能力拒绝路径验证，不再解引用魔数地址）。
- [ ] **P0-6a**：接通 `gpu_window.rs:588` `register_font_bytes` 调用链，使 `SceneDirect` 窗口 GPU 管线真实绘制 `GlyphRun` 文本；补充断言像素非空白的测试。
- [ ] **P0-6b**：修复 `ir.rs:2070-2081,2975-3330` 静默丢弃的 13 个 `Modifier` 字段与错误事件映射（`DoubleClick`/`LongPress`/`HoverEnter`/`HoverLeave`/`Drag`/`Focus`/`Blur` 独立映射或按规范显式报错）。**（Wave 21 对账：`ir.rs` 接线已具备 `FrameEngine` 存储的 `FoldedNode` 字段，并对尚无 `FrameEngine` 存储的字段暴露 `unapplied_modifiers()` 诊断；完整引擎侧存储延期至 Stage 2/3。）**
- [ ] **P0-6c**：修复 `bindings/forma-uniffi/src/session.rs:961-965` 的 `CommandNodeId` 与打包 `NodeId` 混淆，建立权威映射并在 `on_drag`/`on_overlay_closed` 传递一致句柄。

### 4.6 B5 任务清单（CLI、配方、A2UI 校验器与 CI）
- [ ] **P0-8a**：对齐 `attach.rs:724-756`、`audit.rs:150-167`、`test_cmd.rs:444-455`、`inspect.rs:240-245`、`dev.rs:290-349` 与 `forma-ax` 实际 RPC 方法与信封结构（热重载暂未接通前明确报错而非假成功，或接入真实端点）。
- [ ] **P0-8b**：修复全部 8 份 `recipes/*/behavior_test.rs`，验证逐一弹射并编译测试通过。
- [ ] **P0-7c**：加固 `apps/forma-inspect/src/ui/log_pane.rs:44-102`，实现递归节点与属性白名单检查、拒绝 `<script`/`<iframe`、非法节点绝不计入 `accepted_nodes`。
- [ ] **P0-8c**：更新 `.github/workflows/ci.yml`：补齐 iOS/OHOS 交叉检查目标；纳入 5 个独立 `[workspace]` manifest 与 `packages/forma-ts` 校验；区分 GPU 测试 `skipped` 与 `passed`。
- [ ] **P0-8d**：修复 `tests/e2e/e2e.mjs` 调用已删导出的问题，确保真跑当前导出 API。

---

## 5. Wave 21C：P1 修复与低风险瘦身（3 路互斥并行）

### 5.1 文件所有权矩阵

| 子包 | 独占修改路径 | 覆盖问题 |
| --- | --- | --- |
| **C1** | `crates/forma-cli/src/arch_lint.rs`, `crates/forma-platform/Cargo.toml`（仅解除逆向依赖部分，协调 Orchestrator）, `crates/forma-runtime/src/{host,compute,engine/**}.rs`, `crates/forma-layout/src/**`, `crates/forma-ax/src/{compact,journal}.rs` | DAG/arch-lint 4 漏洞、`UnifiedHostLoop` 忙睡、`create_node` 守卫、`unmount_subtree`、`ComputePool`、`round_layout_scaled`/`Display::None`/NaN/`child_cursor`、`compact.rs` `O(n²)`、`AuditJournal`、`VsyncScheduler` 去重 |
| **C2** | `crates/forma-render/src/**`, `crates/forma-text/src/**`, `crates/forma-rust-dsl/src/widgets/auto_form.rs`, `crates/forma-runtime-ts/src/bridge.rs`（QuickJS 限额）, 对应 syntax 模块 | GPU swapchain/`upload_tex`/`Blob`/Dual-Kawase/CPU-GPU alpha、`StripRenderer` `GlyphRun`+`blend_px`、`IconRegistry` 缓存、`forma-text` >55% 死代码与 3x span 合并、`forma-syntax` panic/空行重置、`auto_form.rs:106`、QuickJS 内存/中断/`try_borrow_mut` |
| **C3** | `crates/forma-platform/src/{linux,win32,macos,android,harmonyos}/**`, `docs/**`（矛盾修复、清理 `/Users/<user>/`）, `packages/forma-ts/package.json`, `.gitignore`, `.github/workflows/**`（pin SHA） | 六端 P1 资源/事件修复、MSRV 与 `MPL-2.0` 披露、12 处文档矛盾、`INSTANCE.md` 与 34 行 `/Users/<user>/` 清理、P3 卫生项、`thread::sleep` 确定性化（优先高抖动用例） |

### 5.2 C1 / C2 / C3 关键任务检查项
- **C1**：
  - [ ] 封堵 `arch_lint.rs` 4 处漏洞并扫描 5 个独立 workspace。
  - [ ] 解耦 `forma-platform -> forma-runtime` 依赖或提请阶段性接口下沉。
  - [ ] 补齐 `create_node` P3–P7 写守卫；修复 `unmount_subtree` 泄漏与 `O(N²)`；加固 `ComputePool` worker panic 恢复与 epoch 序。
  - [ ] 修复 `round_layout_scaled` 1px 接缝、`Display::None` 残留、NaN/负尺寸与 `child_cursor` `O(N²)`。
  - [ ] 将 `compact.rs::render_diff` 降为线性归并；修复 `AuditJournal` `seq` 续接与 `GENESIS_HASH` 链式校验；合并重复 `VsyncScheduler`。
- **C2**：
  - [ ] 修复 GPU swapchain 脏帧、`upload_tex` 缓存、`Image::Blob` 缓存键、Dual-Kawase 双重混合与 CPU/GPU alpha 一致性；修复 macOS resize。
  - [ ] 修复 `StripRenderer` 跳过 `GlyphRun` 与 `blend_px` 错误。
  - [ ] 修复 `forma-syntax` 越界 panic 与空行重置；清理 `forma-text` >55% 死代码并统一 span 结构体。
  - [ ] 修复 `auto_form.rs:106` 破坏性提交按钮反转逻辑（未匹配确认短语时必须 `disabled = true`）。
  - [ ] 为 QuickJS 配置 `set_memory_limit`、`set_max_stack_size`、`set_interrupt_handler`，并将回调内 `borrow_mut()` 全部改为 `try_borrow_mut()`。
- **C3**：
  - [ ] 逐端修复 Wayland `memfd`/ID 泄漏与阻塞 `recv()`、Linux `O_CLOEXEC`/DRM `wait_vblank`、Win32 `class_registered`/`OFN_NOCHANGEDIR`/剪贴板守卫、macOS `MENU_TABLE`/路由/`RefCell`、Android `detachLooper`/`preDispatchEvent`、OHOS `wait_fence_fd` 与吞错。
  - [ ] 修正 MSRV 声明（`1.92` → 实测最低 `1.96`）并在合规文档中披露 `uniffi` 的 9 个 `MPL-2.0` 传递依赖。
  - [ ] 修复 12 处文档矛盾、清理 `docs/project/INSTANCE.md` 与全仓 34 行 `/Users/<user>/` 个人绝对路径（仅限获批范围）；修复 `forma-ts` 仓库 URL、`.gitignore` `.well-known` 矛盾与 CI `@master` pin。
  - [ ] 治理 20 处 `thread::sleep` 测试，改为条件变量/确定性时钟推进。

---

## 6. Wave 21D：只读终审与收口

- **执行者**：独立只读 Reviewer + Orchestrator
- **检查清单**：
  - [ ] 逐条核销 [2026-12-29 审查报告](../../research/FORMAUI-CRITICAL-ARCHITECTURE-REVIEW-2026-12-29.md) P0-1 ~ P0-8，确认每项均有对应红转绿测试证据。
  - [ ] 复核 `tests/parity/tests/v1_contract_freeze.rs`（`ADR-025`）未被未授权改动。
  - [ ] 复核零新增 `unwrap`/`expect`（生产代码）、零未批准 `unsafe`、零个人绝对路径（如 `/Users/<user>/`）。
  - [ ] 统计净 LOC 变化（区分 prod vs test）及剩余未闭环 P1/P2/P3 台账。

---

## 7. 挂起的 Stage-3 破坏性重构（待人类决策，Wave 21 严禁偷跑）

以下事项涉及公共 API 破坏、外依引入、仓库边界重组或协议取舍，**必须先获人类书面批准与对应 ADR 变更**：

1. **`ADR-025` v1.0 冻结契约重审**：决定是否解冻以清理冗余/借用生命周期 API 及历史包袱（含 `crates/forma-ax/src/audit.rs` 中 `EI-05`/`EI-07` 的 `EI_STATUS_TABLE` 状态翻转，因 `tests/parity/tests/v1_contract_freeze.rs` 锁定为 `EiState::Implemented` 而延期）。
2. **`forma-rust-dsl` v1 41 字段兼容轨移除**（预计净减 `8,000–11,000` prod LOC）。
3. **`UnifiedHostLoop` 彻底替换旧宿主循环**（统一桌面/移动/Web/测试驱动入口）。
4. **DRM/fbdev 独立抽离 + Wayland 后端替换**（评估是否引入成熟 `wayland-client` 外依并登记 `DEPENDENCY-REGISTRY.md`）。
5. **`forma-uniffi` `MPL-2.0` 工作区隔离**（与 Apache/MIT 核心发布 workspace 物理隔离并建立三端对拍矩阵）。
6. **A2UI 1.0 `genui.rs` 决策**：实装完整递归默认拒绝编译器，或从 `ADR-024`/文档/`audit.rs` 正式撤回。
7. **`FUIC v2` 剩余 `FoldedNode` 字段的 `FrameEngine` 存储**：当前 `ir.rs` 仅接线已有引擎存储的字段并通过 `unapplied_modifiers()` 暴露未应用字段诊断；是否及如何扩充引擎存储延期至 Stage 2/3 决定。

---

## 8. 验收门禁命令（Acceptance Gates）

Wave 21 收口前必须在 macOS 与 Linux（podman）环境逐项通过：

```bash
# 1. 主门禁（格式 / Clippy -D warnings / 全量测试 / 基础检查）
bash scripts/gate.sh

# 2. 架构边界与 IR 一致性
cargo run -q -p forma-cli -- arch-lint
cargo run -q -p forma-cli -- codegen-ir --check

# 3. 5 个独立 workspace manifest（不再允许对 CI 隐形）
for manifest in \
  apps/forma-inspect/Cargo.toml \
  apps/forma-hmi-twin/Cargo.toml \
  bindings/forma-ohos-napi/Cargo.toml \
  examples/forma-embedded-mcu/Cargo.toml \
  examples/forma-embedded-rpi/Cargo.toml; do
  cargo check --manifest-path "$manifest" --all-targets
done

# 4. JS/TS 包与 E2E（修复导出后）
(cd packages/forma-ts && npm test)
node tests/e2e/e2e.mjs

# 5. 个人绝对路径清零检查（新增及治理后目标文档均须为空）
test -z "$(git grep -nE '/Users/[^/<>]+/' docs/research/FORMAUI-CRITICAL-ARCHITECTURE-REVIEW-2026-12-29.md docs/superpowers/plans/2026-12-29-wave-21-p0-remediation-and-slimming.md)"
```

> 附加要求：内核 `no_std` 构建（`cargo build -p forma-kernel --no-default-features`）、GPU 检查（`cargo check -p forma-render --features gpu`）与 `wasm32-unknown-unknown` 交叉构建亦须随 `ci.yml` 保持全绿。

---

## 9. Wave 22 战略决策与实测发现（2026-12-29 锁定）

以下 5 项决策已由用户通过对话（`2026-12-29`）正式锁定，作为 **Wave 22** 的执行基准：

- **A1**：顺延 `ADR-025` `v1.0` 冻结至阶段三收口后（允许打破双轨、诚实校准 `EI-05`/`EI-07` 并补齐 `FrameEngine` 存储字段）。
- **A2**：保持 8 端同步演进（继续在全平台并行补齐能力与测试）。
- **A3**：放弃手写 2k 行无输入 `wayland.rs`，登记并引入 `wayland-client`（纯 Rust Wayland 路线，彻底脱钩 GTK4 215MB RSS）。
- **A4**：在 `forma-ax` 重建精简递归默认拒绝的 `genui.rs`（~400 LOC，复用 `forma-inspect` 已加固规则 + 接入 `HitlLedger`），兑现 A2UI 1.0 卖点。
- **A5**：物理隔离 `bindings/forma-uniffi` 出根 `Cargo.toml` 默认工作区（保留独立 CI 任务 + 明确 `MPL-2.0` NOTICE），保持核心仓纯 `MIT OR Apache-2.0`。

### Wave 21 实测 6 环境验证发现

- `tests/e2e/e2e.mjs` 缺少 `Emulation.setDeviceMetricsOverride(1280, 900)`，导致 headless Chrome 默认 `756x469` 裁切 `1120x700` Workbench 画布（`wb:theme` 位于 `801, 23`）——**已在本次补丁中修复**。
- `scripts/check-android.sh` 失败，原因系 `rquickjs-sys 0.9.0` 未随包携带预生成的 `aarch64-linux-android.rs` 绑定——**已登记跟踪至 Wave 22 修复**。
