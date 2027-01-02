# FormaUI SDD v6 总任务书（Task Charter：安全治理闭环、鸿蒙对等、壳收敛与代差超越）

> **日期**：2026-12-31 · **状态**：Draft（待评审冻结）  
> **代码基线**：`main` `c6825fc`（`c6825fcf4e435f291164cc17e4366d6d9b98b169`） / `dev` `dc62f18`（PR `#10`/`#11` 合入 SDD v5；PR `#12` 合入第三轮复审报告）  
> **上游依据**：[FINAL_AUDIT_REPORT.md](../../../.audit/FINAL_AUDIT_REPORT.md) · [repo_map.json](../../../.audit/repo_map.json) · [cross_redteam.json](../../../.audit/cross_redteam.json) · [ADR-017](../../adr/ADR-017-CODE-IS-A-LIABILITY.md) · [ADR-018](../../adr/ADR-018-RADICAL-REFACTOR-AND-BOUNDARY-CONSOLIDATION.md) · [ADR-025](../../adr/ADR-025-V1-API-STABILITY-CONTRACT.md) · [ADR-026](../../adr/ADR-026-WEB-WASM-SLIM-RUNTIME-AND-FONT-PACK-BUDGET.md)

---

## 1. 第三轮复审基线摘要（`round3_post_sdd_v5` @ `c6825fc`）

- **仓库规模**：`11` 个核心 crate（L0–L4 DAG：`19` workspace members + `6` standalone manifests + `5` 非 Rust/宿主包），核心 Rust **`251,860`** LOC；`forma-kernel` = **`11,693 / 15,000`** LOC（零外部依赖、`no_std + alloc`、Miri `-Zmiri-strict-provenance` 通过、生产 `unsafe`/`unwrap`/`expect`/`todo!` 全 `0`）；`AGENTS.md` = **`2,841 / 3,000`** 字符。
- **双轨 80 格终审评级（`91798d6 → c6825fc`）**：
  - 全域汇总：**`66/80` `L2`**（`82.5%`，较 v4 `57/80` **`+9` 格**；Track A 功能域 `30/40`、Track B 技术域 `36/40`）、**`12/80` `L1`**（较 v4 `20/80` `-8` 格；Track A `8/40`、Track B `4/40`）、**`2/80` 全域 `L1-FakeGreen`**（`F1 HarmonyOS-PC` 与 `F1 HarmonyOS-Mobile`；较 v4 `3/80` `-1` 格）、**`0/80` 全域 `L3/L4`**（Stage 2 提出的 `6` 格全域 `L3` 经红队全部降级为 `L2`）。
  - 非鸿蒙 6 端（Windows/Linux/macOS/Web/Android/iOS）在 `F1–F5` **30/30 格全达 `L2`**；`HarmonyOS-PC` 与 `HarmonyOS-Mobile` 在 `F1–F5` **10/10 格仍滞留 `L1`/`L1-FakeGreen`**。
- **`l3_l4_spot_checks` 子项抽检（共 `118` 项：`6` 个全域 L3 格 + `112` 个子项宣称）**：
  - **`7` `VERIFIED_L3` / `44` `VERIFIED_L3_WITH_CAVEAT` / `65` `DOWNGRADED_TO_L2` / `2` `DOWNGRADED_TO_L1_FAKEGREEN`**（**`7 / 44 / 65 / 2`**）。
  - **2 项子项级 `L1-FakeGreen`**：**`T4-03` Linux**（`gpu_window.rs:1702-1731`，对应 `FG-01`）与 **`T3-10` macOS**（`macos/ffi.rs:1940-1956`，对应 `FG-03`）。
- **双轨对账总表**：虚假的绿 **`17`** 项（`0 critical / 6 high / 10 medium / 1 low`；较 v4 `22` 项 `-5`，v4 唯一 `critical` `no_std` 编译断链已清零）；空转能力 **`10`** 项（较 v4 `12` 项 `-2`）；平台断层 **`14`** 项（较 v4 `10` 项 `+4`，审计颗粒度进一步拆细）。
- **反作弊与安全卫生快照**：
  - `CapabilityDenied`：`crates/` 总计 `367`（生产 `154` / 测试 `213`），`crates/forma-platform/src` 总计 `211`（生产 `59` / 测试 `152`）；纯库生产 `unwrap()`/`expect()` = **`0`**；生产 `todo!`/`unimplemented!` = **`0`**。
  - `// SAFETY:` 卫生：`crates/` 生产 `unsafe` 块 `789` 个（12 行回看缺失 **`0`**），`bindings/` 缺失 **`0`**，`packages/` 缺失 **`0`**，**`examples/android-e2e/src/host.rs` 缺失 `28` 个**（4 行回看口径；`tech_T3` 6 行口径为 `24`）。
  - `#[ignore]` 测试共 `7` 个（CI 实跑 `2`、自派生辅助 `3`、**CI 孤儿 `2`**：`wayland/hybrid.rs:1097` 与 `x11/tests.rs:2286`）。
  - CI 诚实度：`continue-on-error: true = 0`、静默 `exit 0` 跳过 `= 0`、`hardware-gated-exit2 = 2`（`harmonyos-mobile`、`harmonyos-pc`）；`nightly-2026-10-15` 动作引用仍用 `dtolnay/rust-toolchain@master`（`ci.yml:478,494`；红队正文曾注 `475,494`）；`ci.yml:276` 含 `--allow-skip-podman`；`e2e-cron.yml:77,95` 含 `--disable-gpu`、缺 `EXIT` trap 与 `if-no-files-found: ignore`；`scripts/lsan-gpu.supp` 仅 `5` 条驱动前缀但缺防宽泛通配守卫。
- **Golden Manifest v2 诚实度**：`schema_version = 2`，共 `51` 条，已验 **`13/51`**（`macos-aarch64` `12/12`、`web-chromium` `1/1`），**`PENDING-CI-REMOTE` `38/51`**（`windows-x64` `0/12`、`linux-wayland` `0/12`、`linux-x11` `0/12`、`android-emu` `0/1` 且 `arch='x86_64'` 与 CI `'arm64-v8a'` 漂移、`ios-sim` `0/1`）；`harmonyos-pc` 与 `harmonyos-mobile` 缺席。
- **WASM 双口径透明对账（`ADR-026` 禁放宽天花板）**：
  - `web_slim_probe`（`gzip-9`，`wasm-opt -O1 --converge`）：**`410,350 B`** / 天花板 `1,192,755 B`（余量 **`+782,405 B`**；注：`wave-47-reaudit-packet.md` 记录为 `412,820 B`）。
  - `full_demo`（`gzip-9`，同一天花板 **`1,258,291 B`**）：
    - **来源 A**（`.audit/cross_redteam.json` 与 `ADR-026:27-28`）：**`1,255,781 B`**（余量 **`+2,510 B`**，约 `0.20%`）。
    - **来源 B**（`docs/acceptance/wave-47-reaudit-packet.md:66,95`）：**`1,258,035 B`**（余量 **`+256 B`**，约 `0.02%`）。
    - **差异说明**：两份快照相差 `2,254 B`，均指向同一工程风险——刀锋边缘余量枯竭；Wave 49 Task 6 将通过精简压至 `<= 1,228,800 B`（恢复 `>= 29,491 B (28.80 KiB)` 余量；注：`30 KiB = 30,720 B` 参考线为 `1,227,571 B`）并在 CI 用 `upload-artifact` 直接归档 `target/wasm-size-report.json`，彻底消除文档快照漂移。
- **OHOS 包体基线**：Branch B `panic = "abort"` + `discard-eh.lds` stripped `libforma_ohos_napi.so` = **`2,376,664 B`** / `2,500,000 B`（`unwind` 版本 `2,961,960 B`）。

---

## 2. 100% 零漏项追踪矩阵（Zero-Drop Traceability）

### 2.1 路线图优先级映射（`P0-1..6`, `P1-1..6`, `P2-1..5`，共 17/17）

| 路线图 ID | 阶段 | 标题 | 波次 | 归属 Spec | 返工成本 |
| :---: | :---: | --- | :---: | :---: | :---: |
| `P0-1` | P0 止血 | 桌面 `GpuWindowBackend` 接通 `ExternalTextureTable`/`WideColorPipeline` 与 HDR/P3 动态协商 | Wave 49 | [SPEC-V6-02](./SPEC-V6-02-GPU-WINDOW-EXT-TEXTURES-HDR-AND-WEB-PIPELINE.md) | 极高（渲染呈面 ABI） |
| `P0-2` | P0 止血 | 修复 `LiveAxBridge::with_dev_reload` 绕过 `GovernanceGate`/`AuditJournal` 破窗 | Wave 48 | [SPEC-V6-01](./SPEC-V6-01-SECURITY-CI-TRUTH-AND-SAFETY-HYGIENE.md) | 高（安全模型前置） |
| `P0-3` | P0 止血 | 打通 `HarmonyOS` `OhosNativeWindow` `wgpu`/收口虚假 `UDMF_DRAG_DROP`/多窗口 `HostState`/皮肤分立 | Wave 50 | [SPEC-V6-03](./SPEC-V6-03-HARMONYOS-PARITY-SCENEDIRECT-AND-MULTIWINDOW.md) | 极高（C-ABI/宿主/SDK） |
| `P0-4` | P0 止血 | 修复 Web `negotiate_backend` 回退中断、`SceneDirect` 脏区/模糊/HDR 与 `full_demo <= 1,228,800 B` | Wave 49 | [SPEC-V6-02](./SPEC-V6-02-GPU-WINDOW-EXT-TEXTURES-HDR-AND-WEB-PIPELINE.md) | 高（刀锋余量/阻塞 W52） |
| `P0-5` | P0 止血 | CI 孤儿测试入列、跨平台 `dev_reload_fuic` E2E、锁 `@master` SHA、去 `--allow-skip-podman` | Wave 48 | [SPEC-V6-01](./SPEC-V6-01-SECURITY-CI-TRUTH-AND-SAFETY-HYGIENE.md) | 极低（立竿见影） |
| `P0-6` | P0 止血 | `examples/android-e2e/src/host.rs` 补齐 `28` 处 `// SAFETY:` 与 `arch-lint` 全仓门禁 | Wave 48 | [SPEC-V6-01](./SPEC-V6-01-SECURITY-CI-TRUTH-AND-SAFETY-HYGIENE.md) | 低 |
| `P1-1` | P1 补齐 | 补全黄金矩阵 `38/51` `PENDING-CI-REMOTE` 基线、修 `android-emu.arch` 与严格 manifest v2 | Wave 52 | [SPEC-V6-05](./SPEC-V6-05-LAYOUT-PERF-GOLDENS-TEXT-AND-PROTOCOLS.md) | 高（依赖原生 CI） |
| `P1-2` | P1 补齐 | Web 真实 Rust WASM Worker + `SharedArrayBuffer`/`Atomics` 环形缓冲、闭包泄漏与缓存 LRU | Wave 49 | [SPEC-V6-02](./SPEC-V6-02-GPU-WINDOW-EXT-TEXTURES-HDR-AND-WEB-PIPELINE.md) | 高（线程与内存模型） |
| `P1-3` | P1 补齐 | iOS `setTheme`、Android 动态色+减弱动效、Linux `explicit_theme`+Portal、macOS 托盘/交通灯/缩放、Win32 `IFileOpenDialog`/活体 UIA | Wave 51 | [SPEC-V6-04](./SPEC-V6-04-DESKTOP-MOBILE-SHELL-THEMES-AND-LIVE-A11Y.md) | 低–中（高收益） |
| `P1-4` | P1 补齐 | 去 `StyleTable` 全表克隆与全缓存清空、粘滞表头、TS 可变行高、真实 100k 渲染基准、跨 OS RSS | Wave 52 | [SPEC-V6-05](./SPEC-V6-05-LAYOUT-PERF-GOLDENS-TEXT-AND-PROTOCOLS.md) | 中–高（布局与回滚） |
| `P1-5` | P1 补齐 | `GlyphCacheKey` `direction`/`locale`、恢复 `wasm32` BiDi、Web 路由/DPI、X11 `INCR`/XIM、Wayland `wp_viewporter`、AT-SPI2 `Socket.Embed`、`subpixel.rs` | Wave 52 | [SPEC-V6-05](./SPEC-V6-05-LAYOUT-PERF-GOLDENS-TEXT-AND-PROTOCOLS.md) | 中–高（协议闭环） |
| `P1-6` | P1 补齐 | 跨 7 非 Web 端 `OsShell` 权限/深链契约、iOS XCFramework 体积门禁与 Android 能力上报对齐 | Wave 51 | [SPEC-V6-04](./SPEC-V6-04-DESKTOP-MOBILE-SHELL-THEMES-AND-LIVE-A11Y.md) | 中–高（每平台族） |
| `P2-1` | P2 超越 | 升级 `OP_GRID` IR（`ADR-025` 修订）、实时 `ContainerQueryBox`、真多格式 `RichEditor` + 防空壳门禁 | Wave 53 | [SPEC-V6-06](./SPEC-V6-06-TRANSCEND-RICH-TEXT-GRID-REMOTE-AX-AND-MULTIMODAL.md) | 高（IR 字节码） |
| `P2-2` | P2 超越 | 移动/Web/OHOS 远程 `LiveAxBridge` + 热重载 + `forma-inspect --attach` + ARIA 反向监听 | Wave 53 | [SPEC-V6-06](./SPEC-V6-06-TRANSCEND-RICH-TEXT-GRID-REMOTE-AX-AND-MULTIMODAL.md) | 高（跨端鉴权传输） |
| `P2-3` | P2 超越 | Win32 `WM_POINTER*`/Wayland tablet/macOS 捏合+`CADisplayLink`/移动压感+内存裁剪/`cold_ttff_ms`+GPU 故障注入 | Wave 53 | [SPEC-V6-06](./SPEC-V6-06-TRANSCEND-RICH-TEXT-GRID-REMOTE-AX-AND-MULTIMODAL.md) | 极高（真机与高刷） |
| `P2-4` | P2 超越 | L0 `forma-kernel::i18n` 复数统一、离线 Arabic/CJK/Emoji font-pack 零豆腐块与 Web/OHOS 体积趋势追踪 | Wave 53 | [SPEC-V6-06](./SPEC-V6-06-TRANSCEND-RICH-TEXT-GRID-REMOTE-AX-AND-MULTIMODAL.md) | 中 |
| `P2-5` | P2 超越 | **双轨拆解**：① OHOS `panic=unwind` vs `B-abort` ADR（`ADR-029`）→ **W50**；② Linux GTK4 范围 ADR（`ADR-028`）→ **W53** | Wave 50 / Wave 53 | [SPEC-V6-03](./SPEC-V6-03-HARMONYOS-PARITY-SCENEDIRECT-AND-MULTIWINDOW.md) / [SPEC-V6-06](./SPEC-V6-06-TRANSCEND-RICH-TEXT-GRID-REMOTE-AX-AND-MULTIMODAL.md) | 中–高（架构决策） |

### 2.2 虚假的绿闭环映射（`FG-01..17`，17/17）

> 明确标注 Stage 3 交叉红队 2 项子项级 `L1-FakeGreen` 强制降级：**`T4-03` Linux（`FG-01`）** 与 **`T3-10` macOS（`FG-03`）**。

| FG ID | 严重度 | 平台 | 跨轨锚点 | 归属波次 / 规格需求 | 计划任务 |
| :---: | :---: | --- | --- | :---: | --- |
| `FG-01` | **high** | Windows, Linux, macOS *(★ `T4-03` Linux `L1-FakeGreen`)* | `gpu_backend_fallback_rendergraph` | W49 / `SPEC-V6-02-R1` | W49 Task 2 |
| `FG-02` | **high** | Web | `gpu_backend_fallback_rendergraph` | W49 / `SPEC-V6-02-R4` | W49 Task 4, Task 6 |
| `FG-03` | **high** | macOS *(★ `T3-10` macOS `L1-FakeGreen`)* | `os_shell_tray_menu_hotkey` | W51 / `SPEC-V6-04-R1` | W51 Task 1 |
| `FG-04` | **high** | Windows | `hybrid_native_view_embed` | W51 / `SPEC-V6-04-R5` (`ADR-030`) | W51 Task 5 |
| `FG-05` | **high** | Web | `reactive_engine_threading_sync` | W49 / `SPEC-V6-02-R5` | W49 Task 3, Task 5, Task 6 |
| `FG-06` | **high** | Linux, macOS, Windows | `devex_hotreload_inspector_ci` | W48 / `SPEC-V6-01-R1` *(远程复用: W53)* | W48 Task 1 *(+ W53 Task 3)* |
| `FG-07` | medium | macOS | `frameless_titlebar_backdrop` | W51 / `SPEC-V6-04-R1` | W51 Task 1 |
| `FG-08` | medium | HarmonyOS-PC, HarmonyOS-Mobile | `theme_dark_mode_tokens` | W50 / `SPEC-V6-03-R1` | W50 Task 1 |
| `FG-09` | medium | iOS | `theme_dark_mode_tokens` | W51 / `SPEC-V6-04-R2` | W51 Task 2 |
| `FG-10` | medium | 全部 8 端 | `virtual_scroll_large_list` | W52 / `SPEC-V6-05-R2` | W52 Task 2 |
| `FG-11` | medium | Linux | `virtual_scroll_large_list` | W52 / `SPEC-V6-05-R2` | W52 Task 3 |
| `FG-12` | medium | Linux | `hybrid_native_view_embed` | W52 / `SPEC-V6-05-R4` | W52 Task 6 |
| `FG-13` | medium | Linux | `theme_dark_mode_tokens` | W51 / `SPEC-V6-04-R4` | W51 Task 4 |
| `FG-14` | medium | Windows | `devex_hotreload_inspector_ci` | W48 / `SPEC-V6-01-R2` | W48 Task 2 |
| `FG-15` | medium | Android | `theme_dark_mode_tokens` | W51 / `SPEC-V6-04-R3` | W51 Task 3 |
| `FG-16` | medium | HarmonyOS-PC, HarmonyOS-Mobile | `gpu_backend_fallback_rendergraph` | W50 / `SPEC-V6-03-R4` | W50 Task 5 |
| `FG-17` | low | Web | `rich_text_editing_selection` | W53 / `SPEC-V6-06-R1` | W53 Task 2 |

### 2.3 空转能力闭环映射（`IC-01..10`，10/10）

| IC ID | 返工成本 | 平台 | 跨轨锚点 / 能力说明 | 归属波次 / 规格需求 | 计划任务 |
| :---: | :---: | --- | --- | :---: | --- |
| `IC-01` | low-medium（`1–2 天`） | Windows, Linux, macOS | `ExternalTextureTable`/`WideColorPipeline` 接桌面窗口 | W49 / `SPEC-V6-02-R1` | W49 Task 2 |
| `IC-02` | low（`0.5–1 天`） | 全部 8 端 | `CpuBackend::set_subpixel_order` 生产接线 | W52 / `SPEC-V6-05-R3` | W52 Task 4 |
| `IC-03` | medium（需 OHOS SDK/Runner） | HarmonyOS-PC, HarmonyOS-Mobile | `OhosNativeWindow` `wgpu` surface 桥接 | W50 / `SPEC-V6-03-R4` | W50 Task 5 |
| `IC-04` | low（`0.5 天`） | Web | `negotiate_backend` 回退修复与 `WebCanvas` 文档对齐 | W49 / `SPEC-V6-02-R3` | W49 Task 3 |
| `IC-05` | low（`0.5 天`） | iOS | `FfiThemeMode`/`set_appearance` + UIKit `syncEnvironment()` 接线 | W51 / `SPEC-V6-04-R2` | W51 Task 2 |
| `IC-06` | low（`0.5 天`） | Android | `DynamicAccentChanged` 重着色与 `reduced_motion` 下发 | W51 / `SPEC-V6-04-R3` | W51 Task 3 |
| `IC-07` | low（`0.5 天`） | 全部 8 端 | `VIRTUAL_STICKY_HEADER_Y_KEY` 布局 Y 偏移消费 | W52 / `SPEC-V6-05-R2` | W52 Task 2 |
| `IC-08` | low-medium（`1 天`） | Windows, Linux, macOS | `forma-workbench` `OsShell` 托盘/热键/深链生命周期 | W51 / `SPEC-V6-04-R4` | W51 Task 4 |
| `IC-09` | trivial（`< 1 小时`） | Linux | 2 个真实合成器 `#[ignore]` 孤儿测试入 CI | W48 / `SPEC-V6-01-R3` | W48 Task 3 |
| `IC-10` | medium（每平台族 `2–4 天`） | Win, Linux, macOS, Web *(+ 移动)* | `OsShell::{query_permission, request_permission}` | W51 / `SPEC-V6-04-R6` | W51 Task 6 |

### 2.4 平台断层闭环映射（`PG-01..14`，14/14）

| PG ID | 受影响平台 | 断层内容 | 归属波次 / 规格需求 | 计划任务 |
| :---: | --- | --- | :---: | --- |
| `PG-01` | HarmonyOS-PC, HarmonyOS-Mobile | `ControlSkinSpec` 折叠与外观硬编码/能力位/输入缺失 | W50 / `SPEC-V6-03-R1`, `R2` | W50 Task 1, Task 2, Task 3 |
| `PG-02` | HarmonyOS-PC, HarmonyOS-Mobile | 单一全局 `HostState g_state` 与 `node_content_register` 空转 | W50 / `SPEC-V6-03-R3` | W50 Task 4 |
| `PG-03` | HarmonyOS-PC, HarmonyOS-Mobile | `OH_Vulkan` `SceneDirect` 恒返 `CapabilityDenied` | W50 / `SPEC-V6-03-R4` | W50 Task 5 |
| `PG-04` | Linux | Wayland/X11/GTK4/fbdev 断崖（`INCR`/XIM/`popup`/`resize`/DPI/`wp_viewporter`/AT-SPI2） | W52 / `SPEC-V6-05-R4` | W52 Task 5, Task 6 *(+ W53 Task 6 `ADR-028`)* |
| `PG-05` | Web | `SceneDirect` 缺脏区/模糊/宽色域、回退锁死、Worker 桩、WASM 刀锋余量、图集/图片缓存 | W49 / `SPEC-V6-02-R3..R6` | W49 Task 3, Task 4, Task 5, Task 6 |
| `PG-06` | Web | `wasm32` BiDi 光标亲和被禁用、缺 `wasm32` BiDi/字体包测试与可选多脚本包 | W52 / `SPEC-V6-05-R3` | W52 Task 4 *(+ W53 Task 5)* |
| `PG-07` | Web | 缺 canvas `ResizeObserver` 与 `matchMedia('(resolution: ...dppx)')` | W52 / `SPEC-V6-05-R4` | W52 Task 4 |
| `PG-08` | Web | `extract_route_from_parts` 在根路径 `/?query#hash` 丢弃 query 参数 | W52 / `SPEC-V6-05-R4` | W52 Task 4 |
| `PG-09` | Win, OHOS, Web, Android, iOS | 活体 OS 无障碍桥测试缺口（Win 缺 UIA 探测；非桌面缺 `LiveAxBridge`） | W51 / `SPEC-V6-04-R5`, `R6` + W53 / `SPEC-V6-06-R2` | W51 Task 5, Task 6 + W53 Task 3 |
| `PG-10` | 全部 8 端 | `manifest.json` v2 `38/51` `PENDING-CI-REMOTE`、`android-emu.arch` 漂移、非 Linux RSS `None` | W52 / `SPEC-V6-05-R2`, `R5` | W52 Task 3, Task 7 *(+ W50 Task 6)* |
| `PG-11` | 全部 8 端 | `OsShell` 对话框/通知/权限/深链跨端断层 | W51 / `SPEC-V6-04-R6` | W51 Task 6 |
| `PG-12` | Win, Linux, OHOS-PC/Mob | 多模态输入（`WM_POINTER*`/笔压/`zwp_tablet_manager_v2`/手势） | W53 / `SPEC-V6-06-R3` | W53 Task 4 |
| `PG-13` | HarmonyOS-PC, HarmonyOS-Mobile | `platform-matrix.yml` 双 job `exit 2` 与 `ci.yml:308` 缺 OHOS SDK | W50 / `SPEC-V6-03-R5` | W50 Task 6 |
| `PG-14` | Android | `examples/android-e2e/src/host.rs` `28` 处缺 `// SAFETY:`（4 行回看） | W48 / `SPEC-V6-01-R5` | W48 Task 4 |

### 2.5 遗留项与细节勘误清单（Carry-Over Ledger）

| 遗留项 | 精确位置 / 基线现象 | 归属波次 / 任务 | 收口要求 |
| --- | --- | :---: | --- |
| **`R-W46-01`**（Wave 46 延后 3 项安全细项） | `win32/ffi.rs:2659`（缺 `RoUninitialize` RAII）、`win32/ffi.rs:3389`（`ts_advise_sink` 先释旧 sink/缺 vtable 与 borrow 检查）、`harmonyos/ffi.rs:2084`（`GetData` 失败附带非空指针泄漏） | W48 Task 5 (`SPEC-V6-01-R6`) | `RoInitGuard`（仅 `S_OK`/`S_FALSE`）、先校验再替换 sink、`UdmfGuard` 销毁非空 `raw_data` |
| **`x11/ffi.rs:268-272` `dlclose`** | `OnceLock` 初始化中 `dlopen` 后若其一为空或 `load_sym` 失败漏 `dlclose` | W48 Task 5 (`SPEC-V6-01-R6`) *(W52 Task 5 仅复用校验)* | `DlCloseGuard` 自动释放失败路径句柄，成功路径 `into_raw()` |
| **`e2e-cron.yml:77,95`** | `:77` 仅传裸 `--disable-gpu`（缺 SwiftShader WebGL 参数）且缺 `EXIT` trap 清理后台服务/Chrome；`:95` `if-no-files-found: ignore` | W48 Task 3 (`SPEC-V6-01-R4`) | 对齐 `check-web-e2e.sh:330` SwiftShader WebGL 参数并加真实 WebGL/WebGPU adapter 探测步骤、加 `EXIT` trap、改 `if-no-files-found: error` |
| **Wave 47 验收包 3 处文档微瑕** | `docs/acceptance/wave-47-reaudit-packet.md` `:96`（`15.1 MiB` 误算）、`:79`（`R-W46-01` 混入 remote/hw/owner）、`:110`（Podman `live_ax_attach_e2e` 缺 `skipped` 限定词） | W48 Task 6 (`SPEC-V6-01-R7`) | `:96` → `14.74 MiB`（`15,454,208 B`）、`:79` 拆分独立标注、`:110` 加 `live AT-SPI probe skipped` |
| **`collection-view` `78.7 MiB` `VmHWM` 峰值调查** | Linux `bench --check`：`peak_rss_bytes = 82,489,344`（`78.7 MiB`）vs 稳态 `15,454,208 B`（`14.74 MiB`），峰稳比 `> 5.3×` | W52 Task 3 (`SPEC-V6-05-R1`/`R2`) | 消除临时全量行/重复布局缓冲区分配，目标 `VmHWM <= 48 MiB` 且稳态 `<= 20 MiB` |
| **`scripts/lsan-gpu.supp` 宽泛守卫** | 现有 5 条驱动前缀，缺防 `leak:.+` / `leak:forma_*` / `leak:vello*` / `leak:wgpu*` 回归校验 | W48 Task 4 (`SPEC-V6-01-R4`) | 纳入 `arch-lint` 自动化负向单测与扫描 |

---

## 3. 38 项任务 WBS 总表（Waves 48–53）

| 任务 ID | 波次 | 规格 / 需求 | 目标路径 | 依赖 | 交付产物 | 机检退出证据 |
| :---: | :---: | :---: | --- | :---: | --- | --- |
| `W48-T1` | W48 | `V6-01-R1` | `crates/forma-ax/src/live.rs` | `dc62f18` | 显式 dev profile + `AuditJournal` SHA-256 链 | `cargo test -p forma-ax -- dev_reload audit_journal governance` `0`；非 dev 返回 `-32604` |
| `W48-T2` | W48 | `V6-01-R2` | `crates/forma-cli/tests/dev_reload_e2e.rs` | `W48-T1` | 跨平台 `UnixSocket`/`NamedPipe` + 原子 `rename` + RAII Drop | 三端 `cargo test -p forma-cli --test dev_reload_e2e -- --test-threads=1` `0` |
| `W48-T3` | W48 | `V6-01-R3`, `R4` | `.github/workflows/{ci,platform-matrix,e2e-cron}.yml`, `scripts/cross-check.sh` | `dc62f18` | 2 孤儿测试入 CI、锁 `@master` 40 位 SHA、去 `--allow-skip-podman`、加固 `e2e-cron.yml` | 零 `@master`/零 `allow-skip-podman`/`actionlint` `0`/两测试名各命中 `>=1` |
| `W48-T4` | W48 | `V6-01-R4`, `R5` | `crates/forma-cli/src/arch_lint.rs`, `examples/android-e2e/src/host.rs` | `dc62f18` | 28 处 `// SAFETY:`、`arch-lint` 4 行门禁与 `lsan-gpu.supp` 守卫 | 4 行回看脚本缺失 `== 0`；`cargo test -p forma-cli -- arch_lint` 与 `arch-lint` `0` |
| `W48-T5` | W48 | `V6-01-R6` | `forma-platform/src/{win32,harmonyos,linux/x11}/ffi.rs` | `dc62f18` | `RoInitGuard`、`ts_advise_sink`、`GetData` 非空销毁、X11 `DlCloseGuard` | `x11_dlclose_on_init_failure`/`harmonyos_getdata_*`/`win32_ro_init_guard` 与双端 `check` `0` |
| `W48-T6` | W48 | `V6-01-R7`, `AC8` | `docs/acceptance/wave-47-reaudit-packet.md`, `docs/acceptance/wave-48-gate-log.md` | `W48-T1..T5` | 修正 3 处文档微瑕 + Wave 48 双端门禁日志 | `14.74 MiB`、无 `15.1 MiB`、含 `skipped`、全仓双端门禁 `0` |
| `W49-T1` | W49 | `V6-02-R2` | `crates/forma-render/src/gpu.rs` | `W48-T6` | `ExternalTextureTable` 墓碑自动回收 + `retired_floor_generation` | `external_texture_table_reclaims_tombstones`（2,048 轮 + `StaleNode`）`0` |
| `W49-T2` | W49 | `V6-02-R1` | `crates/forma-render/src/gpu_window.rs`, `forma-platform/src/ios/ffi.rs` | `W49-T1` | 桌面窗口外部纹理/HDR/P3 动态协商 + iOS `potentialEDRHeadroom` | `read_pixels_calls == 0`、`encoded_ext_textures >= 1`、`Rgba16Float` 分支生效、iOS `check` `0` |
| `W49-T3` | W49 | `V6-02-R3`, `R5` | `crates/forma-platform/src/web/canvas.rs` | `W48-T6` | 协商 `Err` 续回退、去 `CpuPixels` 锁死、清 `canvas.rs` 闭包泄漏 | `! grep Closure::once_into_js canvas.rs`；`web_canvas_negotiation` 与 `wasm32` `0` |
| `W49-T4` | W49 | `V6-02-R4`, `R6` | `forma-platform/src/web/{scene_gpu,canvas}.rs` | `W49-T3` | `damage`/模糊/宽色域遥测、`BoundedImageCache` 超限拒插、`ShelfAtlasPacker` LRU | `web_scene_gpu`/`bounded_image_cache`/`shelf_atlas_lru` `0` |
| `W49-T5` | W49 | `V6-02-R5` | `forma-platform/src/web/worker.rs`, `forma-runtime/src/compute.rs`, `examples/forma-shell-web-demo/src/lib.rs` | `W49-T3` | Rust WASM Worker + `SharedArrayBuffer`/`Atomics` 环形缓冲 + 协作取消 + 清 `worker.rs:496` | `! grep Closure::once_into_js worker.rs`；`compute` & `worker_ring_buffer` `0` |
| `W49-T6` | W49 | `V6-02-R4`, `AC3..8` | `examples/forma-shell-web-demo/`, `scripts/check-web-e2e.sh`, `.github/workflows/{ci,platform-matrix}.yml`, `wave-49-gate-log.md` | `W49-T1..T5` | `full_demo <= 1,228,800 B`、归档 `wasm-size-report.json`、Pass 1/1b/2 CDP 门禁 | `jq` 双预算通过、`worker_kind=="wasm"`、`closure_live_count` 增量 `0`、双端 GPU `0` |
| `W50-T1` | W50 | `V6-03-R1` | `forma-design/src/theme.rs`, `forma-platform/src/harmonyos/stage.rs`, `EntryAbility.ets` | `W48-T6` | `HarmonyDesktop`/`HarmonyCapsule` 分立、外观探测/多折痕/动态 DPI/`onBackPress` | `control_skin_splits_harmony_pc_and_mobile` 与多折痕测试 `0` |
| `W50-T2` | W50 | `V6-03-R2` | `forma-platform/src/harmonyos/{framebuffer,surface,keymap}.rs`, `bindings/forma-ohos-napi/src/capi.rs`, `forma_xcomponent_napi.cpp` | `W50-T1` | 收口 `Pc2In1` `UDMF_DRAG_DROP`、Axis/Hover/多点/全量键名/`image_rgba` 剪贴板 | `pc_capabilities_match_wired_features` 与 `forma-ohos-napi` 测试（含 `-6`/`-7`/`-10`）`0` |
| `W50-T3` | W50 | `V6-03-R2` | `EntryAbility.ets`, `forma_xcomponent_napi.cpp`, `ime_a11y.rs`, `bindings/forma-ohos-napi/Cargo.toml` | `W50-T2` | `getSystemLocale`/IMEKit/`AccessibilityProvider` 与可选字体 feature 矩阵 | `ohos_locale_ime_and_a11y_provider_dispatch_roundtrip` 与 `embedded-latin-font` `0` |
| `W50-T4` | W50 | `V6-03-R3` | `forma_xcomponent_napi.cpp`, `forma-platform/src/harmonyos/{desktop_2in1,pc_ffi,hybrid}.rs` | `W50-T2` | 每窗口 `HostState` 路由表、PC 原生多窗口回调、真实调用 `node_content_register` | 零 `HostState g_state;`、`>=1` `node_content_register(`、双窗与 Mobile 拒绝 `0` |
| `W50-T5` | W50 | `V6-03-R4` | `forma-render/src/gpu_window.rs`, `forma-platform/src/harmonyos/{ffi,surface}.rs`, `bindings/forma-ohos-napi/Cargo.toml` | `W49-T2`, `W50-T2` | `OhosNativeWindow` `wgpu` 桥、`gpu` feature、`FG-16` mock 测试重命名 | 零 `scene_direct_ok_with_injected_vulkan_hook`；`ohos_native_window` `0` |
| `W50-T6` | W50 | `V6-03-R5` | `crates/forma-cli/`, `tests/goldens/manifest.json`, `.github/workflows/{ci,platform-matrix}.yml` | `W50-T4` | 同步在 `.platforms["harmonyos-pc"\|"harmonyos-mobile"]` 与对应 `.entries` 注册黄金槽位（自托管 runner 就绪前维持 `PENDING-CI-REMOTE`）及条件 SDK CI | `manifest_includes_harmonyos_pc_and_mobile_slots` `0`；无 runner 保持 `exit 2` |
| `W50-T7` | W50 | `V6-03-R6` | `docs/adr/ADR-029-OHOS-PANIC-CONTAINMENT-STRATEGY.md`, `docs/acceptance/wave-50-harmonyos-parity-log.md` | `W50-T1..T6` | `P2-5`：`panic=unwind` vs `B-abort` 实测字节 ADR + 验收日志 | ADR 含字节对比与 `<= 2,500,000 B` 约束；全仓门禁 `0` |
| `W51-T1` | W51 | `V6-04-R1` | `crates/forma-platform/src/macos/{ffi,surface}.rs` | `W48-T6` | `NSStatusItem` 图标/菜单/点击、`NSVisualEffectView` 缩放、交通灯显隐、IME/AX 关系 | `macos_status_item_icon_menu_click` 等 5 项测试 `0` |
| `W51-T2` | W51 | `V6-04-R2` | `bindings/forma-uniffi/src/{types,session}.rs`, `examples/forma-ios-host/`, `scripts/build-ios-xcframework.sh` | `W48-T6` | `set_appearance` 透传、AX/IME、`build-ios-xcframework.sh` 体积 JSON 门禁 | `swift test` `0`；`--budget-bytes 1` 非零退出 |
| `W51-T3` | W51 | `V6-04-R3` | `examples/android-e2e/`, `crates/forma-platform/src/android/surface.rs` | `W48-T4` | 动态强调色/`reduced_motion`/能力位对齐/多点压感 JNI/`FormaFoldTracker` 动态密度 | `dynamic_accent_recolors_theme` 与 `android_capabilities_advertise_*` `0` |
| `W51-T4` | W51 | `V6-04-R4` | `examples/forma-workbench/src/main.rs`, `crates/forma-platform/src/linux/portal.rs` | `W48-T6` | `explicit_theme` 仲裁、Wayland `SceneDirect`、Portal `reduced-motion`、桌面 `OsShell` | `portal_reduced_motion`、`explicit_theme`、`os_shell_lifecycle` `0` |
| `W51-T5` | W51 | `V6-04-R5` | `docs/adr/ADR-030-WIN32-WEBVIEW2-SCOPE.md`, `forma-platform/src/win32/`, `live_ax_attach_e2e.rs` | `W48-T5` | WebView2 ADR、`IFileOpenDialog`/DWM/托盘/TSF、Win32 活体 UIA 探测 | `windows-latest` 4 项 Win32 单测 + `live_ax_attach_e2e`（真 UIA）`0` |
| `W51-T6` | W51 | `V6-04-R6` | `forma-platform/src/shell.rs`, 6 端 `surface.rs`, `docs/acceptance/wave-51-shell-themes-a11y-log.md` | `W51-T1..T5` | 7 非 Web 端 `query_permission`/`request_permission`/深链契约 + 非桌面活体路线图 | `os_shell_permission_query`、`os_shell_deeplink_dispatch` 与全仓门禁 `0` |
| `W52-T1` | W52 | `V6-05-R1` | `docs/adr/ADR-027-LAYOUT-PASS-CAP-AND-TEXT-RESETTLE.md`, `forma-runtime/src/{engine/mod.rs,ir.rs}` | `W48-T6` | `ADR-027` 对账、稀疏风格覆盖、选择性文本重结算失效、`editor`/`state_store` 回滚 | `style_table_no_full_clone`、`text_resettle_partial_invalidation`、`rollback_safe_restores_*` `0` |
| `W52-T2` | W52 | `V6-05-R2` | `forma-design/src/state/collections.rs`, `forma-rust-dsl/`, `packages/forma-ts/src/forma.js` | `W52-T1` | 粘滞表头布局 Y 偏移、TS `DataTable`/`LogViewer` 可变 `rowHeights` + Fenwick 缓存 | `sticky_header_offset_applied` 与 `npm --prefix packages/forma-ts test` `0` |
| `W52-T3` | W52 | `V6-05-R2` | `ADR-018`, `forma-cli/{Cargo.toml,src/{arch_lint,bench}.rs}`, `forma-platform/src/{macos,win32}/ffi.rs` | `W51-T5`, `W52-T1` | `ADR-018` 增补 + `arch_lint.rs:51-55` `CRATE_RULES` 放行 target-gated `forma-cli` → `forma-platform`（`default-features = false`）、真实 100k 渲染基准、`collection-view` `VmHWM <= 48 MiB`、macOS/Windows RSS | `arch-lint` `0`、`backend != "headless-state-machine"`、`peak_rss_bytes <= 50331648`、3 端 `Some(n>0)` |
| `W52-T4` | W52 | `V6-05-R3`, `R4` | `forma-runtime/src/{text_edit,engine/text}.rs`, `forma-render/src/lib.rs`, `forma-platform/src/{web/navigation,web/web_surface}.rs`, `scripts/check-web-e2e.sh` | `W49-T6` | `GlyphCacheKey` `direction`/`locale`、恢复 `wasm32` BiDi、`subpixel` 接线、Web 路由/退订/`ResizeObserver` | `glyph_cache_invalidates_*`、`subpixel_order_wired`、`web_navigation_*`、`check-web-e2e.sh` `0` |
| `W52-T5` | W52 | `V6-05-R4` | `crates/forma-platform/src/linux/x11/{clipboard,ffi,surface,input,tests}.rs` | `W48-T5` | X11 入站 `INCR`、`setlocale`+`XIMPreeditCallbacks`、`popup`/`resize`、per-monitor RandR DPI | `xvfb-run` 4 项 X11 测试 `0`（复用 W48 `DlCloseGuard`） |
| `W52-T6` | W52 | `V6-05-R4` | `crates/forma-platform/src/linux/{wayland/{hybrid,mod,tests}.rs,atspi_dbus.rs}` | `W48-T3` | `wp_viewporter` + 圆角裁剪、`wl_output.mode` Hz、`DeleteSurroundingText`、AT-SPI2 `Socket.Embed` | Weston + `FORMA_REQUIRE_LIVE_ATSPI=1 dbus-run-session` 4 项测试 `0` |
| `W52-T7` | W52 | `V6-05-R5` | `crates/forma-cli/src/capture.rs`, `tests/goldens/manifest.json`, `tests/goldens/**`, `platform-matrix.yml` | `W50-T6`, `W52-T3..T6` | 拒缺失/v1 manifest、`android-emu.arch="arm64-v8a"`、原生 CI 采集 5 个非 OHOS 远端平台 `38/51` 基线（OHOS 归 `W50-T6`） | 5 个非 OHOS 远端平台（+macOS/Web = 7/7）`PENDING-CI-REMOTE == 0`、`max_channel_diff <= 2`、`ssim >= 0.995`、双端门禁 `0` |
| `W53-T1` | W53 | `V6-06-R1` | `ADR-025`, `forma-runtime/src/{ir,ir_schema,modifier}.rs`, `forma-layout/`, `packages/forma-ts/` | `W52-T7` | `ADR-025` 修订、`OP_GRID` 扩展（向后兼容）、实时 `ContainerQueryBox` | `grid_minmax_fit_repeat_areas_spans`、`container_query_live_resize`、`forma-ts` `0` |
| `W53-T2` | W53 | `V6-06-R1` | `forma-rust-dsl/src/widgets/`, `packages/forma-ts/src/forma.js`, `forma-cli/src/codegen_ir.rs` | `W53-T1` | 真多格式 `RichEditor`（双端 parity + undo/redo）+ 行为防空壳门禁 | `codegen-ir --check --check-widget-catalog` `0`（注入薄壳返回非 `0`） |
| `W53-T3` | W53 | `V6-06-R2` | `forma-ax/src/{live,transport}.rs`, `apps/forma-inspect/`, `forma-platform/src/web/aria_mirror.rs`, `live_ax_attach_e2e.rs` | `W48-T1`, `W51-T5`, `W52-T7` | 远程 `LiveAxBridge`（Web/Android/iOS/OHOS，复用 W48 治理）+ `inspect --attach` + ARIA 反向监听 | `live_ax_attach_e2e`（含 `ReadOnly -32604` + SHA-256 链）与 `aria_mirror_reverse` `0` |
| `W53-T4` | W53 | `V6-06-R3` | `forma-platform/src/{win32,linux/wayland,macos,android,ios}/`, `forma-render/src/gpu.rs`, `.github/workflows/{ci,platform-matrix}.yml` | `W52-T7` | 多模态压感/手势、`CADisplayLink`、`onTrimMemory`/`onMemoryWarning`、`cold_ttff_ms` 门禁、GPU 故障注入 | 5 项输入/内存测试、`vk_device_lost`/双模糊/HDR 与 `exit 1` 性能门禁 `0` |
| `W53-T5` | W53 | `V6-06-R4` | `forma-kernel/src/{i18n,lib}.rs`, `forma-design/src/i18n.rs`, `forma-text/src/intl.rs`, `scripts/{check-web-e2e,track-footprint}.sh`, `tests/parity/` | `W52-T4` | L0 `< 60` LOC 复数统一、离线 Arabic/CJK/Emoji font-pack 零豆腐块、体积趋势脚本 | `intl_plural_parity_with_design`、`notdef_count == 0`、`forma-kernel` `no_std < 15k` `0` |
| `W53-T6` | W53 | `V6-06-R5` | `docs/adr/ADR-028-LINUX-GTK4-BACKEND-SCOPE.md`, `forma-platform/src/linux/surface.rs`, `docs/acceptance/wave-53-reaudit-packet.md` | `W53-T1..T5` | GTK4 范围 ADR、能力位对齐、汇总 Wave 48–53 证据触发 Round 4 双轨终审 | `ADR-028` 落盘、`wave-53-reaudit-packet.md` 覆盖全部 `FG/IC/PG`、全仓门禁 `0` |
