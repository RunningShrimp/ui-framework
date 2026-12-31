# SPEC-V6-06: `OP_GRID` 演进、真富文本编辑器、全端远程活体附着、多模态压感、离线字体与 Round 4 复审包

> **状态**：Draft · **日期**：2026-12-31 · **波次**：Wave 53（`P2-1`, `P2-2`, `P2-3`, `P2-4`, `P2-5 (Linux GTK4 ADR)`）  
> **代码基线**：`main` `c6825fc` / `dev` `dc62f18`（依赖 Wave 48 治理门与 Wave 52 协议/黄金矩阵闭环）  
> **所属 Crate**：`crates/forma-kernel/` · `crates/forma-layout/` · `crates/forma-text/` · `crates/forma-design/` · `crates/forma-runtime/` · `crates/forma-rust-dsl/` · `crates/forma-ax/` · `crates/forma-platform/` · `crates/forma-render/` · `crates/forma-cli/` · `packages/forma-ts/` · `apps/forma-inspect/`  
> **追踪审计项**：`P2-1`, `P2-2`, `P2-3`, `P2-4`, `P2-5 (Linux GTK4 ADR)`, `FG-17`, `PG-12`  
> **关联文档**：[FINAL_AUDIT_REPORT.md](../../../.audit/FINAL_AUDIT_REPORT.md) · [ADR-018](../../adr/ADR-018-RADICAL-REFACTOR-AND-BOUNDARY-CONSOLIDATION.md) · [ADR-025](../../adr/ADR-025-V1-API-STABILITY-CONTRACT.md) · [ADR-026](../../adr/ADR-026-WEB-WASM-SLIM-RUNTIME-AND-FONT-PACK-BUDGET.md)

---

## 1. 现状审计（Grounded at `c6825fc` / `dev dc62f18`）

- **布局与控件深度差距（`P2-1`, `FG-17`）**：
  - `OP_GRID = 0x0F`（`crates/forma-runtime/src/ir.rs:80`、`ir_schema.rs:237`）仅支持基础显式轨道与 `auto_flow`，缺少 `minmax()`、`fit-content()`、`repeat()`、命名区域（`grid-template-areas`）及子项跨行列（row/col span）。
  - `ContainerQueryBox` 缺乏由 Taffy 实时布局尺寸驱动的断点切换（拖拽窗口需重建树）。
  - `packages/forma-ts/src/forma.js:4442-4465` `RichEditor` 仅为包着单个无样式多行 `text()` 的 `TextInput` 薄壳（`FG-17`）；`codegen-ir --check-widget-catalog` 仅校对导出符号存在性（`79/79`），未阻止别名空壳。
- **跨端 AI 语义治理与远程附着缺口（`P2-2`）**：
  - `LiveAxBridge` 目前仅覆盖桌面端（TCP/Unix/NamedPipe）；Web（WS/CDP）、Android（`adb forward`）、iOS/OHOS（USB 代理）缺乏统一的远程 `LiveAxBridge`、状态保留热重载传输层与 `forma-inspect` 远程附着。
  - `crates/forma-platform/src/web/aria_mirror.rs` 仅单向修补 DOM/ARIA 属性，无反向 DOM 点击/焦点事件监听器。
- **多模态输入、显示节拍、真机 GPU 与性能门禁差距（`P2-3`, `PG-12`）**：
  - Windows 缺 `WM_POINTER*` / `GetPointerPenInfo` / 捏合（`PG-12`）。
  - Wayland 缺 `zwp_tablet_manager_v2` / `zwp_pointer_gestures_v1`，且 `Axis` 硬编码 `ScrollPhase::Update`。
  - macOS 缺触控板捏合（magnify）/旋转（rotate）手势；`CVDisplayLink` 在 macOS 15+ 已弃用，需迁移至 `CADisplayLink`。
  - Android/iOS 宿主在输入桥丢弃压感/倾角；缺 `ComponentCallbacks2::onTrimMemory`（Android）与 `onMemoryWarning`（iOS）缓存裁剪回调。
  - Web/Android/iOS/OHOS 缺乏统一的 `cold_ttff_ms` 与内存/JS-heap CI 硬失败门禁（`exit 1`）。
  - CI GPU 测试仅跑软光栅（WARP/Lavapipe/SwiftShader），缺乏覆盖 `Shape`、`DualKawase`、`WideColor` 与 `vk_device_lost` 故障注入的真实 GPU 验证。
- **离线国际化、字体包与体积看板差距（`P2-4`）**：
  - `crates/forma-design/src/i18n.rs:124` 与 `crates/forma-text/src/intl.rs:244` 的复数规则已分叉——`intl.rs` 含 `ru`/`uk`/`pl`/`fr`，`i18n.rs` 缺失上述 4 语种。因 **ADR-018** 禁止 L1 `forma-text` 与 L2 `forma-design` 互依，必须下沉共享纯函数至 L0 `forma-kernel`（保持 `no_std + alloc`、零外依且 `< 15,000` LOC）。
  - 仓库缺可选离线 Arabic/CJK/Emoji 字体包流水线及 CDP 零豆腐块断言，也缺 Web/OHOS 包体长期趋势追踪器。
- **Linux GTK4 维护面（`P2-5 (Linux GTK4 ADR)`）**：
  - `gtk`/`gtk-ffi` 仅 CPU、空 `impl OsShell`、永不查询 `gtk_widget_get_scale_factor`，与主力 Wayland/X11 后端差距悬殊，亟需通过 ADR 拍板其定位（升格完整后端或显式限定为极简嵌入式后端）。

---

## 2. 规范性需求（Normative Requirements）

- **SPEC-V6-06-R1（`OP_GRID` IR 扩展、实时 `ContainerQueryBox` 与真多格式 `RichEditor`）**（`P2-1`, `FG-17`）：
  - 须先行起草并修订 **`ADR-025`**（向后兼容增量扩展协议说明）后升级 `OP_GRID = 0x0F`（或通过新 `v2` 扩展尾标保证旧字节流可读）：支持 `minmax(min, max)`、`fit-content(limit)`、`repeat(count|auto-fill|auto-fit, tracks)`、`grid-template-areas` 命名区域及子项 `row_span`/`col_span`/`area` 放置；双端 `ir_schema.rs`、`ir.rs`、`forma-layout` 与 `packages/forma-ts` 编解码与 Taffy 0.9 映射保持一致。
  - `ContainerQueryBox` MUST 由 Taffy 实时计算的节点内容尺寸触发断点重求值与子布局切换，窗口拖拽过程中无需重建整个组件树。
  - `RichEditor` MUST 在 Rust DSL 与 Forma-TS 双端提供真实多 span 富文本模型（行内样式 bold/italic/underline/color/background、光标/选区跨 span 编辑、撤销/重做栈 undo/redo、工具栏命令派发），彻底替换 `forma.js:4442` 薄壳。
  - 升级 `forma-cli codegen-ir --check-widget-catalog`：新增**行为防空壳门禁**（校验关键交互控件不仅存在导出符号，还须通过最小行为契约探针，例如 `RichEditor` 须能产出带样式 span、选区变更与 undo/redo 字节码命令），阻断 `FG-17` 类薄壳回归。

- **SPEC-V6-06-R2（全端远程 `LiveAxBridge`、状态保留热重载、`forma-inspect` 附着与 ARIA 反向监听）**（`P2-2`）：
  - 为 Web（WebSocket / Chrome CDP 桥）、Android（`adb forward` 回环通道）、iOS/OHOS（USB 代理通道）实现统一协议帧的远程 `LiveAxBridge` 与状态保留热重载传输层。
  - **强制安全门禁**：全部远程传输通道与 `dev/reload_script` MUST 严格复用 Wave 48 的 `GovernanceGate`、`AuditJournal`（记录每次负载 SHA-256 与哈希链）以及 `SessionProfile::ReadOnly` fail-closed（`-32604`），严禁为任何端开设旁路后门。
  - 升级 `apps/forma-inspect` 支持 `--attach <ws|adb|usb>` 远程附着、实时树快照（`@eN`）与审计日志查看。
  - 在 `crates/forma-platform/src/web/aria_mirror.rs` 增加反向 DOM 事件监听（`click`/`focus`/`blur` 经节点 `data-forma-id` 回注至内核 `AccessibilityTree` / `EventBus`），并确保 DOM 移除与表面 `Drop` 时解绑监听器无闭包泄漏。

- **SPEC-V6-06-R3（多模态输入、显示节拍迁移、内存回收、真机 GPU 与 `cold_ttff_ms` 门禁）**（`P2-3`, `PG-12`）：
  - **Windows**：接入 `WM_POINTERDOWN`/`WM_POINTERUPDATE`/`WM_POINTERUP`、`GetPointerPenInfo`（压感/倾角 X/Y/旋转）与捏合手势。
  - **Linux Wayland**：绑定 `zwp_tablet_manager_v2`（笔压/倾角/工具类型）与 `zwp_pointer_gestures_v1`（pinch/swipe/hold），修正 `wl_pointer::Axis` 真实 `ScrollPhase`（`Began`/`Update`/`Ended` 来自 `axis_stop`）。
  - **macOS**：接入触控板 `magnifyWithEvent:` / `rotateWithEvent:` 手势，并在 macOS 15+ 分支迁移 `CVDisplayLink` 至 `CADisplayLink`（旧版 macOS `< 15` 保留安全回退）。
  - **Android / iOS**：通过 JNI / UniFFI 透传全量多点触摸、压感与倾角（修复当前仅传 `(x,y)` 的瘦身问题）；接入 Android `ComponentCallbacks2::onTrimMemory` 与 iOS `UIApplication.didReceiveMemoryWarningNotification`（触发字形/图片/纹理缓存分层回收）。
  - **性能与真机 GPU CI 门禁**：`platform-matrix.yml` 中 Web、Android、iOS、OHOS 均归档包含 `cold_ttff_ms` 与内存指标（RSS / PSS / JS-heap）的 JSON 报告，配置超限 **`exit 1`** 失败门禁；`ci.yml` 增加覆盖 `Shape`、`DualKawase`、`WideColor` 像素断言与 `vk_device_lost` 故障注入恢复的 GPU 测试任务（支持硬件 runner 标签，软光栅作为最低保底并显式标注 `driver_kind`）。

- **SPEC-V6-06-R4（离线 i18n 复数统一、可选字体包流水线与包体趋势追踪）**（`P2-4`）：
  - 按 `ADR-018`（L1/L2 禁止互依），将零外依 `no_std` 规范基数复数分类逻辑下沉至 `forma-kernel::i18n`（新增 `< 60` LOC，保持 `forma-kernel < 15,000` LOC），由 `forma-design::i18n::plural_category_for` 与 `forma-text::intl::cldr_plural_category` 统一委托调用，确保 `ar`/`he`/`ru`/`uk`/`pl`/`fr`/`zh`/`ja`/`ko`/default **100% 一致**。
  - 构建可选离线 Arabic / CJK / Color Emoji font-pack 打包与运行时按需装配流水线（保持 `ADR-026` `web-slim` 默认零内置字体不变），并在 `scripts/check-web-e2e.sh` 增跑 Arabic RTL + CJK + Emoji ZWJ 字体包加载 CDP **零豆腐块（`.notdef` glyph id `== 0` 次数为 `0`）**断言。
  - 新增 `Web`（`web_slim_probe`、`full_demo`）与 `OHOS`（`libforma_ohos_napi.so` stripped）体积趋势追踪脚本与 JSON 历史记录格式（含基线对比与超预算告警/失败）。

- **SPEC-V6-06-R5（Linux GTK4 范围 ADR 与 Round 4 终审证据包）**（`P2-5 (Linux GTK4 ADR)`）：
  - 起草并评审 **`docs/adr/ADR-028-LINUX-GTK4-BACKEND-SCOPE.md`**：明确评估并拍板两条路线之一——（A）升格为完整桌面后端（补 `OsShell`/DPI/GPU/popup）或（B）正式限定为极简嵌入式/辅助窗口后端（并在能力位与文档中诚实披露无 GPU/托盘/热键）。本规范默认要求提交完整成本-收益对比并按裁决锁定代码能力位与 CI 断言。
  - 汇总 Wave 48–53 全部证据，生成 **`docs/acceptance/wave-53-reaudit-packet.md`**，触发 **Round 4 四阶段双轨终审**（对照 `round3_post_sdd_v5` 基线核验全部 `FG-*`、`IC-*`、`PG-*` 清零与 `L3` 达成度）。

---

## 3. 可证伪机检验收标准（Acceptance Criteria）

- **SPEC-V6-06-AC1**：`cargo test -p forma-runtime -- grid_minmax_fit_repeat_areas_spans` 与 `npm --prefix packages/forma-ts test` 退出码 `0`；`cargo test -p forma-layout -- container_query_live_resize` 断言窗口尺寸改变无需重建树即切换断点；`ADR-025` 已记录 `OP_GRID` 兼容性修订。
- **SPEC-V6-06-AC2**：`cargo run -q -p forma-cli -- codegen-ir --check --check-widget-catalog` 退出码 `0`（注入薄壳夹具时单测断言返回非 `0`）；`RichEditor` 双端 parity 测试验证行内粗体/选区/undo/redo 字节码与语义状态完全一致。
- **SPEC-V6-06-AC3**：`cargo test -p forma-cli --test live_ax_attach_e2e` 新增 `web`/`android`/`ios`/`ohos` 传输集成测试全通，断言 `@eN` 快照、`AuditJournal` SHA-256 哈希链校验通过、且 `SessionProfile::ReadOnly` 返回 `-32604`；`apps/forma-inspect` 支持 `--attach` 远程附着冒烟通过；`aria_mirror` 反向 click/focus 回注测试通过。
- **SPEC-V6-06-AC4**：`cargo test -p forma-platform -- win32_pointer_pen_pressure wayland_tablet_v2_pressure wayland_scroll_phases macos_trackpad_magnify_rotate mobile_pressure_tilt_and_trim_memory` 在对应平台 CI 退出码 `0`（macOS 15+ 路径编译与运行验证 `CADisplayLink`）。
- **SPEC-V6-06-AC5**：`platform-matrix.yml` 中 Web/Android/iOS/OHOS 均归档 `cold_ttff_ms` 与内存/PSS/JS-heap JSON 且带超限 `exit 1` 检查；GPU 测试覆盖 `Shape`/`DualKawase`/`WideColor`/`vk_device_lost` 退出码 `0`。
- **SPEC-V6-06-AC6**：`cargo test -p forma-parity -- intl_plural_parity_with_design` 与 `cargo test -p forma-design -- i18n` 与 `cargo test -p forma-text -- intl` 退出码 `0`，覆盖 `ar`/`he`/`ru`/`uk`/`pl`/`fr`/`zh`/`ja`/`ko`（通过 `tests/parity` 交叉验证，严守 `ADR-018` L1/L2 互不依赖边界）；`scripts/check-web-e2e.sh` CDP 零豆腐块断言（`notdef_count == 0`）通过；Web/OHOS 体积趋势 JSON 生成且校验脚本通过。
- **SPEC-V6-06-AC7**：`docs/adr/ADR-028-LINUX-GTK4-BACKEND-SCOPE.md` 已落盘且代码能力位与 ADR 裁决一致；`docs/acceptance/wave-53-reaudit-packet.md` 已生成并包含全部 Wave 48–53 命令证据及 `round3 → round4` 对账表。
- **SPEC-V6-06-AC8**：全仓门禁通过：`cargo fmt --all --check && cargo clippy --workspace --all-targets --all-features -- -D warnings && cargo test --workspace && cargo run -q -p forma-cli -- arch-lint && cargo build -p forma-kernel --no-default-features` 退出码 `0`；`forma-kernel < 15,000` LOC（预计 `~11,753` LOC），`AGENTS.md <= 3,000` 字符。

---

## 4. 交付产物（Deliverables）

- `docs/adr/ADR-025-V1-API-STABILITY-CONTRACT.md` 增量修订 + `docs/adr/ADR-028-LINUX-GTK4-BACKEND-SCOPE.md`。
- `crates/forma-kernel/src/i18n.rs`（`< 60` LOC 零依赖复数规则），`crates/forma-design/src/i18n.rs` 与 `crates/forma-text/src/intl.rs` 复用收口。
- `crates/forma-runtime/src/{ir.rs,ir_schema.rs}`、`crates/forma-layout/`、`crates/forma-rust-dsl/src/widgets/`、`packages/forma-ts/src/forma.js`、`crates/forma-cli/src/codegen_ir.rs`：`OP_GRID` 扩展、实时 `ContainerQueryBox`、真多格式 `RichEditor`、行为防空壳门禁。
- `crates/forma-ax/`、`apps/forma-inspect/`、`crates/forma-platform/src/web/aria_mirror.rs`：Web/Android/iOS/OHOS 受治理远程 `LiveAxBridge` + 热重载 + `forma-inspect` 远程附着 + ARIA 反向监听。
- `crates/forma-platform/src/{win32,linux/wayland,macos,android,ios}/`、`crates/forma-render/`、`.github/workflows/{ci.yml,platform-matrix.yml}`：多模态压感/手势、`CADisplayLink`、`onTrimMemory`/`onMemoryWarning`、`cold_ttff_ms`/JS-heap 门禁、真实 GPU `Shape`/`DualKawase`/`WideColor`/`vk_device_lost` 测试。
- `scripts/track-footprint.sh`（或等价脚本）、离线 Arabic/CJK/Emoji 字体包流水线、`docs/acceptance/wave-53-reaudit-packet.md`。

---

## 5. 非目标与 ADR 边界（Non-Goals / ADR Boundaries）

- **ADR-018（L0–L4 DAG 与内核体量）**：`forma-text`（L1）与 `forma-design`（L2）严禁建立直接依赖，复数规则统一经 L0 `forma-kernel` 共享（新增 `< 60` LOC，零外部依赖，保持 `no_std + alloc` 与 `< 15,000` LOC）；严禁新增未登记 Cargo crate（涉及 `zwp_tablet_manager_v2`/`zwp_pointer_gestures_v1` 优先复用现有 `wayland-protocols 0.32` 特征或手写最小 wire，如确需新 crate 须先登记 `docs/design/DEPENDENCY-REGISTRY.md`）。
- **ADR-025（向后兼容契约）**：`OP_GRID` 扩展必须向后兼容既有 v2 编码流并同步修订 `ADR-025`；所有公共 API 保持平扁零 `<'a>` 借用返回与 `Copy` `NodeId`。
- **ADR-026（WASM 瘦身与分包）**：Arabic/CJK/Emoji font-pack 为**可选离线分包**，绝不重新打入 `web-slim` 或默认 `full_demo` 核心 `.wasm` 二进制。
- **范围切分**：`P2-5` 中的 OHOS `B-abort` → `panic=unwind` 恢复探索属独立 OHOS 运行时与 ABI 轨道（不在本规格范围内重复设计），本规格严格承接 `P2-5 (Linux GTK4 ADR)`。
