# SPEC-V4-01: CI 反假绿门禁、GPU 设备丢失恢复与内核调度基座止血

> **状态**：Draft · **日期**：2026-12-30 · **波次**：Wave 36（`P0-1`, `P0-2`, `P0-3`）  
> **代码基线**：`HEAD` `44aef71`  
> **所属 Crate**：`forma-kernel`（L0）· `forma-render`（L1）· `forma-runtime`（L3）· `forma-platform`（L3）· `bindings/forma-ohos-napi` · `packages/forma-ts` · `.github/workflows/`  
> **追踪审计项**：`FG-04`, `FG-05`, `FG-06`, `FG-08`, `FG-09`, `FG-10`, `FG-11`, `FG-12`, `FG-13`, `FG-15`, `FG-16`, `FG-17`, `FG-18`, `FG-19`, `FG-23`, `FG-24`, `FG-25`, `FG-26`, `FG-27`, `PC-01`, `PC-11`  
> **关联文档**：[TASK-CHARTER.md](./TASK-CHARTER.md) · [ADR-011](../../adr/ADR-011-GPU-BACKEND-WGPU-VELLO.md) · [ADR-017](../../adr/ADR-017-CODE-IS-A-LIABILITY.md) · [ADR-018](../../adr/ADR-018-RADICAL-REFACTOR-AND-BOUNDARY-CONSOLIDATION.md)

---

## 1. 现状审计（Grounded Current-State Audit）

| 缺陷域 | 精确文件与行号 | 实证问题（来自 `.audit/`） |
| --- | --- | --- |
| GPU 测试静默跳过 | `crates/forma-render/src/gpu.rs:1062-1065`（共 12 处）与 `gpu_window.rs`（2 处） | 无 GPU 适配器时打印 `SKIPPED (no GPU adapter)` 并静默 `return ()` 假通过 |
| macOS 单测静默跳过 | `crates/forma-platform/src/macos/surface.rs:1236-1240,1344,1558,1599-1607,1709`, `ffi.rs:1657`, `bridge.rs:679` | 7 个平台单测在工作线程遇到 `MainThreadMarker::new() == None` 时静默返回 |
| 剪贴板假测试 mock | `crates/forma-platform/src/macos/bridge.rs:344-366`, `crates/forma-platform/src/win32/bridge.rs:452-474` | `#[cfg(test)]` 下以内存 `Mutex` `test_clipboard` 替换真实 `NSPasteboard` / `OpenClipboard` |
| CI 跳过与定时伪装 | `.github/workflows/ci.yml:91-95,133-140,146-149`, `.github/workflows/e2e-cron.yml:10-15`, `scripts/check-android.sh:15-24` | Windows 跳 GPU job；Linux 未测 `gtk-ffi`；PR 的 `wasm32` 仅 `cargo build`；Web CDP E2E 仅每日 cron；`check-android.sh` 无 NDK 静默 `exit 0`；`--matrix-dlp` 未接 CI |
| GPU 能力探测硬编码 | `crates/forma-platform/src/win32/surface.rs:652-662`, `macos/surface.rs:990-1002`, `android/surface.rs:368-378`, `ios/surface.rs:444-447` | 硬编码 `gpu_available: true, compositor_materials: true`（iOS 仅查窗口打开态），令 `ladder::decide` 沦为永真判断 |
| 零设备丢失恢复 | `crates/forma-render/src/gpu_window.rs:753-781` | 全仓零 `set_device_lost_callback` / `on_uncaptured_error` / `webglcontextlost`；`Outdated`/`Lost` 仅重试一次 `surface.configure` 而不重建 `Device`/`Queue`/`Renderer` |
| OHOS NAPI 空特性与泄漏 | `bindings/forma-ohos-napi/Cargo.toml:31`, `bindings/forma-ohos-napi/src/capi.rs`, `crates/forma-platform/src/harmonyos/ffi.rs:272-283` | `ohos-napi = []` 为空 feature；`capi.rs` 无 ABI 版本握手符号；`FlushBuffer` 失败分支漏调 `AbortBuffer`；`probe_vulkan_ohos_surface` 恒返回 `Err`（Vulkan 实机探测见 `SPEC-V4-03`） |
| `Owner` 泄漏与栈溢出 | `crates/forma-kernel/src/reactive.rs:431,978` | `Owner` 无 `Drop`；`mark_check_downstream` 无深度上限递归且逐节点克隆 `subs`；`flush_undo` `O(U^2)`；`detach_deps` `O(degree^2)`；`packages/forma-ts/src/forma.js:1011` `flushRx` `O(N*R)` |
| `wasm32` 线程池失活与假耗时 | `crates/forma-runtime/src/compute.rs:193-208`, `crates/forma-runtime/src/host.rs:208-216` | `ComputePool::new` 静默吞掉 `spawn` 失败导致队列永久挂起；`UnifiedHostLoop::step_once` 恒传 `elapsed_in_frame_ns=0` |
| 桌面/鸿蒙缺原生 VSync | `crates/forma-platform/src/win32/surface.rs:590-615`, `macos/surface.rs:750-765`, `harmonyos/surface.rs:520-535` | 零 `DwmFlush`/`IDXGISwapChain` WaitableObject、`CVDisplayLink`/`CADisplayLink`、`OH_NativeVSync_RequestFrame` 接线 |

---

## 2. 破坏性变更与删除清单（ADR-017）

| 删除 / 替换目标 | 位置 | 替代方案 |
| --- | --- | --- |
| `eprintln!("SKIPPED (no GPU adapter)")` 静默早退 | `crates/forma-render/src/gpu.rs`, `gpu_window.rs` | CI 强制可用软件或硬件适配器（WARP/Lavapipe/Metal）；缺失直接 `panic!` |
| `let Some(_mtm) = MainThreadMarker::new() else { return; }` | `crates/forma-platform/src/macos/{surface,ffi,bridge}.rs` | 主线程测试 harness（`dispatch` 到主队列或显式 `#[test]` 线程配置）并强制执行断言 |
| `#[cfg(test)]` 内存 `test_clipboard` 分支 | `crates/forma-platform/src/{macos,win32}/bridge.rs` | 拆分纯解析逻辑单测 + 独立进程级真实 OS 剪贴板集成测试 |
| `gpu_available: true` / `compositor_materials: true` 硬编码 | `win32/macos/android/ios` `surface.rs` | 统一调用真实 `probe_gpu_capabilities()` 返回 `GpuProbeResult` |
| 空 feature `ohos-napi = []` | `bindings/forma-ohos-napi/Cargo.toml:31` | 正确转发 `napi-ohos` / `napi-derive-ohos` 或删除伪 feature 声明 |
| 递归 `mark_check_downstream` 与 `Vec::iter().any()` | `crates/forma-kernel/src/reactive.rs:431,978` | 显式迭代工作栈 + `undo_seen` 索引集合 / 侵入式 O(1) 边卸载 |
| 假零帧耗时 `elapsed_in_frame_ns = 0` | `crates/forma-runtime/src/host.rs:212` | 单调时钟实测本帧消耗纳秒 |

---

## 3. 核心架构与精确 API 契约

### 3.1 真实 GPU 能力探测与设备丢失恢复（`crates/forma-render/src/gpu_window.rs`）

```rust
/// 真实 GPU 适配器探测结果（SPEC-V4-01-R2）。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct GpuProbeResult {
    /// 是否实际成功枚举到满足特征的硬件或软件适配器。
    pub adapter_available: bool,
    /// 是否为软件光栅适配器（如 WARP / Lavapipe）。
    pub is_software_adapter: bool,
    /// 合成器材质（模糊/半透明）是否受支持。
    pub compositor_materials: bool,
}

/// GPU 设备生命周期与重建状态机（SPEC-V4-01-R2）。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum DeviceRecoveryState {
    Healthy,
    SurfaceLost,
    DeviceLost { reason_code: u8 },
    Recovered { generation: u64 },
    FailedFallbackCpu,
}
```
- `GpuWindowBackend` 注册 `device.on_uncaptured_error` 与 `device.set_device_lost_callback`，触发 `AtomicBool`/`AtomicU8` 标志（零跨线程锁）。
- `recover_device_and_surface(&mut self) -> Result<DeviceRecoveryState, FormaError>` 完整重建 `wgpu::Device`、`wgpu::Queue`、`vello::Renderer` 与 `wgpu::Surface`，递增 `generation`。
- Web 端 `crates/forma-platform/src/web/canvas.rs` 增加 `webglcontextlost` / `webglcontextrestored` 事件监听钩子并暴露至上层恢复回调。

### 3.2 OHOS C-API ABI 版本握手与资源回收（`bindings/forma-ohos-napi/src/capi.rs`）

```rust
/// 导出稳定 ABI 版本号（供 dlopen/dlsym 启动握手，SPEC-V4-01-R2）。
#[unsafe(no_mangle)]
pub extern "C" fn forma_ohos_abi_version() -> u32 {
    FORMA_OHOS_ABI_VERSION // 初始值为 1
}
```
- `crates/forma-platform/src/harmonyos/surface.rs` 中凡 `OH_NativeWindow_NativeWindowFlushBuffer` 失败分支 MUST 调用 `OH_NativeWindow_NativeWindowAbortBuffer` 归还缓冲，避免缓冲池耗尽死锁。

### 3.3 `Owner::drop` 与无栈溢出响应式图（`crates/forma-kernel/src/reactive.rs`）

- 为 `Owner` 实现 `Drop`：若未显式调用 `.dispose()`，自动执行等价幂等清理并递减 `active_owner_count()` 与 `active_slot_count()` 诊断计数器（`#[cfg(any(test, feature = "diagnostics"))]`）。
- `ReactiveGraph::mark_check_downstream` 改为 `Vec<NodeRef>` 显式栈遍历 + visited 去重，严禁无界递归和逐节点 `subs.clone()`。
- `flush_undo` 改用幂等标记位（按 `flush_epoch: u32` 数组标记 `O(1)` 判定重复），`detach_deps`/`detach_all_edges` 改为 `swap_remove` 或反向索引，消除 `O(U^2)`/`O(degree^2)`；`packages/forma-ts/src/forma.js` `flushRx` 改为脏节点队列 `dirtyQueue`（仅处理本轮脏节点）。

### 3.4 `ComputePool` `wasm32` 与原生 `VsyncDriver`（`crates/forma-runtime/src/{compute,host}.rs`）

- `ComputePool::new` 在 `wasm32`（无 `atomics`/Worker 环境）不再静默吞掉 `spawn` 失败，改返回显式 `Err(FormaError::CapabilityDenied("wasm-threads-unavailable"))` 或在 `try_submit` 拒绝并附带诊断码。
- `UnifiedHostLoop::step_once` 以注入的 `MonotonicClock` 测量 `elapsed_in_frame_ns = frame_end_ns.saturating_sub(frame_start_ns)`（确保实测耗时 `> 0` 或真实计测），严禁传常量 `0`。
- 新增统一 `VsyncDriver` trait（`poll_tick_ns(&mut self) -> Option<u64>`、`target_refresh_hz(&self) -> f32`、`request_next_tick(&mut self)`），分别在：
  - `win32/surface.rs` 接 `DwmFlush` / DXGI waitable object；
  - `macos/surface.rs` 接 `CVDisplayLink`（或 macOS 14+ `CADisplayLink`）；
  - `harmonyos/surface.rs` 接 `OH_NativeVSync_RequestFrame` 绑定（无真机 SDK 时通过抽象 FFI 函数表供宿主注入与单测校验）。

---

## 4. 规范性需求（Normative Requirements）

- **SPEC-V4-01-R1（反假绿测试与 CI）**：仓库生产与测试代码 MUST NOT 包含静默跳过 GPU 测试的 `SKIPPED (no GPU adapter)`、macOS `MainThreadMarker::new() else { return; }` 早退，以及 `#[cfg(test)]` 内存假剪贴板替换真实 FFI；`.github/workflows/ci.yml` MUST 在 PR 阻塞门禁中执行 Windows/Linux/macOS GPU 测试（无硬卡时使用 WARP/Lavapipe）、Linux `gtk-ffi` 编译与单测、Web Chrome CDP 冒烟与 `forma test --matrix-dlp`，且 `ci.yml` 零 `continue-on-error`；`scripts/check-android.sh` 在缺失 NDK 时 MUST 以非 0 退出码失败。
- **SPEC-V4-01-R2（GPU 失面重建与探测真实化）**：全 8 端 `supports_scene_direct()` MUST 源自真实 `GpuProbeResult` 而非硬编码 `true`；`GpuWindowBackend` MUST 注册 `on_uncaptured_error` 与 `set_device_lost_callback` 并支持完整 `Device`/`Queue`/`Renderer` 重建；`web/canvas.rs` MUST 注册 `webglcontextlost`/`webglcontextrestored` 监听回调；`bindings/forma-ohos-napi` MUST 移除空 feature `ohos-napi = []`、导出 `forma_ohos_abi_version()`，并在 OHOS `FlushBuffer` 失败分支调用 `AbortBuffer`。
- **SPEC-V4-01-R3（响应式生命周期与并发安全）**：`Owner` MUST 实现幂等 `Drop`；`mark_check_downstream` MUST 使用显式栈消除深链栈溢出风险；`flush_undo`、`detach_deps` 与 `forma.js` `flushRx` MUST 消除二次方扫描；`ComputePool` 在 `wasm32` 无线程环境下 MUST 返回显式错误而非静默吞错队列。
- **SPEC-V4-01-R4（真实帧耗时与原生 VSync）**：`UnifiedHostLoop::step_once` MUST 记录真实单调帧耗时且接入至少一个真实宿主的帧循环；Windows、macOS、`HarmonyOS-PC`、`HarmonyOS-Mobile` MUST 接入原生 VSync 驱动接口并支持 120Hz 节拍计算。

---

## 5. 可证伪机检验收标准（Acceptance Criteria）

- **SPEC-V4-01-AC1**：`! rg -n "SKIPPED \(no GPU adapter\)" crates/` 退出码 `0`（命中 `0`）。
- **SPEC-V4-01-AC2**：`! rg -n "MainThreadMarker::new\(\) else \{ return;" crates/forma-platform/src/macos/` 退出码 `0`（命中 `0`），且 macOS CI 日志显示 7 个原跳过测试全部实际执行 `ok`。
- **SPEC-V4-01-AC3**：`! rg -n "test_clipboard" crates/forma-platform/src/{macos,win32}/bridge.rs` 退出码 `0`；真实剪贴板集成测试通过。
- **SPEC-V4-01-AC4**：`! rg -n "continue-on-error:\s*true" .github/workflows/ci.yml` 退出码 `0`；`ci.yml` 包含 Windows GPU step、`gtk-ffi` step、`forma test --matrix-dlp` step 与 PR 级 Web CDP smoke step；`ANDROID_NDK_HOME=/nonexistent bash scripts/check-android.sh` 退出码 `!= 0`。
- **SPEC-V4-01-AC5**：`! rg -n "gpu_available:\s*true" crates/forma-platform/src/` 退出码 `0`；注入模拟 `DeviceLost` 与 `Outdated` 的单测断言返回 `DeviceRecoveryState::Recovered { generation: 1 }` 且零 panic。
- **SPEC-V4-01-AC6**：`cargo test --manifest-path bindings/forma-ohos-napi/Cargo.toml` 断言 `forma_ohos_abi_version() == 1` 且 `dlsym` 可见；`FlushBuffer` 注入失败单测断言 `abort_buffer_calls == 1`；`bindings/forma-ohos-napi/Cargo.toml` 无空 `ohos-napi = []`。
- **SPEC-V4-01-AC7**：`cargo test -p forma-kernel reactive_100k_chain_does_not_overflow_and_owner_drop_reclaims_all_slots` 通过（100,000 节点链式 `Memo` 零栈溢出，drop 未 dispose 的子 `Owner` 后槽位回落至基线 `0`）。
- **SPEC-V4-01-AC8**：`cargo test -p forma-runtime` 断言 `flush_undo` 在 10,000 不同 Signal 写场景耗时满足线性预期（对比旧版无二次方退化）；`wasm32` `ComputePool::new` / `try_submit` 不再静默丢失任务；`packages/forma-ts` `npm test` 断言 `flushRx` 仅访问脏子图。
- **SPEC-V4-01-AC9**：`UnifiedHostLoop::step_once` 遥测单测断言 `elapsed_in_frame_ns > 0`（注入耗时时钟）；`win32`、`macos`、`harmonyos` VSync 驱动单测断言 `120Hz` 目标周期 `8_333_333 ns` 偏差 `<= 5%`。
- **SPEC-V4-01-AC10**：全仓 `cargo fmt --all --check && cargo clippy --workspace --all-targets --all-features -- -D warnings && cargo test --workspace && cargo run -q -p forma-cli -- arch-lint` 及 Podman Linux 跑通。

---

## 6. 交付产物清单（Deliverables / Artifacts）

| 产物类型 | 精确路径 / 符号 | 说明 |
| --- | --- | --- |
| CI 工作流与脚本 | `.github/workflows/ci.yml`、`scripts/check-android.sh` | 移除跳过与定时盲区，PR 阻塞 GPU/`gtk-ffi`/CDP/`--matrix-dlp` |
| GPU 恢复与探测模块 | `crates/forma-render/src/gpu_window.rs`、`crates/forma-platform/src/web/canvas.rs` | `GpuProbeResult`、`DeviceRecoveryState`、`recover_device_and_surface`、Web context loss 监听 |
| 平台测试与去 mock | `crates/forma-render/src/gpu.rs`、`crates/forma-platform/src/{macos,win32}/{surface,bridge,ffi}.rs` | 清零 `SKIPPED`/`MainThreadMarker` 早退/内存剪贴板 mock |
| OHOS ABI 与缓冲修复 | `bindings/forma-ohos-napi/{Cargo.toml,src/capi.rs}`、`crates/forma-platform/src/harmonyos/surface.rs` | `forma_ohos_abi_version()`、移除空 feature、`AbortBuffer` 回收 |
| 内核与调度基座 | `crates/forma-kernel/src/reactive.rs`、`crates/forma-runtime/src/{host,compute}.rs`、`packages/forma-ts/src/forma.js` | `Owner::drop`、迭代 `mark_check_downstream`、去二次方扫描、真帧耗时、`ComputePool` 止血 |
| 原生 VSync 驱动 | `crates/forma-platform/src/{win32,macos,harmonyos}/surface.rs` | `VsyncDriver` 实现（`DwmFlush`/`CVDisplayLink`/`OH_NativeVSync`） |
| 验收证据产物 | `docs/acceptance/wave-36-gate-log.md`（或 CI Artifacts 日志） | 上述 `AC1..AC10` 命令输出与 0-hit grep 证明 |
