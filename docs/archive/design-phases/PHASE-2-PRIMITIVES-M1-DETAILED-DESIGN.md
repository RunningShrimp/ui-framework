# Phase 2 · 语义原语层 M1 实现级详设（forma-design）

> 规范依据:`docs/architecture/platform-design-languages-and-adaptive-architecture.md` §3.2(第一支柱:语义原语层——视觉槽位契约 + 无头行为状态机 + 键盘焦点策略 + AccessKit/MCP 语义描述)、§3.3(DLP 五维契约)、§5.1(EI-01~08 人体工学不变量,消费语义原语的槽位契约)。框架定位:L5 设计系统层,依赖收口 `forma-kernel`(红线 2:design 仅依赖 kernel)。

## 1. 动机与范围

业务代码只写平台无关的语义原语,DLP 在运行时完成皮肤与布局解析。原语层是"意图 SSOT":它不暴露任何平台私有控件,也不退化为无语义画框。若原语层缺失,后续 DLP/四轴自适应/EI 守卫都无宿主。

M1(本里程碑)交付:

1. **原语目录**:四大族、15 个原语种类(枚举),含 `SurfaceRole`/`MaterialTier` 与 AX 角色映射表;
2. **无头行为状态机**(7 个交互原语):`ActionTrigger`、`SelectionControl`、`SegmentedSelection`、`TextField`、`Slider`、`Tabs`、`Overlay`;外加 `TransientFeedback` 轻状态;
3. 每个状态机封装:状态字段、事件驱动转换、边界校验、AX 状态对齐(选中/禁用/展开)。

M1 明确**不**做:DLP 令牌三元组(`Tokens`)、材质配方、弹簧动效表、焦点环绘制、RichEditor/CollectionView/CommandSurface 的完整行为——它们分别落在 DLP-M1、EI-M1、CollectionView-M1。

## 2. 归属与依赖

- 新 crate `crates/forma-design`(L5),`Cargo.toml` 仅依赖 `forma-kernel`(path);
- 零外部依赖;公共 API 全部 `Copy` 枚举或值类型,不返回借用生命周期;
- 错误统一 `forma_kernel::FormaError`(M1 状态机多为无错路径,仅参数越界返回 `FormaError::CapabilityDenied`?否——design 层无扩展上下文,越界用 `Option::None`/饱和,不伪造错误变体)。

## 3. 原语目录(§3.2 表格为唯一真相)

| 族 | 原语种类(`PrimitiveKind`) |
| --- | --- |
| 导航与拓扑 `NavigationAndTopology` | `AppScaffold` / `SplitNavigation` / `DestinationSet` / `CommandSurface` |
| 层级与浮层 `LayeringAndOverlays` | `ModalPresentation` / `AnchoredOverlay` / `TransientFeedback` |
| 交互与表单 `InteractionAndForms` | `ActionTrigger` / `ActionBar` / `SplitAction` / `SelectionControl` / `SegmentedSelection` / `TextField` / `RichEditor` / `CollectionView` |
| 表面材质 `SurfaceMaterials` | `Surface(SurfaceRole)` |

`SurfaceRole`(5):`Canvas` / `Elevated` / `Chrome` / `Transient` / `Scrim`。
`MaterialTier`(4,§3.3 降级阶梯):`Full` → `Balanced` → `Solid` → `HighContrast`;`degrade()` 单步下移,`HighContrast` 为终点。

`ax_role()` 映射(内核 `Role` 17 变体闭集):
- `ActionTrigger` → `Button`；`ActionBar`/`SplitAction` → `Generic` 容器（动作以 `Button` 角色子项表达，E5 实现口径）
- `SelectionControl(Checkbox|Radio|Toggle)` → `Checkbox`/`Radio`/`Switch`;`SegmentedSelection` → `Tab`? 否——分段选择是单选组,选 `Radio`;`Tabs`(DestinationSet)→ `Tab`
- `TextField`/`RichEditor` → `TextInput`
- `Slider` → `Slider`
- `ModalPresentation` → `Dialog`;`AnchoredOverlay` → `Generic`(浮层本身容器,内容自报);`TransientFeedback` → `Generic`
- `AppScaffold`/`SplitNavigation` → `Generic`;`CommandSurface` → `Navigation`;`DestinationSet` → `Navigation`
- `CollectionView` → `List`;`Surface(_)` → `Generic`

焦点策略 `FocusPolicy`:`Focusable`(Button/TextField/Slider/Toggle 类)、`FocusableGroup`(Dialog/Overlay 容器,含焦点陷阱)、`NotFocusable`(Surface/纯布局)。

## 4. 无头状态机契约

所有状态机为**值类型**,`on_event(&mut self, EventType) -> Option<StateChange>` 返回"是否产生可观察变化";AxStates 位由 `ax_flags()` 提供(选中/禁用/展开),与内核 `AxStates` 兼容。

| 原语 | 状态字段 | 转换规则 |
| --- | --- | --- |
| `ActionTriggerState` | `intent`,`phase:Idle/Hovered/Pressed`,`enabled` | PointerDown→Pressed;PointerUp on Pressed→Idle 且 `activate()` 返回 true;hover 派生;disabled 全忽略 |
| `SelectionControlState` | `mode:Single/Multiple`,`selected:BTreeSet<u32>` | `Click`→切换 0 号项?不——切片接口 `toggle(index)`;Single 模式点已选不取消(M3 单选语义);`ax_flags` 出 Checked |
| `SegmentedSelectionState` | `selected: usize`,`count` | `select(i)` 越界饱和;`next()`/`prev()` 循环 |
| `TextFieldState` | `value: String`,`caret: usize`,max_len | `insert(&str)` 光标处插入并推进;`backspace()`;`set_caret` 越界饱和;max_len 截断 |
| `SliderState` | `value: f64`,`min`,`max`,`step` | `increment/decrement` 按步长且夹取 [min,max];`set_value` NaN 拒绝 |
| `TabsState` | `selected: usize`,`count` | `select(i)` 越界饱和;`ax_flags` 出 Selected |
| `OverlayState` | `open: bool`,`focus_return_pending` | `open()` 置位;`dismiss()` 置 open=false 且 pending=true;`take_focus_return()` 取走一次 |
| `TransientFeedbackState` | `visible: bool`,`undo_available: bool` | `show(undo)`/`dismiss()`;3s 计时由宿主负责(M1 纯状态) |

## 5. 测试计划(行为化命名)

目录映射(每族/每原语至少一条)、SurfaceRole/MaterialTier 降级终点、ActionTrigger disabled 无副作用与 press 序列、SelectionControl 单选不可取消、Segmented 越界饱和、TextField 插入/退格/max_len、Slider 步长夹取与 NaN、Tabs 选中标志、Overlay 焦点回交一次性、FocusPolicy 与 is_interactive 一致性。

## 6. 验收门禁

- `cargo fmt --all --check`、`cargo clippy --workspace --all-targets --all-features -- -D warnings`、`cargo test --workspace`、`cargo build -p forma-kernel --no-default-features`;
- podman Linux `rust:1.99-trixie` 交叉验证;
- 提交前 AGENTS.md 登记 `forma-design` 依赖(仅 kernel,红线 2 不新增外部依赖故无需登记表)。
