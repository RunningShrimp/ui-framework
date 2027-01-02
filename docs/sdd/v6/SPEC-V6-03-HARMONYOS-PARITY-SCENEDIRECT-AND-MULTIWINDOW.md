# SPEC-V6-03: HarmonyOS 双形态对等、`OH_Vulkan` `SceneDirect` 与多窗口宿主

> **状态**：Draft · **日期**：2026-12-31 · **波次**：Wave 50（`P0-3` / `P2-5`）  
> **代码基线**：`main` `c6825fc` / `dev` `dc62f18`（依赖 `SPEC-V6-01/02` 无新未登记 crate 前置）  
> **所属 Crate / 宿主**：`crates/forma-design` · `crates/forma-render` · `crates/forma-platform/src/harmonyos/` · `crates/forma-cli` · `bindings/forma-ohos-napi` · `examples/forma-ohos-host/` · `.github/workflows/`  
> **追踪审计项**：`P0-3`, `P2-5`（OHOS `panic=unwind` 评估 / ADR）, `FG-08`, `FG-16`, `IC-03`, `PG-01`, `PG-02`, `PG-03`, `PG-13`  
> **关联文档**：[ADR-018](../../adr/ADR-018-RADICAL-REFACTOR-AND-BOUNDARY-CONSOLIDATION.md) · [ADR-025](../../adr/ADR-025-V1-API-STABILITY-CONTRACT.md) · [ADR-026](../../adr/ADR-026-WEB-WASM-SLIM-RUNTIME-AND-FONT-PACK-BUDGET.md) · [SPEC-V5-02](../v5/SPEC-V5-02-HARMONYOS-ABI-V3-AND-SCENEDIRECT.md)

---

## 1. 上下文与基线证据（Grounded at `main c6825fc` / `dev dc62f18`）

第三轮双轨终审（`round3_post_sdd_v5`）显示，非鸿蒙 6 端在 `F1–F5` 全部拉齐 `L2`（`30/30`），而 `HarmonyOS-PC` 与 `HarmonyOS-Mobile` 在 `F1–F5` 全部滞留 `L1` / `L1-FakeGreen`（`F1: L1-FakeGreen`, `F2–F5: L1`, `T1: L1`, `T5: L1`）。工程底座基线：`forma-kernel = 11,693 < 15,000` LOC（零外部依赖、`no_std + alloc`），`11` 个核心 crate，`AGENTS.md = 2,841 <= 3,000` 字符。

关键源码锚点：

- **`FG-08` / `PG-01`（皮肤折叠与外观硬编码）**：
  - `crates/forma-design/src/theme.rs:77`：`ControlSkinSpec::for_platform` 将 `Platform::HarmonyPc | Platform::HarmonyMobile` 折叠进同一变体 `ControlSkinSpec::HarmonyCapsule`，PC 桌面密度与移动端触控胶囊未分立。
  - `examples/forma-ohos-host/entry/src/main/ets/entryability/EntryAbility.ets:114-118`：`syncAppearance` 硬编码 `formaHost.setAppearance(this.isPcFormFactor, dark, 0, false)`（`contrastMode=0`, `reducedMotion=false`）。
  - `EntryAbility.ets:402-403`：折叠屏仅转发 `region.creaseRects[0]`，遗漏三折叠多折痕区域；缺 `onBackPress` 预测性返回转发；无 `display.getAllDisplays` / `densityPixels` 动态 DPI 监听。
- **虚假能力位与输入/IME/A11y 缺口**：
  - `crates/forma-platform/src/harmonyos/framebuffer.rs:34,45`：`capabilities_for_form_factor(HarmonyFormFactor::Pc2In1)` 声明了 `PlatformCapabilities::UDMF_DRAG_DROP` 与 `WINDOW_DECOR`，但 `crates/forma-platform/src/harmonyos/surface.rs:325` 的 `drain_drag_drop_events` 恒为空、`OsShell::start_drag` 恒拒，且 `pc_ffi.rs:283` 的 `set_window_decor_visible` 与 `desktop_2in1.rs:635` 的 `create_window_native` 恒返 `CapabilityDenied`；`Pc2In1` 还漏报 `SAFE_AREA`（即使 `EntryAbility.ets` 已监听 `avoidAreaChange`）。
  - `examples/forma-ohos-host/entry/src/main/cpp/forma_xcomponent_napi.cpp:1219-1229,1956`：`DispatchHoverEventCB` 与 `DispatchAxisEventCB` 已注册回调但仅打日志丢弃；Mobile 仅单点触控（丢 `touchPoints[]`、`pointer_id`、压感）；键盘仅映射 12 个导航键（`key_name=None`）；`bindings/forma-ohos-napi/src/capi.rs` 缺滚轮/剪贴板 `image_rgba`/UDMF 导出。
  - 缺失 `i18n.System.getSystemLocale()`、`OH_InputMethodController` / `@kit.IMEKit`、`OH_ArkUI_AccessibilityProvider` 活体注册；`bindings/forma-ohos-napi/Cargo.toml:23` 的 `default = []` 使 `.so` 缺系统字体、内置 Latin/CJK 与 CJK 分词。
- **`PG-02`（多窗口全局状态瓶颈与 `NodeContent` 空转）**：
  - `examples/forma-ohos-host/entry/src/main/cpp/forma_xcomponent_napi.cpp:156`：仅有单一全局 `HostState g_state`，PC 次级 `XComponent` 窗口无法独立路由表面与生命周期。
  - `forma_xcomponent_napi.cpp:96,267`：`forma_ohos_node_content_register` 已 `dlsym` 加载，但全文件零调用点，真实 `ArkUI_NodeContentHandle*` 挂载未接通（`crates/forma-platform/src/harmonyos/hybrid.rs:292,439`）。
- **`FG-16` / `PG-03` / `IC-03`（`OH_Vulkan` `SceneDirect` 断开与 mock 命名）**：
  - `crates/forma-render/src/gpu_window.rs:1055-1060`：`map_surface_target` 的 `other => Err(...)` 分支直接拒绝 `GpuSurfaceSource::OhosNativeWindow`。
  - `crates/forma-platform/src/harmonyos/ffi.rs:481-492`：`present_vulkan_scene_direct` 探测 `VK_OHOS_surface` 后恒返 `CapabilityDenied` 回退 `NativeWindowCpu`（诚实标注 `PENDING-HARDWARE-OHOS`），但存在命名为 `harmonyos_surface_scene_direct_ok_with_injected_vulkan_hook` 的 mock 闭包单测易被误读为真机通过。
- **`PG-13`（CI 无 OHOS SDK 与黄金矩阵缺席）**：
  - `.github/workflows/ci.yml:308`：明确注释 `PENDING-CI-OHOS-SDK`，`ubuntu-latest` 无 OHOS NDK/sysroot，仅做 `host-os` 单测与 `Cargo.toml` 静态检查。
  - `.github/workflows/platform-matrix.yml:798-897`（`harmonyos-mobile`，port `10002`，`com.forma.ohoshost.mobile`）与 `899-998`（`harmonyos-pc`，port `10003`，`com.forma.ohoshost.pc`）仍为 `hardware-gated-exit2`。
  - `tests/goldens/manifest.json` 与 `KNOWN_PLATFORMS` 完全缺席 `harmonyos-pc`、`harmonyos-mobile`。
- **`P2-5`（`panic=abort` 与 `2.5 MB` 体积矛盾）**：
  - `bindings/forma-ohos-napi/src/capi.rs:4-11` 与 `Cargo.toml:40-53`：采用 Branch B `panic = "abort"` + `discard-eh.lds` 将 stripped `libforma_ohos_napi.so` 压至 `2,376,664 B <= 2,500,000 B`（`ADR-018:60` 记录 `unwind` 版本为 `2,961,960 B`）；错误码 `-6` 已退役，`-7` (`ERR_INVALID_UTF8`) 与 `-10` (`FORMA_OHOS_ERR_ABI_MISMATCH`) 冻结不可重排。`panic = "abort"` 使 `ReactiveGraph` 与 `ComputePool` 的 `catch_unwind` 无法拦截传递依赖 panic。

---

## 2. 规范性需求（Normative Requirements）

- **SPEC-V6-03-R1（双形态皮肤分立与真实外观/折叠/返回感知，`P0-3`, `FG-08`, `PG-01`）**：
  - MUST 在 `crates/forma-design/src/theme.rs:77` 拆开 `Platform::HarmonyPc` 与 `Platform::HarmonyMobile` 的 `ControlSkinSpec` 映射（新增桌面密度变体如 `HarmonyDesktop`，保留 `HarmonyCapsule` 供移动端，同步更新 `ControlSkinSpec::ALL` 及全部 `match` 与 `switch_*`/`capsule_controls`/`focus_double_ring` 策略）。
  - MUST 在 `EntryAbility.ets` 中接入真实系统外观、高对比度与减弱动效读取（若目标 API Level ≥ 对应公开 getter 则直接读取并监听；若运行在仅暴露 `colorMode` 的 API 12 SDK 上，MUST 通过能力探测诚实上报 `0/false` 并附 `apiLevel` 遥测，严禁伪造取值），同时接入 `display.getAllDisplays()`/`densityPixels` 动态 DPI 监听、全量 `region.creaseRects[]` 多折痕数组转发及 `onBackPress()` 预测性返回转发。

- **SPEC-V6-03-R2（能力位诚实对齐与全量输入/剪贴板/i18n/IME/A11y/可选字体，`P0-3`, `PG-01`）**：
  - MUST 二选一收口 `Pc2In1` 的 `UDMF_DRAG_DROP`（默认收口路径：**若未完成真实 `libudmf.so` 投递与 `drain_drag_drop_events`/`start_drag` 端到端往返，MUST 从 `capabilities_for_form_factor(Pc2In1)` 移除 `UDMF_DRAG_DROP`**；若启用真实往返，MUST 通过往返单测与真机冒烟）。`Pc2In1` 能力位需与实际挂接的 `avoidAreaChange` 对齐。
  - MUST 将 `forma_xcomponent_napi.cpp` 的 `DispatchAxisEventCB` 与 `DispatchHoverEventCB` 接入真实 `FormaEvent` 分发队列（禁止仅打日志丢弃）；`TouchEvent` 升级为完整 `touchPoints[]` 多点数组，保留 `pointer_id` 与压感 `pressure`。
  - MUST 将键盘映射表从 12 个导航键扩展为全量 ASCII/功能/媒体/编辑键并填充非空 `key_name`；在 `bindings/forma-ohos-napi/src/capi.rs` 新增滚轮、剪贴板（含 `image_rgba` 载荷校验与拷贝）与 UDMF C-API 导出函数（严禁复用已退役 `-6` 错误码，严禁修改 `-7`/`-10` 语义；若破坏既有结构体布局 MUST 升 ABI 版本并在 `capi.rs` 与 C++ 双端同步握手）。
  - MUST 在 ArkTS/C++ 层接入 `i18n.System.getSystemLocale()`、`OH_InputMethodController`（或 `@kit.IMEKit`）软键盘/组合态桥接及 `OH_ArkUI_AccessibilityProvider` 语义树 provider 注册。
  - MUST 为 `bindings/forma-ohos-napi/Cargo.toml` 定义可测的按需字体/CJK feature 矩阵（`default`、`latin-only`、`cjk-lite`、`full-cjk` 或复用现有 `embedded-latin-font`/`embedded-cjk-font`/`cjk-segmentation`），每次构建均校验证据 `.so <= 2,500,000 B`（超出预算的组合 MUST 明确标记为外置字体包模式而非静默超限）。

- **SPEC-V6-03-R3（每窗口 `HostState` 多窗口表、原生 PC 窗口管理与 `node_content_register` 接线，`P0-3`, `PG-02`）**：
  - MUST 将 `forma_xcomponent_napi.cpp:156` 的单一全局 `HostState g_state` 重构为受互斥保护的每窗口 `HostState` 路由表（按 `window_id` / `OH_NativeXComponent*` / `session_id` 索引，保留统一锁序 `g_draw_mutex` 先于 `g_mutex` 且无释放后使用）。
  - MUST 通过 `dlopen`/`dlsym` 或 C-ABI 宿主回调表为 `PcMultiWindowManager::create_window_native`（`desktop_2in1.rs:635`）与 `pc_ffi::set_window_decor_visible`（`pc_ffi.rs:283`）打通真实原生调用（非 OHOS 或无回调时继续诚实返回 `CapabilityDenied`，`Mobile` 形态显式拒绝）。
  - MUST 在 `forma_xcomponent_napi.cpp` 中增加 `api.node_content_register(&kNodeContentHooks)` 的真实调用点，完成 `ArkUI_NodeContentHandle*` 的 `mount`/`sync`/`unmount` 与 `hybrid.rs` 桥接契约；无真机节点句柄时返回明确错误码而非静默吞错。

- **SPEC-V6-03-R4（`OhosNativeWindow` `wgpu` 桥接与 `FG-16` 诚实命名，`P0-3`, `FG-16`, `IC-03`, `PG-03`）**：
  - MUST 在 `crates/forma-render/src/gpu_window.rs:1055-1060` 之前新增 `#[cfg(all(target_os = "linux", target_env = "ohos"))]` 分支处理 `GpuSurfaceSource::OhosNativeWindow`（基于 `raw-window-handle` `OhosNdkWindowHandle` / `OH_NativeWindow` 创建 `wgpu::Surface`），非 OHOS 目标诚实返回 `CapabilityDenied`；在 `bindings/forma-ohos-napi` 中增加可选 `gpu` feature 开关，保持默认 CPU-only 包体 `<= 2,500,000 B`。
  - MUST 在 `harmonyos/ffi.rs` 中将 `present_vulkan_scene_direct` 路由至真实 `OhosNativeWindow` `wgpu` swapchain（仅在真机无 `VK_OHOS_surface` 或创建/丢失失败时回退 `NativeWindowCpu` 并记录退级原因）。
  - MUST 将现有 `harmonyos_surface_scene_direct_ok_with_injected_vulkan_hook` 类 mock 单测显式重命名为 `*_dispatch_contract_with_mock_hook`（并附加文档注释说明不代表真机 Vulkan swapchain 通过），杜绝 `FG-16` 混淆。

- **SPEC-V6-03-R5（OHOS 黄金矩阵槽位、CI SDK/Runner 激活与诚实门禁，`P0-3`, `PG-13`）**：
  - MUST 在 `crates/forma-cli` 的 `KNOWN_PLATFORMS` 与 `tests/goldens/manifest.json` 中**同步**注册 `.platforms["harmonyos-pc" | "harmonyos-mobile"]` **以及匹配的 `.entries` 条目**（在自托管 OHOS runner 未跑出基线前，`.platforms` 与 `.entries` 均诚实标记为 `PENDING-CI-REMOTE`，禁止伪造 `VERIFIED`；这些 OHOS 条目由本规格 / `W50-T6` 独立跟踪，`SPEC-V6-05-AC9` / `W52-T7` 仅断言其余 5 个非 OHOS 远端平台清零）。
  - MUST 在 `.github/workflows/ci.yml:308` 接入可选 OHOS NDK/sysroot 交叉构建检查路径（无 SDK 时保持显式 `PENDING-CI-OHOS-SDK` 守卫，有 SDK 时实编译 `libforma_ohos_napi.so` 并执行 `<= 2,500,000 B` 断言）；在 `.github/workflows/platform-matrix.yml:798-998` 保持 `HAS_OHOS_MOBILE_RUNNER` / `HAS_OHOS_PC_RUNNER` 诚实开关，并在 runner 就绪后实跑 `scripts/build-ohos-host.sh` 与 `scripts/test-ohos-hap.sh` 产出 `"pass"` 状态 JSON（未配 runner 时维持诚实 `exit 2` 绝不静默 `exit 0`）。

- **SPEC-V6-03-R6（`P2-5`：`panic=unwind` 隔离 vs `B-abort` ADR 评估）**：
  - MUST 撰写 ADR 决策记录（`docs/adr/ADR-029-OHOS-PANIC-CONTAINMENT-STRATEGY.md`），量化评估 `panic = "unwind"` 启用（结合 `-Z build-std` / `panic_unwind` 体积裁剪、按需特性门、`opt-level="z"`）与维持 `B-abort` + 全量无 panic 静态证明之间的包体与稳定性权衡。
  - 硬约束：无论选定 `unwind` 还是阶段性保留 `B-abort`，**stripped `libforma_ohos_napi.so` 体积 MUST `<= 2,500,000 B`**；若实测 `unwind <= 2,500,000 B` 则切换到真实 `catch_unwind` 并附跨 `extern "C"` panic 拦截测试；若实测仍超限，则保留 `B-abort`、维持零死 `catch_unwind`、`clippy::panic = "deny"` 及 C-API 错误码契约，并记录下一阶段缩减路径（如外置字体/分离 `vello_cpu`）。

---

## 3. 可证伪机检验收标准（Acceptance Criteria）

- **SPEC-V6-03-AC1**：`cargo test -p forma-design -- control_skin harmony` 退出 `0`，断言 `ControlSkinSpec::for_platform(Platform::HarmonyPc, ContrastMode::Standard) != ControlSkinSpec::for_platform(Platform::HarmonyMobile, ContrastMode::Standard)` 且 `HighContrast` 覆盖两者。
- **SPEC-V6-03-AC2**：`cargo test -p forma-platform -- harmonyos` 退出 `0`，断言：
  - 若未启用真实 UDMF 往返，`!capabilities_for_form_factor(HarmonyFormFactor::Pc2In1).contains(PlatformCapabilities::UDMF_DRAG_DROP)`；若已启用，则往返测试断言 `drain_drag_drop_events()` 非空且 payload 无损。
  - `DispatchAxisEventCB` / `DispatchHoverEventCB`、多点 `touchPoints[]`（`>= 2` 触点含 `pointer_id` 与 `pressure`）、`> 12` 键值与非空 `key_name`、`image_rgba` 剪贴板往返及多折痕 `creaseRects[]` 解析测试全部通过。
  - `PcMultiWindowManager` PC 创建/关闭/显隐装饰栏与 `Mobile` 拒绝契约测试通过。
- **SPEC-V6-03-AC3**：`grep -n "node_content_register(" examples/forma-ohos-host/entry/src/main/cpp/forma_xcomponent_napi.cpp` 命中 `>= 1` 次真实调用点；`grep -n "HostState g_state;" examples/forma-ohos-host/entry/src/main/cpp/forma_xcomponent_napi.cpp` 返回 `0` 命中（已替换为多窗口路由表）；`grep -n "onBackPress\|getAllDisplays\|densityPixels\|getSystemLocale\|IMEKit\|AccessibilityProvider" examples/forma-ohos-host/entry/src/main/ets/ examples/forma-ohos-host/entry/src/main/cpp/` 覆盖全部 6 项接线点。
- **SPEC-V6-03-AC4**：`cargo test --manifest-path bindings/forma-ohos-napi/Cargo.toml` 退出 `0`（验证 ABI 握手、滚轮/剪贴板 `image_rgba`/UDMF 导出、错误码 `-6` 未复用、`-7`/`-10` 保持不变）；`cargo check -p forma-platform --target aarch64-unknown-linux-ohos` 与 `cargo check -p forma-render --features gpu --target aarch64-unknown-linux-ohos` 退出 `0`（或无 OHOS sysroot 时记录于验收日志的 `PENDING-CI-OHOS-SDK` 证据，不伪绿）；`grep -rn "scene_direct_ok_with_injected_vulkan_hook" crates/forma-platform/` 返回 `0` 命中（mock 测试已诚实重命名）。
- **SPEC-V6-03-AC5**：`jq -e '(.platforms["harmonyos-pc"].status == "PENDING-CI-REMOTE" or .platforms["harmonyos-pc"].status == "VERIFIED") and (.platforms["harmonyos-mobile"].status == "PENDING-CI-REMOTE" or .platforms["harmonyos-mobile"].status == "VERIFIED") and ([.entries[] | select(.platform == "harmonyos-pc")] | length >= 1) and ([.entries[] | select(.platform == "harmonyos-mobile")] | length >= 1)' tests/goldens/manifest.json` 退出码 `0`（在自托管 OHOS runner 跑出真实基线前，`.platforms` 与匹配 `.entries` 均保持 `PENDING-CI-REMOTE` 且独立于 `SPEC-V6-05-AC9` 的非 OHOS 范围之外）；在自托管 OHOS runner 激活前，`platform-matrix.yml` 中 `harmonyos-pc` / `harmonyos-mobile` 维持诚实 `exit 2`（禁止静默 `exit 0`），激活后输出 status JSON `"pass"`。
- **SPEC-V6-03-AC6**：`docs/adr/ADR-029-OHOS-PANIC-CONTAINMENT-STRATEGY.md` 存在且包含 `panic=unwind` vs `B-abort` 实测 stripped `.so` 字节对比表，且选定发布配置的 `libforma_ohos_napi.so` 实测 `<= 2,500,000 B`（含无 SDK 宿主上的静态 profile 校验）。
- **SPEC-V6-03-AC7**：仓库门禁全绿：`cargo fmt --all --check && cargo clippy --workspace --all-targets --all-features -- -D warnings && cargo test --workspace && cargo run -q -p forma-cli -- arch-lint && test $(wc -m < AGENTS.md) -le 3000`。

---

## 4. 交付物（Deliverables）

1. 分立的 `ControlSkinSpec` PC/Mobile 变体（`crates/forma-design/src/theme.rs`）。
2. 升级后的 `EntryAbility.ets` 与 `forma_xcomponent_napi.cpp`（外观/多折痕/动态 DPI/`onBackPress`/`i18n`/IME/A11y/多点/Axis/Hover/全量键值/每窗口 `HostState` 表/`node_content_register` 调用点）。
3. 诚实对齐的能力位与 `capi.rs` 扩展导出（`crates/forma-platform/src/harmonyos/`、`bindings/forma-ohos-napi/`）。
4. `OhosNativeWindow` `wgpu` surface bridge（`crates/forma-render/src/gpu_window.rs`）与 `FG-16` 重命名契约测试。
5. `tests/goldens/manifest.json` + `forma-cli` OHOS 黄金槽位、CI SDK/runner 配置更新。
6. `P2-5` ADR 决策记录（`panic=unwind` vs `B-abort`）。
7. Wave 50 验收日志 `docs/acceptance/wave-50-harmonyos-parity-log.md`。

---

## 5. 非目标与 ADR 边界（Non-Goals / ADR Boundaries）

- **不新增未登记 Cargo crate**，不向 `forma-kernel` 引入任何依赖（保持 `no_std + alloc`、`< 15,000` LOC），不放宽 `unsafe_code = deny`（所有新增 FFI `unsafe` 须隔离于 `ffi.rs` / `gpu_window.rs` / `capi.rs` 并附 `// SAFETY:`，库代码零 `unwrap`/`expect`）。
- **不伪造真机硬件通过**：在无自托管 MateBook Pro（port `10003`）/ Mate 90 Pro（port `10002`）与 DevEco SDK 时，OHOS 硬件步骤与黄金图保持诚实 `PENDING-HARDWARE-OHOS` / `PENDING-CI-OHOS-SDK` / `PENDING-CI-REMOTE` / `exit 2`。
- **不修改既有 ABI 错误码 `-7`/`-10` 或复活已退役 `-6`**；如新增导出需调整 `FormaOhosAppearance` 或核心结构布局，必须递增 ABI 版本号并在 Rust/C++/ArkTS 三端同步。
- **不覆盖非鸿蒙 6 端桌面/移动壳修复**：macOS/iOS/Android/Linux/Win32 的托盘、主题、`OsShell`、活体 UIA 属 `SPEC-V6-04`（Wave 51）。
- **不强行把 `embedded-cjk-font`（1.7 MiB）塞进默认 `.so`**：默认发布配置严守 `<= 2,500,000 B`（`ADR-018`/`ADR-026` 预算纪律）。
