# FormaUI 生产级组件生态与 9 大场景架构蓝图

> **状态**：设计研究与演进蓝图（Wave 8 前置调研） · **日期**：2026-12-27  
> **关联决策**：[ADR-017](../adr/ADR-017-CODE-IS-A-LIABILITY.md) · [ADR-018](../adr/ADR-018-RADICAL-REFACTOR-AND-BOUNDARY-CONSOLIDATION.md) · [ADR-019](../adr/ADR-019-UNIFFI-UNIFIED-MULTILANG-API.md) · [ADR-020](../adr/ADR-020-RENDER-ENGINE-PERFORMANCE-ARCHITECTURE.md)  
> **真源对齐**：`forma-kernel`、`forma-text`、`forma-design`、`forma-runtime`、`forma-rust-dsl`、`forma-runtime-ts`、`bindings/forma-uniffi`、`examples/forma-workbench`。

---

## 1. 执行摘要与现有组件资产精准盘点

FormaUI 已完成 ADR-018 收敛（11 个核心 crate，L0–L4 单向 DAG）并建立了从无头状态机、外观代理到确定性光栅的完整纵切链路。然而，面向真实多行业生产应用时，现有组件资产仍处于「演示级完备、工程场景缺口显著」阶段：

- **可实例化组件总量**：`view.rs` 含 **6 个基础元素/控件**（外加容器 `Element` 共 7 个 `View` 变体）、`primitives.rs` 含 **13 个自适应结构原语结构体**、`widgets.rs`（已膨胀至 **2,003 LOC**）含 **20 个结构体 + 1 个枚举**（其中独立控件 **19 个**、辅助数据结构 `TreeNode` **1 个**、色调枚举 `BadgeTone` **1 个**）。
- **无头底座资产**：`forma-design/src/state.rs` 仅 **8 个**无头状态机；`forma-design/src/style.rs` 中 `ControlKind` 仅 **8 个**变体。
- **跨端暴露瓶颈**：`crates/forma-runtime/src/ir.rs` 的 `NodeKind` 与 `bindings/forma-uniffi/src/types.rs` 的 `FfiViewNodeKind` 均仅有 **6 个**变体（`View`/`Text`/`Button`/`Input`/`Checkbox`/`Radio`）；`examples/forma-workbench/src/catalog.rs` 仅有 **12 个** Stories（10 Rust + 2 TS）。
- **关键结论**：不应在 `widgets.rs` 内继续堆砌单体组件，而应遵循 **ADR-017「每一行代码都是负担」**，先补齐 **6 大底座缺口**并拆解 `widgets/` 目录，再按 **Tier 1 无头状态机（8 → 16+）→ Tier 2 核心控件与零外依微图表（新增 ~24）→ Tier 3 领域配方包（Recipe Kits，置于核心 crate 外）** 三层推进，覆盖 **9 大生产应用场景**。

### 1.1 `crates/forma-rust-dsl/src/view.rs` 精准盘点（1,386 LOC，14 个公有类型）

| 类别 | 公有类型 | 数量 | 说明与语义角色 |
| --- | --- | :---: | --- |
| `View` 枚举 | `View` | 1 | 7 变体：`Element`、`Text`、`Button`、`ScrollView`、`Input`、`Checkbox`、`Radio` |
| 布局/排版枚举与值对象 | `Align`、`Justify`、`Direction`、`EdgeInsets`、`TextKind`、`AgentActionTool` | 6 | 布局对齐/四边内边距、3 档字号阶梯（`Title`/`Body`/`Caption`）、UI-as-API 声明（带 `RiskTier`） |
| 基础容器与文本 | `Element`、`Text` | 2 | `Element` 为展开式通用容器（默认 `Role::Generic`）；`Text` 支持 `color_role` |
| 基础交互与滚动控件 | `Button`、`ScrollView`、`Input`、`Checkbox`、`Radio` | 5 | `Button` 支持 5 种 `TriggerIntent` 与 `destructive()`（EI-07）；`Checkbox`/`Radio` 经 `ControlStyleDelegate` 绘制 |

> 合计：**14 个公有 `struct`/`enum`**，其中视图构建实体为 **7 个**（`Element`、`Text`、`Button`、`ScrollView`、`Input`、`Checkbox`、`Radio`）。

### 1.2 `crates/forma-rust-dsl/src/primitives.rs` 精准盘点（1,393 LOC，13 个公有结构体）

对应 `forma-design/src/primitives.rs` 的 `PrimitiveKind::ALL`（**16 个变体**），另有 `catalog(PrimitiveKind) -> View` 与 `catalog_role(PrimitiveKind) -> Role`（其中 `ActionTrigger`→`Button`、`TextField`→`Input`、`SelectionControl(_)`→`Checkbox`、`Surface(role)`→`Element.surface(role)`）。

| 所属族（`Family`） | 结构体 | AX 角色 | 当前实现形态与局限 |
| --- | --- | --- | --- |
| `NavigationAndTopology` | `AppScaffold`、`SplitNavigation`、`DestinationSet`、`CommandSurface` | `Generic`/`Navigation`/`Tab` | `DestinationSet` 钳制上限 8 项；`CommandSurface` 仅为带 `clip()` 的纵排容器，无浮层与模糊检索 |
| `LayeringAndOverlays` | `ModalPresentation`、`AnchoredOverlay`、`TransientFeedback` | `Dialog`/`Generic` | `AnchoredOverlay` 无 Portal Z-Index 栈与锚点避障；`TransientFeedback` 无自动消失/堆叠管理 |
| `InteractionAndForms` | `ActionBar`、`SplitAction`、`Toggle`、`SegmentedSelection`、`RichEditor`、`CollectionView` | `Generic`/`Button`/`Switch`/`Radio`/`TextInput`/`List` | `RichEditor` 仅包裹单块 `Text`（无多行编辑、无富文本 Span）；`CollectionView` 仅支持**等高单列**窗口化 |

> 合计：**13 个自适应结构原语结构体**（`Toggle` 承担 `SelectionControl` 的布尔开关形态）。  
> **文档漂移勘误**：`crates/forma-design/src/primitives.rs:105` 注释仍写“十五个语义原语种类”（实际 `PrimitiveKind::ALL` 为 **16**），第 `179` 行仍写“14 变体闭集”（实际 `forma_kernel::Role` 为 **17**）。

### 1.3 `crates/forma-rust-dsl/src/widgets.rs` 精准盘点（2,003 LOC，21 个公有类型）

单文件已达 **2,003 LOC**（含测试），包含 **20 个 `pub struct` + 1 个 `pub enum`**（19 个独立控件 + `TreeNode` + `BadgeTone`）：

| 批次 | 公有类型 | 数量 | 关键实现事实与限制 |
| --- | --- | :---: | --- |
| 首批（`SPEC-03-R4`） | `Slider`、`SearchInput`、`Tabs`、`Select`、`TreeNode`、`TreeView`、`SplitPane`、`ModalDialog`、`Popover`、`ColorPicker`、`CodeView` | 11 | `Slider` 有 `action_prefix` 步进但无拖拽；`Select`/`Popover` 内联展开而非浮层；`SplitPane` 分隔条固定 2dp 不可拖；`CodeView` 按行拆纯 `Text::caption`，无行号/高亮；`ModalDialog::open_on` 已接 `push_focus_trap` |
| Stage 6A | `BadgeTone`（enum）、`Badge`、`Chip`、`Divider`、`Card`、`ProgressBar`、`AlertBanner`、`SegmentedControl`、`DataTable`、`Accordion` | 10 | `BadgeTone::Success`/`Warning` 硬编码 RGB（`widgets.rs:956-957`）；`DataTable` 非虚拟化且仅 `Role::List`；`ProgressBar`/`AlertBanner` 注释显式注明 `Role` 缺失暂退化为 `Role::Generic` |

### 1.4 `crates/forma-design` 底座盘点（`state.rs` 706 LOC、`style.rs` 1,125 LOC、`primitives.rs` 297 LOC）

- **8 个无头状态机**（`crates/forma-design/src/state.rs`，另有辅助枚举 `StateChange`、`ActionPhase`）：
  1. `ActionTriggerState`（按下→抬起/键盘激活，禁用拦截）
  2. `SelectionControlState`（`Single`/`Multiple` 切换，`AxStates::CHECKED`）
  3. `SegmentedSelectionState`（循环选择）
  4. `TextFieldState`（单行插入/退格/字节边界光标；未接入 `forma-text::editing` 字素簇工具）
  5. `SliderState`（区间夹取与步长量化）
  6. `TabsState`（选中索引与 `AxStates::SELECTED`）
  7. `OverlayState`（展开/关闭与一次性焦点回交）
  8. `TransientFeedbackState`（显示/隐藏与 Undo 标记）
- **`ControlKind`（8 变体，`crates/forma-design/src/style.rs:88-127`）**：
  `Button(TriggerIntent)`、`Checkbox { checked, indeterminate }`、`Radio { selected }`、`Switch { checked }`、`Slider { ratio }`、`TextInput { focused, has_value }`、`Tab { selected }`、`FocusRing { kind }`。
- **外观代理与护栏**：`ControlStyleDelegate`、`DefaultStyleDelegate`、`apca_lc`（`APCA_BODY_MIN_LC = 75.0`）、`enforce_hit_target`、`enforce_apca_body_contrast`。
- **`ExtendedColors`（`crates/forma-design/src/dlp.rs:53-66`）**：已定义 `surface_container`、`outline`、`warning`、`success`、`scrim`、`shadow`，但因内核 `ColorRole` 未收录对应角色，无法走统一的语义色角色绑定通道。

### 1.5 `crates/forma-kernel` 语义与绘制基元盘点

| 模块（LOC） | 核心类型 | 当前数量 | 枚举变体 / 关键常量明细 |
| --- | --- | :---: | --- |
| `accesskit.rs` (1,044) | `Role` | 17 | `Button`、`TextInput`、`Switch`、`Checkbox`、`Radio`、`Link`、`Slider`、`Tab`、`TabPanel`、`Dialog`、`Image`、`Text`、`Heading`、`List`、`ListItem`、`Navigation`、`Generic` |
| `accesskit.rs` (1,044) | `AxStates(u16)` | 8 位 | `FOCUSED`(0)、`DISABLED`(1)、`CHECKED`(2)、`EXPANDED`(3)、`SELECTED`(4)、`REQUIRED`(5)、`READONLY`(6)、`MULTISELECTABLE`(7) |
| `extension.rs` (1,425) | `ColorRole` | 10 | `Background`、`Surface`、`Elevated`、`Text`、`TextMuted`、`Accent`、`OnAccent`、`Danger`、`Border`、`FocusRing` |
| `extension.rs` (1,425) | `SurfaceRole` | 5 | `Canvas`、`Elevated`、`Chrome`、`Transient`、`Scrim` |
| `extension.rs` (1,425) | `SceneItem` | 8 | `Rect`、`Path`、`RoundedRect`、`BoxShadow`、`BackdropBlur`、`Image`、`PushLayer`、`PopLayer` |
| `paint.rs` (74) | `PathCommand` | 5 | `MoveTo`、`LineTo`、`QuadTo`、`CubicTo`、`Close` |
| `events.rs` (1,154) | `EventType` / `Key` | 8 / 10 | `EventType`: `Click`/`PointerDown`/`PointerUp`/`PointerMove`/`KeyDown`/`KeyUp`/`Input`/`Wheel`；`Key`: `Tab`/`Enter`/`Space`/`Escape`/`ArrowUp`/`ArrowDown`/`ArrowLeft`/`ArrowRight`/`Home`/`End` |
| `hitl.rs` (270) | `HitlLedger` | 1 | `MAX_PENDING_APPROVALS = 64`、`ApprovalRequestId`、`PendingApproval`、`HitlApprovalProof`（`extension.rs:1045`），仅接受 `InputSource::Human` 签发并一次性核销 |

### 1.6 阻断生产级多场景应用的 6 大底座缺口

| # | 缺口 | 精确源码位置 | 对上层组件的阻断影响 |
| :---: | --- | --- | --- |
| **G1** | **`Role` 缺失关键语义变体**（及部分 `AxStates` 位） | `crates/forma-kernel/src/accesskit.rs:31-66`、`129-147`；`crates/forma-rust-dsl/src/widgets.rs:1355, 1445, 1611` | 缺 `ProgressBar`、`Alert`、`Menu`、`MenuItem`、`Tree`、`Grid`、`ComboBox`、`Tooltip`、`TabList`、`Status`（以及 `INVALID`/`BUSY`/`PRESSED`/`INDETERMINATE`/`HAS_POPUP`/`MODAL` 状态位），导致 `ProgressBar`/`AlertBanner`/`DataTable`/`TreeView`/`Select` 被迫退化为 `Role::Generic`/`Role::List`，无障碍树与 MCP `@eN` 语义失真 |
| **G2** | **`ColorRole` 缺失语义反馈角色** | `crates/forma-kernel/src/extension.rs:743-767`；`crates/forma-design/src/dlp.rs:58-61`；`crates/forma-rust-dsl/src/widgets.rs:956-957` | `ColorRole` 仅 10 角色（只有 `Danger`），导致 `BadgeTone::Success`（`[22,163,74,255]`）与 `BadgeTone::Warning`（`[217,119,6,255]`）在 `widgets.rs` 硬编码 RGB，绕过主题极性（Light/Dark/HighContrast）与 APCA 对比度护栏；同时缺 `Info` |
| **G3** | **无真实 Overlay Portal / Z-Index 浮层栈** | `crates/forma-runtime/src/engine.rs:672, 2126-2159`（仅有 `focus_trap_stack`）；`crates/forma-rust-dsl/src/widgets.rs:384-420, 770`；`primitives.rs:387` | `Select` 下拉列表、`Popover`、`AnchoredOverlay` 直接挂在普通 Flex 流中，会挤占兄弟布局、被父级 `overflow_hidden` 裁剪；缺乏顶层绘制栈、逆序拦截、点击外部关闭、`Esc` 逐层出栈与锚点翻转避障，阻塞 `ContextMenu`、`Tooltip`、`CommandPalette`、`BottomSheet`、`Combobox` |
| **G4** | **缺乏连续指针拖拽捕获（Pointer Drag Capture）** | `crates/forma-runtime/src/input.rs:34-49`；`crates/forma-runtime/src/engine.rs:2722-2761`；`widgets.rs:639-659` | `InputRouter` 的 `captured_target` 仅用于 `PointerUp` 同目标合成 `Click`；`PointerMove` 不锁定至捕获节点，也无拖拽阈值与 `DragStart`/`DragMove`/`DragEnd` 语义。导致 `SplitPane` 分隔条不可拖动、`Slider`/`RangeSlider`/`SeekBar` 不可拖滑、`KanbanBoard` 不可拖拽排序 |
| **G5** | **多行富文本 Span 样式不足 & 编辑键位/剪贴板缺口** | `crates/forma-text/src/spec.rs:362-371`；`crates/forma-kernel/src/events.rs:88-115`；`crates/forma-runtime/src/engine.rs:2769-2777` | `TextSpanSpec` 仅支持 `weight`/`size`，无 `color`/`italic`/`underline`/`background`/字体族覆写，`CodeView` 与 `MarkdownView` 无法着色彩色语法；`Key` 枚举缺失 `Backspace`/`Delete`（`tick_with_inputs` 仅向 `apply_text_key_to_focus` 转发 `ArrowLeft`/`ArrowRight`/`Home`/`End`）；无统一剪贴板接口。注：`OsShellBridge::update_ime_caret_rect` 已在 `crates/forma-runtime/src/runtime.rs:264-290` 实现增量推送，剩余工作是**多行/滚动编辑器下的 IME 锚点坐标收敛** |
| **G6** | **虚拟化能力局限于单列等高 `CollectionView`** | `crates/forma-rust-dsl/src/primitives.rs:899-1039`；`crates/forma-rust-dsl/src/widgets.rs:1614-1760` | `CollectionView` 仅支持固定 `row_height`、单列、正向滚动。`DataTable`（多列固定表头/行多选/列宽）、`LogViewer`（百万行变高/底部粘滞尾随）、`ChatList`（消息气泡变高/反向锚定）均无法直接复用 |

---

## 2. 反膨胀三层组件架构（遵循 ADR-017）

遵循 [ADR-017](../adr/ADR-017-CODE-IS-A-LIABILITY.md)「每一行代码都是负担」，组件生态**严禁**演变为动辄 5 万行、强绑定单一行业视觉的巨型单体库，而是划分为职责清晰、按需依赖的三层架构：

```mermaid
flowchart TB
    subgraph L0["L0–L2 语义与绘制底座 (crates/forma-kernel, forma-text, forma-design)"]
        K["forma-kernel: Role / ColorRole / AxStates / SceneItem / Key / HitlLedger"]
        T["forma-text: Parley + Rich TextSpanSpec + UAX #29 编辑"]
        S1["Tier 1 无头状态机 (forma-design/src/state/)<br/>8 → 16+ 纯逻辑 FSM + ControlStyleDelegate"]
    end

    subgraph L3["L3 运行时与核心组件层 (crates/forma-runtime, forma-rust-dsl)"]
        RT["FrameEngine: Overlay Portal 栈 / Drag Capture / 虚拟化窗口原语 / Clipboard"]
        IR["FUIC v1 UiCommand IR (二进制单通道批提交)"]
        W["Tier 2 核心控件 + 零外依矢量微图表<br/>(crates/forma-rust-dsl/src/widgets/ 模块化目录)"]
    end

    subgraph EXT["核心 Crate 外围 (examples/ · kits/ · bindings/)"]
        TS["Forma-TS 运行时桥 (forma-runtime-ts)"]
        FFI["UniFFI 外置边界包 (bindings/forma-uniffi)<br/>Swift / Kotlin / Python"]
        KIT["Tier 3 领域配方包 (shadcn 式可复制/可组合配方)<br/>AI-Agent / Admin-BI / IDE / Media / IoT / Social"]
    end

    K --> T --> S1
    K --> RT --> IR
    S1 --> W
    T --> W
    RT --> W
    IR --> TS
    IR --> FFI
    S1 -.->|"共享 FSM 契约"| TS
    S1 -.->|"共享 FSM 契约"| FFI
    W --> KIT
    K -->|"HitlLedger 直连审批盾"| KIT
```

### 2.1 三层职责与依赖红线

| 层级 | 物理位置 | 依赖规则 | 核心职责 | 为何反膨胀 |
| --- | --- | --- | --- | --- |
| **Tier 1：无头状态机（Headless FSM）** | `crates/forma-design/src/state/`（随数量增长由单文件拆为模块） | 仅依 `forma-kernel`（`no_std` 友好，`core + alloc`） | 管理相位、区间量化、选择集合、展开栈、焦点回交、拖拽阈值、虚拟窗口偏移与 AX 状态位；**零渲染、零布局、零回调闭包** | 跨 Rust / Forma-TS / UniFFI 三端共享同一份状态转换规则，避免每端重复实现交互 Bug |
| **Tier 2：核心控件 + 零外依矢量微图表** | `crates/forma-rust-dsl/src/widgets/` | 依 `forma-design`、`forma-kernel`、`forma-runtime`（不引入任何第三方 UI/图表 crate） | 面向高频通用的原子/分子控件，以及基于 `SceneItem::Path`/`RoundedRect` 的轻量矢量微图表（`Sparkline`/`BarChart`/`LineChart`/`DonutChart`/`Gauge`/`WaveformView`） | 单一职责、展开为 `Element` + `SceneItem`，复刻零额外运行时内存开销，不扩充 `View` 枚举 |
| **Tier 3：领域配方包（Domain Recipe Kits）** | **核心 `crates/` 外**（如 `examples/` 或独立 `kits/` 模板，shadcn 式按需拷入/组合） | 仅组合 Tier 2 公开 API 与 `HitlLedger` 等内核契约 | 封装强业务语义场景模板：`HitlApprovalCard`、`ToolCallCard`、`CheckoutStepper`、`SettingsSection`、`KanbanBoard`、`ParticipantGrid` 等 | 领域文案/字段/品牌动效变化极快，置于核心外使 11 个核心 crate 长期稳定、编译耗时可控、无废弃业务 API 债务 |

### 2.2 `crates/forma-rust-dsl/src/widgets/` 模块化拆分方案

将当前 **2,003 LOC** 的单文件 `crates/forma-rust-dsl/src/widgets.rs` 平滑拆分为目录模块（`mod.rs` 保持全部现有 `pub use`，零破坏性变更）：

```text
crates/forma-rust-dsl/src/widgets/
├── mod.rs            # 统一重导出与模块索引（≤ 80 LOC）
├── display.rs        # BadgeTone, Badge, Chip, Divider, Card, Avatar, Skeleton, EmptyState, StatusDot, StatCard
├── feedback.rs       # ProgressBar, AlertBanner, ToastStack, NotificationCenter, AlarmBanner, Tooltip, ConfirmPopover
├── input.rs          # Slider, RangeSlider, SearchInput, NumberInput, OtpInput, Rating, Combobox, DatePicker, FilterBar, TagInput, ColorPicker
├── navigation.rs     # Tabs, SegmentedControl, Breadcrumb, Pagination, MenuBar, ContextMenu, ToolBar, StatusBar, BottomNavigationBar, Stepper
├── overlay.rs        # ModalDialog, Popover, Drawer/Sheet, BottomSheet, CommandPalette（统一接 Portal 栈）
├── data.rs           # TreeNode, TreeView, DataTable（虚拟多选）, PropertyGrid, LogViewer, CalendarView
├── layout.rs         # SplitPane（可拖拽）, Accordion, Carousel/Pager, ListTile, FloatingActionButton, SwipeActionRow
├── text_code.rs      # CodeView（行号 + Span 语法高亮）, MarkdownView, InlineEditableText
└── charts.rs         # 纯矢量零外依微图表：Sparkline, BarChart, LineChart, DonutChart, Gauge, LevelMeter, WaveformView
```

拆分原则：单个文件控制在 **250–500 LOC**，独立单元测试随文件就近放置，便于增量编译与多人/多 Agent 并行开发。

### 2.3 Rust / Forma-TS / UniFFI 三端共享机制

- **绝不逐控件手写 FFI/JS 胶水**：当前 `NodeKind` 与 `FfiViewNodeKind` 仅 6 变体；若将 50+ 控件逐一硬编码进 `NodeKind` 和 `FfiViewNodeKind`，维护成本将呈 `O(控件数 × 语言数)` 爆炸。
- **共享机制**：
  1. **IR 承载原语**：新增渲染/交互能力优先通过 `UiCommand` IR（`FUIC` v1 的扩展属性位 `BIT_EXT`）表达基础容器、角色、表面、圆角/描边/阴影、`custom_paint` 矢量命令、Portal 层级与拖拽事件，保持 `NodeKind` 紧凑；
  2. **状态机单源导出**：Tier 1 无头状态机（`forma-design/src/state`）可通过轻量命令式句柄在 `forma-runtime-ts` 和 `bindings/forma-uniffi` 中按需暴露，业务层无论使用 Rust DSL、TSX 还是 Swift/Kotlin/Python，键盘导航、量化、禁用拦截与焦点回交语义 100% 同源。

---

## 3. 9 大生产应用场景组件覆盖矩阵与缺口分析

以下覆盖 9 大代表性生产场景（覆盖企业软件、生产力工具、AI-Native、消费移动、交易表单、工业/IoT、协作知识库、音视频 RTC 与系统设置）。优先级定义：**P0** = 阻断核心流程或差异化护城河、**P1** = 生产可用必需、**P2** = 体验增强与长尾能力。

### 场景 1：企业后台 / SaaS 管理台 / BI 数据分析

- **(a) 典型产品对标**：Retool、Linear Admin、Stripe Dashboard、Metabase、Ant Design Pro。
- **(b) 现有可复用组件**：`AppScaffold`、`DestinationSet`、`DataTable`（基础排序/斑马纹）、`Card`、`Badge`、`Chip`、`Divider`、`ProgressBar`、`AlertBanner`、`SearchInput`、`Select`、`Tabs`、`CollectionView`。
- **(c) 缺失/待补控件**：
  - `Pagination`（页码/每页条数/跳转）— **Tier 2 / P1**（配合 `PaginationState`）
  - `Breadcrumb`（层级路径）— **Tier 2 / P1**
  - `Drawer` / `Sheet`（侧滑详情抽屉，接 Portal）— **Tier 2 / P0**
  - `DatePicker` / `DateRangePicker`（日历网格 + 范围选择）— **Tier 2 / P1**（配合 `DateRangeState`）
  - `FilterBar` / `TagInput`（多条件筛选条 + 标签增删）— **Tier 2 / P1**（复合 `Chip` + `Combobox`）
  - `StatCard`（KPI 指标卡 + 趋势徽章 + 嵌入 `Sparkline`）— **Tier 3 / P1**
  - `Sparkline` / `BarChart` / `LineChart` / `DonutChart`（零外依矢量微图表）— **Tier 2 / P1**
  - `Skeleton`（骨架屏加载占位）— **Tier 2 / P1**
  - `EmptyState`（空态插画槽 + CTA）— **Tier 2 / P1**
  - **虚拟多选 `DataTable`**（行虚拟化 + 多选复选框 + 固定表头 + 列宽拖拽）— **Tier 2 / P0**（依赖 G1/G4/G6）
- **(d) 8 端自适应要点**：桌面端高密度紧凑表行（28dp）、键盘上下键与 Shift 多选、列头悬停排序提示；移动端折叠为卡片列表或横滑表格、筛选栏收起进 `BottomSheet`、所有行操作按钮满足 `COARSE_MIN_HIT_DP = 48dp`（EI-01）。

### 场景 2：专业创作工具 / IDE / DevTools / 设计工作台

- **(a) 典型产品对标**：VS Code、Zed、Figma、Blender 属性面板、Chrome DevTools。
- **(b) 现有可复用组件**：`SplitNavigation`、`SplitPane`（静态）、`TreeView`、`Tabs`、`CodeView`（纯行）、`ColorPicker`、`Slider`、`Popover`、`SearchInput`、`CommandSurface`。
- **(c) 缺失/待补控件**：
  - `MenuBar` / `ContextMenu`（嵌套菜单、快捷键提示，接 Portal + `OsShellBridge::sync_global_menu_bar`）— **Tier 2 / P0**（依赖 G1/G3）
  - `ToolBar`（紧凑图标动作条 + 分隔组 + 溢出收起）— **Tier 2 / P1**
  - 真浮层 `CommandPalette`（模糊搜索 + 快捷键高亮 + 焦点陷阱 + Portal 居中）— **Tier 2 / P0**（依赖 G3）
  - **可拖拽 `SplitPane`**（水平/垂直分隔条拖拽与双双击复位）— **Tier 2 / P0**（依赖 G4）
  - `DockTabs`（可关闭、可重排页签组）— **Tier 2 / P1**（配合 `TabReorderState`）
  - `PropertyGrid`（键值检查器行：label + 动态编辑器槽）— **Tier 3 / P1**
  - `StatusBar`（底部诊断/行列号/分支状态条）— **Tier 2 / P1**（依赖 `Role::Status`）
  - `Timeline` / `ScrubBar`（关键帧时间轴与游标拖拽）— **Tier 2 / P2**（依赖 G4）
  - **增强 `CodeView`**（行号槽、等宽对齐、富文本 Span 语法高亮、选区复制）— **Tier 2 / P0**（依赖 G5）
- **(d) 8 端自适应要点**：桌面端 `FINE_MIN_HIT_DP = 24px` 密集工具条、`Cmd/Ctrl+K` 唤起命令面板、全局菜单委托原生 OS 壳层（macOS NSMenu）；平板/移动端隐藏次要侧栏至 `Drawer`，属性面板改为底部半屏抽屉，触摸拖动分隔条自动扩大隐形热区至 48dp。

### 场景 3：AI-Native / Agent 对话与多模态工作空间（核心差异化护城河）

- **(a) 典型产品对标**：Claude Desktop/Artifacts、Cursor Agent、ChatGPT Canvas、Perplexity。
- **(b) 现有可复用组件**：`Card`、`Badge`、`Button`（带 `AgentActionTool` + `RiskTier`）、`RichEditor`（占位）、`CollectionView`、`CodeView`、`ModalDialog`、`HitlLedger`（`crates/forma-kernel/src/hitl.rs`）、`EventBus` 审批盾（EI-07）。
- **(c) 缺失/待补控件**：
  - `ChatMessageBubble`（用户/助手/系统角色对齐、流式增量渲染、时间戳与复制动作）— **Tier 3 / P0**（配合反向锚定虚拟 `ChatList`，依赖 G6）
  - `ThinkingDisclosure`（可折叠推理过程卡片 + 耗时/Token 徽章）— **Tier 3 / P0**（复用 `Accordion` + `Badge`）
  - `ToolCallCard`（工具名、参数折叠、执行中/成功/失败态与耗时）— **Tier 3 / P0**（依赖 G2 `Success`/`Warning`/`Info`）
  - **直连 `HitlLedger` 的 `HitlApprovalCard`**（显示 `ApprovalRequestId`/风险等级/差异预览，确认按钮强制绑定审批盾、物理屏蔽 `InputSource::Agent` 合成点击）— **Tier 3 / P0**（核心安全差异化）
  - `PromptComposer`（多行自适应输入 + 附件预览槽 + 发送/停止双态按钮 + IME 兼容）— **Tier 3 / P0**（依赖 G5）
  - `ArtifactPreviewCard`（生成代码/文档/UI 预览缩略卡 + 打开分栏/导出）— **Tier 3 / P1**
  - `CitationBadge`（内联引用角标 + 悬停来源 `Popover`）— **Tier 3 / P1**（依赖 G3）
- **(d) 8 端自适应要点**：桌面端支持左右分栏「对话 + Artifact 实时预览」（复用可拖拽 `SplitPane`）、`Cmd+Enter` 发送与 `Esc` 中断生成；移动端全屏对话流、键盘弹出时 `PromptComposer` 紧贴安全区（`SafeAreaInsets`）底部、Artifact 切换为全屏 `BottomSheet`、HITL 确认按钮加大并保持显著间隔防误触。

### 场景 4：移动端消费者 App / 社交 / 内容信息流

- **(a) 典型产品对标**：Instagram、X/Threads、小红书、微信、Apple Music 发现页。
- **(b) 现有可复用组件**：`ScrollView`、`CollectionView`、`Button`、`Chip`、`Card`、`Divider`、`TransientFeedback`、`DestinationSet`。
- **(c) 缺失/待补控件**：
  - `NavigationHeader` / `AppBar`（返回键/标题/右侧操作槽，避让安全区）— **Tier 2 / P1**
  - 控件化 `BottomNavigationBar`（3–5 图标+文案目的地 + 角标小红点）— **Tier 2 / P0**
  - `BottomSheet`（可拖拽吸附多档高度 `peek`/`half`/`full`）— **Tier 2 / P0**（依赖 G3/G4）
  - `Avatar` / `AvatarGroup`（圆形头像、首字母兜底、在线点、叠放 `+N`）— **Tier 2 / P1**
  - `ListTile`（前导图标/头像 + 标题/副标题 + 尾随控件标准行）— **Tier 2 / P1**
  - `Carousel` / `Pager`（横向分页轮播 + 圆点指示器）— **Tier 2 / P2**（依赖 G4）
  - `FloatingActionButton`（右下悬浮主按钮）— **Tier 2 / P1**
  - `SwipeActionRow`（左滑/右滑露出删除/归档动作）— **Tier 2 / P2**（依赖 G4）
  - `PullToRefresh`（下拉阻尼回弹 + 刷新指示）— **Tier 2 / P2**（依赖 G4）
- **(d) 8 端自适应要点**：移动端底部导航 + 全宽 `BottomSheet` + 单指滑动手势，严格遵守 iOS/Android/HarmonyOS 底部 Home Indicator 安全区与 `48dp` 热区；桌面端自动退化为侧边 `DestinationSet` + 居中 `ModalDialog` + 显式悬停按钮（替代滑动隐藏操作）。

### 场景 5：电商 / 金融交易 / 复杂表单与结账流

- **(a) 典型产品对标**：Shopify Checkout、Stripe Elements、Robinhood、银行 App 转账/KYC。
- **(b) 现有可复用组件**：`Input`、`Checkbox`、`Radio`、`Toggle`、`SegmentedControl`、`Select`、`Button`、`Card`、`AlertBanner`、`Divider`。
- **(c) 缺失/待补控件**：
  - `FormField`（统一标签/必填星号/说明文/校验错误提示/关联 AX 状态 `REQUIRED`/`INVALID`）— **Tier 2 / P0**（依赖 G1 `AxStates::INVALID`）
  - `NumberInput` / `StepperInput`（数值解析/步长/上下限/精度格式化）— **Tier 2 / P0**（配合 `NumberInputState`）
  - `OtpInput` / `PinCode`（分格验证码输入、自动跳格、粘贴填充）— **Tier 2 / P1**
  - `Combobox` / `Autocomplete`（可输入检索下拉框，接 Portal）— **Tier 2 / P0**（依赖 G1/G3）
  - `RangeSlider`（双滑块价格/数值区间选择）— **Tier 2 / P1**（依赖 G4 + `RangeSliderState`）
  - `Rating`（星级评分，支持半星/只读/键盘左右键）— **Tier 2 / P2**
  - `RadioCardGroup`（带标题/价格/说明的大卡片单选组）— **Tier 3 / P1**
  - `CheckoutStepper`（步骤条：购物车→配送→支付→确认）— **Tier 3 / P1**
  - `PriceTag`（货币符号、等宽数字、原价删除线与折扣徽章）— **Tier 3 / P1**
- **(d) 8 端自适应要点**：桌面端支持多栏表单网格、`Tab` 连续聚焦、破坏性支付/撤单按钮受 EI-07 保护禁 `Enter` 误提交；移动端单栏垂直排列、数字/OTP 调起数字软键盘提示、提交栏固定底部安全区，错误消息即时播报无障碍状态。

### 场景 6：实时监控 / DevOps 运维 / IoT / 工业控制与车机（对标 Qt）

- **(a) 典型产品对标**：Grafana、Datadog、Kubernetes Dashboard、Qt Quick Automotive/HMI。
- **(b) 现有可复用组件**：`ProgressBar`、`DataTable`、`Badge`、`AlertBanner`、`Card`、`SegmentedControl`、`SplitPane`。
- **(c) 缺失/待补控件**：
  - `Gauge` / `RadialMeter`（圆弧仪表盘、阈值分区色、指针矢量路径）— **Tier 2 / P1**（依赖 `SceneItem::Path`）
  - `RealtimeSparkline`（定长环形缓冲高频折线）— **Tier 2 / P0**
  - **虚拟滚动 + 级别过滤 `LogViewer`**（百万行、等宽字体、`TRACE/INFO/WARN/ERROR` 着色、底部自动尾随与搜索高亮）— **Tier 2 / P0**（依赖 G2/G5/G6）
  - `StatusDot` / `Heartbeat`（在线/降级/离线/告警指示点）— **Tier 2 / P0**（依赖 G2）
  - `LevelMeter`（音频/信号/温度竖向分段电平条）— **Tier 2 / P2**
  - `PipelineGraph` / `TopologyNode`（有向节点连线与状态着色）— **Tier 3 / P2**
  - `AlarmBanner`（置顶严重告警条、确认/静音操作、高对比度）— **Tier 3 / P1**（依赖 G1/G2）
- **(d) 8 端自适应要点**：工业/车机场景对标 Qt 强制启用高对比度与 `APCA |Lc| >= 75`（EI-02），车机触控热区 ≥ `48dp`–`56dp`，禁用冗余动效（EI-05 `reduced_motion`），`LogViewer` 与 `RealtimeSparkline` 配合 Render Phase R1 局部脏矩形重绘控制 CPU/GPU 帧耗。

### 场景 7：协作文档 / 知识库 / 看板与项目管理（Notion / Linear 风格）

- **(a) 典型产品对标**：Notion、Linear、Jira、Confluence、Obsidian。
- **(b) 现有可复用组件**：`TreeView`、`Card`、`Chip`、`Badge`、`Tabs`、`Accordion`、`ModalDialog`、`RichEditor`、`Divider`。
- **(c) 缺失/待补控件**：
  - `KanbanBoard` / `KanbanColumn` / `TaskCard`（列内与跨列拖拽排序、WIP 上限提示）— **Tier 3 / P1**（依赖 G4 + `DragDropState`）
  - `MarkdownView` / `Callout`（标题/列表/代码块/引用/提示块渲染）— **Tier 2 / P0**（依赖 G5 富文本 Span + G2）
  - `CommentThread`（嵌套评论、回复输入框、已解决折叠态）— **Tier 3 / P1**
  - `PresenceAvatarStack`（协作者在线头像堆叠 + 悬停状态 `Popover`）— **Tier 3 / P2**（复用 `AvatarGroup` + G3）
  - `CalendarView`（月/周网格视图与事件条）— **Tier 2 / P2**（依赖 `DateRangeState`）
  - `InlineEditableText`（单击查看/双击或回车原地编辑/失焦提交/`Esc` 回滚）— **Tier 2 / P1**（依赖 G5）
- **(d) 8 端自适应要点**：桌面端看板多列横排并支持指针拖拽与快捷键新建任务；移动端单列分页切换（`Pager`/`Tabs`），拖拽改为长按唤起「移动到列…」操作菜单（确保无障碍与单手可操作性），文档宽幅自动回退单栏阅读宽度。

### 场景 8：多媒体播放 / 音视频剪辑 / 实时通讯会议（Media / RTC）

- **(a) 典型产品对标**：Spotify、YouTube、QuickTime/DaVinci 预览条、Zoom/Teams 会议界面。
- **(b) 现有可复用组件**：`Slider`、`Button`、`Toggle`、`Badge`、`ModalDialog`、`Card`、`ProgressBar`。
- **(c) 缺失/待补控件**：
  - `TransportControls`（上一首/播放暂停/下一首/倍速/循环按钮组）— **Tier 3 / P1**
  - **带缓冲与章节标记的 `SeekBar`**（已播/已缓冲/总长三层轨道 + 悬停时间预览 + 拖拽寻址）— **Tier 2 / P0**（依赖 G4）
  - `VolumeControl`（静音开关 + 弹出/内联音量滑杆）— **Tier 3 / P1**（依赖 G3/G4）
  - `WaveformView`（音频振幅柱状波形矢量图 + 播放进度着色）— **Tier 2 / P2**（零外依矢量）
  - `ParticipantGrid` / `VideoTile`（自适应 `1×1`/`2×2`/`3×3` 宫格 + 说话人高亮边框 + 静音角标）— **Tier 3 / P1**
  - `CallControlBar`（麦克风/摄像头/共享屏幕/举手/挂断，挂断走 `Destructive`）— **Tier 3 / P1**
  - `SubtitleOverlay`（高对比半透底字幕浮层，接 Portal 或叠加层）— **Tier 3 / P2**（依赖 G3 + EI-02）
- **(d) 8 端自适应要点**：桌面端支持 `Space` 播停、`←/→` 快退快进、底栏悬停显隐与精细拖帧；移动端大尺寸中心播放键与底部控制栏，安全区避让刘海与手势条；高对比/强制色模式下 `SubtitleOverlay` 退化为全不透明黑底白字满足 EI-02。

### 场景 9：系统设置中心 / 新手引导与无障碍交互

- **(a) 典型产品对标**：macOS System Settings、Windows 11 Settings、iOS 设置、Figma Onboarding。
- **(b) 现有可复用组件**：`SplitNavigation`、`Toggle`、`Radio`、`Checkbox`、`Select`、`Slider`、`Accordion`、`Card`、`AlertBanner`、`Divider`。
- **(c) 缺失/待补控件**：
  - `SettingsSection` / `SettingsRow`（分组标题 + 左右两栏「名称/说明」与「操作控件」对齐）— **Tier 3 / P0**
  - `Wizard` / `Onboarding`（步骤进度、上一步/下一步/跳过、引导高亮）— **Tier 3 / P1**（复用 `Stepper`）
  - `ShortcutRecorder`（捕获按键组合、冲突提示、清除重置）— **Tier 2 / P2**
  - `FileUploadDropzone`（虚线拖放区 + 点击调用 `OsShellBridge::open_native_file_picker` + 上传列表）— **Tier 2 / P1**
  - `ToastStack` / `NotificationCenter`（右上/底部瞬态通知堆叠、自动消退计时、Undo 按钮、历史抽屉）— **Tier 2 / P0**（依赖 G3 + `TransientFeedbackState`）
  - `ConfirmPopover`（就地二次确认气泡，避免破坏性操作滥用重模态）— **Tier 2 / P0**（依赖 G3 + EI-07）
  - `Tooltip`（悬停/聚焦延时浮现说明气泡，接 `Role::Tooltip`）— **Tier 2 / P0**（依赖 G1/G3）
- **(d) 8 端自适应要点**：桌面端左导航 + 右分组列表（`SplitNavigation`）；移动端退化为二级压栈导航（点击分组进入详情页）；全平台严格支持 `Tab`/`Shift+Tab` 全覆盖、`Esc` 关闭浮层焦点归还、动态字号 `0.8×–3.0×`（`MIN_TEXT_SCALE`/`MAX_TEXT_SCALE`）下 `SettingsRow` 自动从横排折行至纵排不截断。

### 3.1 跨场景复用总表（证明反膨胀架构有效性）

| 层级 | 现状 | 目标增量 | 代表新增资产 | 跨场景复用证明 |
| --- | :---: | :---: | --- | --- |
| **Tier 1 无头状态机**（`forma-design/src/state/`） | **8 个** | **+8–10 → 16–18 个** | `PaginationState`、`DateRangeState`、`NumberInputState`、`RangeSliderState`、`ComboboxState`、`DragDropState`、`MenuState`、`ToastQueueState`、`VirtualWindowState`、`ShortcutState` | `VirtualWindowState` 同时驱动场景 1/3/6；`DragDropState` 驱动场景 2/4/7/8；`MenuState` 驱动场景 2/4/9；`ToastQueueState` 覆盖全部 9 场景 |
| **Tier 2 核心控件与零外依微图表**（`widgets/`） | **19 个独立控件**（+`view.rs` 6 + `primitives.rs` 13） | **~24 个核心新件**（含 6–7 个微图表） | **结构/反馈**：`Drawer`、`BottomSheet`、`BottomNavigationBar`、`NavigationHeader`、`ListTile`、`Skeleton`、`EmptyState`、`Avatar`/`AvatarGroup`、`Tooltip`、`ToastStack`、`ConfirmPopover`、`Breadcrumb`、`Pagination`、`MenuBar`/`ContextMenu`、`ToolBar`、`StatusBar`、`CommandPalette`<br>**表单/数据/文本**：`FormField`、`NumberInput`、`OtpInput`、`Combobox`、`DatePicker`、`RangeSlider`、`SeekBar`、`InlineEditableText`、`LogViewer`、`MarkdownView`、`FileUploadDropzone`<br>**零外依微图表**：`Sparkline`、`BarChart`、`LineChart`、`DonutChart`、`Gauge`、`WaveformView` | `Drawer`/`BottomSheet` 同源 `OverlayPortal` 服务场景 1/2/3/4/9；`Avatar` 服务场景 4/7；`Tooltip`/`ToastStack`/`ConfirmPopover` 全 9 场景通用；微图表服务场景 1/6/8 |
| **Tier 3 领域配方包**（核心 crate 外） | 0（仅 12 个 Workbench 演示用例） | 按场景目录化 ~22 个配方 | AI-Agent（7 件）、Admin/BI（`StatCard`）、IDE（`PropertyGrid`）、电商（`RadioCardGroup`/`CheckoutStepper`/`PriceTag`）、IoT（`AlarmBanner`/`PipelineGraph`）、协作（`KanbanBoard`/`CommentThread`/`PresenceAvatarStack`）、媒体（`TransportControls`/`VolumeControl`/`ParticipantGrid`/`CallControlBar`/`SubtitleOverlay`）、设置（`SettingsSection`/`SettingsRow`/`Wizard`） | 全部由 Tier 2 控件组合而成，零新增核心 crate 依赖，按需拷贝/引用 |

---

## 4. 底座能力前置依赖与跨端暴露策略（按 P0 → P2 排序）

### 4.1 底座前置能力清单

1. **P0 — Overlay Portal / Z-Index 浮层栈（解决 G3）**
   - 在 `FrameEngine` 引入有序 `overlay_stack: Vec<OverlayEntry>`（含 `node`、`kind: Modal | Popover | Sheet | Tooltip | Toast`、`anchor: Option<NodeId>`、`dismiss_on_outside`、`modal_scrim`）。
   - **渲染顺序**：主树绘制完毕后按栈顺序绘制浮层（天然位于最顶层且不受主树父级 `clip_rect` 裁切）。
   - **事件路由**：`InputRouter::hit_test` 按逆序先探测浮层栈顶；命中浮层外且 `dismiss_on_outside` 时触发关闭并阻止穿透；`Esc` 弹栈并联动既有 `pop_focus_trap()` 归还打开前焦点。
   - **锚点避障**：基于 `GeometryIndex::world_rect` 自动上下/左右翻转，防止下拉菜单/气泡溢出视口。

2. **P0 — 连续指针拖拽捕获（解决 G4）**
   - 扩展 `InputRouter`：记录 `drag_state: Option<DragSession>`（捕获节点、按下世界坐标、上次坐标、是否越过拖拽阈值 `FINE=4dp / COARSE=8dp`）。
   - `PointerMove` 与 `PointerUp` 在存在活跃捕获时优先锁向 `captured_target`（即使指针移出控件包围盒）；`PointerCancel` 或子树卸载（复用 `clear_if_captured`）自动安全释放，避免“粘手”状态。
   - 支撑：`SplitPane`、`Slider`、`RangeSlider`、`SeekBar`、`BottomSheet`、`KanbanBoard`、`SwipeActionRow`、`Carousel`。

3. **P0 — ADR 门控的语义角色、颜色角色与键位扩展（解决 G1/G2/G5 部分）**
   - 修改 `forma-kernel` 前先走 ADR 变更流程，同步更新 `crates/forma-runtime-ts/src/bridge.rs::parse_role` 与 `docs/architecture/` 规范常量表：
     - `Role`：由 17 变体增补 `ProgressBar`、`Alert`、`Menu`、`MenuItem`、`Tree`、`Grid`、`ComboBox`、`Tooltip`、`TabList`、`Status`（共 27 变体）；同步修正 `forma-design/src/primitives.rs` 过期注释。
     - `AxStates(u16)`：利用剩余 8 位（`u16` 现仅用 8 位）增补 `INVALID`(8)、`BUSY`(9)、`PRESSED`(10)、`INDETERMINATE`(11)、`HAS_POPUP`(12)、`MODAL`(13)。
     - `ColorRole`：由 10 角色增补 `Success`、`Warning`、`Info`（可直接对接 `ExtendedColors` 中已存在的 `success`/`warning` 字段，彻底消除 `widgets.rs:956-957` 的硬编码 RGB），同时校核 `APCA_BODY_MIN_LC = 75.0`。
     - `Key`：增补 `Backspace`、`Delete`，并在 `engine.rs:2769-2777` 补齐路由至 `TextEditor`（`ArrowUp`/`ArrowDown` 在多行文本焦点时转发至 `forma-text::editing::line_up/line_down`）。

4. **P1 — 通用虚拟化框架（解决 G6）**
   - 从 `CollectionView` 抽离 Tier 1 `VirtualWindowState`（支持**定高估算 + 变高行缓存**、**正向顶部锚定**与**反向底部粘滞锚定**、水平/垂直双轴窗口）。
   - 同时驱动：虚拟多选 `DataTable`（固定表头 + 行窗口）、`LogViewer`（百万行变高 + 尾随锁定）、`ChatList`（消息气泡变高 + 底部锚定 + 上滑加载历史）。

5. **P1 — 富文本 Span 增强与剪贴板/IME 锚点打磨（解决 G5）**
   - 扩展 `forma-text::TextSpanSpec`（`spec.rs:362-371`），增加可选 `color: Option<[u8; 4]>`、`italic: bool`、`underline: bool`、`background: Option<[u8; 4]>`。
   - 为 `OsShellBridge` 提供带默认空实现的可选 `read_clipboard`/`write_clipboard`（保持向后兼容），并完善多行/滚动编辑器内 `push_ime_caret_rect` 的世界坐标转换与裁剪校验。

6. **P2 — 纯矢量零外依微图表基元**
   - 不引入 `plotters` / `charming` 等第三方重依赖，仅基于 `forma-kernel::PathCommand`（`MoveTo`/`LineTo`/`QuadTo`/`CubicTo`/`Close`）与 `SceneItem::Path`/`RoundedRect` 编写纯函数几何生成器（折线、面积图、圆弧仪表盘、柱状、环图、波形）。
   - 产物直接落入现有 `custom_paint: Vec<SceneItem>` 通道，天然享受 CPU/GPU 双后端确定性渲染、高对比模式与脏矩形增量重绘（ADR-020）。

### 4.2 `Forma-TS` 与 `UniFFI` 跨端暴露策略

- **为何不扩充 `NodeKind` / `FfiViewNodeKind` 为 50+ 变体**：
  当前 `crates/forma-runtime/src/ir.rs`（`NodeKind` 6 变体）与 `bindings/forma-uniffi/src/types.rs`（`FfiViewNodeKind` 6 变体）设计初衷是**传输层最小原子集合**。每增加一个高层控件变体都要修改二进制编解码器、TS 运行时、UniFFI proc-macro 与 Swift/Kotlin/Python 生成 SDK，违反 ADR-017。
- **推荐双轨暴露策略**：
  1. **IR 能力扩展（一次性、低频）**：在 `FUIC` v1 的 `NodePropPatch`（经 `BIT_EXT` 扩展掩码）中补齐 `role`、`surface_role`、`color_role`、`corner_radii`、`border`、`shadow`、`custom_paint`（精简路径指令流）与 `overlay_kind`，使**任何** Tier 2/Tier 3 控件在 Rust/TS/宿主语言中都可无损序列化与渲染；
  2. **Tier 1 状态机导出（可选、按需）**：在 `bindings/forma-uniffi` 通过轻薄记录型/值型方法（非逐属性 setter）导出高频 FSM 转换函数（如 `VirtualWindowState`、`SliderState`、`PaginationState`、`DragDropState`），保持跨语言交互语义唯一真相源。

---

## 5. 分波次实施路线图（Wave 8A → 8D）与量化预算

> LOC 预算遵循 **ADR-017**，为**核心 crate 净增实现行数**（不含单元测试与核心外 Tier 3 配方包）；每波次结束前必须通过 `cargo fmt --all --check && cargo clippy --workspace --all-targets --all-features -- -D warnings && cargo test --workspace && cargo run -q -p forma-cli -- arch-lint`（macOS + Podman Linux 双跑）。

| 波次 | 范围与核心交付 | 目标场景 | 预估净增 LOC（核心 crate） | 必测项 | 8 端人体工学验收门禁 |
| --- | --- | :---: | :---: | --- | --- |
| **Wave 8A** | 1. ADR 门控扩展 `Role`(+10)、`AxStates`(+6)、`ColorRole`(+3)、`Key::Backspace/Delete`（消除硬编码 RGB）<br>2. `OverlayPortal` 顶层浮层栈 + `InputRouter` 拖拽捕获<br>3. `widgets.rs`（2,003 LOC）拆分为 `widgets/` 模块目录<br>4. Tier 1 状态机 `8 → 16` + 通用 `VirtualWindowState`<br>5. `TextSpanSpec` 色彩/下划线/斜体 + `OsShellBridge` 剪贴板默认接口 | 全场景底座 | **~1,600–2,000** | Portal 逆序拦截与 `Esc` 焦点归还测试；拖拽越界锁定与卸载清理测试；`APCA |Lc| >= 75` 新角色测试；`Backspace`/`Delete` UAX #29 测试；`widgets/` 重构零回归测试 | `mac`/`win`/`linux`/`harmony-pc`/`ios`/`android`/`harmony-mobile`/`web` 全端通过 `FINE≥24px` / `COARSE≥48dp`、`ForcedColors` 与 `arch-lint` |
| **Wave 8B** | 1. 通用浮层与反馈：`Tooltip`、`ToastStack`、`ConfirmPopover`、`Drawer`、`BottomSheet`<br>2. 企业后台：`Breadcrumb`、`Pagination`、`Skeleton`、`EmptyState`、`DatePicker`、`FilterBar`/`TagInput`、虚拟多选 `DataTable`<br>3. 表单：`FormField`、`NumberInput`、`OtpInput`、`Combobox`、`RangeSlider`、`Rating`<br>4. 设置：`FileUploadDropzone`、`ShortcutRecorder` + Tier 3 `StatCard`/`RadioCardGroup`/`CheckoutStepper`/`PriceTag`/`SettingsSection`/`SettingsRow`/`Wizard` | **1、5、9** | **~2,200–2,600** | 10k 行多选 `DataTable` 几何与回收测试；`FormField` 必填/错误 AX 位测试；`Combobox` 键盘导航与浮层避障测试；`RangeSlider` 双拇指防穿越测试 | 桌面紧凑表格/表单网格 vs 移动单栏折叠与 `BottomSheet` 筛选；`0.8×–3.0×` 字号缩放无重叠；EI-07 破坏性结账按钮禁 `Enter` 误触 |
| **Wave 8C** | 1. IDE/工作台：`MenuBar`/`ContextMenu`、`ToolBar`、`CommandPalette`（真浮层）、可拖拽 `SplitPane`、`DockTabs`、`StatusBar`、增强 `CodeView`（行号+高亮）<br>2. 协作：`MarkdownView`、`InlineEditableText`、`CalendarView`<br>3. Tier 3 配方：`ChatMessageBubble`、`ThinkingDisclosure`、`ToolCallCard`、`HitlApprovalCard`（直连 `HitlLedger`）、`PromptComposer`、`ArtifactPreviewCard`、`CitationBadge`、`PropertyGrid`、`KanbanBoard`、`CommentThread`、`PresenceAvatarStack` | **2、3、7** | **~1,900–2,300** | **`HitlApprovalCard` 屏蔽 `InputSource::Agent` 合成点击 100% 拦截测试**；反向锚定 `ChatList` 变高滚动测试；`SplitPane` 拖拽限位测试；`CodeView` 多行 Span 渲染快照测试 | 桌面分栏（对话+Artifact / IDE 三栏）与 `Cmd+K`；移动全屏对话 + `SafeAreaInsets` 输入框贴底 + 看板转分页与移动菜单操作 |
| **Wave 8D** | 1. 移动端：`NavigationHeader`、`BottomNavigationBar`、`Avatar`/`AvatarGroup`、`ListTile`、`Carousel`/`Pager`、`FloatingActionButton`、`SwipeActionRow`、`PullToRefresh`<br>2. 零外依微图表（`widgets/charts.rs`）：`Sparkline`/`RealtimeSparkline`、`BarChart`、`LineChart`、`DonutChart`、`Gauge`、`LevelMeter`、`WaveformView`<br>3. 监控与媒体：`StatusDot`、`LogViewer`（百万行虚拟尾随）、`SeekBar`（缓冲/章节/拖拽）+ Tier 3 `AlarmBanner`/`PipelineGraph`/`TransportControls`/`VolumeControl`/`ParticipantGrid`/`CallControlBar`/`SubtitleOverlay`<br>4. **`examples/forma-workbench` 由 12 Stories 升级至 24+ Stories**（覆盖 9 大场景及 Rust+TS 双前端），完成 8 端实跑与渲染基准回归 | **4、6、8** + 全景验收 | **~1,800–2,200** | `LogViewer` 1M 行内存有界与尾随锁定测试；`SeekBar` 章节点击与拖动测试；微图表纯矢量零 Panic 与高对比测试；Workbench 24+ Stories 全量挂载与 AX 零空名校验 | **8 端实跑验收**（含 Web `wasm32` 与 GPU/CPU 双后端对比）：移动端手势/热区/安全区，车机/工业高对比与 `reduced_motion`，`forma bench` 帧耗不劣于 Phase R1 基线 |

### 5.1 退出门禁与规模护栏

- **核心 `crates/` 数量**：始终锁定 **11**（遵循 ADR-018），不因组件增加新建核心 crate。
- **`forma-kernel` 依赖数**：始终为 **0**（`no_std` 构建通过）。
- **单文件复杂度上限**：拆分后 `crates/forma-rust-dsl/src/widgets/*.rs` 单文件建议 ≤ 500 LOC，杜绝再次回退为 2,000+ LOC 单体文件。
- **零硬编码语义色**：Wave 8A 完成后，`widgets/` 内禁止出现绕过 `ColorRole`/`ExtendedColors` 的状态提示硬编码 RGB（如原 `BadgeTone::Success`/`Warning`）。
- **Workbench 验收矩阵**：`examples/forma-workbench/src/catalog.rs` 新增 12+ Stories（12 → 24+），确保每个生产场景至少有 **1–2 个可交互 Story**，并补齐至少 2 个基于 `FUIC` IR 的 Forma-TS 综合 Story 验证双端同构。

---

## 6. 风险与架构取舍说明

### 6.1 为何不做“大而全”的单体组件库
将 60+ 业务形态组件全部塞入 `forma-rust-dsl` 会导致编译时间飙升、API 冻结负担沉重、视觉与交互耦合难以适配 8 端 DLP。通过 **Tier 1（纯逻辑 FSM）/ Tier 2（通用控件+微图表）/ Tier 3（核心外配方包）** 隔离，既保障了企业/AI/IDE/IoT 等全场景覆盖，又维持了 ADR-017 要求的最小核心代码面。

### 6.2 为何不引入第三方图表库（如 `plotters` / `echarts`）
第三方图表 crate 通常带来大量传递依赖、绑定特定像素后端或要求 `std`/字体扫描，会破坏 `forma-render` 的 CPU/GPU 确定性双后端、增加 `wasm32` 包体与编译耗时（违背 ADR-017 与依赖登记纪律）。UI 框架高频使用的微图表（`Sparkline`/`Bar`/`Line`/`Donut`/`Gauge`/`Waveform`）几何计算均在百行级，直接生成 `SceneItem::Path`/`RoundedRect` 可获得最佳体积、高对比度兼容与增量脏矩形性能。

### 6.3 为何优先走 ADR 门控修改 `forma-kernel`
`Role`、`AxStates`、`ColorRole` 与 `Key` 是全仓 L0–L4 及外部 FFI/MCP 的共享契约。绕过内核在 `widgets.rs` 里做临时妥协（如当前 `ProgressBar` 用 `Role::Generic`、`BadgeTone` 硬编码 RGB）只会让无障碍语义债务与主题对比度缺陷向更多组件传染。一次性走完 ADR 评审并同步更新 `parse_role` 与文档常量，是长期成本最低的选择。

### 6.4 如何控制 `widgets/` 可读性与编译耗时
- 先做 **Wave 8A 模块化拆目录**（`widgets.rs` 2,003 LOC → 9 个职责单一子模块），再承接 Wave 8B–8D 增量；
- 测试用例就近模块化，避免每次微调一个控件都触发整个 2,000 行文件的重编译与巨型集成测试耦合；
- 对强业务场景（Tier 3）优先在 `examples/` 或独立配方目录实现，避免膨胀 `forma-rust-dsl` 的默认公共导出面。

### 6.5 关键技术风险与缓解措施

| 风险 | 影响 | 缓解措施 |
| --- | --- | --- |
| Portal 栈与现有 `focus_trap_stack` 状态双源漂移 | `Esc` 或点击外部关闭后焦点丢失或悬空 | 以 `overlay_stack` 为唯一真相源，`focus_trap_stack` 收敛为对其模态子集的投影/内部字段，并统一在 `unmount_subtree` 时联动清理 |
| 拖拽捕获在触摸屏与滚动容器内手势冲突（如 `BottomSheet`/`SwipeActionRow`） | 列表无法滚动或横向滑动误触发 | 明确轴锁定（Axis Lock）与拖拽阈值（Fine 4dp / Coarse 8dp），未越阈值前保持滚动候选，越阈值后锁定单一手势 |
| 变高虚拟化列表（`ChatList`/`LogViewer`）在快速滚动或流式追加时产生跳动 | 视口抖动、底部锚定失效 | 采用“已测行高缓存 + 未测估算 + 锚点行相对视口偏移补偿”机制，禁止直接按全局平均行高覆盖当前锚点 |
| `Role` 扩展触发 `match` 穷尽编译报错与跨端不一致 | `forma-ax`/`forma-runtime-ts`/`forma-cli` 失配 | 在 Wave 8A 单次原子提交中同步更新 `Role::Display`、`is_interactive`、`parse_role`、`forma-ax` 映射与单测，利用 Rust 穷尽检查一次性收口 |
| 百万行 `LogViewer` / 多微图表导致软光栅超帧预算 | 低端设备掉帧 | 依托 Phase R1 局部脏矩形重绘（`submit_frame_damaged`）与 `VirtualWindowState` 视口裁剪，只提交可见窗口的 `SceneItem` |
