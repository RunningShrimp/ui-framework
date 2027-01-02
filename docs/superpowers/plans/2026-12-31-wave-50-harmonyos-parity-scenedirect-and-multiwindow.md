# Wave 50: HarmonyOS 双形态对等、`OH_Vulkan` `SceneDirect` 与多窗口宿主 Implementation Plan

> **For agentic workers:** REQUIRED SUB-SKILL: Use superpowers:subagent-driven-development (recommended) or superpowers:executing-plans to implement this plan task-by-task. Steps use checkbox (`- [ ]`) syntax for tracking.

**Goal:** 修复 HarmonyOS-PC 与 HarmonyOS-Mobile 全部 `L1`/`L1-FakeGreen` 断层：分立 `ControlSkinSpec`、接线真实外观/多折痕/动态 DPI/`onBackPress`、对齐能力位与全量输入/IME/A11y/剪贴板/可选字体、将单一全局 `HostState g_state` 升级为每窗口路由表并调用 `node_content_register`、补齐 `OhosNativeWindow` `wgpu` 桥接与 `manifest.json` 槽位、评估 `panic=unwind` vs `B-abort` ADR 并保持 stripped `.so <= 2,500,000 B`。

**Architecture:** Rust 侧在 `forma-design` 拆分 `ControlSkinSpec::HarmonyDesktop` / `HarmonyCapsule`，在 `forma-render/src/gpu_window.rs` 为 `OhosNativeWindow` 添加 `cfg(ohos)` `wgpu` surface 映射，在 `forma-platform/src/harmonyos/` 与 `bindings/forma-ohos-napi/` 收口诚实能力位、多窗口原生管理与 C-ABI 扩展导出（冻结 `-6` 退役与 `-7`/`-10` 语义）。宿主 C++/ArkTS 层将 `forma_xcomponent_napi.cpp:156` 全局状态改为互斥保护的多窗口表、真实调用 `node_content_register`、接线 `DispatchAxisEventCB`/`DispatchHoverEventCB`/多点 `touchPoints[]`/IME/A11y/i18n，并在 `ci.yml` / `platform-matrix.yml` 保持诚实 SDK/runner 门禁。

**Tech Stack:** Rust 2024（`aarch64-unknown-linux-ohos`）、`wgpu 29`、`raw-window-handle`、C++ NAPI（`OH_NativeXComponent`、`OH_InputMethodController`、`OH_ArkUI_AccessibilityProvider`）、ArkTS（`EntryAbility.ets`、`@kit.IMEKit`、`@ohos.i18n`、`display`）、GitHub Actions YAML。

**Spec:** `docs/sdd/v6/SPEC-V6-03-HARMONYOS-PARITY-SCENEDIRECT-AND-MULTIWINDOW.md`

## Global Constraints

- 基线：`main c6825fc` / `dev dc62f18`；`forma-kernel = 11,693 < 15,000` LOC（零外依、`no_std + alloc`）；`11` 个核心 crate；`AGENTS.md = 2,841 <= 3,000` 字符。
- 零未登记新 Cargo crate；全仓 `unsafe_code = deny`（新增 `unsafe` 仅限 `ffi.rs`/`gpu_window.rs`/`capi.rs` 且必带 `// SAFETY:`）；库代码零 `unwrap`/`expect`；扁平 Rust API（零 `<'a>` 借用返回）。
- stripped `libforma_ohos_napi.so` 体积 MUST `<= 2,500,000 B`（默认发布配置禁将 1.7 MiB `embedded-cjk-font` 静默打入默认包）。
- `bindings/forma-ohos-napi/src/capi.rs` 错误码 `-6` 已退役不可复用，`-7` (`ERR_INVALID_UTF8`) 与 `-10` (`FORMA_OHOS_ERR_ABI_MISMATCH`) 冻结不可重排；若破坏结构布局必须升 ABI 版本并双端同步握手。
- 无自托管 DevEco SDK / MateBook Pro（port `10003`）/ Mate 90 Pro（port `10002`）时，保持诚实 `PENDING-CI-OHOS-SDK`、`PENDING-HARDWARE-OHOS`、`PENDING-CI-REMOTE` 与 `exit 2`，严禁伪绿。
- 追踪审计项：`P0-3`, `P2-5`（OHOS `panic=unwind` 评估 / ADR）, `FG-08`, `FG-16`, `IC-03`, `PG-01`, `PG-02`, `PG-03`, `PG-13`。

## Review Focus

1. **`Pc2In1` 仍声明虚假 `UDMF_DRAG_DROP` 或 `Mobile` 越权创建多窗口**：未实现真实 `libudmf.so` 投递时必须移除能力位，且 `Mobile` 必须拒绝 `create_window_native` 与 `set_window_decor_visible`（绑定在 Task 2 & Task 4）。
2. **多窗口销毁并发引发 UAF 或锁序死锁**：`OnSurfaceDestroyedCB` 与在途绘制线程操作多窗口 `HostState` 表时必须严格遵守 `g_draw_mutex` 先于 `g_mutex` 锁序并校验 `window_id` 存活，句柄失效返回明确错误码（绑定在 Task 4）。
3. **API 12 SDK 无 `contrastMode`/`reducedMotion` getter 时伪造数值**：`EntryAbility.ets` 仅可在运行时特征探测到公开 API 时读取真实值，否则诚实上报 `0/false` 并附 `apiLevel` 遥测（绑定在 Task 1）。
4. **开启可选字体或 `panic=unwind` 悄悄撑爆 `2,500,000 B`**：任何 feature 组合或 `unwind` 实验必须记录实测 stripped `.so` 字节数，超限则回退 `B-abort`/外置字体包策略（绑定在 Task 3 & Task 7）。
5. **Mock hook 单测或无 SDK CI 被误读为真机 Vulkan/黄金通过**：`FG-16` mock 单测必须改名标注契约测试；`manifest.json` 新槽位无真机产物前保持 `PENDING-CI-REMOTE`；`platform-matrix.yml` 无 runner 时必须 `exit 2`（绑定在 Task 5 & Task 6）。

---

## File Map

| Action | Path | Responsibility |
| --- | --- | --- |
| Modify | `crates/forma-design/src/theme.rs` | 拆分 `ControlSkinSpec` 为 `HarmonyDesktop`（PC）与 `HarmonyCapsule`（Mobile） |
| Modify | `examples/forma-ohos-host/entry/src/main/ets/entryability/EntryAbility.ets` | 外观能力探测、`densityPixels` 动态 DPI、全量 `creaseRects[]`、`onBackPress`、`getSystemLocale`、IME/A11y 宿主桥 |
| Modify | `crates/forma-platform/src/harmonyos/{framebuffer,surface,ime_a11y,keymap,desktop_2in1,pc_ffi,ffi,hybrid}.rs` | 诚实能力位、多点/Axis/Hover/全量键值、`image_rgba` 剪贴板、多折痕、原生 PC 多窗口回调、Vulkan 路由、`FG-16` 重命名 |
| Modify | `bindings/forma-ohos-napi/{Cargo.toml,src/capi.rs,src/lib.rs}` | 滚轮/剪贴板/UDMF C-API 导出、可选字体与 `gpu` feature 矩阵、保持 `-6`/`-7`/`-10` 纪律 |
| Modify | `examples/forma-ohos-host/entry/src/main/cpp/forma_xcomponent_napi.cpp` | 每窗口 `HostState` 表、`node_content_register` 调用点、Axis/Hover/多点/键名/IME/A11y C++ 桥 |
| Modify | `crates/forma-render/src/gpu_window.rs` | `OhosNativeWindow` `wgpu` surface bridge（`cfg(ohos)`） |
| Modify | `crates/forma-cli/src/capture.rs`（或 `KNOWN_PLATFORMS` 所在模块）、`tests/goldens/manifest.json` | 注册 `harmonyos-pc`、`harmonyos-mobile` 槽位（`PENDING-CI-REMOTE`） |
| Modify | `.github/workflows/ci.yml`, `.github/workflows/platform-matrix.yml` | OHOS NDK/sysroot 可选交叉检查与 runner 激活守卫 |
| Create | `docs/adr/ADR-029-OHOS-PANIC-CONTAINMENT-STRATEGY.md` | `P2-5`：`panic=unwind` vs `B-abort` 实测字节与隔离策略 ADR |
| Create | `docs/acceptance/wave-50-harmonyos-parity-log.md` | Wave 50 验收日志与双平台证据包 |

---

### Task 1: 分立 `ControlSkinSpec` PC/Mobile 与 `EntryAbility.ets` 外观/多折痕/动态 DPI/返回（`SPEC-V6-03-R1`, `P0-3`, `FG-08`, `PG-01`）

**Files:**
- Modify: `crates/forma-design/src/theme.rs:55-135`
- Modify: `examples/forma-ohos-host/entry/src/main/ets/entryability/EntryAbility.ets:110-180,395-425`
- Modify: `crates/forma-platform/src/harmonyos/stage.rs`（多折痕数组解析）

**Interfaces:**
- Consumes: `Platform::HarmonyPc`, `Platform::HarmonyMobile`, `ContrastMode`
- Produces: `ControlSkinSpec::HarmonyDesktop`（与 `HarmonyCapsule` 并列，更新 `ALL` 与全部 `match`）、`HarmonyFoldPosture` 多折痕 `crease_rects: Vec<Rect>`、ArkTS `syncAppearance` / `onBackPress` / `display.getAllDisplays()` 动态 `densityPixels` 转发。

**Deliverables (产物):**
- PC 桌面密度变体 `ControlSkinSpec::HarmonyDesktop` 与 Mobile 触控胶囊 `HarmonyCapsule` 分立
- `EntryAbility.ets` 能力探测式 `contrastMode`/`reducedMotion`、全量 `creaseRects[]`、动态 `densityPixels`、`onBackPress()` 接线

**Acceptance Criteria (`SPEC-V6-03-AC1`, 部分 `AC2`/`AC3`):**
- `cargo test -p forma-design -- control_skin harmony` 退出 `0` 且 `HarmonyPc != HarmonyMobile`
- 多折痕 `creaseRects[]`（`>= 2` 折痕）解析测试通过；`EntryAbility.ets` 含 `onBackPress`、`getAllDisplays`、`densityPixels` 且无无条件伪造 getter

- [ ] **Step 1: Write failing tests**
  - 在 `crates/forma-design/src/theme.rs` `#[cfg(test)] mod tests` 新增 `control_skin_splits_harmony_pc_and_mobile`：断言 `ControlSkinSpec::for_platform(Platform::HarmonyPc, ContrastMode::Standard) == ControlSkinSpec::HarmonyDesktop`、`ControlSkinSpec::for_platform(Platform::HarmonyMobile, ContrastMode::Standard) == ControlSkinSpec::HarmonyCapsule`、`HarmonyDesktop != HarmonyCapsule`、`capsule_controls(HarmonyDesktop) == false`、`HighContrast` 覆盖两者。
  - 在 `crates/forma-platform/src/harmonyos/stage.rs` 新增 `fold_posture_preserves_multiple_crease_rects`：断言传入 2 个折痕矩形时全部保留且无截断。
- [ ] **Step 2: Run test to verify RED**
  - Run: `cargo test -p forma-design -- control_skin_splits_harmony_pc_and_mobile && cargo test -p forma-platform -- fold_posture_preserves_multiple_crease_rects`
  - Expected: FAIL（`HarmonyDesktop` 未定义 / 仅保留 `creaseRects[0]`）。
- [ ] **Step 3: Implement minimal changes**
  - 在 `theme.rs` 新增 `ControlSkinSpec::HarmonyDesktop`（桌面紧凑开关尺寸、`capsule_controls() == false`），同步更新 `ALL` 与全部穷举 `match` 分支（排查 `crates/forma-rust-dsl` 等下游 match）。
  - 在 `stage.rs` 支持 `crease_rects: Vec<Rect>` 并保留单折痕兼容访问器。
  - 在 `EntryAbility.ets` 更新 `syncAppearance`（探测高对比度/减弱动效公开 getter；API 12 不支持时诚实传 `0/false` 并记录 `apiLevel`）、遍历全部 `region.creaseRects`、监听 `display` 变化上报 `densityPixels`、实现 `onBackPress()` 转发返回键至宿主。
- [ ] **Step 4: Run test to verify GREEN**
  - Run: `cargo test -p forma-design -- control_skin harmony && cargo test -p forma-platform -- fold_posture_preserves_multiple_crease_rects`
  - Expected: PASS。
- [ ] **Step 5: Commit**
  - `git add crates/forma-design/src/theme.rs crates/forma-platform/src/harmonyos/stage.rs examples/forma-ohos-host/entry/src/main/ets/entryability/EntryAbility.ets`
  - `git commit -m "feat(ohos): split PC/Mobile ControlSkinSpec and wire real fold/DPI/back-press"`

---

### Task 2: 收口虚假 `UDMF_DRAG_DROP` 与补齐 Axis/Hover/多点/全量键值/剪贴板（`SPEC-V6-03-R2`, `P0-3`, `PG-01`）

**Files:**
- Modify: `crates/forma-platform/src/harmonyos/{framebuffer,surface,keymap,ime_a11y}.rs`
- Modify: `bindings/forma-ohos-napi/src/capi.rs`
- Modify: `examples/forma-ohos-host/entry/src/main/cpp/forma_xcomponent_napi.cpp:1219-1235,1950-1965`

**Interfaces:**
- Consumes: Task 1 的 `HarmonyFormFactor` / `stage.rs` 多折痕；既有 `capi.rs` 错误码 `-1..-5`, `-7`, `-10`
- Produces: 对齐后的 `capabilities_for_form_factor(Pc2In1)`、`capi.rs` 新增 `forma_ohos_session_on_axis` / `forma_ohos_session_on_hover` / `forma_ohos_session_pointer_batch` / `forma_ohos_session_clipboard_set_image_rgba` / `forma_ohos_session_clipboard_get_image_rgba`（及若接通真实 UDMF 时的 `udmf` 导出，否则诚实移除 `UDMF_DRAG_DROP`）、完整键值表与 `key_name`。

**Deliverables (产物):**
- 移除虚假 `Pc2In1` `UDMF_DRAG_DROP`（或完成真实往返）并对齐 `SAFE_AREA`
- 真实接线 `DispatchAxisEventCB`/`DispatchHoverEventCB`、多点 `touchPoints[]`（`pointer_id` + `pressure`）、`> 12` 键值与非空 `key_name`、`image_rgba` 剪贴板往返

**Acceptance Criteria (`SPEC-V6-03-AC2`, 部分 `AC4`):**
- `cargo test -p forma-platform -- harmonyos` 断言 `UDMF_DRAG_DROP` 与真实实现一致、多点/Axis/Hover/键名/`image_rgba` 全通
- `cargo test --manifest-path bindings/forma-ohos-napi/Cargo.toml` 断言新导出边界校验（空指针/超长/无效尺寸）与 `-6` 未复用、`-7`/`-10` 冻结

- [ ] **Step 1: Write failing tests**
  - 在 `framebuffer.rs` 更新/新增 `pc_capabilities_match_wired_features`：断言若未挂载真实 UDMF 往返则 `!caps.contains(PlatformCapabilities::UDMF_DRAG_DROP)`，且 `caps.contains(PlatformCapabilities::SAFE_AREA)`。
  - 在 `keymap.rs` 新增 `ohos_keymap_covers_ascii_and_function_keys_with_names`：断言至少映射 `A..Z`/`0..9`/`F1..F12`/导航键/编辑键并返回非空 `key_name`。
  - 在 `surface.rs` 新增 `ohos_multi_touch_axis_hover_and_image_clipboard_roundtrip`：断言 2 触点保留各自 `pointer_id` 与 `pressure`、axis/hover 入队、`image_rgba` 校验宽高与字节长度并无损往返。
  - 在 `bindings/forma-ohos-napi/src/capi.rs` 新增 `capi_v3_extensions_reject_null_and_preserve_error_codes`：断言空指针返回 `-1`、越界返回 `-2`/`-5`、`FORMA_OHOS_ERR_ABI_MISMATCH == -10`。
- [ ] **Step 2: Run test to verify RED**
  - Run: `cargo test -p forma-platform -- pc_capabilities_match_wired_features ohos_keymap_covers ohos_multi_touch_axis_hover`
  - Expected: FAIL（`UDMF_DRAG_DROP` 仍存在 / 键值仅 12 键 / 缺 axis·hover·image_rgba 接口）。
- [ ] **Step 3: Implement minimal changes**
  - 按默认诚实路径从 `capabilities_for_form_factor(Pc2In1)` 移除 `UDMF_DRAG_DROP` 并补充 `SAFE_AREA`（同步更新 `framebuffer.rs:638,646` 与 `surface.rs:987,1000` 旧断言）；若在 OHOS 真机完成 `libudmf.so` 投递闭环，则改写往返测试保留能力位。
  - 扩展 `keymap.rs` 覆盖 ASCII/功能/编辑/媒体键并输出 `key_name: Option<String>`（无借用生命周期）。
  - 在 `surface.rs` 与 `capi.rs` 实现多点批量事件、Axis/Hover 派发与 `image_rgba` 剪贴板拷贝（严守 `clippy::panic = "deny"` 与无 `unwrap`/`expect`）；若新增函数不修改既有 struct 布局保持 ABI v3 兼容加载，若改 struct 须同步递增至 v4。
  - 在 `forma_xcomponent_napi.cpp` 将 `DispatchAxisEventCB` 与 `DispatchHoverEventCB` 由仅打日志改为调用 Rust `capi.rs` 派发函数，并解析完整 `touchPoints[]` 数组上报 `pointer_id` 与 `pressure`。
- [ ] **Step 4: Run test to verify GREEN**
  - Run: `cargo test -p forma-platform -- harmonyos && cargo test --manifest-path bindings/forma-ohos-napi/Cargo.toml`
  - Expected: PASS。
- [ ] **Step 5: Commit**
  - `git add crates/forma-platform/src/harmonyos/ bindings/forma-ohos-napi/src/capi.rs examples/forma-ohos-host/entry/src/main/cpp/forma_xcomponent_napi.cpp`
  - `git commit -m "feat(ohos): align Pc2In1 capabilities and wire axis, hover, multi-touch, keys, and image clipboard"`

---

### Task 3: 接入 `i18n.System.getSystemLocale()`、`OH_InputMethodController`/`@kit.IMEKit`、`OH_ArkUI_AccessibilityProvider` 与可选字体矩阵（`SPEC-V6-03-R2`, `P0-3`）

**Files:**
- Modify: `examples/forma-ohos-host/entry/src/main/ets/entryability/EntryAbility.ets`
- Modify: `examples/forma-ohos-host/entry/src/main/cpp/forma_xcomponent_napi.cpp`
- Modify: `crates/forma-platform/src/harmonyos/ime_a11y.rs`
- Modify: `bindings/forma-ohos-napi/Cargo.toml`

**Interfaces:**
- Consumes: Task 2 的 `capi.rs` 扩展规范
- Produces: `forma_ohos_session_set_locale`、`OH_InputMethodController` / `@kit.IMEKit` 预编辑/提交/光标锚点桥、`OH_ArkUI_AccessibilityProvider` 节点查询/动作分发桥、`forma-ohos-napi` 可选字体 feature 矩阵（`default`、`embedded-latin-font`、`embedded-cjk-font`、`cjk-segmentation`）与体积预算文档注释。

**Deliverables (产物):**
- `i18n.System.getSystemLocale()`、IME 与 A11y 原生桥接
- 遵守 `.so <= 2,500,000 B` 约束的可选字体/CJK feature 矩阵说明与 CI 静态检验

**Acceptance Criteria (`SPEC-V6-03-AC3`, 部分 `AC4`):**
- `EntryAbility.ets` / `forma_xcomponent_napi.cpp` 均包含 `getSystemLocale`、`IMEKit`/`OH_InputMethodController`、`AccessibilityProvider` 真实调用
- `cargo test --manifest-path bindings/forma-ohos-napi/Cargo.toml --features embedded-latin-font` 退出 `0`；`default` 保持不含 `embedded-cjk-font` 以严守 `2.5 MB` 预算

- [ ] **Step 1: Write failing tests**
  - 在 `ime_a11y.rs` 新增 `ohos_locale_ime_and_a11y_provider_dispatch_roundtrip`：断言 BCP-47 locale 校验、IME composing/commit 与 cursor rect 更新、`AccessibilityProvider` action 分发。
  - 在 `bindings/forma-ohos-napi/src/capi.rs` 新增 `capi_set_locale_rejects_invalid_utf8_with_err_minus_7`：断言非法 UTF-8 固定返回 `-7`（`ERR_INVALID_UTF8`）。
- [ ] **Step 2: Run test to verify RED**
  - Run: `cargo test -p forma-platform -- ohos_locale_ime_and_a11y_provider_dispatch_roundtrip`
  - Expected: FAIL（函数未定义）。
- [ ] **Step 3: Implement minimal changes**
  - 在 `ime_a11y.rs` 与 `capi.rs` 补齐 locale 设置、IME 锚点与 A11y provider 动作回调契约。
  - 在 `EntryAbility.ets` 读取 `i18n.System.getSystemLocale()` 并同步；在 `forma_xcomponent_napi.cpp` 按 `OH_InputMethodController`（辅以 ArkTS `@kit.IMEKit`）与 `OH_ArkUI_AccessibilityProvider` 注册真实回调（无真机运行时句柄时返回明确错误码，禁止静默假成功）。
  - 在 `bindings/forma-ohos-napi/Cargo.toml` 标注各字体/CJK feature 字节预算（`default = []`、`embedded-latin-font`、`cjk-segmentation`、外置 `embedded-cjk-font`），确保默认 `.so <= 2,500,000 B`。
- [ ] **Step 4: Run test to verify GREEN**
  - Run: `cargo test -p forma-platform -- harmonyos::ime_a11y && cargo test --manifest-path bindings/forma-ohos-napi/Cargo.toml && cargo test --manifest-path bindings/forma-ohos-napi/Cargo.toml --features embedded-latin-font`
  - Expected: PASS。
- [ ] **Step 5: Commit**
  - `git add crates/forma-platform/src/harmonyos/ime_a11y.rs bindings/forma-ohos-napi/Cargo.toml bindings/forma-ohos-napi/src/capi.rs examples/forma-ohos-host/entry/src/main/ets/entryability/EntryAbility.ets examples/forma-ohos-host/entry/src/main/cpp/forma_xcomponent_napi.cpp`
  - `git commit -m "feat(ohos): wire system locale, IMEKit, AccessibilityProvider, and optional font matrix"`

---

### Task 4: 每窗口 `HostState` 路由表、PC 原生多窗口管理与 `node_content_register` 接线（`SPEC-V6-03-R3`, `P0-3`, `PG-02`）

**Files:**
- Modify: `examples/forma-ohos-host/entry/src/main/cpp/forma_xcomponent_napi.cpp:150-290`
- Modify: `crates/forma-platform/src/harmonyos/{desktop_2in1,pc_ffi,hybrid}.rs`

**Interfaces:**
- Consumes: Task 2 的 `capi.rs` 多窗口/session ID 契约
- Produces: C++ `HostWindowTable`（`std::unordered_map<uint64_t, std::unique_ptr<HostState>>` 或定长槽位，含 `OH_NativeXComponent* -> window_id` 索引）、`pc_ffi::register_pc_window_hooks`、`api.node_content_register(&kNodeContentHooks)` 真实调用点。

**Deliverables (产物):**
- 消除 `forma_xcomponent_napi.cpp:156` 单一全局 `HostState g_state`
- 打通 `PcMultiWindowManager::create_window_native` 与 `pc_ffi::set_window_decor_visible` 原生回调（`Mobile` 拒绝）
- 在 `InitRustApiOnce` 真实调用 `node_content_register` 对接 `ArkUI_NodeContentHandle*`

**Acceptance Criteria (`SPEC-V6-03-AC2` & `AC3`):**
- `grep -n "HostState g_state;" examples/forma-ohos-host/entry/src/main/cpp/forma_xcomponent_napi.cpp` 返回 `0` 命中
- `grep -n "node_content_register(" examples/forma-ohos-host/entry/src/main/cpp/forma_xcomponent_napi.cpp` 返回 `>= 1` 命中
- `cargo test -p forma-platform -- harmonyos::desktop_2in1 harmonyos::pc_ffi harmonyos::hybrid` 退出 `0`（含 PC 双窗口独立创建/销毁、锁序与失效句柄错误、Mobile 拒绝）

- [ ] **Step 1: Write failing tests**
  - 在 `desktop_2in1.rs` 新增 `pc_create_window_and_decor_visible_route_through_registered_hooks` 与 `mobile_rejects_pc_multi_window_hooks`：断言注入原生回调时 `create_window_native` 与 `set_window_decor_visible` 执行真实路径并返回窗口 ID，无回调时返 `CapabilityDenied`，`Mobile` 形态显式拒绝。
  - 在 `hybrid.rs` 新增 `node_content_hooks_reject_null_handle_cleanly`：断言空 `ArkUI_NodeContentHandle` 返回明确错误码而非静默成功。
- [ ] **Step 2: Run test to verify RED**
  - Run: `cargo test -p forma-platform -- pc_create_window_and_decor_visible_route_through_registered_hooks node_content_hooks_reject_null_handle_cleanly`
  - Expected: FAIL（hook 注册函数未定义 / `set_window_decor_visible` 恒返 `CapabilityDenied`）。
- [ ] **Step 3: Implement minimal changes**
  - 在 `pc_ffi.rs` 与 `desktop_2in1.rs` 新增进程级回调注册槽位（原子/Mutex，无泄漏），使 `create_window_native` / `set_window_decor_visible` 在 OHOS 回调就绪时走原生调用、未就绪或非 OHOS 时诚实返 `CapabilityDenied`。
  - 在 `forma_xcomponent_napi.cpp` 用每窗口 `HostState` 表替代单一全局 `HostState g_state`，保留严格锁序（`g_draw_mutex` 先于 `g_mutex`），`OnSurfaceDestroyedCB` 仅回收对应窗口槽位不影响其它打开窗口；在 `InitRustApiOnce` 成功后调用 `api.node_content_register(&kNodeContentHooks)`。
- [ ] **Step 4: Run test to verify GREEN**
  - Run: `cargo test -p forma-platform -- harmonyos::desktop_2in1 harmonyos::pc_ffi harmonyos::hybrid`
  - Expected: PASS。
- [ ] **Step 5: Commit**
  - `git add crates/forma-platform/src/harmonyos/desktop_2in1.rs crates/forma-platform/src/harmonyos/pc_ffi.rs crates/forma-platform/src/harmonyos/hybrid.rs examples/forma-ohos-host/entry/src/main/cpp/forma_xcomponent_napi.cpp`
  - `git commit -m "feat(ohos-pc): replace global HostState with per-window table and call node_content_register"`

---

### Task 5: `OhosNativeWindow` `wgpu` 桥接与 `FG-16` mock 测试诚实命名（`SPEC-V6-03-R4`, `P0-3`, `FG-16`, `IC-03`, `PG-03`）

**Files:**
- Modify: `crates/forma-render/src/gpu_window.rs:1045-1065`
- Modify: `crates/forma-platform/src/harmonyos/{ffi,surface}.rs`
- Modify: `bindings/forma-ohos-napi/Cargo.toml`

**Interfaces:**
- Consumes: `GpuSurfaceSource::OhosNativeWindow`, `probe_vulkan_ohos_surface`
- Produces: `cfg(all(target_os = "linux", target_env = "ohos"))` `OhosNativeWindow -> wgpu::SurfaceTargetUnsafe` 桥接、可选 `gpu` feature（默认保持 CPU-only `<= 2.5 MB`）、诚实重命名的 dispatch contract 单测。

**Deliverables (产物):**
- `gpu_window.rs` 中 `OhosNativeWindow` 分支（非 OHOS 诚实返 `CapabilityDenied`）
- `present_vulkan_scene_direct` 对接真实 swapchain（无 `VK_OHOS_surface`/失活时诚实回退 `NativeWindowCpu`）
- `FG-16` mock hook 单测重命名为 `*_dispatch_contract_with_mock_hook`

**Acceptance Criteria (`SPEC-V6-03-AC4`):**
- `grep -rn "scene_direct_ok_with_injected_vulkan_hook" crates/forma-platform/` 返回 `0` 命中
- `cargo test -p forma-render --features gpu -- ohos_native_window` 与 `cargo test -p forma-platform -- harmonyos` 退出 `0`

- [ ] **Step 1: Write failing tests**
  - 在 `crates/forma-render/src/gpu_window.rs` 测试模块新增 `ohos_native_window_target_denied_off_ohos`（非 OHOS 返明确 `CapabilityDenied` 提示目标 OS）与 `cfg(ohos)` 空指针守卫测试（空 `OHNativeWindow*` 返错误不触发 UB）。
  - 检查 `crates/forma-platform/src/harmonyos/` 将 `harmonyos_surface_scene_direct_ok_with_injected_vulkan_hook` 重命名为 `harmonyos_surface_scene_direct_dispatch_contract_with_mock_hook`，并在注释注明“仅验证调度契约，不代表真机 Vulkan swapchain 通过”。
- [ ] **Step 2: Run test to verify RED**
  - Run: `cargo test -p forma-render --features gpu -- ohos_native_window_target_denied_off_ohos`
  - Expected: FAIL（当前 `other =>` 泛化错误未区分 `OhosNativeWindow`）。
- [ ] **Step 3: Implement minimal changes**
  - 在 `crates/forma-render/src/gpu_window.rs:1055` 前新增显式 `GpuSurfaceSource::OhosNativeWindow` 分支：`cfg(all(target_os = "linux", target_env = "ohos"))` 通过 `raw_window_handle::OhosNdkWindowHandle`（带 `// SAFETY:` 校验非空与生命周期契约）构建 `wgpu::Surface`；非 OHOS 目标诚实返回 `CapabilityDenied`。
  - 在 `bindings/forma-ohos-napi/Cargo.toml` 增加可选 `gpu = ["forma-render/gpu", "forma-platform/gpu"]` feature（不加入 `default`）。
  - 在 `harmonyos/ffi.rs` 中将 `present_vulkan_scene_direct` 条件路由至 `forma-render` OHOS swapchain（`#[cfg(all(target_os = "linux", target_env = "ohos", feature = "gpu"))]`），否则保持诚实 `CapabilityDenied` 回退 `NativeWindowCpu` 并附原因日志。
- [ ] **Step 4: Run test to verify GREEN**
  - Run: `cargo test -p forma-render --features gpu -- ohos_native_window && cargo test -p forma-platform -- harmonyos`
  - Expected: PASS。
- [ ] **Step 5: Commit**
  - `git add crates/forma-render/src/gpu_window.rs crates/forma-platform/src/harmonyos/ffi.rs crates/forma-platform/src/harmonyos/surface.rs bindings/forma-ohos-napi/Cargo.toml`
  - `git commit -m "feat(ohos): add OhosNativeWindow wgpu surface bridge and rename mock Vulkan test"`

---

### Task 6: OHOS `manifest.json` 槽位与 CI SDK / Runner 诚实门禁（`SPEC-V6-03-R5`, `PG-13`）

**Files:**
- Modify: `crates/forma-cli/src/`（定位 `KNOWN_PLATFORMS` 所在文件，例如 `capture.rs`）
- Modify: `tests/goldens/manifest.json`
- Modify: `.github/workflows/ci.yml:305-340`
- Modify: `.github/workflows/platform-matrix.yml:798-998`

**Interfaces:**
- Consumes: `tests/goldens/manifest.json` `schema_version = 2` 格式
- Produces: `KNOWN_PLATFORMS` 与 `manifest.json` 中的 `.platforms["harmonyos-pc" | "harmonyos-mobile"]` 及匹配 `.entries` 条目（在自托管 OHOS runner 运行前均诚实标记为 `PENDING-CI-REMOTE`，独立于 `W52-T7` 的 5 个非 OHOS 远端平台清零范围）、`ci.yml` 可选 `OHOS_NDK_HOME` 真编译+2.5 MB 体积检查分支、无 runner 时继续诚实 `exit 2` 的 `platform-matrix.yml` 双 job。

**Deliverables (产物):**
- `harmonyos-pc` 与 `harmonyos-mobile` 同时注册进 `manifest.json` 的 `.platforms` 与匹配 `.entries`（自托管 runner 运行前均保持 `PENDING-CI-REMOTE`）
- `ci.yml` 具备有 SDK 时实编+体积门禁、无 SDK 时显式 `PENDING-CI-OHOS-SDK` 守卫

**Acceptance Criteria (`SPEC-V6-03-AC5`):**
- `cargo test -p forma-cli -- known_platforms harmonyos` 退出 `0`
- `jq` 验证 `tests/goldens/manifest.json` 同时包含 `.platforms["harmonyos-pc" | "harmonyos-mobile"]` 与匹配 `.entries`（自托管 runner 运行前均为 `PENDING-CI-REMOTE`，未伪造 `VERIFIED`）
- `.github/workflows/platform-matrix.yml` 无 `continue-on-error: true` 且无 runner 时仍 `exit 2`

- [ ] **Step 1: Write failing test**
  - 在 `crates/forma-cli` 黄金矩阵单测中新增 `manifest_includes_harmonyos_pc_and_mobile_slots`：断言 `KNOWN_PLATFORMS` 包含 `"harmonyos-pc"` 与 `"harmonyos-mobile"`，且 `manifest.json` 解析后 `.platforms["harmonyos-pc" | "harmonyos-mobile"]` 与匹配 `.entries` 均存在、自托管 runner 运行前状态均为 `PENDING-CI-REMOTE`（非虚假验证）。
- [ ] **Step 2: Run test to verify RED**
  - Run: `cargo test -p forma-cli -- manifest_includes_harmonyos_pc_and_mobile_slots`
  - Expected: FAIL（两者缺席 `KNOWN_PLATFORMS` 与 `manifest.json`）。
- [ ] **Step 3: Implement minimal changes**
  - 更新 `KNOWN_PLATFORMS` 与 `tests/goldens/manifest.json`，同时补入 `.platforms["harmonyos-pc" | "harmonyos-mobile"]` 与匹配 `.entries`（均标记 `PENDING-CI-REMOTE`，注明由本任务/自托管 OHOS runner 跟踪，不纳入 `W52-T7` 非 OHOS 平台清零断言）。
  - 在 `ci.yml:308` 保留 `PENDING-CI-OHOS-SDK` 注释并补充条件分支：当仓库配置 `OHOS_NDK_HOME` 时实跑 `aarch64-unknown-linux-ohos` release-small 编译并校验 `libforma_ohos_napi.so <= 2,500,000 B`。
  - 在 `platform-matrix.yml:798-998` 确认 `harmonyos-mobile`（port `10002`）与 `harmonyos-pc`（port `10003`）在 `HAS_OHOS_*_RUNNER=true` 时运行 `build-ohos-host.sh` + `test-ohos-hap.sh` 并校验 status JSON 为 `"pass"`，否则维持 `exit 2`。
- [ ] **Step 4: Run test to verify GREEN**
  - Run: `cargo test -p forma-cli -- manifest_includes_harmonyos_pc_and_mobile_slots`
  - Expected: PASS。
- [ ] **Step 5: Commit**
  - `git add crates/forma-cli/ tests/goldens/manifest.json .github/workflows/ci.yml .github/workflows/platform-matrix.yml`
  - `git commit -m "chore(ohos): register golden manifest slots and conditional OHOS SDK CI gate"`

---

### Task 7: `P2-5` `panic=unwind` vs `B-abort` ADR 评估与 Wave 50 验收日志（`SPEC-V6-03-R6`, `P2-5`）

**Files:**
- Create: `docs/adr/ADR-029-OHOS-PANIC-CONTAINMENT-STRATEGY.md`
- Create: `docs/acceptance/wave-50-harmonyos-parity-log.md`

**Interfaces:**
- Consumes: Tasks 1–6 测试结果与 `ADR-018:60`（`B-abort: 2,376,664 B` vs `unwind: 2,961,960 B` 基线）
- Produces: 量化决策 ADR（严守 `<= 2,500,000 B` 门禁）与全套 Wave 50 机检证据包。

**Deliverables (产物):**
- `docs/adr/ADR-029-OHOS-PANIC-CONTAINMENT-STRATEGY.md`（含字节对比表、选型结论与后续缩减路径）
- `docs/acceptance/wave-50-harmonyos-parity-log.md`

**Acceptance Criteria (`SPEC-V6-03-AC6`, `SPEC-V6-03-AC7`):**
- ADR 文件包含 `2,376,664 B` / `2,961,960 B` / `2,500,000 B` 对照及裁剪实验（若本机有 OHOS SDK 则实测新数值；无 SDK 则诚实标注 `PENDING-CI-OHOS-SDK`）
- 全仓验证门禁退出 `0`

- [ ] **Step 1: Collect exact size / toolchain evidence**
  - 检查本机是否含 `OHOS_NDK_HOME`：若有则分别构建 `B-abort` 与 `unwind`（含 `opt-level="z"`, `lto="fat"`, `codegen-units=1`, `strip="symbols"`）并记录精确 stripped 字节数；若无则引用 `ADR-018:60` 基线并诚实标记 `PENDING-CI-OHOS-SDK`。
- [ ] **Step 2: Author `ADR-029-OHOS-PANIC-CONTAINMENT-STRATEGY.md`**
  - 若 `unwind <= 2,500,000 B`，在单独立项任务中切换 `panic="unwind"` 并加跨 `extern "C"` panic 拦截测试；否则维持 `B-abort` + `clippy::panic = "deny"` + 零死 `catch_unwind`，记录后续通过外置字体/`vello_cpu` 解耦恢复 `unwind` 的路线。
- [ ] **Step 3: Run full Wave Exit Gate & write acceptance log**
  - Run: `cargo fmt --all --check && cargo clippy --workspace --all-targets --all-features -- -D warnings && cargo test --workspace && cargo run -q -p forma-cli -- arch-lint && test $(wc -m < AGENTS.md) -le 3000`
  - 将全部命令与结果写入 `docs/acceptance/wave-50-harmonyos-parity-log.md`。
- [ ] **Step 4: Commit**
  - `git add docs/adr/ADR-029-OHOS-PANIC-CONTAINMENT-STRATEGY.md docs/acceptance/wave-50-harmonyos-parity-log.md`
  - `git commit -m "docs(ohos): record P2-5 panic containment ADR and Wave 50 acceptance log"`
