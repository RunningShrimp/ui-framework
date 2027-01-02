# FormaUI 跨平台统一 UI 框架终审架构验收报告（SDD v5 合入后第三轮复审）

> **元数据（Header Metadata）**
>
> - **`audit_round`**: `round3_post_sdd_v5`（分支：`feat/v5-reaudit`）
> - **当前基线 SHA**: `c6825fc`（`c6825fcf4e435f291164cc17e4366d6d9b98b169`，`main`）
> - **PR 合并链**: PR `#10` `e91024b`（`Merge pull request #10 from RunningShrimp/feat/wave47-web-gpu-ext-textures-goldens-and-dx` → `dev`） → PR `#11` `c6825fc`（`Merge pull request #11 from RunningShrimp/dev` → `main`）
> - **上一轮 v4 基线 SHA**: `91798d6`（v4 报告快照见 `git show 0c4a57d:.audit/FINAL_AUDIT_REPORT.md`；切勿混淆 v4 与 v5 结论）
> - **审计范围**: `11` 个核心 crate（L0–L4 DAG，合计 **`251,860`** Rust LOC，其中 `forma-kernel` = **`11,693 / 15,000`** LOC，零外部依赖、`no_std + alloc`），`AGENTS.md` = `2,841 / 3,000` 字符；覆盖 `19` 个 workspace member + `6` 个 standalone manifest + `5` 个非 Rust/宿主包（`forma-ts`、`forma-demo-ts`、`forma-window-demo`、`forma-ios-host`、`forma-ohos-host`）；全量审计 **8 个目标端**：`Windows`、`Linux`、`macOS`、`HarmonyOS-PC`、`HarmonyOS-Mobile`、`Web`、`Android`、`iOS`。
> - **黑板证据链**: [repo_map.json](file:///Users/rs/Desktop/project/ui-framework/.audit/repo_map.json)、[func_F1.json](file:///Users/rs/Desktop/project/ui-framework/.audit/func_F1.json)、[func_F2.json](file:///Users/rs/Desktop/project/ui-framework/.audit/func_F2.json)、[func_F3.json](file:///Users/rs/Desktop/project/ui-framework/.audit/func_F3.json)、[func_F4.json](file:///Users/rs/Desktop/project/ui-framework/.audit/func_F4.json)、[func_F5.json](file:///Users/rs/Desktop/project/ui-framework/.audit/func_F5.json)、[tech_T1.json](file:///Users/rs/Desktop/project/ui-framework/.audit/tech_T1.json)、[tech_T2.json](file:///Users/rs/Desktop/project/ui-framework/.audit/tech_T2.json)、[tech_T3.json](file:///Users/rs/Desktop/project/ui-framework/.audit/tech_T3.json)、[tech_T4.json](file:///Users/rs/Desktop/project/ui-framework/.audit/tech_T4.json)、[tech_T5.json](file:///Users/rs/Desktop/project/ui-framework/.audit/tech_T5.json)、[cross_redteam.json](file:///Users/rs/Desktop/project/ui-framework/.audit/cross_redteam.json)（只读合成，未触碰任何引擎/业务源码）。
> - **`l3_l4_spot_checks` 终审分布（共 `118` 项：`6` 个全域 L3 单元格 + `112` 个子项 L3 宣称）**:
>   - `VERIFIED_L3`: **`7`**
>   - `VERIFIED_L3_WITH_CAVEAT`: **`44`**
>   - `DOWNGRADED_TO_L2`: **`65`**
>   - `DOWNGRADED_TO_L1_FAKEGREEN`: **`2`**（`T4-03` Linux、`T3-10` macOS）
>   - **汇总 `7 / 44 / 65 / 2`**；全域矩阵 **`0` 个 L3/L4 存活**（Stage 2 提出的 `6` 个全域 L3 全部降级为 `L2`，`2` 个 Func 全域 L2 降级为 `L1-FakeGreen`）。
> - **双轨对账统计**: 虚假的绿（Fake Greens） **`17`** 项（`0 critical / 6 high / 10 medium / 1 low`，较 v4 的 `22` 项 `-5`，critical 清零）；空转能力（Idle Capabilities） **`10`** 项（较 v4 的 `12` 项 `-2`）；平台断层（Platform Gaps） **`14`** 项（较 v4 的 `10` 项 `+4`，审计颗粒度进一步拆细）。
> - **反作弊扫描摘要（Anti-Cheat Scan）**:
>   - `CapabilityDenied`: `crates/` 总计 `367`（生产 `154` / 测试 `213`）；`crates/forma-platform/src` 总计 `211`（生产 `59` / 测试 `152`；生产分布：`src` `12`、`win32` `11`、`macos` `10`、`android` `6`、`web` `6`、`harmonyos` `5`、`ios` `4`、`linux` `2`、`linux/x11` `2`、`linux/wayland` `1`）。
>   - `todo!`/`unimplemented!`: 生产 **`0`**（4 处仅在测试/夹具：`codegen_ir.rs:3169,3173`、`extension.rs:2329,2335`）。
>   - 纯库生产 `unwrap()`/`expect()`: **`0`**（`linux/portal.rs:1714-1902` 的 5 处均位于 `#[cfg(all(test, ...))] pub(crate) mod mock_bus`）。
>   - `unsafe` `// SAFETY:` 卫生: `crates/` 生产 `unsafe` 块 `789` 个（12 行回看缺失 **`0`**），`bindings/` 缺失 **`0`**，`packages/` 缺失 **`0`**；**`examples/android-e2e/src/host.rs` 缺失 `28` 个**（4 行回看口径；`tech_T3.json` 以 6 行窗口统计为 `24` 个，均属外层示例宿主）。
>   - `#[ignore]` 测试: 共 **`7`** 个（CI 实跑 `2`、自派生子进程辅助 `3`、**CI 孤儿 `2`**：`wayland/hybrid.rs:1097` 与 `x11/tests.rs:2286`）。
>   - CI 诚实度: `continue-on-error: true` = **`0`**；静默 `exit 0` 跳过 = **`0`**；诚实 `hardware-gated-exit2` = **`2`**（`harmonyos-mobile`、`harmonyos-pc`；v4 为 `3`，`android-emulator` 已在 v5 转正为真实 `e2e-emulator`）；`nightly-2026-10-15` 锁定版本但 action ref 使用 `dtolnay/rust-toolchain@master`（`ci.yml:478,494`）；`scripts/lsan-gpu.supp` 仅 **`5`** 条驱动规则；`ci.yml:276` 含 `--allow-skip-podman`；`e2e-cron.yml:77,95` 使用 `--disable-gpu`、无 EXIT trap、`if-no-files-found: ignore`。
>   - **WASM 体积透明对账（双口径并列）**:
>     - `web_slim_probe`（`gzip-9`，`wasm-opt -O1 --converge`，`binaryen version_134.a` SHA-256 锁定）：`410,350 B` / 天花板 `1,192,755 B`（余量 **`+782,405 B`**，见 `ADR-026:27-28` 与 [cross_redteam.json](file:///Users/rs/Desktop/project/ui-framework/.audit/cross_redteam.json)）。
>     - `full_demo`（`gzip-9`，同一天花板 `1,258,291 B`）：
>       - 来源 A（`.audit/cross_redteam.json` 与 `ADR-026:27-28`）：**`1,255,781 B`**（余量 **`+2,510 B`**，约 `0.20%`）。
>       - 来源 B（`docs/acceptance/wave-47-reaudit-packet.md` Wave 47 Exit Gate）：**`1,258,035 B`**（余量 **`+256 B`**，约 `0.02%`）。
>       - 说明：本轮为只读终审未重跑 WASM 构建，两份快照相差 `2,254 B`（均指向**刀锋边缘余量不足**的同一工程风险），须在 CI 中直接归档产物 JSON 消除文档快照漂移。
> - **Golden Manifest v2 诚实度**: `schema_version = 2`，共 `51` 条目，已验证 **`13/51`**（`macos-aarch64` `12/12`、`web-chromium` `1/1` 且采集宿主为 `macos-aarch64`），`PENDING-CI-REMOTE` **`38/51`**（`linux-wayland` `0/12`、`linux-x11` `0/12`、`windows-x64` `0/12`、`android-emu` `0/1` 且 `arch='x86_64'` 与 CI `'arm64-v8a'` 漂移、`ios-sim` `0/1`）；`HarmonyOS-PC` 与 `HarmonyOS-Mobile` 完全缺席 `KNOWN_PLATFORMS` 与 `manifest.json`。

---

## 一、功能域 5×8 真实成熟度矩阵（终审裁决版）

> **强制裁决规则**：本表 40 个单元格严格采用 [cross_redteam.json](file:///Users/rs/Desktop/project/ui-framework/.audit/cross_redteam.json) 中 `final_adjudicated_func_matrix` 的终审裁决值（已执行 `L1-FakeGreen` 覆写），括号内标注与上一轮 v4 终审基线 `91798d6` 的变化对照。

| 功能域 | Windows | Linux | macOS | HarmonyOS-PC | HarmonyOS-Mobile | Web | Android | iOS |
| :--- | :--- | :--- | :--- | :--- | :--- | :--- | :--- | :--- |
| **F1 组件与布局** (`widgets_layout`) | **`L2`** *(v4: L2 →)* | **`L2`** *(v4: L2 →)* | **`L2`** *(v4: L2 →)* | **`L1-FakeGreen`** *(v4: L1；Stage 2 raw L2↓)* | **`L1-FakeGreen`** *(v4: L1；Stage 2 raw L2↓)* | **`L2`** *(v4: L2 →)* | **`L2`** *(v4: L2 →)* | **`L2`** *(v4: L2 →)* |
| **F2 文本、IME 与国际化** (`text_ime_i18n`) | **`L2`** *(v4: L2 →)* | **`L2`** *(v4: L2 →)* | **`L2`** *(v4: L2 →)* | **`L1`** *(v4: L1 →)* | **`L1`** *(v4: L1 →)* | **`L2`** *(v4: L2 →)* | **`L2`** *(v4: L2 →)* | **`L2`** *(v4: L2 →)* |
| **F3 交互、焦点与路由** (`interaction_nav`) | **`L2`** *(v4: L2 →)* | **`L2`** *(v4: L2 →)* | **`L2`** *(v4: L2 →)* | **`L1`** *(v4: L2 ↓)* | **`L1`** *(v4: L2 ↓)* | **`L2`** *(v4: L2 →)* | **`L2`** *(v4: L2 →)* | **`L2`** *(v4: L2 →)* |
| **F4 窗口与系统 UX** (`window_os_ux`) | **`L2`** *(v4: L2 →)* | **`L2`** *(v4: L2 →)* | **`L2`** *(v4: L2 →)* | **`L1`** *(v4: L1 →)* | **`L1`** *(v4: L1 →)* | **`L2`** *(v4: L1 ↑)* | **`L2`** *(v4: L1 ↑)* | **`L2`** *(v4: L2 →)* |
| **F5 混合嵌入、无障碍与系统集成** (`hybrid_a11y_sys`) | **`L2`** *(v4: L2 →)* | **`L2`** *(v4: L1-FakeGreen ↑)* | **`L2`** *(v4: L2 →)* | **`L1`** *(v4: L1 →)* | **`L1`** *(v4: L1 →)* | **`L2`** *(v4: L2 →)* | **`L2`** *(v4: L1 ↑)* | **`L2`** *(v4: L1 ↑)* |

### v4（`91798d6`）→ v5（`c6825fc`）功能域变化汇总

| 统计项 | v4 终审 (`91798d6`) | v5 终审 (`c6825fc`) | 变化 |
| :--- | :---: | :---: | :---: |
| **`L3`（全域）** | `0/40` | `0/40` | `0` |
| **`L2`（全域）** | `27/40` (`67.5%`) *(raw 28)* | **`30/40` (`75.0%`)** *(raw 32)* | **`+3` 格** |
| **`L1`（诚实缺口）** | `12/40` (`30.0%`) | `8/40` (`20.0%`) | `-4` 格 |
| **`L1-FakeGreen`（红队降级）** | `1/40` *(`F5 Linux FG-18`)* | `2/40` *(`F1 OHOS-PC/Mobile`)* | `+1` 格 |

- **实质提升（`+5` 格由 `L1/L1-FakeGreen → L2`）**：
  - `F4 Web`（`L1 → L2`）：真实 `devicePixelRatio` 缩放 + Chrome CDP 验证的 `webglcontextlost`/`webglcontextrestored` 恢复与 Canvas2D 回退。
  - `F4 Android`（`L1 → L2`）：API 35 模拟器 CI 转正，真实 `WindowInsets` + 反射式 `FoldingFeature` + `displayMetrics.density` 接线。
  - `F5 Linux`（`L1-FakeGreen → L2`）：修复 v4 `FG-18`——`linux-portal` 入 CI 并落地纯 Rust AT-SPI2 D-Bus 活体会话测试（`FORMA_REQUIRE_LIVE_ATSPI=1`）+ Wayland `wl_subsurface` / X11 `SHAPE`。
  - `F5 Android`（`L1 → L2`）：打通 JNI 混合视图队列（`FrameLayout` + `SurfaceView`/`TextureView`）与 `FormaAxProvider`（API 35 实跑）。
  - `F5 iOS`（`L1 → L2`）：Swift UIKit 双视图 `UIView`/`WKWebView` 混合宿主与 `UIAccessibilityElement` 投射进入 Simulator CI。
- **更严格复审回调（`-2` 格 `L2 → L1` + `2` 格 `L2 → L1-FakeGreen`）**：
  - `F3 HarmonyOS-PC` / `F3 HarmonyOS-Mobile`（`L2 → L1`）：暴露出 C++ `DispatchAxisEventCB`/`DispatchHoverEventCB` 仅打日志丢弃、`capi.rs` 缺滚轮/剪贴板/UDMF 导出、仅 12 个导航键（`key_name=None`）、Mobile 仅单点触控、PC 虚假声明 `UDMF_DRAG_DROP` 但 `drain_drag_drop_events` 恒空且 `start_drag` 恒拒，叠加 `hardware-gated-exit2`。
  - `F1 HarmonyOS-PC` / `F1 HarmonyOS-Mobile`（Stage 2 raw `L2` → 终审 **`L1-FakeGreen`**）：`EntryAbility.ets:114-118` 硬编码 `contrastMode=0`/`reducedMotion=false`、`ControlSkinSpec::for_platform` 把 PC 与 Mobile 折叠进同一 `HarmonyCapsule`、OH_Vulkan `SceneDirect` 恒返 `CapabilityDenied`、且 CI 无 OHOS SDK（`exit 2`）。

### 核心回答：对标 Qt / Flutter / Tauri 缺哪些能力？8 端齐不齐？

1. **非鸿蒙 6 端实现“全部 L2 拉齐”，鸿蒙 2 端全面掉队**：`Windows`、`Linux`、`macOS`、`Web`、`Android`、`iOS` 在 `F1–F5` **30/30 格全部达到 `L2`**，无一 `L1`；而 `HarmonyOS-PC` 与 `HarmonyOS-Mobile` 在 `F1–F5` **10/10 格全部停在 `L1` / `L1-FakeGreen`**。**8 端仍不齐，鸿蒙是唯一的系统性短板带。**
2. **对标 Qt / Flutter / Tauri 仍缺的关键功能**：
   - **控件深度**：Rust DSL 与 Forma-TS `RichEditor` 仍是纯文本多行框壳子（`FG-17`）；`MenuBar` 在 `mount.rs:530` 为空分支无下拉子菜单；`PullToRefresh`/`SwipeActionRow` 缺内置手势绑定；`Popover` 仅文本、`Tooltip` 无 hover/focus 触发；Rust `DatePicker`/`CalendarView` 未按月初星期偏移对齐；`ContainerQueryBox`/`ResponsiveGrid` 非实时 Taffy 尺寸驱动；粘滞表头 `VIRTUAL_STICKY_HEADER_Y_KEY` 算而不渲染（`FG-10`）。
   - **多模态输入与系统集成**：Windows 缺 `WM_POINTER*`/触控/压感笔；macOS 缺触控板捏合/旋转手势且托盘无图标/菜单/点击事件（`FG-03`）；Linux 缺 Wayland `zwp_tablet_manager_v2`、X11 入站 `INCR` 剪贴板及 `portal.rs` reduced-motion；Android/iOS/OHOS/Web 的 `OsShell` 文件对话框/通知/权限均为缺省 `CapabilityDenied`；**跨端深链（`F5-05`）仅 Web 为 `L2`，其余 7 端全为 `L0`**；`FrameEngine`/DSL 完全未接线 `DragDropEvent`。
   - **字体与国际化**：仓库仅内置 Latin（607 KiB）和 CJK（1.7 MiB），**无内置 Arabic 与 Color Emoji 字体**；`forma-text::intl` 零生产调用方且与 `forma-design::i18n` 复数规则分叉；`GlyphCacheKey` 遗漏 `direction` 与 `locale`；Web 端编译禁用了视觉 BiDi `CaretAffinity` 导航（`engine/text.rs:1657`）。

---

## 二、技术域 5×8 引擎健康度矩阵（终审裁决版）

> **强制裁决规则**：本表 40 个单元格严格采用 [cross_redteam.json](file:///Users/rs/Desktop/project/ui-framework/.audit/cross_redteam.json) 中 `final_adjudicated_tech_matrix` 的终审裁决值；同时显式标注被红队从 Stage 2 `L3` 降级的 **6 个全域单元格**与 **2 项子项 `L1-FakeGreen`**。

| 技术域 | Windows | Linux | macOS | HarmonyOS-PC | HarmonyOS-Mobile | Web | Android | iOS |
| :--- | :--- | :--- | :--- | :--- | :--- | :--- | :--- | :--- |
| **T1 渲染与图形管线** (`render_graphics`) | **`L2`** *(v4: L2 →)* | **`L2`** *(v4: L2 →)* | **`L2`** *(v4: L2 →)* | **`L1`** *(v4: L1 →)* | **`L1`** *(v4: L1 →)* | **`L2`** *(v4: L2 →)* | **`L2`** *(v4: L2 →)* | **`L2`** *(v4: L2 →)* |
| **T2 核心引擎与调度** (`core_engine_sched`) | **`L2`** *(v4: L2 →)* | **`L2`** *(v4: L2 →)* | **`L2`** *(v4: L2 →)* | **`L2`** *(v4: L2 →)* | **`L2`** *(v4: L2 →)* | **`L2`** *(v4: L2 →)* | **`L2`** *(v4: L2 →)* | **`L2`** *(v4: L2 →)* |
| **T3 平台 HAL 与 FFI** (`platform_hal_ffi`) | **`L2`** *(v4: L2；raw L3↓)* | **`L2`** *(v4: L2；raw L3↓)* | **`L2`** *(v4: L2；raw L3↓；子项 T3-10 L1-FG)* | **`L2`** *(v4: L2 →)* | **`L2`** *(v4: L2 →)* | **`L2`** *(v4: L2 →)* | **`L2`** *(v4: L2 →)* | **`L2`** *(v4: L2 →)* |
| **T4 性能、内存与包体** (`perf_mem_binary`) | **`L2`** *(v4: L2 →)* | **`L2`** *(v4: L1-FG ↑；raw L3↓；子项 T4-03 L1-FG)* | **`L2`** *(v4: L2 →)* | **`L2`** *(v4: L1 ↑)* | **`L2`** *(v4: L1 ↑)* | **`L2`** *(v4: L2 →)* | **`L2`** *(v4: L2 →)* | **`L2`** *(v4: L2 →)* |
| **T5 开发体验、测试与 CI** (`devex_test_ci`) | **`L2`** *(v4: L2 →)* | **`L2`** *(v4: L1-FG ↑；raw L3↓)* | **`L2`** *(v4: L2；raw L3↓)* | **`L1`** *(v4: L1 →)* | **`L1`** *(v4: L1 →)* | **`L2`** *(v4: L2 →)* | **`L2`** *(v4: L1 ↑)* | **`L2`** *(v4: L1 ↑)* |

### v4（`91798d6`）→ v5（`c6825fc`）技术域变化汇总

| 统计项 | v4 终审 (`91798d6`) | v5 终审 (`c6825fc`) | 变化 |
| :--- | :---: | :---: | :---: |
| **`L3`（全域）** | `0/40` | `0/40` *(Stage 2 raw `6/40`)* | `0` *(Stage 2 raw `+6`)* |
| **`L2`（全域）** | `30/40` (`75.0%`) *(raw 32)* | **`36/40` (`90.0%`)** | **`+6` 格** |
| **`L1`（诚实缺口）** | `8/40` (`20.0%`) | `4/40` (`10.0%`) | **`-4` 格** |
| **`L1-FakeGreen`（全域格）** | `2/40` *(`T4/T5 Linux FG-02`)* | `0/40` *(另 `2` 子项 L1-FG)* | **`-2` 格** |
| **子项 `L3` 核准** | `2` / `26` | **`7` `VERIFIED_L3` + `44` `WITH_CAVEAT`** / `118` | 核验面扩大 `4.5×` |

- **80 格双轨总计（`Func + Tech`）**：终审 `L2` 由 v4 的 **`57/80` (`71.25%`)** 升至 v5 的 **`66/80` (`82.5%`)**（**`+9` 格**）；`L1` 由 `20/80` 降至 `12/80`；全域 `L1-FakeGreen` 由 `3/80` 降至 `2/80`；v4 致命阻断 `FG-02`（`--no-default-features` 编译失败）**已彻底修复**。

### Stage 3 交叉红队 8 格全域降级说明（`downgrades_applied` 全表）

| # | 轨道 | 域 | 平台 | 降级 | 关键证据 `file:line` | 降级核心理由 |
| :-: | :--- | :--- | :--- | :---: | :--- | :--- |
| 1 | Tech | `T3_platform_hal_ffi` | `Windows` | `L3 → L2` | `crates/forma-platform/src/win32/ffi.rs:5785-5806` | WebView2 仅 `LoadLibraryW` 探测后立即 `FreeLibrary`（无 `ICoreWebView2`）；打开文件对话框为旧版 `GetOpenFileNameW`；缺 `DwmExtendFrameIntoClientArea`、`WM_POINTERDOWN`/笔压及权限覆盖；`live_ax_attach_e2e.rs` 无活体 UIA 探测。 |
| 2 | Tech | `T3_platform_hal_ffi` | `Linux` | `L3 → L2` | `crates/forma-platform/src/linux/wayland/hybrid.rs:36-40` | Wayland `hybrid.rs` 声明 `wp_viewporter` `crop_rect`/`clip_radius` 但未绑定协议且无圆角视觉裁剪；`wayland/mod.rs:442` 硬编码 `VsyncScheduler::new(60)`、缺 `zwp_tablet_manager_v2`；X11 `clipboard.rs:552` 拒收 `INCR`；`portal.rs` 缺 reduced-motion；2 个真实合成器 `#[ignore]` 测试孤儿化未入 CI。 |
| 3 | Tech | `T3_platform_hal_ffi` | `macOS` | `L3 → L2` | `crates/forma-platform/src/macos/ffi.rs:1940-1956` | `create_status_item` 仅设 `title` 与 `toolTip`（零图标、零 `NSMenu`、零点击回调）；`NSVisualEffectView` frame 随窗口缩放不更新；无边框模式未隐藏红黄绿按钮；`request_permission` 仅处理通知且缺 `query_permission`。 |
| 4 | Tech | `T4_perf_mem_binary` | `Linux` | `L3 → L2` | `crates/forma-render/src/gpu_window.rs:1702-1731` | `T4-03` 宣称 `ExternalTextureTable` L3，但 `GpuWindowBackend` 传 `None`/`None`/`None` 绕过外部纹理与 `WideColorPipeline`，墓碑永不自动淘汰（`1024` 上限）；`bench-gate --variable-height` 仅跑 `headless-state-machine`；`x11/ffi.rs:268-272` `OnceLock` 失败路径漏 `dlclose`；活体 weston/xvfb 二进制未跑 LSan。 |
| 5 | Tech | `T5_devex_test_ci` | `Linux` | `L3 → L2` | `crates/forma-ax/src/live.rs:608-620` | `LiveAxBridge::with_dev_reload` 显式绕过 `GovernanceGate` 与 `AuditJournal`；`manifest.json` 中 Linux 黄金图 **`0/24`** 已验证（`PENDING-CI-REMOTE`）；2 个合成器 `#[ignore]` 孤儿未入 CI；`ci.yml:276` 含 `--allow-skip-podman`，`475,494` 行用 `@master`。 |
| 6 | Tech | `T5_devex_test_ci` | `macOS` | `L3 → L2` | `crates/forma-ax/src/live.rs:608-620` | `LiveAxBridge::with_dev_reload` 绕过治理与审计日志；macOS 上 `bench` `resident_bytes`/`peak_resident_bytes` 返回 `None` 且无 bench-gate/Miri/ASan/LSan；`dev_reload_fuic_rolls_back_malformed_mid_edit_and_keeps_state` 用非原子 `fs::write` 轮询且缺 RAII 清理。 |
| 7 | Func | `F1_widgets_layout` | `HarmonyOS-PC` | `L2 → L1-FakeGreen` | `examples/forma-ohos-host/entry/src/main/ets/entryability/EntryAbility.ets:114-118` | `EntryAbility.ets` 硬编码 `contrastMode=0` 和 `reducedMotion=false`；`ControlSkinSpec::for_platform` 折叠 `HarmonyPc \| HarmonyMobile` 为 `HarmonyCapsule`；OH_Vulkan `SceneDirect` 恒返 `CapabilityDenied`；CI 无 OHOS SDK（`harmonyos-pc` `exit 2`）。 |
| 8 | Func | `F1_widgets_layout` | `HarmonyOS-Mobile` | `L2 → L1-FakeGreen` | `examples/forma-ohos-host/entry/src/main/ets/entryability/EntryAbility.ets:114-118` | 同上，`harmonyos-mobile` 独立 job 同样无 OHOS SDK（`exit 2`）。 |

### 核心回答：底层实现真不真？架构级暗伤？超越主流框架的底座稳不稳？

1. **底座真实性很高，无“空气工程”**：`forma-kernel`（`11,693` LOC，零依赖，`no_std`，Miri `-Zmiri-strict-provenance` 通过，生产 `unsafe`/`unwrap`/`expect`/`todo!` 全为 `0`）、`forma-layout`（Taffy 0.9 真实适配）、`forma-text`（Parley 0.14.0）、`forma-render`（`wgpu 29` + `vello 0.9` + `vello_cpu 0.5.0`）、以及桌面端原生协议栈（Win32 COM/TSF/UIA/DWM、Linux 纯 Rust X11 11.0 wire + Wayland + AT-SPI2 D-Bus + XDG Portal、macOS `objc2`/AppKit/Metal、OHOS C-ABI v3 `25/25` `dlsym` 对齐）均为货真价实的底层实现。**`T2/T3/T4` 在 8 端实现全员 `L2`！**
2. **4 项架构级暗伤**：
   - **渲染“离屏强、窗口弱”割裂**：`ExternalTextureTable` 与 `WideColorPipeline`/`Rgba16Float` 在无头 `GpuBackend`（`gpu.rs`）已实现，但真实桌面窗口 `GpuWindowBackend` 硬编码 `Rgba8Unorm` 并传入 `None, None, None`（`FG-01`）；非 Apple 平台在 `gpu_window.rs:1175` 被强钳制为 `SdrSrgb`，iOS `supports_edr` 硬编码 `false`（`ios/ffi.rs:220`）。
   - **Web 管线与线程模型割裂**：`web/canvas.rs:2384-2425` 在 `Err` 分支提前返回中断 WebGPU→WebGL2→Canvas2D 自动回退，且 `dev.lost` 永久锁死；`SceneDirect` 忽略 `damage`、降级 `BackdropBlur` 为纯色圆角矩形、降级 `WideRect` 为 sRGB8（`FG-02`）；`DEFAULT_WORKER_JS` 仅为 JS `echo`/`sum_u32` 桩（`FG-05`），无 Rust WASM Worker 与 `SharedArrayBuffer`/`Atomics` 环形缓冲；`Closure::once_into_js` 在未触发分支泄漏；`ShelfAtlasPacker` 满页清空而非 LRU；`BoundedImageCache::insert` 仍会插入超预算单图。
   - **引擎层隐藏开销与回滚缺口**：`engine/mod.rs:2199` 在存在 `content_clamps` 或任意 `root inset > 0` 时每次重排全量克隆 `StyleTable`（重创 Android/iOS/OHOS-Mobile）；`composite_layout_cap()` 实际为 `8`（非规范常量 `4`），且文本重结算清空整张 `LayoutCacheTable`；`apply_bytes_rollback_safe` 的 `NodeUndoSnapshot` 遗漏 `editor`/`state_store`；`OP_GRID=0x0F` 缺 `minmax`/`repeat`/`areas`/跨行列。
   - **安全与治理单点破窗**：`LiveAxBridge::with_dev_reload`（`forma-ax/src/live.rs:610-619`）允许任意 `FORMA_ATTACH_TOKEN` 持有者绕过 `GovernanceGate` 与 `AuditJournal` 执行任意 QuickJS 代码（`FG-06`），直接威胁 FormaUI 的核心护城河“可审计 AI 控制面”。

---

## 三、双轨对账冲突总表（`cross_redteam.json`）

### 3.1 全部 17 项【虚假的绿】（Fake Greens，按严重度 High → Medium → Low 排序）

> 含 `2` 项 Stage 3 子项级 `L1-FakeGreen` 强制降级：**`T4-03` Linux（对应 `FG-01`）**、**`T3-10` macOS（对应 `FG-03`）**。v4 唯一 `critical`（`FG-02` `--no-default-features` 编译失败）已在 v5 清零。

| ID | 严重度 | 平台 | 跨轨锚点 (`tag`) | 精确 `file:line` | 宣称 vs 源码证据摘要 | 降级结果 |
| :--- | :---: | :--- | :--- | :--- | :--- | :--- |
| **`FG-01`** | **high** | Windows, Linux, macOS | `gpu_backend_fallback_rendergraph` | `crates/forma-render/src/gpu_window.rs:1702-1731` | 宣称桌面窗口零拷贝外部纹理与 HDR 宽色域；源码中 `GpuWindowBackend` 硬编码 `TextureFormat::Rgba8Unorm`，向 `prepare_composite_plan` 传 `None`、向 `blur.encode_all` 传 `None, None`，`ExternalTextureTable` 与 `WideColorPipeline` 仅在无头 `gpu.rs` 接线，真实窗口完全绕过。 | **★ 子项 `T4-03` Linux: `L3 → L1-FakeGreen`**；`T4` Linux `L3 → L2` |
| **`FG-02`** | **high** | Web | `gpu_backend_fallback_rendergraph` | `crates/forma-platform/src/web/scene_gpu.rs:1216-1234` *(另 `1425-1441`, `web/canvas.rs:2562-2566`)* | 宣称 Web `SceneDirect` 具备脏矩形、背景模糊与宽色域对等能力；源码把 `SceneItem::BackdropBlur` 静默替换为 `push_solid_rrect`（注释推给 `SPEC-V5-06-R2`），把 `WideRect` 截断为 `to_srgb_rgba8()`，且在 `present_frame` 用 `..` 丢弃 `damage`。 | 窗口路径 `L1-FakeGreen`；`T4-02` Web `L3 → L2` |
| **`FG-03`** | **high** | macOS | `os_shell_tray_menu_hotkey` | `crates/forma-platform/src/macos/ffi.rs:1940-1956` | 宣称生产级 macOS 托盘/菜单/热键集成；源码 `create_status_item` 仅调 `setTitle` 与 `setToolTip`，零 `NSImage` 图标、零 `setMenu` `NSMenu`、零点击 target/action 回调或事件发射。 | **★ 子项 `T3-10` macOS: `L3 → L1-FakeGreen`**；`T3` macOS `L3 → L2` |
| **`FG-04`** | **high** | Windows | `hybrid_native_view_embed` | `crates/forma-platform/src/win32/ffi.rs:5788-5806` | 宣称具备 WebView2 混合原生视图能力；源码仅 `LoadLibraryW("WebView2Loader.dll")` → `GetProcAddress` 探测存在性后立即 `FreeLibrary`，未保留任何函数指针，零 `ICoreWebView2` 嵌入。 | WebView2 子路径 `L1-FakeGreen`；`T3-12` / `T3` Win `L3 → L2` |
| **`FG-05`** | **high** | Web | `reactive_engine_threading_sync` | `crates/forma-platform/src/web/worker.rs:19-20` *(另 `compute.rs:155-158`)* | 宣称 Web Worker / COOP/COEP 多线程隔离；源码 `DEFAULT_WORKER_JS` 仅支持 `echo`/`sum_u32`/`panic_test`（抛 JS `Error` 非 Rust WASM panic）/`hang_test`（`setTimeout 60s`）；`cancel()` 硬杀 `slot.terminate()`；`JobOutcome::wait()` 在无 atomics 时静默退化为 `status()`。 | Worker 多线程宣称 `L1-FakeGreen`；`F3-09` Web `L3 → L2` |
| **`FG-06`** | **high** | Linux, macOS, Windows | `devex_hotreload_inspector_ci` | `crates/forma-ax/src/live.rs:610-619` | 宣称受治理审计的 L3 热重载与活体 MCP 附着；源码文档自陈 `with_dev_reload` 开启后 `dev/reload_script` 显式绕过 `GovernanceGate` 和 `AuditJournal`，任意 Bearer token 持有者可执行任意 QuickJS 且无审计留痕（仅 `ReadOnly` profile 拒绝 `-32604`）。 | `T5` Linux/macOS `L3 → L2`；`F5-08`/`F5-09` `L3 → L2` |
| **`FG-07`** | medium | macOS | `frameless_titlebar_backdrop` | `crates/forma-platform/src/macos/surface.rs:547-553` *(另 `macos/ffi.rs:1866-1872`)* | 宣称生产级无边框标题栏与 `NSVisualEffectView` 合成；`effect.setFrame(...)` 仅在 `apply_backdrop_to_window` 调用一次，窗口缩放不更新；`!spec.decorations` 仅设 `FullSizeContentView` 隐藏标题，未隐藏红黄绿 `standardWindowButtons`。 | `T3-03` macOS `L3 → L2` |
| **`FG-08`** | medium | HarmonyOS-PC, HarmonyOS-Mobile | `theme_dark_mode_tokens` | `examples/forma-ohos-host/entry/src/main/ets/entryability/EntryAbility.ets:114-118` *(另 `theme.rs:77`)* | 宣称 OS 主题/对比度/减弱动效自适应及 PC/Mobile DLP 分立；源码硬编码 `formaHost.setAppearance(this.isPcFormFactor, dark, 0, false)`，且 `ControlSkinSpec::for_platform` 将两者合并为 `HarmonyCapsule`。 | `F1` OHOS-PC & Mobile `L2 → L1-FakeGreen` |
| **`FG-09`** | medium | iOS | `theme_dark_mode_tokens` | `examples/forma-ios-host/Sources/FormaIosHost/FormaUIKitHost.swift:406-412` *(另 `session.rs:295-297`)* | 宣称 UIKit 监听深浅色/高对比度/减弱动效并同步主题；`examples/forma-ios-host/Sources/` 下零处调用 `setTheme`，且 `FfiThemeMode` 仅含 `Light`/`Dark`/`HighContrast`（丢失 `Dark+HighContrast` 与 `reduced_motion`）。 | iOS 主题同步 `L1-FakeGreen`（`F1-05` 原为 `L1`） |
| **`FG-10`** | medium | 全部 8 端 | `virtual_scroll_large_list` | `crates/forma-rust-dsl/src/widgets/data.rs:89-95` *(另 `mount.rs:1153`, `forma.js:3617,3985`)* | 宣称 Rust DSL 与 Forma-TS 支持可变行高虚拟化与粘滞表头；`VIRTUAL_STICKY_HEADER_Y_KEY` 写入后零布局/渲染代码消费；TS `DataTable`/`LogViewer` 在传入 `rowHeights` 时仍硬编码 `height: rowH` 且每次重建 O(N) 前缀数组。 | 粘滞表头与 TS 可变行高渲染 `L1-FakeGreen` |
| **`FG-11`** | medium | Linux | `virtual_scroll_large_list` | `crates/forma-cli/src/bench.rs:338-358` | 宣称 `100k --variable-height` 为渲染性能门禁；源码 `measure_variable_window_run` 忽略 `config.gpu`，仅计时纯算术 `VirtualWindowState`，返回 `backend="headless-state-machine"`（零布局/排版/渲染）。 | `T4-05`/`T4-07` Linux `L3 → L2` |
| **`FG-12`** | medium | Linux | `hybrid_native_view_embed` | `crates/forma-platform/src/linux/wayland/hybrid.rs:36-40` *(另 `hybrid.rs:1097`)* | 宣称 Wayland subsurface 支持裁剪与圆角；结构体声明 `crop_rect`（注 `wp_viewporter`）与 `clip_radius`，但从未绑定 `wp_viewporter` 也无圆角视觉裁剪，且 weston 活体测试 `#[ignore]` 孤儿化。 | `T3-12` Linux `L3 → L2` |
| **`FG-13`** | medium | Linux | `theme_dark_mode_tokens` | `examples/forma-workbench/src/main.rs:710-715` *(另 `786,853`, `portal.rs:47,422`)* | 宣称 Workbench 完整主题仲裁；3 处 `run_native` 签名接收并丢弃 `_explicit_theme: bool`；XDG Portal 仅解码 `color-scheme` 与 `contrast`，无 `reduced-motion`。 | `F1-04` Linux `L3 → L2` |
| **`FG-14`** | medium | Windows | `devex_hotreload_inspector_ci` | `crates/forma-cli/tests/dev_reload_e2e.rs:928-931` | 宣称跨端 FUIC 热重载回滚 E2E 覆盖；`dev_reload_fuic_rolls_back_malformed_mid_edit_and_keeps_state` 缺 `#[cfg(unix)]` 却硬编码 `/tmp/ffu-{pid}` 与 `AttachTarget::UnixSocket`（Windows 拒收），Windows 缺 NamedPipe 回滚测试。 | Windows FUIC 回滚测试 `L1-FakeGreen` |
| **`FG-15`** | medium | Android | `theme_dark_mode_tokens` | `examples/android-e2e/src/host.rs:737-746` | 宣称 Android 上报并应用 `DynamicAccentChanged`（API 31+）与 `ReducedMotionChanged`；源码仅缓存 `last_dynamic_accent` 从未重着色 `Theme`，且 `app.set_theme(...)` 遗漏 `reduced_motion`。 | Android 动态取色/减弱动效应用 `L1-FakeGreen` |
| **`FG-16`** | medium | HarmonyOS-PC, HarmonyOS-Mobile | `gpu_backend_fallback_rendergraph` | `crates/forma-platform/src/harmonyos/ffi.rs:481-492` *(另 `gpu_window.rs:1055-1060`)* | 存在 `GpuSurfaceSource::OhosNativeWindow` 与返回 `Ok(PresentedFull)` 的注入 mock 单测；但真实 `present_vulkan_scene_direct` 探测 `VK_OHOS_surface` 后恒返 `CapabilityDenied`（源码本身诚实标注 `PENDING-HARDWARE-OHOS`）。 | Mock hook 测试 `L1-FakeGreen`（真实路径诚实降级） |
| **`FG-17`** | **low** | Web | `rich_text_editing_selection` | `packages/forma-ts/src/forma.js:4442-4465` | Forma-TS 目录校验 `79/79` 通过导出 `RichEditor`；源码仅为包着单个无样式多行 `text()` 的 `TextInput` 薄壳，零富文本 span、行内格式或工具栏。 | TS `RichEditor` 深度 `L1-FakeGreen` |

### 3.2 全部 10 项高性价比【空转能力】（Idle Capabilities，仅需接线/绑定/解锁即可生效）

| ID | 返工成本 (`rework_cost`) | 平台 | 跨轨锚点 | 已有底层实现证据 | 缺失的上层接线 |
| :--- | :--- | :--- | :--- | :--- | :--- |
| **`IC-09`** | **trivial（`< 1 小时`）** | Linux | `surface_loss_hal_ffi` | `wayland_weston_subsurface_mount_position_z_order_destroy`（`wayland/hybrid.rs:1097`）与 `x11_hybrid_shape_live_xvfb`（`x11/tests.rs:2286`）两个真实合成器测试已就绪。 | 均标 `#[ignore]` 且未在 `.github/workflows/ci.yml` 或 `platform-matrix.yml` 调用，直接补入现有 weston/xvfb 步骤即可激活。 |
| **`IC-04`** | **low（`0.5 天`）** | Web | `gpu_backend_fallback_rendergraph` | `gpu_window.rs:394` 定义 `WebCanvas`；`web/canvas.rs:2380` 另有 `WebGpuCanvasTarget::negotiate_backend`。 | `gpu_window.rs:1055-1060` 拒绝 `WebCanvas`；且 `web/canvas.rs:2531-2538` 若先提交 `CpuPixels` 会静默锁死 Canvas2D 跳过 GPU 协商。 |
| **`IC-05`** | **low（`0.5 天`）** | iOS | `theme_dark_mode_tokens` | `FormaUIKitHost.swift:408,571,1056` 已监听 `UITraitUserInterfaceStyle`/`Contrast`/`isReduceMotionEnabled`；`bindings/forma-uniffi/src/session.rs:986` 已暴露 `set_theme`。 | Swift 宿主零调用 `setTheme`；扩展 `FfiThemeMode`/`setAppearance` 携带对比度与减弱动效并在 `syncEnvironment()` 调用。 |
| **`IC-06`** | **low（`0.5 天`）** | Android | `theme_dark_mode_tokens` | `examples/android-e2e/src/host.rs:1448,1451` 已接收 `ReducedMotionChanged` 与 `DynamicAccentChanged`。 | `last_dynamic_accent`（`host.rs:739,1122`）仅缓存未改写主题强调色，`set_theme` 丢弃 `reduced_motion`。 |
| **`IC-07`** | **low（`0.5 天`）** | 全部 8 端 | `virtual_scroll_large_list` | `crates/forma-design/src/state/collections.rs:289,817` 实现 `clamp_sticky_header_y`；`mount.rs:1153` 持久化 `VIRTUAL_STICKY_HEADER_Y_KEY`。 | `VirtualList::sticky_header_y`（`data.rs:90,487`、`log_viewer.rs:200`）未被任何布局/渲染 pass 消费。 |
| **`IC-02`** | **low（`0.5–1 天`）** | 全部 8 端 | `glyph_atlas_subpixel_render` | `crates/forma-render/src/subpixel.rs:86,162,336-634` 实现完整线性光 RGB/BGR 3× 超采样 5-tap FIR 亚像素光栅化；`lib.rs:217` 暴露 `CpuBackend::set_subpixel_order`。 | 全仓 grep 生产调用方为 **`0`**（默认全部 Grayscale），仅需读取显示器像素排列/配置并调用。 |
| **`IC-08`** | **low-medium（`1 天`）** | Windows, Linux, macOS | `os_shell_tray_menu_hotkey` | `linux/portal.rs:970-1160` 实现 `PortalGlobalShortcutHandle`，Win32/macOS 亦实现托盘/热键后端。 | `forma-workbench` 等桌面宿主未端到端接线 `OsShell` 深链/托盘/热键生命周期。 |
| **`IC-01`** | **low-medium（`1–2 天`）** | Windows, Linux, macOS | `gpu_backend_fallback_rendergraph` | `crates/forma-render/src/gpu.rs:1059,2357-2359,2900-2917` 已实现 `ExternalTextureTable`、`ExternalTexturePipeline`、`WideColorPipeline`。 | `gpu_window.rs:1702-1731` 传 `None, None, None` 且硬编码 `Rgba8Unorm`，桌面真实窗口未接入。 |
| **`IC-03`** | **medium（需 OHOS SDK/Runner）** | HarmonyOS-PC, HarmonyOS-Mobile | `gpu_backend_fallback_rendergraph` | `gpu_window.rs:384` 定义 `OhosNativeWindow`；`harmonyos/ffi.rs:481` 探测 `VK_OHOS_surface`。 | `gpu_window.rs:1055-1060` 拒绝 `OhosNativeWindow`；`forma-ohos-napi` 未启用 `gpu` feature（需 `raw-window-handle` 桥接与真机 CI）。 |
| **`IC-10`** | **medium（每平台族 `2–4 天`）** | Windows, Linux, macOS, Web | `system_dialogs_notif_perm_deeplink` | `crates/forma-platform/src/shell.rs:478,489` 已定义 `OsShell::query_permission` 与 `request_permission`；`macos/surface.rs:1734` 仅实现通知请求。 | **0 个平台**实现 `query_permission`；Win/Linux/Web/Android/iOS/OHOS 均未覆盖 `request_permission`（全返 `CapabilityDenied`）。 |

### 3.3 全部 14 项【平台断层】（Platform Gaps）汇总表

| ID | 受影响平台 | 跨轨锚点 | 统一抽象 API / 契约 | 断层 / 退化表现 | 证据 `file:line` |
| :--- | :--- | :--- | :--- | :--- | :--- |
| **`PG-01`** | HarmonyOS-PC, HarmonyOS-Mobile | `theme_dark_mode_tokens` | `Platform::HarmonyPc` vs `HarmonyMobile`；`ControlSkinSpec::for_platform` | 两端折叠为同一 `HarmonyCapsule`，`EntryAbility.ets:118` 均硬编码 `contrastMode=0`/`reducedMotion=false`；形态差异仅停留在窗口/折叠屏层。 | `crates/forma-design/src/theme.rs:77` |
| **`PG-02`** | HarmonyOS-PC, HarmonyOS-Mobile | `hybrid_native_view_embed` | `HybridSurfaceHost` (`OhosPc*` / `OhosMobile*`) | 依赖注入桥或 C-ABI v3 动态 hook；非 OHOS 返回 `CapabilityDenied`；真实 `ArkUI_NodeContentHandle*` 注册仍 `PENDING-HARDWARE-OHOS`。 | `crates/forma-platform/src/harmonyos/hybrid.rs:1-9` |
| **`PG-03`** | HarmonyOS-PC, HarmonyOS-Mobile | `gpu_backend_fallback_rendergraph` | `PresentFrame::SceneDirect` & `OhosNativeWindow` | 其余 6 端均支持 GPU `SceneDirect`，仅 OHOS 两端在 `present_vulkan_scene_direct` 返 `CapabilityDenied` 回退 CPU `NativeWindowCpu`。 | `crates/forma-platform/src/harmonyos/ffi.rs:481-492` |
| **`PG-04`** | Linux | `surface_loss_hal_ffi` | Linux 4 后端表面协议 | 内部断崖显著：Wayland 强于分数 DPI/subsurface 但缺 `wp_viewporter`/圆角裁剪/`zwp_tablet_manager_v2`；X11 拒收 `INCR` 剪贴板、仅主屏 RandR DPI、无实时 VBlank FFI；GTK4 缺外观/GPU/DPI/托盘/热键；`fbdev` 仅单屏 CPU。 | `crates/forma-platform/src/linux/x11/clipboard.rs:550-555` |
| **`PG-05`** | Web | `gpu_backend_fallback_rendergraph` | `SceneDirect` & `negotiate_backend` | `SceneDirect` 丢弃 `damage`、扁平化 `BackdropBlur`、截断 `WideRect` 为 sRGB8；先传 `CpuPixels` 锁死 Canvas2D；Worker 为 JS 桩；`full_demo` gzip-9 余量刀锋边缘（`+2,510 B` / `+256 B`）。 | `crates/forma-platform/src/web/canvas.rs:2562-2566` |
| **`PG-06`** | Web | `text_shaping_complex_scripts` | `forma-text` BiDi / 复杂文字排版与字体包 | `ADR-026` 剥离内置 Latin/CJK 字体依赖运行时拉取；BiDi 光标遍历测试仅跑桌面（CI 零 wasm32 BiDi 单测）；`web-slim` 排除阿拉伯语/CJK/Emoji 包。 | `crates/forma-text/src/font_pack.rs:3` |
| **`PG-07`** | Web | `heterogeneous_dpi_scaling` | 动态 DPI / 尺寸监听 | 仅在 `window resize` 轮询 `device_pixel_ratio()`；缺 canvas `ResizeObserver` 与 `matchMedia('(resolution: ...dppx)')` 跨屏恒尺寸 DPI 切换监听。 | `crates/forma-platform/src/web/web_surface.rs:1` |
| **`PG-08`** | Web | `focus_navigation_routing` | `WebNavigationHost::extract_route_from_parts` | 根路径 `/?query#hash` 非对称：在 `/`、`/index.html` 或 `""` 存在非空 hash 时直接丢弃 query 字符串，仅返回 `'#hash'`。 | `crates/forma-platform/src/web/navigation.rs:62-80` |
| **`PG-09`** | Windows, OHOS-PC/Mob, Web, Android, iOS | `a11y_semantic_tree_ai` | 活体 OS 无障碍桥测试 (`live_ax_attach_e2e.rs`) | Linux（AT-SPI2）与 macOS（`NSAccessibility`）跑真实原生无障碍树探测；Windows 仅测 `NamedPipeStream` 附着（零 UIA 探测）；OHOS/Web/Android/iOS 无 `LiveAxBridge`/`forma-inspect` 附着。 | `crates/forma-cli/tests/live_ax_attach_e2e.rs:83,404` |
| **`PG-10`** | 全部 8 端 | `devex_hotreload_inspector_ci` | `manifest.json` v2 黄金矩阵 & `forma bench` | 仅 `macos-aarch64`（`12/12`）与 `web-chromium`（`1/1`）已验；`windows-x64`/`linux-wayland`/`linux-x11`/`android-emu`/`ios-sim` 共 `38` 条 `PENDING-CI-REMOTE`；OHOS 缺席；`bench` RSS/VmHWM 在 Linux 之外全返 `None`。 | `tests/goldens/manifest.json:1` |
| **`PG-11`** | 全部 8 端 | `system_dialogs_notif_perm_deeplink` | `OsShell` 对话框/通知/权限/深链 | Win32 用旧版 `GetOpenFileNameW` 且无权限覆盖；macOS 仅通知请求；Linux 依赖 `linux-portal`+session bus；深链（`F5-05`）除 Web 外 7 端全 `L0`；Android/iOS/OHOS 无 `OsShell` 对话框/通知实现。 | `crates/forma-platform/src/shell.rs:478-489` |
| **`PG-12`** | Windows, Linux, OHOS-PC/Mob | `input_multimodal_pointer_key` | 多模态输入（笔压/触控/键鼠） | macOS 读 `TabletPoint` 压感、Web 读 `PointerEvent` 压感/倾角/扭转；Windows 无 `WM_POINTERDOWN`/`GetPointerPenInfo`；Wayland 无 `zwp_tablet_manager_v2`；OHOS 缺硬件输入 CI。 | `crates/forma-platform/src/macos/ffi.rs:3134-3154` |
| **`PG-13`** | HarmonyOS-PC, HarmonyOS-Mobile | `devex_hotreload_inspector_ci` | 8 端 CI 矩阵 (`platform-matrix.yml`) | 6 端在 CI 真实跑单测/模拟器/浏览器；`harmonyos-pc`（端口 `10003`）与 `harmonyos-mobile`（端口 `10002`）仍 `hardware-gated-exit2` 且 `ci.yml:308` 缺 OHOS NDK/sysroot。 | `.github/workflows/platform-matrix.yml:897,998` |
| **`PG-14`** | Android | `perf_memory_zerocopy_footprint` | FFI `unsafe` `// SAFETY:` 注释规范 | `crates/`（12 行回看）与 `bindings/` 缺失 **`0`**，但 `examples/android-e2e/src/host.rs` 存在 **`28`** 个生产 `unsafe` 块在 4 行回看内缺少 `// SAFETY:`（`tech_T3` 6 行口径为 `24`）。 | `examples/android-e2e/src/host.rs:183-260` |

---

## 四、8 端短板诊断书（逐端独立剖析）

### 4.1 重点对比：`HarmonyOS-PC` vs `HarmonyOS-Mobile`

> **形态分流进展（较 v4 重大改善）**：v4 遗留的“ABI v2 冻结”已彻底解除——Rust/C++/ArkTS 现已统一对齐 **`FORMA_OHOS_ABI_VERSION = 3`**（`25/25` `dlsym` 对齐，`Pc2In1` 大小写无拼写异常），`platform-matrix.yml` 已拆分为独立 `harmonyos-pc`（MateBook Pro，端口 `10003`，`com.forma.ohoshost.pc`）与 `harmonyos-mobile`（Mate 90 Pro，端口 `10002`，`com.forma.ohoshost.mobile`）两个 job，并采用 `panic=abort` 分支 B 将 stripped `.so` 压入 **`2,500,000 B`** 门禁（`ADR-018:60` 记录 `2,376,664 B`，余量 `123,336 B`，而 `unwind` 版本达 `2,961,960 B`）。

| 维度 | `HarmonyOS-PC`（`HarmonyFormFactor::Pc2In1`） | `HarmonyOS-Mobile`（`HarmonyFormFactor::Mobile`） | 共同瓶颈 / 架构暗伤 |
| :--- | :--- | :--- | :--- |
| **矩阵状态（Func / Tech）** | `F1: L1-FG`, `F2–F5: L1` / `T1: L1`, `T2–T4: L2`, `T5: L1` | `F1: L1-FG`, `F2–F5: L1` / `T1: L1`, `T2–T4: L2`, `T5: L1` | 全仓唯一全 `F1–F5` 滞留 `L1` 的端；`ControlSkinSpec::for_platform` 仍将两者折叠为 `HarmonyCapsule`（`PG-01`/`FG-08`）。 |
| **窗口与多屏** | `desktop_2in1.rs` + ArkTS `createPcWindow`/`setWindowDecorVisible(false)`/`setWindowTitleButtonVisible`；**但 `forma_xcomponent_napi.cpp:156` 仅有单一全局 `HostState g_state`，次级窗口无法独立路由 XComponent 表面**；`PcMultiWindowManager::create_window_native` 与 `pc_ffi::set_window_decor_visible` 恒返 `CapabilityDenied`；`TYPE_DIALOG` 缺 `SYSTEM_FLOAT_WINDOW` 权限实机验证。 | 单窗口策略（诚实拒绝 PC 多窗口）；真实 ArkTS `getWindowAvoidArea`（SYSTEM/CUTOUT/KEYBOARD/NAV）+ `isFoldable`/`foldStatusChange` 接线（`F4-06 L2`），但仅转发 `creaseRects[0]` 漏掉三折叠多折痕。 | 均无 `display.getAllDisplays`/`densityPixels` 动态 DPI 监听（`F4-03 L0`）；`EntryAbility.ets:118` 硬编码 `contrastMode=0`、`reducedMotion=false`；PC 虽挂 `avoidAreaChange` 却在能力位省略 `SAFE_AREA`。 |
| **渲染、字体与混合嵌入** | `OhosPcHybridSurfaceHost`（无界 `i32` Z 序），`libnative_window_manager.so`/`libudmf.so` 懒加载。 | `OhosMobileHybridSurfaceHost`（Z 序钳制 `≤999` + `HarmonySafeInsets` 裁剪）。 | **均无 `OH_Vulkan` `SceneDirect` 交换链**（`gpu_window.rs:1055` 未处理 `OhosNativeWindow`，`FG-16`/`PG-03`）；`forma-ohos-napi` **`default = []`（零系统字体、零内置 Latin/CJK、零 CJK 分词）**；`forma_xcomponent_napi.cpp:267` 仅 `dlsym` 加载 `node_content_register` 从未调用（`PG-02`）；三缓冲 `BufferQueue` 局部脏区存在旧像素残留风险（`PENDING-HARDWARE-OHOS`）。 |
| **输入、IME、剪贴板与无障碍** | 注册 5 键鼠标回调，**虚假声明 `UDMF_DRAG_DROP`**（实际 `drain_drag_drop_events` 恒空、`OsShell::start_drag` 恒拒）。 | 单点触控（丢 `touchPoints[]`/`pointer_id`/压感）；无 `onBackPress` 预测性返回；诚实拒绝 DnD。 | `DispatchAxisEventCB`/`DispatchHoverEventCB` 仅打日志丢弃；仅映射 12 导航键（`key_name=None`）；`capi.rs` 缺滚轮/剪贴板/UDMF 导出；无 `OH_InputMethodController`/`@kit.IMEKit`；无 `i18n.System.getSystemLocale()`；`OH_ArkUI_AccessibilityProvider` 未注册；`image_rgba` 剪贴板拒收；`OsShell` 全空。 |
| **CI 与健壮性** | `platform-matrix.yml:899-998` `hardware-gated-exit2`（无自托管runner）。 | `platform-matrix.yml:798-897` `hardware-gated-exit2`（无自托管runner）。 | `ci.yml:308` 缺 OHOS NDK/sysroot（`PENDING-CI-OHOS-SDK`）；**`panic=abort` 使 `catch_unwind` 在 `ReactiveGraph` 与 `ComputePool` 失效**（传递依赖 panic 直接崩掉宿主）；缺席 `manifest.json` 黄金矩阵；无热重载/MCP 附着。 |

### 4.2 重点对比：`Linux Wayland` vs `Linux X11` vs `GTK4` vs `fbdev`

> Linux 在 CI 深度上居全仓第一（`6` 个 `real-test` + `1` 个 `asan-lsan` + Miri + `bench-gate` + Weston/Xvfb/Lavapipe），但 **4 套表面后端之间断层极剧烈（`PG-04`）**：

| 维度 | `Linux Wayland` (`linux-wayland`) | `Linux X11` (`linux-x11`) | `GTK4` (`gtk`/`gtk-ffi`) | `fbdev` (`fbdev`) |
| :--- | :--- | :--- | :--- | :--- |
| **渲染与零拷贝** | **主力最优**：`wl_surface` + Vulkan `SceneDirect`（Weston CI 断言 `shm_bytes_written==0`）+ `wl_shm` 回退；缺 `ext_background_effect_v1` 模糊。 | 纯 Rust X11 11.0 wire + `dlopen libxcb/libvulkan` + `X11GpuBridge` + `MIT-SHM`/`PutImage` 回退（Xvfb CI 通过）；缺毛玻璃协议。 | **仅 CPU**（`linux/surface.rs:339` 拒 `SceneDirect`），`GtkWindow`/`GtkPicture`。 | **仅单屏 CPU `/dev/fb0`**（`linux/fbdev.rs:151,411`），面向嵌入式 RPi。 |
| **多窗口、弹窗与 DPI** | `xdg_toplevel` + `xdg_popup` + `zxdg_toplevel_decoration_v1` + `wp_fractional_scale_v1`（`scale/120` 分数 DPI）。 | 多窗口 + `_MOTIF_WM_HINTS` + `_NET_WM_MOVERESIZE`（仅移动）；**缺 `open_popup`、缺 `begin_interactive_resize`、RandR 仅主屏全局 DPI（非异构每屏 DPI）**。 | 基础多窗口；**永不查询 `gtk_widget_get_scale_factor`（DPI 冻结在初始值）**。 | 单屏全屏无窗口管理。 |
| **输入、IME 与剪贴板/DnD** | `wl_pointer`/`keyboard`/`touch` + `zwp_text_input_v3`（忽略 `DeleteSurroundingText`、丢弃 `preedit cursor`）+ `wl_data_device`/`wl_data_source`；**缺 `zwp_tablet_manager_v2`、缺 `zwp_pointer_gestures_v1`、`Axis` 硬编码 `ScrollPhase::Update`**。 | XInput2 `≥2.1/2.2` 平滑滚轮与多点 + `dlopen libX11` XIM + Xdnd v5（含出站 `INCR`）；**缺 `XIMPreeditCallbacks`（无应用内 preedit）、未调 `setlocale(LC_CTYPE,"")`、拒收入站 `INCR`（`clipboard.rs:552`）、缺笔压 valuator**。 | 基础键盘/指针，无 `OsShell`。 | `evdev` 基础输入解码。 |
| **混合嵌入、VSync 与桌面壳** | `wl_subsurface`（**未绑 `wp_viewporter`、无圆角视觉裁剪、`FG-12`**）；`wl_surface.frame` 但回退硬编码 **`VsyncScheduler::new(60)`**；SNI+dbusmenu + Portal GlobalShortcuts（需 `linux-portal`）。 | `XReparentWindow` + `SHAPE` 扫描线圆角/遮挡裁剪；**无实时硬件 VBlank FFI**（仅 RandR Hz 定时器）；SNI+dbusmenu + 根窗口 `GrabKey`。 | **空 `impl OsShell`**（无 chrome/弹窗/托盘/热键/外观钩子）。 | 无桌面壳/托盘/热键/外观钩子。 |
| **共享 Linux 短板** | — | — | — | **全 4 后端缺原生窗口菜单栏 `NATIVE_MENU`、`portal.rs` 无 `reduced-motion`、`atspi_dbus.rs` 缺 `Socket.Embed`/`Registry` 注册（Orca 无法自动发现）、`Workbench` 忽略 `_explicit_theme` 且 Wayland 分支恒提交 `CpuPixels`、`manifest.json` Linux 黄金图 `0/24`（`PENDING-CI-REMOTE`）、2 个真实合成器 `#[ignore]` 测试孤儿化（`IC-09`）、`x11/ffi.rs:268-272` 失败漏 `dlclose`。** |

### 4.3 `Web` 与原生端落差

- **渲染与画质落差（`FG-02`、`PG-05`）**：纯安全 Rust（零 `unsafe`）+ 自定义 WebGPU/WebGL2 uber-shader + Canvas2D 回退并通过 Chrome CDP 验证，但 `SceneDirect` **静默忽略 `damage`、将 `BackdropBlur` 扁平化为纯色圆角矩形、将 `WideRect` 截断为 8-bit sRGB**；`negotiate_backend` 遇到 `Err` 提前返回中断向 WebGL2/Canvas2D 自动回退（`web/canvas.rs:2384-2425`），`dev.lost` 永久锁死；先传 `CpuPixels` 会静默锁死 Canvas2D（`IC-04`）。
- **并发与内存落差（`FG-05`）**：`DEFAULT_WORKER_JS` 为纯 JS `echo`/`sum_u32` 桩，`panic_test` 仅抛 JS Error，无 `MessageChannel`、无 `SharedArrayBuffer` 环形缓冲与 `Atomics`，无 Rust WASM Worker，`cancel()` 硬杀重建 Worker，`setTimeout(10ms)` 轮询；**3 处 `Closure::once_into_js` 在未触发分支泄漏**（`worker.rs:496`、`canvas.rs:434,443,810,816`）；`ShelfAtlasPacker`（1024×1024 满 4096 槽位）全页清空引发 CJK 帧抖动；`BoundedImageCache::insert` 在单图 `>32 MiB` 时清空缓存后仍强行插入；`WebNavigationHost::on_route_change` 只增不删。
- **文本、DPI 与路由落差（`PG-06`、`PG-07`、`PG-08`）**：`wasm32` 编译禁用视觉 BiDi `CaretAffinity` 导航（`engine/text.rs:1657`）；`web-slim`/默认 demo 零内置字体与零 `cjk-segmentation`，CI 仅拉取拉丁 `NotoSans-Regular.ttf`；缺 `ResizeObserver` 与 `resolution matchMedia`；隐藏 `<input>` 单行 IME 桥无多行 `<textarea>` 或 CDP CJK 组合测试；根路径 `/?query#hash` 丢弃 query 参数。
- **工具链、包体与生态落差**：`full_demo` gzip-9 余量处于 **`+2,510 B`（`cross_redteam`/`ADR-026`）/ `+256 B`（`wave-47`）刀锋边缘**；`aria_mirror.rs` 无反向 DOM 点击/焦点事件监听；无 `navigator.clipboard.read()`、无出站 `start_drag`、无 `Notification`/文件选择器/`OsShell`；无 `LiveAxBridge` 或状态保留热重载；无 `cold_ttff_ms`/JS heap 门禁；`e2e-cron.yml:77,95` 使用 `--disable-gpu` 与 `if-no-files-found: ignore`。

### 4.4 `Windows` 诊断

- **亮点**：真实 DX12（WARP CI）/CPU 回退、Per-Monitor V2 `WM_DPICHANGED`、双栈 TSF（COM `ITfThreadMgr`/`ITextStoreACP`）+ IMM32、`OpenClipboard` 4 格式、COM `IDropTarget`/`IDataObject`/`IDropSource`、WinRT Toast + 托盘 + `HMENU` + `RegisterHotKey`、COM UIA（含 5 个 pattern）、NamedPipe `LiveAxBridge`、20 轮零 USER/GDI 泄漏测试。
- **关键短板**：**`FG-04`** WebView2 仅探测后立即 `FreeLibrary`；**`FG-01`** `GpuWindowBackend` 未接 `ExternalTextureTable`/`WideColorPipeline` 且非 Apple 强钳制 `SdrSrgb`；**`FG-14`** `dev_reload_fuic` E2E 测试无 `#[cfg(unix)]` 在 Windows 上误用 `UnixSocket`；缺 `WM_POINTER*`/触控/压感笔/捏合（`PG-12`）；缺 `DwmExtendFrameIntoClientArea` 且吞掉 `set_backdrop` 错误；`GetOpenFileNameW` 未升 `IFileOpenDialog`；托盘硬编码 `IDI_APPLICATION`、`HMENU` 无加速键表、`hwnd==0` 收不到 `WM_HOTKEY`；CPU 回退丢弃 `damage`；TSF `ts_get_text_ext` 仅返 1px 矩形且 `ts_get_acp_from_point` 恒 `0`；`live_ax_attach_e2e.rs` **零活体 UIA 探测**（`PG-09`）；`windows-x64` 黄金图 **`0/12`（`PENDING-CI-REMOTE`）**；无 Windows `WorkingSet` RSS 门禁、无 ASan/LSan/Miri/深链/权限覆盖。

### 4.5 `macOS` 诊断

- **亮点**：8 端最成熟桌面宿主——**唯一 `12/12` 已验证黄金矩阵端**（`macos-aarch64` Metal+CPU，`SSIM 1.0`）、真实 `CAMetalLayer` Metal + Display P3/EDR 查询、真实 `NSTextInputClient`（CI 实测 `NSWindow`）、`TabletPoint` 压感/倾角/旋转、完整 4 相 `ScrollPhase`、`NSPasteboard`、`NSDraggingDestination`/`Source`、`NSWindow`+`NSPanel` 级联关闭、无锁 `CVDisplayLink`、主线程 `NSAccessibility` 实测。
- **关键短板**：**`FG-03`（`T3-10 L1-FakeGreen`）** `create_status_item` 仅设 `title`/`toolTip`（零图标/菜单/点击事件）；**`FG-07`** `NSVisualEffectView` frame 不随缩放更新且无边框模式未隐藏红黄绿交通灯；**`FG-01`** 离屏 `Rgba8Unorm` 仍把 `WideRect` 截断为 sRGB8 且未接 `ExternalTextureTable`；**`FG-06`** `dev/reload_script` 绕过审计；`NSTextInputClient` 的 `attributedSubstringForProposedRange` 恒 `null`、`validAttributesForMarkedText` 空数组、忽略 `replacement_range`；`NSAccessibility` 缺语义关系投射（`agent_actions` 扁平化为只读帮助文本）；缺触控板捏合/旋转手势、无边框 `Resize(_)` 命中区、深链、`query_permission`；`CVDisplayLink` 已在 macOS 15+ 弃用；无 `mach task_info` RSS 门禁、无 bench-gate/ASan/LSan/Miri。

### 4.6 `Android` 诊断

- **亮点**：CI 已由 v4 的 `exit 2` **转正为真实 `android-emulator` E2E**（API 35 `arm64-v8a`，16 KiB `PT_LOAD` + `< 7 MiB` APK 门禁）；真实 `ANativeWindow` Vulkan/GLES + 行跨度 `damage` 回退、`FormaInputConnection`（代理对安全）、`WindowInsets` + 反射式 `FoldingFeature`、`OnBackInvokedCallback` 预测性返回、`ClipboardManager` + `OnDragListener`/`startDragAndDrop`、`FormaAxProvider` 反向点击、JNI 混合 `FrameLayout` 队列。
- **关键短板**：**`FG-15`/`IC-06`** `DynamicAccentChanged` 仅缓存不重着色主题，`set_theme` 丢弃 `reduced_motion`；**`PG-14`** `examples/android-e2e/src/host.rs` **`28` 个 `unsafe` 块缺少附近 `// SAFETY:`**；Java `FormaSurfaceView.onTouchEvent` **仅传单点 `(x,y)` 丢弃 NDK 层已实现的多点/压感/倾角/滚轮/悬停**；`AndroidSurface::capabilities()` 漏报 `SAFE_AREA`/`IME`/`CLIPBOARD` 且 `OsShell::start_drag` 返 `CapabilityDenied`；`FormaInputConnection` 脱离 `FrameEngine::TextEditorService`（`Preedit` 硬编码 `new_cursor_pos=1`）且缺 `updateCursorAnchorInfo`/`showSoftInput`；`FormaFoldTracker` 启动后缓存固定密度未动态更新；`androidx.window` 依赖反射（裸 `android-35/android.jar` 缺失）；无 `ComponentCallbacks2::onTrimMemory` 裁剪缓存；无 `OsShell` 对话框/通知/权限/深链；无 `LiveAxBridge`/设备端 JS 实测；`manifest.json` 仍 `0/1` 且 `arch='x86_64'` 与 CI `'arm64-v8a'` 漂移。

### 4.7 `iOS` 诊断

- **亮点**：CI 已具备真实 `ios-simulator` `xcrun simctl spawn` + `FormaUIKitSimProbe` 实测（含 Swift 6.0 `@MainActor` 严格并发、UniFFI 工作线程隔离、`FormaSceneDelegate` 多场景、`UITextInput` 几何校验、`UIPasteboard.general`、双视图 `UIView`/`WKWebView`、`UIAccessibilityElement`、`CADisplayLink` 60–120Hz `CAFrameRateRange`、Display P3 探测）。
- **关键短板**：**`FG-09`/`IC-05`** Swift UIKit 监听全部外观/对比度/减弱动效 trait 但**零调用 `setTheme`**，且 `FfiThemeMode` 丢失 `Dark+HighContrast` 与 `reduced_motion`；**UniFFI 桥严重瘦身**——仅导出 `(x,y)` 触摸，丢失 Apple Pencil 压感/倾角/合并触摸、硬件键、剪贴板与 DnD；`IosSurface` 单窗口与 Swift 多场景不对称；**`supports_edr` 硬编码 `false`**（`ios/ffi.rs:220`）；`UIAccessibilityCustomAction` 回调恒返 `false`（纯元数据）、缺语义关系；`UITextInput` `baseWritingDirection` 硬编码 `.natural`、`characterRange(at:)` 活体快照恒 `nil`；**`T4-06 L0` 完全没有 XCFramework / 二进制体积门禁**；CI 仅 `cargo check --features gpu`（无运行时 Metal `SceneDirect` 校验）；CPU 回退丢弃 `damage`；无 `UIDragInteraction`/`UIDropInteraction`/`OsShell`/深链/`onMemoryWarning`/in-sim JS eval/黄金图（`0/1`）。

---

## 五、超越 Qt / Flutter / Tauri 的代差差距评估

| 核心指标维度 | Qt 6（参考标杆） | Flutter 3.x（参考标杆） | Tauri 2（参考标杆） | FormaUI 现状（`c6825fc` 实测口径） | 客观代差判断 |
| :--- | :--- | :--- | :--- | :--- | :--- |
| **多窗口 + 独立渲染表面** | 全桌面成熟多窗口 + 原生 popup/dock | 桌面多窗口仍推进/实验期；移动端单主屏为主 | 原生系统 WebView 多窗口（每窗独立 WebView 进程内存高） | Win32 / macOS（`NSPanel` 级联关闭）/ Wayland（`xdg_popup`）真实多窗口独立 swapchain；X11 缺 popup；GTK4 无 GPU/popup；iOS 仅 Swift 多场景（Rust 单窗）；OHOS-PC 受单全局 `g_state` 阻塞 | **桌面基础追平 Tauri、领先 Flutter**，但 GTK4/X11/iOS-Rust/OHOS-PC 阻塞全端一致性。 |
| **小体积 WASM / OHOS `.so` / 安装包** | Desktop 几十 MB；Qt WASM 约 5–15 MB+ | Flutter Web CanvasKit 约 2–3 MB+（SkWasm 仍较重）；APK 最小 ~5–8 MB | 原生 WebView 宿主壳 ~3–10 MB（依赖 OS WebView，不自带引擎） | **WASM `web_slim_probe`: `410,350 B` (`gzip-9`)**（强优势）；`full_demo`: **`1,255,781 B`**（`ADR-026`/`cross_redteam`）或 **`1,258,035 B`**（`wave-47`），仅剩 `+2,510 B` / `+256 B` 余量；**OHOS `.so`: `2,376,664 B` / `2.5 MB`**（代价是 `panic=abort`）；**Android APK `< 7 MiB`**；**iOS 零体积门禁** | **`web_slim`（`400 KB` 级）具备代际优势**（远小于 Flutter Web/Qt WASM）；但 `full_demo` 余量枯竭、OHOS 牺牲 `unwind`、桌面/iOS 缺闭环门禁。 |
| **像素一致性 & 黄金矩阵** | 依赖 OS 控件或 QQuick/RHI，跨端像素差异大 | Impeller/Skia 自绘一致性极强，官方黄金测试完善 | 极度依赖系统 WebView（Safari/WebView2/WebKitGTK 排版渲染差异大） | 同一套 Taffy 0.9 + Parley 0.14.0 + `vello`/`vello_cpu` 自绘底座；**但 `manifest.json` v2 仅验证 `13/51`（`macos-aarch64 12/12` + `web-chromium 1/1`），Win/Linux/Android/iOS 共 `38/51` 挂 `PENDING-CI-REMOTE`，OHOS 缺席** | **理论架构对标 Flutter、碾压 Tauri**；但工程证据严重滞后——仅 macOS 完成 12 场景全验证。 |
| **AI 语义树 & 活体附着 (`Live Attach`)** | 无内置 MCP/AI 语义治理面 | 仅基础 Semantics 树，无内置 HITL/审计/MCP | 依赖前端 DOM/DevTools，无原生跨端风控审计链 | **显著差异化领先**：`forma-ax`（`15,224` LOC）提供 11 个 MCP 工具、紧凑 `@eN` 快照、动态 RiskTier、单次 HITL 审批、SHA-256 链式审计日志、A2UI GenUI 沙箱 + 活体 TCP/Unix/NamedPipe 附着；**缺口**：`with_dev_reload` 绕过审计（`FG-06`），Windows 无活体 UIA 探测，OHOS/Web/Android/iOS 无活体附着。 | **已建立代差级领先原型**，补齐 `FG-06` 审计闭环与移动端/Web 附着即可稳固壁垒。 |
| **响应式内核 & 无 `unsafe` 边界** | C++ 大体量运行时（内存安全靠规范） | Dart GC + C++/ObjC 引擎（非 `no_std`，无零依赖微内核） | Rust 宿主 + JS 前端（双栈 IPC 开销大，核心仍靠 WebView 引擎） | **`forma-kernel` 仅 `11,693` LOC，零依赖，`no_std + alloc`，Miri `-Zmiri-strict-provenance` 通过，生产 `unsafe`/`unwrap`/`expect`/`todo!` 全 `0`**；`crates/` `789` 个 `unsafe` 100% 带 `// SAFETY:` | **结构性超越三者的核心底座优势**（唯一短板在 `examples/android-e2e/src/host.rs` `28` 处漏写 `// SAFETY:` 及 `panic=abort` 下无法捕获计算闭包 panic）。 |
| **GPU 渲染完备度与硬件加速** | Qt RHI（DX12/Metal/Vulkan）成熟 | Impeller（Metal/Vulkan）成熟、无着色器卡顿 | 依赖浏览器合成器（CSS/WebGL/WebGPU 成熟） | 无头 `GpuBackend` 有 DualKawase/HDR/`ExternalTextureTable`；**但真实窗口 `GpuWindowBackend` 未接外部纹理/HDR（`FG-01`），非 Apple 强制 `SdrSrgb`，OHOS 无 GPU（`FG-16`），Web `SceneDirect` 缺模糊/HDR/脏区（`FG-02`），CI 仅跑软光栅（WARP/Lavapipe/SwiftShader）** | **仍落后 Flutter / Qt 一代**；窗口管线接线（`IC-01`）与真机 GPU 验证是关键破局点。 |

---

## 六、分阶段改造路线图（按“架构返工成本最高”排序，全部绑定机检验收标准）

> **排序原则**：同一阶段内优先处理**越晚改、返工面越爆炸（涉及 ABI/渲染管线契约/安全模型/CI 真值门）**的任务；每条任务**必须**绑定可执行命令 + 精确机检断言，严禁人工目测。

### P0：止血项（阻塞安全、假绿清零、消除刀锋余量与 CI 盲区）

| 优先级 | 任务与根因引用 | 返工成本说明 | 机检验收标准（可执行命令 + 精确断言） |
| :-: | :--- | :--- | :--- |
| **P0-1** | **桌面 `GpuWindowBackend` 接通 `ExternalTextureTable` / `WideColorPipeline` 与 HDR/P3 格式协商**（`FG-01`、`IC-01`、`T4-03`） | 涉及 `forma-render` 窗口呈现 ABI、`gpu_memory_bytes()` 字节计算及全桌面平台表面契约，晚改影响面最大。 | `cargo test -p forma-render --features gpu -- external_texture wide_color gpu_window --nocapture` **退出码 `0`** 且断言 `GpuWindowBackend` 渲染 `SceneItem::WideRect` 与外部纹理时 `read_pixels_calls == 0`、`encoded_ext_textures >= 1`、`Rgba16Float` 分支实际生效；同时 `cargo test -p forma-platform --features gpu` **退出码 `0`**。 |
| **P0-2** | **修复 `LiveAxBridge::with_dev_reload` 绕过 `GovernanceGate` / `AuditJournal` 的安全破窗**（`FG-06`） | 破坏核心护城河安全边界；必须在更多客户端接入 `LiveAxBridge` 前收口协议与审计 schema。 | `cargo test -p forma-ax -- dev_reload audit_journal governance` **退出码 `0`**，断言：① `dev/reload_script` 每次调用向 `AuditJournal` 追加含负载 SHA-256 的记录且哈希链校验通过；② 非显式 dev-mode profile（即使持 Bearer token 且非 `ReadOnly`）返回 `-32604` 拒绝；`cargo test -p forma-cli --test dev_reload_e2e` **退出码 `0`**。 |
| **P0-3** | **打通 `HarmonyOS` `OhosNativeWindow` `wgpu` 交换链或清理虚假 `UDMF_DRAG_DROP` / mock 命名 + 解锁多窗口 `HostState`**（`FG-08`、`FG-16`、`PG-01`、`PG-02`、`PG-03`、`IC-03`） | 涉及 C-ABI、多窗口路由表、`ControlSkinSpec` 枚举分拆与 OHOS SDK 构建链；须先停止虚假能力位声明。 | ① `cargo test -p forma-design -- control_skin harmony` 断言 `ControlSkinSpec::for_platform(HarmonyPc) != ControlSkinSpec::for_platform(HarmonyMobile)`；② `cargo test -p forma-platform -- harmonyos` 断言 `capabilities_for_form_factor(Pc2In1)` **不含**未接线的 `UDMF_DRAG_DROP`（或实现端到端投递并通过往返测试）；③ CI `platform-matrix.yml` 接入自托管 runner 后 `harmonyos-pc` 与 `harmonyos-mobile` status JSON 均为 `"pass"`（非 `exit 2`）。 |
| **P0-4** | **修复 Web `negotiate_backend` 静默回退中断、补全 `SceneDirect` 脏区/模糊/HDR 与消除 `full_demo` WASM 刀锋余量**（`FG-02`、`IC-04`、`PG-05`） | `full_demo` 仅余 `+2,510 B`（`cross_redteam`）/ `+256 B`（`wave-47`），任何小 PR 即可直接炸穿门禁；同时 `web/canvas.rs` 存在永久锁死 bug。 | `bash scripts/check-web-e2e.sh` **退出码 `0`** 且：① 产物 JSON 中 `full_demo_gz9_bytes <= 1228800`（恢复 `>= 30 KiB` 安全余量，同时消除 `wave-47` 与 `cross_redteam` 快照差）；② `cargo test -p forma-platform --target wasm32-unknown-unknown` 或 CDP 注入 `WEBGL_lose_context` 断言不永久锁死且自动回退成功；③ CDP 断言 `SceneDirect` 局部更新 `dirty_rects_honored >= 1`、`BackdropBlur` 输出显式能力遥测或真实模糊 pass。 |
| **P0-5** | **修复 CI 孤儿测试、Windows `dev_reload_fuic` 跨平台测试、固定 `@master` 与消除 `--allow-skip-podman`**（`FG-14`、`IC-09`、`PG-10`） | 极低返工、立竿见影止血 CI 真值缺口。 | ① `rg -n "dtolnay/rust-toolchain@master" .github/workflows/` **零命中**（已锁 commit SHA）；② `rg -n "allow-skip-podman" .github/workflows/ci.yml` **零命中**；③ `rg -n "wayland_weston_subsurface_mount_position_z_order_destroy|x11_hybrid_shape_live_xvfb" .github/workflows/` **均命中 `>= 1` 次**且在对应 job 中 `1 passed; 0 ignored`；④ `cargo test -p forma-cli --test dev_reload_e2e` 在 `windows-latest` 与 `ubuntu-latest`/`macos-latest` **全部 `0` 失败**（Windows 走 `NamedPipeStream`/TCP 且带 RAII Drop 与原子 `rename`）。 |
| **P0-6** | **为 `examples/android-e2e/src/host.rs` 补齐 `28` 处 `// SAFETY:` 注释并修复 `arch-lint` 豁免检查**（`PG-14`） | 阻止外层宿主绕过仓库 `unsafe` 文档纪律。 | 执行与 `cross_redteam.json` 同口径的 4 行回看脚本扫描 `crates/`、`bindings/`、`packages/`、`examples/`，缺失 `// SAFETY:` 的生产 `unsafe` 块总数 **`== 0`**；且 `cargo run -q -p forma-cli -- arch-lint` **退出码 `0`**。 |

### P1：补齐项（消除剩余假绿、收割高性价比空转能力、拉齐 8 端基础体验）

| 优先级 | 任务与根因引用 | 返工成本说明 | 机检验收标准（可执行命令 + 精确断言） |
| :-: | :--- | :--- | :--- |
| **P1-1** | **补全黄金矩阵 `38/51` `PENDING-CI-REMOTE` 基线并修复 `manifest.json` 元数据漂移**（`PG-10`） | 阻塞跨端像素一致性证明，须在更多渲染改动合入前建立全端锁定基准。 | ① `jq '[.. \| objects \| select(.status? == "PENDING-CI-REMOTE")] \| length' tests/goldens/manifest.json` 返回 **`0`**（Win/Linux-Wayland/Linux-X11 各 `12/12`，`android-emu` `arch` 对齐 `arm64-v8a`）；② `cargo run -q -p forma-cli -- capture --check --backends cpu,gpu --platform windows-x64`（及 `linux-wayland`、`linux-x11`、`macos-aarch64`）均返回 `overall_pass == true`、`max_channel_diff <= 2`、`ssim >= 0.995`；③ `load_manifest_for_check` 拒绝 v1/缺失 manifest（单测断言退出码非 `0`）。 |
| **P1-2** | **升级 Web `WorkerComputePool` 为真实 Rust WASM Worker + `SharedArrayBuffer`/`Atomics` 环形缓冲并修补 `Closure::once_into_js` 泄漏与图集/图片缓存缺陷**（`FG-05`、`PG-05`） | 影响 Web 端多线程 API 与内存上限设计。 | `bash scripts/check-web-e2e.sh` **退出码 `0`** 且 Pass 1b 断言：① Worker 执行的是 Rust WASM 函数（`worker_kind == "wasm"`，含真实 WASM trap 隔离）；② `shared_memory` 冒烟验证 `Atomics.load/store` 与零拷贝 `SharedArrayBuffer` 字节往返；③ 连续 100 次任务取消/结算后 `closure_live_count` 增量 `== 0`；④ `BoundedImageCache::insert` 拒绝 `bytes > max_bytes` 单图（单测断言 `len() == 0`）。 |
| **P1-3** | **修复全端主题/外观与空转接线：iOS `setTheme`、Android 动态强调色+减弱动效、Linux `_explicit_theme`+Portal `reduced-motion`、macOS 交通灯/`NSVisualEffectView` 缩放、macOS 托盘完整实现、Win32 `IFileOpenDialog`/活体 UIA 探测**（`FG-03`、`FG-07`、`FG-09`、`FG-13`、`FG-15`、`IC-05`、`IC-06`、`PG-09`） | 单点接线低成本、收益高，直接清零 `T3-10 macOS L1-FakeGreen` 与 4 项 `medium` 假绿。 | ① `rg -n "setTheme" examples/forma-ios-host/Sources/` 命中 `>= 1` 且 `swift test --package-path examples/forma-ios-host` **退出码 `0`** 断言 `Dark+HighContrast+reducedMotion` 透传；② `cargo test -p forma-android-e2e -- dynamic_accent reduced_motion` 断言 `Theme` 主色变更；③ `cargo test -p forma-platform -- macos_status_item_icon_menu_click macos_backdrop_resize macos_frameless_hides_traffic_lights` **退出码 `0`**；④ `windows-latest` 上 `cargo test -p forma-cli --test live_ax_attach_e2e` 新增并断言真实 `IRawElementProviderSimple` UIA 节点与 Invoke 执行成功。 |
| **P1-4** | **消除 `StyleTable` 全量克隆、粘滞表头接线、Forma-TS 可变行高与 `forma bench` 真实渲染 100k 门禁**（`FG-10`、`FG-11`、`IC-07`） | 涉及 `FrameEngine` 布局缓存、DSL 挂载、TS 前缀和及跨 OS RSS 接口。 | ① `cargo test -p forma-rust-dsl -- sticky_header_offset_applied` 断言滚动后表头节点布局 Y 偏移精确等于钳制值；② `npm --prefix packages/forma-ts test` 断言 `DataTable`/`LogViewer` 在 `rowHeights=[24,48,36]` 下输出对应 `height` 而非统一 `rowH`；③ `cargo run --release -p forma-cli -- bench --check --items 100000 --frames 500 --variable-height` 输出 `backend != "headless-state-machine"` 且 `window_rows <= viewport_cap + overscan`；④ `bench::peak_resident_bytes()` 在 Linux/macOS/Windows 均返回 `Some(n)` 且 `n > 0`；⑤ `engine/mod.rs` 单测断言有 `root inset > 0` 时脏重排 `style_table_clones == 0`。 |
| **P1-5** | **修复核心文本与路由/协议缺陷：`GlyphCacheKey` 补 `direction/locale`、恢复 wasm32 BiDi 光标亲和、修复 Web `/?query#hash`、X11 入站 `INCR` + `setlocale`、Wayland `wp_viewporter` + AT-SPI2 `Socket.Embed`、接入 `subpixel.rs`**（`FG-12`、`IC-02`、`PG-04`、`PG-06`、`PG-07`、`PG-08`） | 消除跨端文本错乱、剪贴板截断与读屏发现盲区。 | ① `cargo test -p forma-runtime -- glyph_cache_invalidates_on_bidi_and_locale` **退出码 `0`**；② `cargo test -p forma-platform -- x11_clipboard_inbound_incr wayland_subsurface_viewporter_crop atspi_socket_embed_registers` **退出码 `0`**；③ `cargo test -p forma-platform -- web_navigation_root_query_hash` 断言 `/?a=1#h` 保留 `?a=1`；④ `cargo test -p forma-render -- subpixel_order_wired` 且 `rg -n "set_subpixel_order" crates/forma-platform/` 命中 `>= 1`；⑤ `crates/forma-runtime/src/engine/text.rs:1657` 移除 `#[cfg(not(target_arch = "wasm32"))]` 并过 `cargo check -p forma-runtime --target wasm32-unknown-unknown`。 |
| **P1-6** | **补齐跨端 `OsShell`（文件对话框/通知/权限/深链）、iOS XCFramework 体积门禁与 Android/iOS 宿主能力上报一致性**（`IC-10`、`PG-11`、`T4-06`） | 统一 8 端桌面/移动应用生命周期接口。 | ① `scripts/build-ios-xcframework.sh` 输出体积 JSON 并强制 `xcframework_slice_bytes <= BUDGET`（超限退出非 `0`）；② `cargo test -p forma-platform -- os_shell_permission_query` 验证 Win/Linux/macOS/Web 不再全返 `CapabilityDenied`；③ `AndroidSurface::capabilities()` 与 `FormaActivity` JNI 能力对齐测试通过；④ `e2e-cron.yml` 移除 `--disable-gpu`、补 `trap` 清理且改 `if-no-files-found: error`。 |

### P2：超越项（建立对 Qt / Flutter / Tauri 的不可逆代际壁垒）

| 优先级 | 任务与战略价值 | 返工成本说明 | 机检验收标准（可执行命令 + 精确断言） |
| :-: | :--- | :--- | :--- |
| **P2-1** | **升级 `OP_GRID` IR（支持 `minmax`/`fit-content`/`repeat`/命名区域/跨行列）、实时 `ContainerQueryBox` 与真正多格式 `RichEditor`（双端对等）**（`FG-17`） | 涉及 `ir_schema.rs` 字节码演进与 `codegen-ir` 双端代码生成；须走 ADR。 | `cargo run -q -p forma-cli -- codegen-ir --check --check-widget-catalog` 扩展**行为断言**（拒绝别名空壳），`RichEditor` 增删行内粗体/选区/撤回双端 parity 测试通过；`ContainerQueryBox` 窗口拖拽后无需重建树即可触发断点切换测试通过。 |
| **P2-2** | **打通移动/Web/OHOS 端 `LiveAxBridge` 与状态保留热重载 + `forma-inspect` 统一远程附着**（放大 AI 语义树领先优势） | 需为浏览器 WebSocket/CDP、Android `adb forward`、iOS/OHOS USB 代理建立统一安全鉴权传输层。 | `cargo test -p forma-cli --test live_ax_attach_e2e` 新增 `web`/`android`/`ios` 传输协议集成测试，断言 `@eN` 快照、`AuditJournal` 哈希链校验与 `ReadOnly` fail-closed 全通。 |
| **P2-3** | **多模态桌面/移动极致体验：Win32 `WM_POINTER*`/压感笔、Wayland `zwp_tablet_manager_v2`、macOS 触控板捏合+`CADisplayLink` 迁移、Android/iOS 全量压感/笔倾角与 `ComponentCallbacks2`/`onMemoryWarning` 缓存裁剪、Web/Android/iOS 真实 `cold_ttff_ms` 性能门禁**（`PG-12`、`T4-07`） | 涉及各端最深层原生输入与显示调度升级；依赖真机/高刷设备 runner 配套。 | ① `cargo test -p forma-platform -- win32_pointer_pen_pressure wayland_tablet_v2_pressure macos_trackpad_magnify` 通过；② `platform-matrix.yml` 中 Web/Android/iOS/OHOS 均归档 `cold_ttff_ms` 与内存/PSS/JS-heap JSON 并配置超限 `exit 1` 失败门禁；③ `ci.yml` 在真实 GPU（或云真机）跑 `Shape`/`DualKawase`/`WideColor` 像素与 `vk_device_lost` 故障注入测试通过。 |
| **P2-4** | **统一 `forma-text` 多脚本零外网开箱包（可选 Arabic/Emoji font-pack 流水线 + 合并 `forma-design::i18n` 与 `forma-text::intl` 复数表）与 `Web` / `OHOS` 体积自动追踪看板** | 解决零外网环境复杂文字与长期体积防膨胀。 | ① `cargo test -p forma-text -- intl_plural_parity_with_design` 断言 `ru`/`uk`/`pl`/`fr` 复数分类 100% 一致；② `scripts/check-web-e2e.sh` 增跑 Arabic RTL + CJK + Emoji ZWJ 字体包加载 CDP 断言（零豆腐块回退）。 |
| **P2-5** | **解除 OHOS `B-abort` 妥协（探索按需裁剪或独立纯 Rust 运行时以恢复 `panic=unwind` 隔离能力）与桌面 `X11`/`GTK4` 能力收敛** | 长期稳定性工程：避免任意传递依赖 panic 直接击崩鸿蒙宿主进程，并降低 Linux 4 后端维护面。 | `bindings/forma-ohos-napi` release-small stripped `.so <= 2,500,000 B` 且 `Cargo.toml` 无 `panic = "abort"`，单测断言 `catch_unwind` 成功拦截算子 panic 返回错误码而非 abort；`linux-gtk` 决议或补齐 `OsShell`/DPI/GPU 或显式 ADR 标注为嵌入式/极简后端。 |

---

*报告生成时间：2026-12-31｜合成节点：`Stage 4 Final Audit Report Synthesizer`（`round3_post_sdd_v5` @ `c6825fc`）｜所有数字均来自 `.audit/*.json` 与 `git show 0c4a57d:.audit/FINAL_AUDIT_REPORT.md` 原始证据，零猜测、零伪造。*
