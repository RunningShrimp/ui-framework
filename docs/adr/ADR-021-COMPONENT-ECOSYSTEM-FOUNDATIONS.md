# ADR-021 组件生态底座扩展（语义角色、浮层栈、拖拽捕获、富文本与三层架构）

> **状态**：Accepted（Wave 8 实施中） · **日期**：2026-12-27  
> **依据**：[COMPONENT-ECOSYSTEM-8-SCENARIOS.md](../research/COMPONENT-ECOSYSTEM-8-SCENARIOS.md) · [ADR-002](./ADR-002-semantic-primitives-and-platform-dlp.md) · [ADR-017](./ADR-017-CODE-IS-A-LIABILITY.md) · [ADR-018](./ADR-018-RADICAL-REFACTOR-AND-BOUNDARY-CONSOLIDATION.md) · [ADR-020](./ADR-020-RENDER-ENGINE-PERFORMANCE-ARCHITECTURE.md)

## 背景

在完成 ADR-018 架构收敛（11 个核心 crate，L0–L4 单向 DAG）后，面向 9 大生产应用场景的系统调研识别出 6 大底座缺口（G1–G6）：

1. **`Role` 与 `AxStates` 缺位**：`forma-kernel::Role` 仅 17 变体，迫使 `ProgressBar`/`AlertBanner`/`DataTable`/`TreeView`/`Select` 退化为 `Role::Generic`/`Role::List`；`AxStates(u16)` 尚余 8 位未用，缺少校验、忙态、按下、不确定、弹层与模态语义。
2. **`ColorRole` 缺少反馈色**：仅 10 角色（只有 `Danger`），导致 `BadgeTone::Success`/`Warning` 在 `widgets.rs` 硬编码 RGB，绕过主题极性（Light/Dark/HighContrast）与对比度护栏。
3. **缺少真实 `OverlayPortal` 浮层栈**：仅有 `focus_trap_stack`，`Popover`/`Select`/`AnchoredOverlay` 只能内联流式展开并被父级 `clip_rect` 裁切。
4. **缺少连续指针拖拽捕获**：`InputRouter::captured_target` 仅用于 `PointerUp` 合成 `Click`，`PointerMove` 不锁定至捕获目标，阻塞 `SplitPane`/`Slider`/`RangeSlider`/`SeekBar`/`Kanban`。
5. **富文本与键位/剪贴板缺口**：`TextSpanSpec` 仅含 `weight`/`size`，`Key` 缺少 `Backspace`/`Delete`，`OsShellBridge` 缺少可选剪贴板默认方法。
6. **单体文件膨胀与 FSM 覆盖不足**：`crates/forma-rust-dsl/src/widgets.rs` 达 2,003 LOC，`crates/forma-design/src/state.rs` 仅含 8 个无头状态机且未覆盖分页、变高/反向锚定虚拟窗口、拖拽排序、区间输入与浮层队列。

## 决策

1. **内核最小语义与契约扩展（`forma-kernel`，保持零外依、`no_std`）**：
   - **`Role`（17 → 27）**：在 `Generic` 之后顺序追加 `ProgressBar`、`Alert`、`Menu`、`MenuItem`、`Tree`、`Grid`、`ComboBox`、`Tooltip`、`TabList`、`Status`；既有变体序号与线格式字节值绝不重排，确保 AccessKit v2/v3 向后兼容。其中 `MenuItem`、`ComboBox` 计入 `is_interactive()`，`Menu`、`Tree`、`Grid`、`TabList`、`Alert`、`Status`、`Tooltip`、`ProgressBar` 归入语义容器/只读状态角色。
   - **`AxStates(u16)`（8 → 14 位）**：追加 `INVALID`（bit 8）、`BUSY`（bit 9）、`PRESSED`（bit 10）、`INDETERMINATE`（bit 11）、`HAS_POPUP`（bit 12）、`MODAL`（bit 13）。
   - **`ColorRole`（10 → 13）**：`COLOR_ROLE_COUNT` 升至 `13`，追加 `Success`、`Warning`、`Info`，由 `forma-design` 接入 `ExtendedColors` 与浅/深色极性解析，消除组件层硬编码反馈色 RGB。
   - **`Key`（10 → 12）**：追加 `Backspace`、`Delete`，并接入 `forma-runtime` 的 UAX #29 字素簇删除路由。
   - **`OsShellBridge` 可选剪贴板默认方法**：追加带默认实现的 `read_clipboard(&self) -> Option<String>`（默认 `None`）与 `write_clipboard(&mut self, _text: &str) -> Result<(), FormaError>`（默认返回 `CapabilityDenied`），零破坏兼容既有平台桥接实现。
2. **富文本 Span 增强（`forma-text`）**：
   - `TextSpanSpec` 追加可选样式字段 `color: Option<[u8; 4]>`、`italic: bool`、`underline: bool`、`background: Option<[u8; 4]>`（均具默认零值/空值，保留现有排版行为兼容）。
3. **运行时浮层栈与连续拖拽捕获（`forma-runtime`）**：
   - 在 `FrameEngine` 引入有序 `overlay_stack: Vec<OverlayEntry>`（`OverlayKind::{Modal, Popover, Sheet, Tooltip, Toast}`），主树绘制完成后按栈序顶层绘制（不受主树 `clip_rect` 裁切，可选 `modal_scrim`）；`InputRouter` 按栈顶逆序命中并拦截外部点击（`dismiss_on_outside`）；`Esc` 弹栈并联动 `focus_trap_stack` 归还焦点；`unmount_subtree` 原子清理相关浮层与拖拽状态。
   - 在 `InputRouter` 引入 `DragSession`（`target`、`start`、`last`、`active`、`threshold_dp`：`Fine = 4.0` / `Coarse = 8.0`），越过阈值后将 `PointerMove` 锁定至捕获目标并暴露 `active_drag_delta` / `is_dragging`。
4. **反膨胀三层组件架构（遵循 ADR-017）**：
   - **Tier 1（`crates/forma-design/src/state/`）**：零外依无头状态机由 `8 → 17`（拆分为 `mod.rs`/`core.rs`/`collections.rs`/`inputs.rs`/`overlays.rs`），引入支持变高行缓存与正向/底部粘滞反向锚定的 `VirtualWindowState`。
   - **Tier 2（`crates/forma-rust-dsl/src/widgets/`）**：将 2,003 LOC 的单体 `widgets.rs` 平滑拆分为 `mod.rs`/`display.rs`/`feedback.rs`/`input.rs`/`navigation.rs`/`overlay.rs`/`data.rs`/`layout.rs`/`text_code.rs`（全部公开符号由 `mod.rs` 原样重导出），并将既有控件升级至新语义 `Role` 与 `ColorRole`。
   - **Tier 3（核心 `crates/` 外）**：行业领域配方包（AI-Agent、BI、IDE、RTC 等）置于核心 11 个 crate 之外，保持核心稳定与编译可控。

## 不变量与兼容性

- 核心 `crates/` 数量锁定 **11**；`forma-kernel` 与 `forma-design` 维持 **0 外部依赖**；`forma-kernel` 通过 `--no-default-features` `no_std` 构建。
- 所有 `Role`/`ColorRole`/`Key` 穷举匹配在同一原子变更中同步至 `forma-kernel`、`forma-ax`、`forma-runtime`、`forma-runtime-ts`、`forma-platform`、`forma-rust-dsl`、`forma-cli` 与 `bindings/forma-uniffi`。
- `IR` 编解码（`FUIC`）对既有 `Role`（0..=16）与 `ColorRole`（0..=9）字节值保持严格不变，新变体顺序追加至末尾。

## 后果

- **正向收益**：彻底消除组件层硬编码反馈色与失真语义角色，为 Wave 8B–8D（企业后台、表单、IDE、AI-Agent、移动消费、监控与媒体组件）奠定零破坏底座。
- **风险与缓解**：新增 `Role`/`ColorRole`/`Key` 触发跨仓穷举匹配更新，须以 `cargo clippy --workspace --all-targets --all-features -- -D warnings`、macOS + Podman Linux 双跑与 `arch-lint` 门禁收敛。
