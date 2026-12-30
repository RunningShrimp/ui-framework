# FormaUI 跨平台统一 UI 框架复审架构验收报告（SDD v4 合入后）

> **审计基准**：4 阶段双轨背靠背独立取证 + 交叉红队反假绿终审（目标分支：`feat/v4-reaudit`，基线 `main` = `91798d6`，由 PR `#7` → `dev` `b669d71`、PR `#8` → `main` `91798d6` 合入）  
> **对比基线**：Waves 36–41 前基线快照 `6d1b4ff`（即 `91798d6:.audit/*` 中提交的上一轮四阶段审计报告；25 个 Rust manifest，约 `211,547` LOC）  
> **审计范围**：11 个核心 crate（L0–L4 DAG，25 个 manifest：`19` workspace member + `6` standalone，约 `285,217` Rust LOC / `crates/` 占 `223,742` LOC / `420` `.rs` 文件，`forma-kernel` = **`11,010 / 15,000` LOC**），以及 JS/TS、Swift/SwiftPM、ArkTS/C++ NAPI、Android JNI、WASM 与嵌入式目标；覆盖全部 **8 个目标端**：`Windows`、`Linux`、`macOS`、`HarmonyOS-PC`、`HarmonyOS-Mobile`、`Web`、`Android`、`iOS`。  
> **黑板证据链**：[repo_map.json](file:///Users/rs/Desktop/project/ui-framework/.audit/repo_map.json)、[func_F1.json](file:///Users/rs/Desktop/project/ui-framework/.audit/func_F1.json)–[func_F5.json](file:///Users/rs/Desktop/project/ui-framework/.audit/func_F5.json)、[tech_T1.json](file:///Users/rs/Desktop/project/ui-framework/.audit/tech_T1.json)–[tech_T5.json](file:///Users/rs/Desktop/project/ui-framework/.audit/tech_T5.json)、[cross_redteam.json](file:///Users/rs/Desktop/project/ui-framework/.audit/cross_redteam.json)（总控零直接读源码，业务源码零改动）。  
> **终审核心统计**：核对跨轨锚点 **208** 对；核验 **26** 条 `L3` 宣称（`0` 条 `L4`）→ **`2 UPHELD` / `24 DOWNGRADED_L2` / `0 DOWNGRADED_L1_FAKEGREEN`**；抓出 **`22`** 条残余虚假的绿（`1 critical` / `11 high` / `9 medium` / `1 low`）、**`12`** 条残余空转能力、**`10`** 条平台断层。  
> **反作弊清洁度**：`continue-on-error: true` = **`0`**；CI 静默 `exit 0` 跳过 = **`0`**；源码 `mock`/`fake` 标识符 = **`0`**；生产 `todo!`/`unimplemented!` = **`0`**（4 处仅在测试/夹具）；`#[ignore]` = **`4`**（全部有明确用途）；诚实 `runner-pending` (`exit 2`) = **`3`**。

> [!CAUTION]
> **P0 阻断发现（`FG-02`）**：复现 `cargo test -p forma-design --no-default-features --lib --no-run` 在 `crates/forma-design/src/state/collections.rs:1121` 编译失败（`std::time::Instant::now()`），直接击穿 `.github/workflows/ci.yml:190` 的 Linux PR 门禁。同时 `forma-kernel`（16 个错误，`accesskit.rs:1021,1023`）与 `forma-layout`（6 个错误，`world.rs:1109,1191`）在 `--no-default-features --lib --no-run` 下亦无法编译；`apps/forma-inspect` `--no-default-features` 测试在 `forma_inspect_e2e.rs:401` 断言失败（`FG-03`）。

---

## 一、功能域 5×8 真实成熟度矩阵（`6d1b4ff` → `91798d6`）

> 裁决规则：单元格主值展示 Track A 独立评级的 **`6d1b4ff → 91798d6`** 原始变化（`L2` 总数由 **`14/40`** 提升至 **`28/40`**，`+14` 格）；若该域×端存在被 Stage 3 实锤的残余 `FG-*` 缺陷导致严格跨轨失配（`Func≥L2 & Tech≤L1`）或关键子项证伪，则加注 **`[FG→L1-FakeGreen]`** 强制降级标注（`FG` 编号见第三章）。

| 功能域 | Windows | Linux | macOS | HarmonyOS-PC | HarmonyOS-Mobile | Web | Android | iOS |
| :--- | :--- | :--- | :--- | :--- | :--- | :--- | :--- | :--- |
| **F1 组件与布局** (`widgets_layout`) | `L2 → L2` *(子项 `FG-05/06/07`)* | `L1 → L2` *(X11 `FG-08`)* | `L2 → L2` *(子项 `FG-05/09`)* | `L1 → L1` | `L1 → L1` | `L1 → L2` | `L1 → L2` | `L1 → L2` |
| **F2 文本、IME 与国际化** (`text_ime_i18n`) | `L2 → L2` | `L2 → L2` *(Wayland 实/X11 无 XIM)* | `L2 → L2` | `L1 → L1` | `L1 → L1` | `L2 → L2` | `L1 → L2` | `L1 → L2` |
| **F3 交互、焦点与路由** (`interaction_nav`) | `L2 → L2` *(子项 `FG-21`)* | `L2 → L2` *(子项 `FG-21`)* | `L2 → L2` *(子项 `FG-21`)* | `L1 → L2` | `L1 → L2` | `L2 → L2` | `L1 → L2` | `L1 → L2` |
| **F4 窗口与系统 UX** (`window_os_ux`) | `L2 → L2` | `L1 → L2` | `L2 → L2` | `L1 → L1` | `L1 → L1` | `L1 → L1` | `L1 → L1` *(子项 `FG-19` 跨轨失配)* | `L1 → L2` |
| **F5 混合嵌入、无障碍与系统集成** (`hybrid_a11y_sys`) | `L2 → L2` *(子项 `FG-04/10`)* | `L1 → L2` **[FG-18→L1-FakeGreen]** | `L2 → L2` *(子项 `FG-03/04/11`)* | `L1 → L1` | `L1 → L1` | `L1 → L2` *(子项 `FG-20`)* | `L1 → L1` | `L1 → L1` |

*Track A 原始评级分布（40 格）：`6d1b4ff` 为 `L1: 26, L2: 14, L3: 0` → `91798d6` 为 **`L1: 12, L2: 28, L3: 0`**。*

### 核心结论：对标 Qt / Flutter / Tauri 缺哪些能力？8 端齐不齐？

1. **显著收敛但仍无全域 `L3`**：Waves 36–41 将功能域 `L2` 覆盖率从 `35% (14/40)` 抬升至 **`70% (28/40)`**，Android/iOS/Web/Linux 的基础功能覆盖明显抬升。但 `F1-06`（Linux）、`F3.5`（Win/Linux/macOS）与 `F5-04`（Win/Linux/macOS）共 7 项 `L3` 宣称经红队核验全部降级至 `L2`。
2. **严格跨轨失配只剩 2 处子项**：
   - **`FG-18`（`F5-02` Linux `L2` vs `T3` `L1`）**：`linux-portal` 默认关闭、未入 CI，且 `read_appearance_settings` / `parse_setting_changed_signal` 无生产调用方。
   - **`FG-19`（`F4` Android 子项 `L2` vs `T1-07/T3` `L1`）**：`android-emulator` CI 仍 `exit 2 runner-pending`，无运行时证明。
3. **8 端仍不齐**：`HarmonyOS-PC` 与 `HarmonyOS-Mobile` 在 `F1/F2/F4/F5` 仍全部停留在 `L1`；`HybridSurfaceHost::mount` 混合原生嵌入（`PC-01`）在 7/9 后端 fail-closed 或仅写 Rust map；`Windows/Linux/HarmonyOS` 各自在托盘、热键、X11 XIM、OHOS ABI v2 冻结等能力上存在断层。

---

## 二、技术域 5×8 引擎健康度矩阵（`6d1b4ff` → `91798d6`）

> 裁决规则：主值展示 Track B 独立评级的 **`6d1b4ff → 91798d6`** 变化（`L2` 总数由 **`28/40`** 提升至 **`32/40`**，`+4` 格），同时标注红队裁决保留的 **`2` 项 `UPHELD L3` 子项**与残余 `FG-*` 降级注解。

| 技术域 | Windows | Linux | macOS | HarmonyOS-PC | HarmonyOS-Mobile | Web | Android | iOS |
| :--- | :--- | :--- | :--- | :--- | :--- | :--- | :--- | :--- |
| **T1 渲染与图形管线** (`render_graphics`) | `L2 → L2` *(子项 `FG-06/07`)* | `L2 → L2` *(X11 `FG-08`)* | `L2 → L2` *(子项 `FG-06/07/09`)* | `L1 → L1` *(`FG-22`)* | `L1 → L1` *(`FG-22`)* | `L2 → L2` *(仅 CpuPixels)* | `L2 → L2` | `L2 → L2` |
| **T2 核心引擎与调度** (`core_engine_sched`) | `L2 → L2` ★`T2-01=L3` | `L2 → L2` ★`T2-01=L3` | `L2 → L2` ★`T2-01=L3` | `L2 → L2` | `L2 → L2` | `L2 → L2` ★`T2-01=L3` | `L2 → L2` | `L2 → L2` |
| **T3 平台 HAL 与 FFI** (`platform_hal_ffi`) | `L2 → L2` *(`FG-10`)* | `L2 → L2` *(`FG-13/18`)* | `L2 → L2` *(`FG-11`)* | `L1 → L2` *(`FG-12/16/17`)* | `L2 → L2` *(`FG-12/17`)* | `L2 → L2` | `L2 → L2` *(`FG-14/19`)* | `L2 → L2` *(`FG-14`)* |
| **T4 性能、内存与包体** (`perf_mem_binary`) | `L2 → L2` *(`FG-06`)* | `L1 → L2` **[FG-02→L1-FakeGreen]** | `L2 → L2` *(`FG-09`)* | `L1 → L1` | `L1 → L1` | `L1 → L2` *(`FG-20`)* | `L2 → L2` | `L2 → L2` |
| **T5 开发体验、测试与 CI** (`devex_test_ci`) | `L2 → L2` | `L2 → L2` **[FG-02→L1-FakeGreen]** *(`FG-01`)* | `L2 → L2` ★`T5-05=L3` *(`FG-01/03`)* | `L1 → L1` *(`FG-15`)* | `L1 → L1` *(`FG-15`)* | `L1 → L2` *(`FG-20`)* | `L1 → L1` *(`FG-19`)* | `L1 → L1` |

*Track B 原始评级分布（40 格）：`6d1b4ff` 为 `L1: 12, L2: 28, L3: 0` → `91798d6` 为 **`L1: 8, L2: 32, L3: 0`**（子项维度 `★` 标注为红队核准维持的 `L3`）。*

### 红队核准维持的 2 项 `L3` 子项

1. **`T2_core_engine_sched / T2-01`**（`Windows, Linux, macOS, Web`）：零依赖 Push-Pull 3 态响应式 DAG、`MAX_REACTIVE_DEPTH=64`、`flush_undo` 回滚、panic 隔离、10 万链测试及 Miri strict-provenance CI（`reactive.rs:254,905-940`; `ci.yml:186,471`）。*遗留注意事项*：`dep_depth`（`reactive.rs:254`）递归无深度限制；`forma-kernel --no-default-features --lib` 测试编不过（16 错）；Web 端未在 `wasm32` 下跑 `forma-kernel` 测试。
2. **`T5_devex_test_ci / T5-05`**（`macOS`）：`gates (macos-latest)` 与 `platform-matrix.yml` `macos` 声明的每一步均真实且阻断（`ci.yml:62,74,186,210-217`; `platform-matrix.yml:270-300`）。*遗留注意事项*：仅覆盖虚拟化 runner；standalone/miri/asan-lsan/bench-gate 仅在 Linux；本地 `forma-inspect --no-default-features` 失败（`FG-03`）。

---

## 三、双轨对账冲突总表（`cross_redteam.json`）

### 3.1 残余【虚假的绿】全表（22 条，按严重度排序）

| ID | 严重度 | 平台 | 跨轨锚点 (`cross_ref_tag`) | 类型 | 精确 `file:line` | 摘要 / 关键证据片段 |
| :--- | :--- | :--- | :--- | :--- | :--- | :--- |
| **`FG-02`** | **critical** | Linux | `devex_hotreload_inspector_ci` | `broken_ci_gate` | `crates/forma-design/src/state/collections.rs:1121; .github/workflows/ci.yml:190` | 复现 `forma-design --no-default-features --lib --no-run` 编译失败（`std::time::Instant::now()`），直接击穿 `ci.yml:190` 及 T4 `virtual_scroll_large_list` L3 举证 |
| **`FG-01`** | high | Linux, macOS | `devex_hotreload_inspector_ci` | `false_ci_citation` | `.github/workflows/platform-matrix.yml:75,172-180,238,290-297` | `tech_T5.json` T5-04 错引 `live_ax_attach_e2e` 在 Linux/macOS 运行；实际仅 Windows job（行 75）执行 |
| **`FG-03`** | high | macOS | `devex_hotreload_inspector_ci` | `failing_test` | `apps/forma-inspect/tests/forma_inspect_e2e.rs:401` | 复现 `forma-inspect --no-default-features` 断言失败（缺少 `TrustCatalog` 诊断） |
| **`FG-05`** | high | Win, Linux, macOS | `widget_catalog_state` | `symbol_only_stub_gate` | `crates/forma-cli/src/codegen_ir.rs:1716; packages/forma-ts/src/forma.js:2965-3145` | `codegen-ir --check-widget-catalog` 仅校符号名；Forma-TS `DataTable`/`DatePicker`/`LogViewer` 等 15+ 组件仍是空壳包装 |
| **`FG-06`** | high | Win, Linux, macOS | `perf_memory_zerocopy_footprint` | `counter_only_implementation` | `crates/forma-render/src/gpu.rs:1329-1348` | `register_external_texture_import` 仅自增计数器（`record_gpu_import()`），未保留、绑定或合成 `wgpu::Texture` |
| **`FG-08`** | high | Linux | `gpu_backend_fallback_rendergraph` | `partial_backend_regression` | `crates/forma-platform/src/linux/x11/surface.rs:1332-1333,1365; crates/forma-render/src/gpu_window.rs:1050` | X11 `SceneDirect` 忽略 `viewport`/`scale_factor`、零 `register_font_bytes`（丢字形）、硬编码 screen 0、首错永久锁死 CPU 回退且无 GPU/golden CI |
| **`FG-10`** | high | Windows | `hybrid_native_view_embed` | `unwired_capability_denied` | `crates/forma-platform/src/win32/ffi.rs:3333-3346` | `win32_hybrid_mount` 探针后无条件返回 `CapabilityDenied`，无 `IDCompositionVisual`/`ICoreWebView2` 挂载 |
| **`FG-11`** | high | macOS | `hybrid_native_view_embed` | `unwired_capability_denied` | `crates/forma-platform/src/macos/ffi.rs:3294-3325` | `mac_hybrid_mount` 检查类后无条件返回 `CapabilityDenied`，未附着父 `NSView` |
| **`FG-12`** | high | OHOS-PC, OHOS-Mob | `hybrid_native_view_embed` | `unwired_capability_denied` | `crates/forma-platform/src/harmonyos/ffi.rs:1866-1882` | `ohos_node_content_mount/sync` 因 ABI v2 冻结无条件返回 `CapabilityDenied` |
| **`FG-13`** | high | Linux | `hybrid_native_view_embed` | `unwired_capability_denied` | `crates/forma-platform/src/linux/wayland/hybrid.rs:190-204` | Wayland `HybridSurfaceHost::mount` 无条件返回 `CapabilityDenied`，未实现子 `wl_surface` |
| **`FG-14`** | high | Android, iOS | `hybrid_native_view_embed` | `map_only_stub` | `crates/forma-platform/src/android/hybrid.rs:78-89; crates/forma-platform/src/ios/hybrid.rs:100-111` | 未 attach 时返回 `CapabilityDenied`；attach 后仅向 Rust map 写入几何体，未创建原生视图 |
| **`FG-22`** | high | OHOS-PC, OHOS-Mob | `gpu_backend_fallback_rendergraph` | `unwired_gpu_probe` | `crates/forma-platform/src/harmonyos/surface.rs:694-699,735-741` | `probe_vulkan_ohos_surface` 存在但 `HarmonyosSurface::present_frame` 无条件拒绝 `SceneDirect` 强制 `NativeWindowCpu` |
| `FG-04` | medium | Win, Linux, macOS | `a11y_semantic_tree_ai` | `hardcoded_ui_status` | `apps/forma-inspect/src/ui/overlay_pane.rs:144-154` | APCA 叠加层对所有 hit rect 硬编码绿色 `APCA_PASS_RGBA`，未计算真实对比度 |
| `FG-07` | medium | Win, Linux, macOS | `gpu_backend_fallback_rendergraph` | `silent_test_skip` | `crates/forma-render/src/gpu.rs:2613,2648,2740` | 保留 3 处 `if !super::gpu_available() { return; }` 早退（2613 行完全静默；2648/2740 仅 `eprintln`） |
| `FG-09` | medium | macOS | `gpu_backend_fallback_rendergraph` | `unwired_config_overclaim` | `crates/forma-render/src/gpu_window.rs:1283,1293` | `attach_with_config` 除 `attach()` 外零调用，macOS 始终协商 `SdrSrgb`，与 T4 宣称的 DisplayP3/HDR 不符 |
| `FG-15` | medium | OHOS-PC, OHOS-Mob | `surface_loss_hal_ffi` | `hardcoded_test_assertion` | `scripts/test-ohos-hap.sh:1612` | 硬编码 `FORMA_TEST_RESULT passed=26 failed=0`；且 `forma-ohos-napi` 的 `panic=abort` 使 `catch_unwind` 失效 |
| `FG-16` | medium | OHOS-PC | `surface_loss_hal_ffi` | `packaging_script_drift` | `scripts/build-ohos-host.sh:267-435` | 内联生成的 `EntryAbility.js` 漏掉 `setFormFactor` 与 `applyPcWindowChrome`，与 `EntryAbility.ets` 漂移 |
| `FG-17` | medium | OHOS-PC, OHOS-Mob | `surface_loss_hal_ffi` | `dlopen_leak_capability_denied` | `crates/forma-platform/src/harmonyos/ffi.rs:1778-1799` | `pasteboard_lib_available()` 泄漏 `dlopen("libpasteboard.so")` 句柄（未 `dlclose`）且 `ohos_read_pasteboard_payload` 仍 `CapabilityDenied` |
| `FG-18` | medium | Linux | `system_dialogs_notif_perm_deeplink` | `func_over_tech` | `crates/forma-platform/src/linux/wayland/mod.rs:917-923; crates/forma-platform/src/linux/portal.rs:381,423` | `linux-portal` 默认关闭、未入 CI 且零生产调用，F5-02 评 `L2` 而 T3 评 `L1` |
| `FG-19` | medium | Android | `heterogeneous_dpi_scaling` | `func_over_tech` | `.github/workflows/platform-matrix.yml:565-566` | `android-emulator` 退出 `2` (`runner-pending`)，F4 局部评 `L2` 而 T1-07/T3 评 `L1` |
| `FG-21` | medium | Win, Linux, macOS | `reactive_engine_threading_sync` | `swallowed_panic` | `crates/forma-runtime/src/compute.rs:402` | `ComputePool` `let _ = catch_unwind(...)` 静默丢弃 worker panic，不通知调用方 |
| `FG-20` | low | Web | `devex_hotreload_inspector_ci` | `ci_pin_and_stale_artifact` | `.github/workflows/e2e-cron.yml:51; examples/forma-shell-web-demo/{pkg,pkg12}` | `wasm-bindgen-cli 0.2.130` 硬编码存在漂移风险；未追踪本地 `pkg/` (9.5 MB) 与 `pkg12/` (3.5 MB) 超 1.2 MiB 预算 |

### 3.2 高性价比【空转能力】低成本补齐清单（12 条，底层已有仅缺上层接线）

| ID | 工作量 | 平台 | 跨轨锚点 | 底层实现位置 | 缺失的上层接线 |
| :--- | :---: | :--- | :--- | :--- | :--- |
| **`IC-01`** | S | All | `layout_solver_flex_grid` | `crates/forma-layout/src/world.rs:345,1794` | 在 `forma-rust-dsl` / `forma-ts` 暴露 `Display::Grid` builder 并补示例 |
| **`IC-03`** | S | All | `i18n_l10n_locale` | `crates/forma-layout/src/world.rs:753; crates/forma-runtime/src/engine/mod.rs:1938` | `FrameEngine` 改调 `run_layout_with_text_dpr_dir` 传入真实 DPR 与 `LayoutDirection`（现硬编码 1.0 + LTR） |
| **`IC-04`** | S | All | `i18n_l10n_locale` | `crates/forma-platform/src/lib.rs:134-161` | 运行时启动阶段调用已实现的 7 端 `query_system_locale()` |
| **`IC-07`** | S | macOS, iOS | `gpu_backend_fallback_rendergraph` | `crates/forma-render/src/gpu_window.rs:1283,1293` | 平台 surface 将 DisplayP3/HDR `GpuWindowConfig` 传入 `attach_with_config` |
| **`IC-08`** | S | Win, Linux, macOS, Web | `focus_navigation_routing` | `crates/forma-runtime/src/router.rs:224,761` | 将已加固的 `forma_runtime::Router` 接入应用/示例（替代临时 `RouterState`） |
| **`IC-10`** | S | Web | `input_multimodal_pointer_key` | `crates/forma-platform/src/web/web_surface.rs:907; examples/forma-shell-web-demo/src/web.rs:273` | Web surface/demo 使用统一多模态事件 drain（现 `take_inputs()` 绕过 shell/matchMedia 队列） |
| **`IC-02`** | M | Win, Linux, macOS | `virtual_scroll_large_list` | `crates/forma-design/src/state/collections.rs:29,289,724` | 将 `FenwickHeights`、`clamp_sticky_header_y`、`reconcile_slots_with` 接入 `DataTable`/`LogViewer`/`mount.rs` 且 `ci.yml:503` 增加 `--variable-height` |
| **`IC-05`** | M | Win, macOS, OHOS-PC/Mob | `animation_vsync_interrupt` | `macos/vsync.rs:24; win32/decode.rs:939; harmonyos/framebuffer.rs:409` | 生产帧循环轮询 `vsync_driver()` / `vsync_driver_mut()`（另需为 X11 补 VSync） |
| **`IC-09`** | M | Linux | `theme_dark_mode_tokens` | `crates/forma-platform/src/linux/portal.rs:381,423` | CI 开启 `linux-portal` 并从 Wayland/X11 surface 调用 `org.freedesktop.appearance` 监听 |
| **`IC-11`** | M | OHOS-PC, OHOS-Mob | `theme_dark_mode_tokens` | `crates/forma-design/src/theme.rs:159,1243; bindings/forma-ohos-napi/src/lib.rs:350` | 升级 OHOS C-ABI v3（`NEEDS-ABI-V3`）转发 `Pc2In1` 与 `ContrastMode::High` |
| **`IC-06`** | L | macOS, iOS | `gpu_backend_fallback_rendergraph` | `crates/forma-design/src/color.rs:86` | 将 `WideColor` 穿透到 `SceneItem`、Forma 着色器与离屏纹理（突破 `Rgba8Unorm`） |
| **`IC-12`** | L | OHOS-PC/Mob, iOS, Web | `a11y_semantic_tree_ai` | `crates/forma-kernel/src/accesskit.rs; crates/forma-platform/src/harmonyos/ime_a11y.rs:352` | 升级 OHOS ABI v3 暴露 `live_region/relations/agent_actions`，并补 iOS/Web/OHOS 真实读屏 E2E |

### 3.3 `6d1b4ff` → `91798d6` 基线问题关闭总账

| 基线类别 | 总数 | `CLOSED` | `PARTIAL` | `OPEN` | 未闭项 ID 索引 |
| :--- | :---: | :---: | :---: | :---: | :--- |
| **`FG`（假绿）** | 28 | **11** (39.3%) | 13 | **4** | `OPEN`: `FG-05`(Android runner-pending)、`FG-10`(OHOS SceneDirect)、`FG-21`(Web SceneDirect)、`FG-22`(Web 无 GPU 矢量/字形图集光栅)<br>`PARTIAL`: `FG-01,02,09,11,12,14,15,16,17,18,19,26,27` |
| **`IC`（空转）** | 54 | **45** (83.3%) | 1 | **8** | `OPEN`: `IC-01,02`(OHOS a11y)、`IC-28,29`(OHOS perf)、`IC-42..45`(OHOS-Mob/PC、Linux、iOS 主题)<br>`PARTIAL`: `IC-03`(iOS a11y) |
| **`PC`（断层）** | 11 | **1** (9.1%) | 7 | **3** | `CLOSED`: `PC-09`<br>`OPEN`: `PC-03`(托盘/菜单/热键)、`PC-08`(X11 XIM & OHOS IME)、`PC-11`(VsyncDriver 未轮询)<br>`PARTIAL`: `PC-01,02,04,05,06,07,10` |

*注：上表为 Waves 36–41 对旧版 `6d1b4ff` 编号的核销结果，与 3.1/3.2 节中新版复审重编的 `FG-01..22` / `IC-01..12` 编号相互独立。*

### 3.4 26 条 `L3` 抽检与全仓反作弊扫描摘要

- **26 条 `L3` 抽检**（`0` 条 `L4`）：**`2 UPHELD`**（`T2-01`、`T5-05 macOS`）、**`24 DOWNGRADED_L2`**（`F1`: 1、`F3`: 3、`F5`: 3、`T1`: 1、`T2`: 4、`T3`: 2、`T4`: 6、`T5`: 4）、**`0 DOWNGRADED_L1_FAKEGREEN`**。
- **反作弊扫描亮点与隐患（19 类）**：
  - 全仓干净：`continue-on-error: true = 0`、`exit 0` CI 静默跳过 = `0`、`mock/fake = 0`、生产 `todo!/unimplemented! = 0`（4 处在测试夹具）、macOS `--no-default-features` 编译警告 = `0`。
  - 诚实显式门禁：`runner-pending` `exit 2` = `3`（`android-emulator`、`harmonyos-mobile`、`harmonyos-pc`）；`#[ignore]` = `4`（2 项子进程 dev reload + Wayland/X11 各 1 项在 `weston`/`xvfb-run` CI 运行）；`CapabilityDenied` 保护点 = **`336`** 处。
  - 待清理风险：34/519 处生产 `unsafe {` 上方 5 行内缺 `// SAFETY:` 注释；`libpasteboard.so` 泄漏 `dlopen` 句柄（`libxcb.so.1`/`libvulkan.so.1` 为有意常驻 `OnceLock`）；`e2e-cron.yml:51` 硬编码 `wasm-bindgen-cli 0.2.130`，`ci.yml:464,480` Miri/ASan 使用未锁版 `nightly`；`scripts/cross-check.sh:101-104` 在缺失 podman 时软跳过；未追踪本地 `pkg/` (9.5 MB) 与 `pkg12/` (3.5 MB) 超 WASM 预算。

---

## 四、8 端短板诊断书

### 4.1 重点分流对比：`HarmonyOS-PC` vs `HarmonyOS-Mobile`

`repo_map.json` 证实**已实现真正的代码与 CI 任务分流**（`is_split: true`）：`pc_ffi.rs`（194 LOC，拒绝 Mobile 的 `validate_udmf_drag_allowed`）、`desktop_2in1.rs`（499 LOC）、`hybrid.rs`（330 LOC，拆分多窗口完整 `i32` Z-order 与 Mobile 单窗口 safe-inset + Z≤999）、`EntryAbility.ets` 调用 `setFormFactor` / `applyPcWindowChrome`，且 `platform-matrix.yml` 独立拆分 `harmonyos-pc` 与 `harmonyos-mobile` 两个 job。

| 维度 | `HarmonyOS-PC` | `HarmonyOS-Mobile` | 共同阻断 |
| :--- | :--- | :--- | :--- |
| **窗口与壳层** | 缺 `window.createWindow` 多窗口创建；`build-ohos-host.sh:267-435` 内联 `EntryAbility.js` 漏掉 `setFormFactor`/`applyPcWindowChrome`（`FG-16`）；无原生托盘/菜单/全局热键 FFI（`PC-05`） | 单窗口 AvoidArea/safe-area 已接线，缺实时密度 DPI 与物理真机 CI 闭环 | **`FORMA_OHOS_ABI_VERSION` 冻结在 v2**（`capi.rs:26`，`NEEDS-ABI-V3`），阻塞 `ArkUI_NodeContentHandle`、`Pc2In1`/`ContrastMode::High` 及丰富 a11y/IME 字段 |
| **渲染与混合** | 仅 `NativeWindowCpu`（`FG-22` 拒绝 `SceneDirect`） | 仅 `NativeWindowCpu`（`FG-22` 拒绝 `SceneDirect`） | `OhosVsyncDriver` 从未轮询（`IC-05`）；`libpasteboard.so` 泄漏且返回 `CapabilityDenied`（`FG-17`） |
| **CI 与健壮性** | `platform-matrix.yml:806` `exit 2 runner-pending` | `platform-matrix.yml:709` `exit 2 runner-pending` | `forma-ohos-napi` `panic="abort"` + `discard-eh.lds` 使 `catch_unwind` 失效；`test-ohos-hap.sh:1612` 硬编码 `passed=26 failed=0`（`FG-15`） |

### 4.2 重点分流对比：`Linux Wayland` vs `Linux X11`

`repo_map.json` 证实**已实现双协议独立模块**（`has_both_wayland_and_x11: true`：`linux/wayland/` 6 文件 + `linux/x11/` 9 文件 + 共享 `dbus_wire.rs`/`atspi_dbus.rs`/`portal.rs`）。

| 维度 | `Linux Wayland` | `Linux X11` |
| :--- | :--- | :--- |
| **渲染管线** | **领先**：Weston + Lavapipe `SceneDirect` 零 SHM smoke 真实通过（`ci.yml:115-140`），缺 `zwp_linux_dmabuf_v1`（`wl_shm` 经 tempfile write_all）与合成器断连 E2E | **严重滞后（`FG-08`）**：`SceneDirect` 忽略 `viewport`/`scale_factor`、零 `register_font_bytes`（丢字形）、硬编码 screen 0、首错永久锁死 CPU 回退、无 GPU/golden CI |
| **输入 / IME / DPI** | 基础 IME/剪贴板/DnD 可用；缺 `zwp_tablet_manager_v2`、`zwp_pointer_gestures_v1` 与真实 Orca 读屏 E2E | **缺失**：`x11/input.rs:128-141` 仅纯 Rust `ImeBridgeState`（零 `XOpenIM`/`XCreateIC`）；仅连接时 RANDR DPI；无 `XInput2` 多指/压感；**零 VSync 驱动** |
| **混合嵌入与桌面壳** | `HybridSurfaceHost::mount` 无条件返回 `CapabilityDenied`（`FG-13`） | 唯一原生桌面 `ReparentWindow` 实现（矩形裁剪，未发 SHAPE 包） |
| **共同缺口** | 零 `StatusNotifierItem` / `dbusmenu` / `RegisterHotKey`（`PC-05`）；`linux-portal` 默认关闭未入 CI 且零调用方（`FG-18`/`IC-09`）；`atspi_dbus.rs` 仅单测无活体总线 E2E（`PC-10`） | 同左 |

### 4.3 `Web` 与原生端落差

- **渲染架构落差（`PC-02`）**：`web/canvas.rs:1406` 无条件拒绝 `SceneDirect`，无 `wasm32` GPU 矢量/字形图集光栅器，每帧以 `CpuPixels` 经 Canvas2D/WebGPU 全屏上传（基线 `FG-21`/`FG-22` 仍 `OPEN`）。
- **并发与输入队列**：`wasm32` 无 Web Worker `ComputePool`；`take_inputs()` 绕过独立 shell/matchMedia 队列（`IC-10`）；缺 `ResizeObserver`/`dppx` 动态监听、`navigator.clipboard.read`、`Notification`/`showOpenFilePicker`；默认 demo 禁用 `embedded-cjk-font` 与 `cjk-segmentation`。
- **包体与工具链**：真实 `-O1` 构建紧贴 `1.2 MiB` 预算线（仅约 `+3 KiB` 余量），但仓库内未自动记录趋势且本地残留未追踪 `pkg/` (9.5 MB) 与 `pkg12/` (3.5 MB)；`e2e-cron.yml:51` 硬编码 `wasm-bindgen-cli 0.2.130`。
- **亮点**：唯一除 X11 外真实挂载原生视图（DOM `div` 嵌套裁剪）的后端，拥有真实 `rAF` 帧节奏、CSS `matchMedia` 深浅色监听与 `web-cdp` 阻断 CI。

### 4.4 其余 4 端诊断摘要

- **`macOS`（最成熟桌面端，但非 `L3` 全绿）**：拥有唯一 `T5-05=L3` 核准 CI、真实 Metal `SceneDirect`、`harness=false` `NSVisualEffectView` 与 `NSTextInputClient` 测试、剪贴板/托盘/状态栏。短板：`attach_with_config` 未接线导致始终 `SdrSrgb`（`FG-09`）；`mac_hybrid_mount` 仍 `CapabilityDenied`（`FG-11`）；缺全局热键与通知；`CVDisplayLink` 未接入生产帧循环且已弃用（`IC-05`）；`forma-inspect --no-default-features` 失败（`FG-03`）；`live_ax_attach_e2e` 未在 macOS 运行（`FG-01`）。
- **`Windows`**：唯一运行 `live_ax_attach_e2e` 真实命名管道 UIA 附着测试（`platform-matrix.yml:75`），具备 `WM_NCHITTEST`/DWM 毛玻璃/`RegisterHotKey`/`CommDlgExtendedError`。短板：CI 仅 DX12 WARP 软光栅；`win32_hybrid_mount` 仍 `CapabilityDenied`（`FG-10`）；缺 TSF IME（`WM_POINTER`/触控笔缺失）、Toast 通知、托盘图标菜单、`IFileSaveDialog`；`Win32VsyncDriver` 未轮询（`IC-05`）；UIA relation 属性返回 `VT_EMPTY`。
- **`Android`**：`android/surface.rs` 已去掉硬编码 `true` 并支持基础 safe-area/折叠屏上报接口。短板：**`android-emulator` CI 仍 `exit 2 runner-pending`（`FG-19`）**；`HybridSurfaceHost` attach 后仅写 map（`FG-14`）；NDK 剪贴板/DnD 仍 `CapabilityDenied`（`PC-03`）；缺生产 `InputConnection`、内置 `FoldingFeature` 监听、通知/权限/深链与 golden 校验。
- **`iOS`**：拥有真实 `ios-simulator` CI、Swift `CADisplayLink`、`safeAreaInsetsDidChange()` 与深色模式监听（`FormaUIKitHost.swift:707`）。短板：CI 跳过 `rquickjs` 与 goldens（`PC-07`）；`HybridSurfaceHost` 仅写 map（`FG-14`）；缺键盘 inset 转发、完整 `UITextInput` 深度、`UITouchTypePencil`、剪贴板/通知/权限/深链、`WideColor`/HDR（`IC-06/07`）与 VoiceOver E2E。

---

## 五、超越 Qt / Flutter / Tauri 的代差差距评估

| 维度 | FormaUI 现状 | 对标 Qt / Flutter / Tauri | 判断 |
| :--- | :--- | :--- | :--- |
| **微内核极简与内存安全** | 零外依 `forma-kernel` **`11,010 / 15,000` LOC**；`T2-01` Push-Pull DAG 获红队核准 `L3`（Miri strict-provenance） | Qt/Flutter 内核庞大；Tauri 绑定系统 WebView 黑盒 | **已领先**（需修 `no_std` 单测编译与 `dep_depth` 递归） |
| **AI 原生语义树与治理** | 内置 `forma-ax` + AccessKit Wire v4 + `HitlLedger` + SHA-256 `AuditJournal` + 3-leg `e2e-governance-smoke.sh` | Qt/Flutter/Tauri 均无内置 AI-native MCP/HITL 审计治理链路 | **已领先**（但须修 `FG-04` APCA 硬编码、补 Live 读屏 & OHOS ABI v3） |
| **确定性排版与零 WebView 体积** | `Arc<parley::Layout>` 共享塑形、跨端位级一致排版；无系统 WebView 运行时包袱 | Tauri 依赖 WebView（跨 OS 字体指标不一致）；Flutter 需携带完整 Skia/Impeller | **局部领先**（但缺 RGB 子像素 AA、CJK/Emoji 字库、Web `-O1` 仅余 ~3 KiB 余量） |
| **多窗口与原生桌面壳** | Win/macOS/Wayland 基础多窗口与毛玻璃成立；托盘/菜单/热键仅 macOS/Win32 局部可用 | Qt/Tauri 原生桌面壳完备（含 Linux StatusNotifier/热键、跨 OS 文件对话框/通知） | **明显落后**（`PC-05`、`HarmonyOS-PC` 缺 `createWindow` 与脚本漂移） |
| **混合原生视图嵌入** | 仅 X11（矩形）与 Web（DOM）挂载真实视图，其余 7/9 后端 fail-closed 或仅写 map | Qt `QWebEngineView`、Flutter Platform Views、Tauri 原生 WebView 全面成熟 | **严重落后**（`PC-01` / `FG-10..14`） |
| **跨端像素一致性** | 仅 `macos-aarch64` Metal 单一基线 7 张（缺 `BackdropBlur`/HDR/P3/DPR>1）；X11/iOS/Android/OHOS 零 golden | Flutter 金标与 Skia/Impeller 跨端回归 mature；Tauri 依赖浏览器渲染标准 | **明显落后**（`PC-07`；须把 CPU/GPU/Web/X11/Mobile 拉入统一基线矩阵） |
| **多模态输入 / IME / i18n** | 底层具备 `query_system_locale`、`run_layout_with_text_dpr_dir` 与 macOS BiDi 快照，但未接线 | Qt/Flutter 完备支持 TSF/XIM/OH_InputMethod/ICU/CLDR 与双向出站拖拽 | **明显落后**（无跨应用出站拖拽、缺 X11 XIM/Win32 TSF/OHOS IME） |
| **零拷贝 GPU 视频 / HDR** | 单 Forma encoder Dual-Kawase 模糊已实装，但 `register_external_texture_import` 仅计数、`attach_with_config` 未接线、`vello 0.9` 私有提交 | Flutter Impeller 与 Qt RHI 支持完整外部纹理绑定与广色域/HDR | **明显落后**（`FG-06`/`FG-09`/`FG-22`/`PC-02`） |

---

## 六、分阶段改造路线图（SDD v5，按架构返工成本从高到低排序）

### P0 止血（阻断 CI / 假绿清零 / 契约失配，返工成本低但影响全局可信度）

| 优先级 | 改造项 | 对应问题 | 机检验收标准（禁止人工目测） |
| :---: | :--- | :--- | :--- |
| P0-1 | **修复 `no_std` 单测编译断链**（`crates/forma-design/src/state/collections.rs:1121`、`crates/forma-kernel/src/accesskit.rs:1021,1023`、`crates/forma-layout/src/world.rs:1109,1191`） | `FG-02`、`T2-RISK-01` | `cargo test -p forma-design --no-default-features --lib --no-run && cargo test -p forma-kernel --no-default-features --lib --no-run && cargo test -p forma-layout --no-default-features --lib --no-run` 全退出 `0`；`ci.yml:190` 绿 |
| P0-2 | **修复 `forma-inspect --no-default-features` E2E 与硬编码 APCA** | `FG-03`、`FG-04` | `cargo test --manifest-path apps/forma-inspect/Cargo.toml --no-default-features` 退出 `0`；`! grep -n 'APCA_PASS_RGBA' apps/forma-inspect/src/ui/overlay_pane.rs` 且新增低对比度失败断言测试通过 |
| P0-3 | **修复 `gpu.rs:2613,2648,2740` 早退跳过、清理 `ComputePool` 吞 panic 与 `dep_depth` 递归上限** | `FG-07`、`FG-21`、`T2-RISK-05` | `! grep -nE 'if !super::gpu_available\(\) \{ return' crates/forma-render/src/gpu.rs`；新增 worker panic 传回 JoinHandle/Error 单元测试与深层 `dep_depth` 防栈溢出测试通过 |
| P0-4 | **修复 `libpasteboard.so` `dlopen` 泄漏、`build-ohos-host.sh` `EntryAbility.js` 漂移与 `test-ohos-hap.sh` 硬编码计数** | `FG-15`、`FG-16`、`FG-17` | `harmonyos/ffi.rs` 使用 `DlHandleGuard` 包裹 `libpasteboard.so`；`grep -q 'setFormFactor' scripts/build-ohos-host.sh && grep -q 'applyPcWindowChrome' scripts/build-ohos-host.sh`；`test-ohos-hap.sh` 动态解析 `passed=N failed=0`（`! grep -q 'passed=26' scripts/test-ohos-hap.sh`） |
| P0-5 | **修正 CI 引用与工具链漂移**（锁 `nightly` 日期、`e2e-cron.yml` 从 `Cargo.lock` 读 `wasm-bindgen-cli` 版本、清理未追踪 `pkg/`/`pkg12/`、`cross-check.sh` 去静默跳过、补齐 34 处 `// SAFETY:`） | `FG-01`、`FG-20`、`T3-RISK-05`、`T5-R5` | `! grep -rn 'dtolnay/rust-toolchain@nightly' .github/workflows/`；`wasm-bindgen` 版本动态读取且 `test ! -e examples/forma-shell-web-demo/pkg12`；34 处 `unsafe {` 均有 5 行内 `SAFETY:` 注释脚本退出 `0` |

### P1 补齐（高架构返工成本优先：ABI / 混合嵌入 / X11 / 空转收割）

| 优先级 | 改造项 | 对应问题 | 机检验收标准（禁止人工目测） |
| :---: | :--- | :--- | :--- |
| P1-1 | **HarmonyOS C-ABI v3 升级（`NEEDS-ABI-V3`）+ `OH_Vulkan` / `SceneDirect` 接通 + `panic=unwind` 验证** | `FG-12`、`FG-22`、`IC-11`、`IC-12`、`PC-04/06/10` | `FORMA_OHOS_ABI_VERSION == 3`；导出 `NodeContent`、`Pc2In1`、`ContrastMode::High`、`live_region/relations/agent_actions`；`HarmonyosSurface` 支持 `SceneDirect` 测试通过；去掉 `discard-eh.lds` 或用错误码替代 `catch_unwind` |
| P1-2 | **`HybridSurfaceHost::mount` 全端真实实现**（Win32 `IDCompositionVisual`/`WebView2`、macOS `NSView`/`WKWebView`、Wayland 子 `wl_surface`、Android `SurfaceView`/iOS `UIView`） | `FG-10..14`、`PC-01` | 8 端真实挂载/裁剪/Z-order/卸载集成测试不返回 `CapabilityDenied` 或纯 map 插入；`CapabilityDenied` 审计白名单显著收敛 |
| P1-3 | **Linux X11 对齐 Wayland（`viewport`/`scale_factor`/`register_font_bytes`/多屏/XInput2/XIM/VSync）与默认开启 `linux-portal` 入 CI** | `FG-08`、`FG-18`、`IC-09`、`PC-04/07/08` | `platform-matrix.yml` `linux-x11` 执行 `--features gpu` + `capture --check --backends cpu,gpu`；`grep -q 'register_font_bytes' crates/forma-platform/src/linux/x11/surface.rs`；`x11/input.rs` 调用 `XOpenIM`/`XCreateIC`；`linux-portal` 在 CI 跑通并被 Wayland/X11 surface 调用 |
| P1-4 | **收割全部 S/M 级高性价比空转能力**：`FrameEngine` 接 `run_layout_with_text_dpr_dir` + `query_system_locale()`、`attach_with_config` 接 DisplayP3/HDR、`Router` 入应用、Web 统一 event drain、`Display::Grid` DSL、`FenwickHeights` 入 `DataTable`/`LogViewer` + `bench-gate --variable-height`、`VsyncDriver` 入生产帧循环 | `IC-01..05`、`IC-07`、`IC-08`、`IC-10`、`FG-09` | `grep -rn 'run_layout_with_text_dpr_dir\|query_system_locale\|attach_with_config\|vsync_driver_mut' crates/forma-runtime crates/forma-platform apps examples` 均有生产调用命中；`ci.yml:503` 包含 `--variable-height`；`codegen-ir --check-widget-catalog` 增加行为级测试而非仅校符号名（`FG-05`） |
| P1-5 | **真机 / 模拟器 CI 闭环与 OS 壳补齐**：点亮 `android-emulator`、`harmonyos-mobile`、`harmonyos-pc` 三个 runner 并消除 `exit 2`；补 Linux `StatusNotifierItem`/热键、macOS 全局热键/通知、Win32 Toast/托盘菜单/`IFileSaveDialog`、OHOS/Android 剪贴板、`live_ax_attach_e2e` 扩至 Linux `at-spi2-bus` 与 macOS | `FG-19`、`PC-03/05/07/10` | `platform-matrix.yml` 零 `exit 2 runner-pending` job；Android/iOS/OHOS/X11/Linux-AT-SPI2 均有非 build-only 运行时 CI 绿灯 |

### P2 超越（形成对 Qt / Flutter / Tauri 的硬代差）

| 优先级 | 改造项 | 对应问题 | 机检验收标准（禁止人工目测） |
| :---: | :--- | :--- | :--- |
| P2-1 | **Web `wasm32` 原生 GPU 矢量/字形图集光栅器 + Web Worker `ComputePool` + 包体预算守门** | 基线 `FG-21`/`FG-22`、`T4-RISK-05/06` | `web/canvas.rs` 接受 `PresentFrame::SceneDirect`（去每帧 `CpuPixels` 全屏上传）；CI 记录 WASM gzip/raw 体积趋势并卡死 `< 1.2 MiB` 且保留 `>= 64 KiB` 余量 |
| P2-2 | **真实外部纹理零拷贝绑定/合成 + `WideColor` 全管线穿透 + 渲染器脏区模糊优化** | `FG-06`、`IC-06`、`T1` 风险、`T4-RISK-03` | `register_external_texture_import` 绑定并合成真实 `wgpu::Texture` 且零 CPU 回读测试在硬件 GPU runner 通过；`WideColor` 突破 `Rgba8Unorm`；`CPU_GPU_SCENES` 覆盖 `BackdropBlur`/HDR/P3/DPR>1 且 `deterministic_atlas` 接入 GPU |
| P2-3 | **跨端多基线黄金像素矩阵 + 性能/冷启动/RSS 门禁 + GPU ASan/LSan** | `T4-RISK-08`、`T5-R1` | `tests/goldens/manifest.json` 覆盖多 OS（macOS/Windows/Linux Wayland+X11/Web/iOS/Android）并纳入 `BackdropBlur` 与 DPR>1；CI 强制输出并校验 `ttff_ms` 与峰值 RSS 上限 |
| P2-4 | **文本/编辑与全栈开发者体验超越**：RGB 子像素 AA、CJK/Emoji/BiDi 完整回退与 ICU 分词/CLDR 格式化、跨应用出站拖拽、`.fuic` 热重载增量编译 | `F2`、`F3`、`T5-R4` | `forma-cli` 热重载支持 `.fuic` 增量更新 E2E 通过；BiDi 视觉光标移动、Emoji 位图/COLR 与出站拖拽测试跨桌面 3 端通过 |

---

*报告生成时间：2026-12-31（严格基于 `.audit/*.json` 与 `git show 91798d6:.audit/*` 生成，总控编排层未直接读取任何业务/引擎源码）。*
