# SPEC-V5-02: HarmonyOS C-ABI v3、`OH_Vulkan` `SceneDirect` 与跨端安全边界

> **状态**：Draft · **日期**：2026-12-31 · **波次**：Wave 43（`P1-1`）  
> **代码基线**：`main` `91798d6` / 依赖 Wave 42（`SPEC-V5-01`）  
> **所属 Crate**：`bindings/forma-ohos-napi` · `crates/forma-platform/src/harmonyos/` · `examples/forma-ohos-host/`  
> **追踪审计项**：`FG-12`, `FG-22`, `IC-11`, `IC-12` (OHOS slice), `PC-02/03/04/06/08/10` (OHOS slice), `T4-RISK-04`, 基线 `FG-10`  
> **关联文档**：[TASK-CHARTER.md](./TASK-CHARTER.md) · [ADR-018](../../adr/ADR-018-RADICAL-REFACTOR-AND-BOUNDARY-CONSOLIDATION.md)

---

## 1. 现状审计（Grounded at `91798d6`）

- `FORMA_OHOS_ABI_VERSION` 冻结在 **`2`**（`bindings/forma-ohos-napi/src/capi.rs:26`），全部扩展能力被标记 `NEEDS-ABI-V3`：`ArkUI_NodeContentHandle` 挂载（`harmonyos/ffi.rs:1866-1882`）、ArkTS `Pc2In1`/`ContrastMode::High` 转发（`bindings/forma-ohos-napi/src/lib.rs:350`）、无障碍扩展字段 `live_region`/`relations`/`agent_actions`/states bits `0..=13` 与 IME 字段（`harmonyos/ime_a11y.rs:352`）。
- `probe_vulkan_ohos_surface` 存在于 `harmonyos/ffi.rs`，但 `HarmonyosSurface::present_frame`（`harmonyos/surface.rs:694-699,735-741`）无条件拒绝 `PresentFrame::SceneDirect` 并强制 `NativeWindowCpu`（基线 `FG-10` 仍 `OPEN`）。
- `bindings/forma-ohos-napi` 使用 `panic = "abort"` + `discard-eh.lds`，使 `capi.rs` 中的 `catch_unwind` 沦为死保护（`T4-RISK-04`）。
- `HarmonyOS-PC` 缺 `window.createWindow` 原生多窗口创建接口，且与 `HarmonyOS-Mobile` 已实现代码分流（`pc_ffi.rs`, `desktop_2in1.rs`, `hybrid.rs`），需在 ABI v3 中固化双形态契约。

---

## 2. 核心架构与 ABI v3 契约

1. **`FORMA_OHOS_ABI_VERSION = 3`**：保持 `extern "C"` 版本握手向后拒绝旧宿主（启动校验 `abi_version == 3`，不匹配返回明确错误码 `FORMA_OHOS_ERR_ABI_MISMATCH = -10`）。
2. **新增导出 C-API 结构体与函数（`bindings/forma-ohos-napi/src/capi.rs`）**：
   - `FormaOhosFormFactor`（`Mobile = 0`, `Pc2In1 = 1`）与 `FormaOhosAppearance`（`light/dark`, `contrast_mode: u32`）；
   - `forma_ohos_session_set_appearance(session, appearance) -> i32`；
   - `forma_ohos_session_get_ax_snapshot_v3(session, out_ptr, out_len) -> i32`（输出含 `live_region`、`relations`、`agent_actions` 与 `states` bits `0..=13` 的紧凑 wire/JSON 负载，替代仅计数的 `forma_ohos_session_ax_count`）；
   - `forma_ohos_session_ime_commit_v3(session, utf8_ptr, utf8_len, cursor, composing_start, composing_end) -> i32`；
   - `forma_ohos_node_content_mount/sync/unmount` 函数指针表注册（为 Wave 44 提供真 `ArkUI_NodeContentHandle` 跨边界入口）。
3. **Panic 安全边界**：方案二选一并在 `docs/adr/` 记录简短决策注记：去掉 `panic = "abort"` / `discard-eh.lds` 使 `catch_unwind` 真实生效，**或**保留 `panic = "abort"` 但显式移除无效 `catch_unwind` 并对全部 C-API 入口建立无 panic 静态/测试证明（`Result -> i32` 错误码）。默认推荐启用可展开 unwind（若包体仍 `<= 2,500,000 B`）以保障 ArkTS 宿主不因单帧异常崩溃。
4. **`OH_Vulkan` `SceneDirect` 接通**：`HarmonyosSurface::present_frame` 依据真实 `probe_vulkan_ohos_surface` 探测结果决定 `PresentFrame::SceneDirect`（支持 Vulkan swapchain 时直呈，仅探测失败或上下文丢失时显式回退 `NativeWindowCpu` 并记录退级原因）。

---

## 3. 规范性需求（Normative Requirements）

- **SPEC-V5-02-R1（ABI v3 冻结升级）**：`FORMA_OHOS_ABI_VERSION` MUST 升为 `3`，并导出 `NodeContent` 回调槽、`Pc2In1`/`ContrastMode::High` 转发、丰富无障碍快照 v3 与 IME 预编辑/选区字段；`EntryAbility.ets` 与 `forma_xcomponent_napi.cpp` MUST 完成对等握手与字段转发。
- **SPEC-V5-02-R2（`SceneDirect` 探测驱动通路与诚实边界）**：`HarmonyosSurface::present_frame` MUST NOT 无条件拒绝 `PresentFrame::SceneDirect`；跨平台状态机 `HarmonySurfaceAdapter::dispatch_scene_direct_with` 与 OHOS `surface.rs` 注入/探测钩子 MUST 在探测到可用 `VK_OHOS_SURFACE` 且就绪 presenter 时走 `SceneDirect` 管线（零 CPU 回拷），在探测失败或上下文丢失时显式回退 `NativeWindowCpu` 并记录退级原因；在 `forma-render` 补齐 `GpuSurfaceSource::OhosNativeWindow` `wgpu` swapchain（`crates/forma-render/src/gpu_window.rs:1070-1076`）且 `bindings/forma-ohos-napi` 脱离 `features = ["cpu"]` 之前（`PENDING-HARDWARE-OHOS`），生产默认 `present_vulkan_scene_direct` MUST 诚实返回 `FormaError::CapabilityDenied` 并回退 `NativeWindowCpu`，禁止伪造 `Ok`。
- **SPEC-V5-02-R3（真实异常隔离）**：`bindings/forma-ohos-napi` MUST NOT 存在被 `panic="abort"`/`discard-eh.lds` 静音的假 `catch_unwind`；若开启 `unwind`，包体 stripped `.so` 仍 MUST `<= 2,500,000 B`。
- **SPEC-V5-02-R4（`HarmonyOS-PC` 多窗口契约）**：`HarmonyOS-PC` MUST 在 `EntryAbility.ets` / `desktop_2in1.rs` 暴露 `window.createWindow` 多窗口创建与销毁句柄，同时在 `Mobile` 形态显式拒绝 PC 专属多窗口与 UDMF 越界调用。

---

## 4. 可证伪机检验收标准（Acceptance Criteria）

- **SPEC-V5-02-AC1**：`cargo test --manifest-path bindings/forma-ohos-napi/Cargo.toml` 断言 `forma_ohos_abi_version() == 3` 且旧版本 `2` 握手被拒；`! rg -n 'NEEDS-ABI-V3' crates/forma-platform/src/harmonyos/ bindings/forma-ohos-napi/` 退出 `0`（仅允许注释说明历史变更）。
- **SPEC-V5-02-AC2**：`forma_ohos_session_get_ax_snapshot_v3` 契约测试验证 `live_region`、`relations`、`agent_actions` 与 `states` bits `0..=13` 完整往返零丢失。
- **SPEC-V5-02-AC3**：*探测驱动分发已验证*（`cargo test -p forma-platform harmonyos` 断言 `HarmonySurfaceAdapter::dispatch_scene_direct_with` 在探测成功时零 CPU 回拷返回 `Ok`、在探测失败或上下文丢失时诚实回退 `NativeWindowCpu` 并重置规划器；OHOS `surface.rs` 钩子测试随 `aarch64-unknown-linux-ohos --tests` 编译校验并在真机/HAP 运行）；*`OhosNativeWindow` `wgpu` swapchain 待完成*（`PENDING-HARDWARE-OHOS`：`crates/forma-render/src/gpu_window.rs:1070-1076` 尚未实现 `OhosNativeWindow` surface bridge，`bindings/forma-ohos-napi` 当前构建为 `features = ["cpu"]`）。
- **SPEC-V5-02-AC4**：若保留 `catch_unwind`，`bindings/forma-ohos-napi/Cargo.toml` 不含 `panic = "abort"` 且注入 panic 跨 C-API 边界测试返回错误码而不 abort；`libforma_ohos_napi.so` stripped 体积 `<= 2,500,000 B`。
- **SPEC-V5-02-AC5**：`HarmonyOS-PC` 多窗口创建/关闭单测与 `Mobile` 拒绝对照测试通过；`EntryAbility.ets` 含 `window.createWindow` 调用。
- **SPEC-V5-02-AC6**：交叉编译 `aarch64-unknown-linux-ohos` 与 `cargo test --workspace` 退出 `0`。
