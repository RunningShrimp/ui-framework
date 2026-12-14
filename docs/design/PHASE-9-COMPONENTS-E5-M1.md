# PHASE-9 · E5 组件层:M1 快捷件全集 + CollectionView 虚拟化

依据:验收计划 FORMAUI-8-PLATFORM-ACCEPTANCE-PLAN.md §7 E5(K6);规范 platform-design-languages-and-adaptive-architecture.md §3.2(15 种 PrimitiveKind,「约 24 个」为约数)+ core-engine §虚拟化(CollectionView 强制虚拟化回收、默认 RepaintBoundary);详设 PHASE-2-PRIMITIVES-M1-DETAILED-DESIGN.md 的 ax 角色映射。

## 交付物

| 文件 | 内容 |
|---|---|
| `crates/forma-rust-dsl/src/primitives.rs` | 12 个新快捷件 + CollectionView 虚拟化 + tests |
| `crates/forma-rust-dsl/src/lib.rs` | `pub mod primitives` + 再导出 + prelude |
| `docs/design/PHASE-9-COMPONENTS-E5-M1.md` | 本文档 |

## 设计决策

1. **纯新增,不动核心**:不改 View 枚举/mount/diff。每个快捷件提供 `to_element() -> Element`,并实现 `impl From<T> for View { View::Element(v.to_element()) }`——`Element::push` 时即展开,复用既有键控差量(M5)与挂载基础设施。这是与 M8(Button/Input/Checkbox/Radio/ScrollView)一致的展开式快捷件形态,只是不再为每个件加 View 变体。
2. **15 种 PrimitiveKind 全覆盖,形态计数 22**:
   - 既有直配(不新建):ActionTrigger→`Button`、TextField→`Input`、SelectionControl→`Checkbox`/`Radio`(已有)+ 新 `Toggle`(Switch 角色)、Surface→`Element::surface(SurfaceRole)`(5 形态)。
   - 新建 12 件(见结构映射)。
   - 计数口径:15 kind 全可实例化;按参数化展开 = 14 直配/新建独立形态 + 3 选控形态(Checkbox/Radio/Toggle)+ 5 Surface 形态 = **22**。规范的「约 24」是约数,本档如实记录 22,不改规范。
3. **CollectionView 虚拟化**:行由 `Box<dyn Fn(usize) -> View>` 生成;`window()` 按 `scroll_offset/row_height` 求可视首行,行数 = `ceil(viewport/row_height) + overscan(默认 2)`,钳制到 `[0, total)`。`to_element()` 只实例化窗口内行:顶部/底部 spacer(`height = 窗外行数 × row_height`)保滚动几何,窗口行按 `row-{i}` 键控(Role::ListItem)。滚动 = 换 `scroll_offset` 后重展开,键控差量自动回收窗外节点——回收证据由测试断言(10_000 行,滚动前后挂载节点数有界且相等)。core-engine 的 RepaintBoundary 要求由挂载层既有 ScrollView/pin 机制承接(本层只产语义树,不新增布局通道)。
4. **零外部依赖**:forma-rust-dsl 现有依赖(kernel/design/engine)不变,不登记新外部依赖。

## 结构映射(ax 角色,承 M1 详设)

| 快捷件 | PrimitiveKind | 展开 |
|---|---|---|
| `AppScaffold` | AppScaffold | Generic 纵排容器(标题区+内容区由调用方 push) |
| `SplitNavigation` | SplitNavigation | Generic 横排容器(primary/detail 槽) |
| `DestinationSet` | DestinationSet | Navigation 纵排,items→Role::Tab 子项(钳制上界 8) |
| `CommandSurface` | CommandSurface | Navigation 容器(命令行/面板槽) |
| `ModalPresentation` | ModalPresentation | Dialog 容器(标题+内容槽) |
| `AnchoredOverlay` | AnchoredOverlay | Generic + `clip()`(锚定弹层槽) |
| `TransientFeedback` | TransientFeedback | Generic 容器 + 文本子项(吐司/提示) |
| `ActionBar` | ActionBar | Generic 横排(动作按钮槽,push Button) |
| `SplitAction` | SplitAction | 横排:主动作 Button + 下拉 Button(▾) |
| `SegmentedSelection` | SegmentedSelection | 横排段元,每段 Role::Radio,选中段带 SELECTED states |
| `RichEditor` | RichEditor | TextInput 多行(height + placeholder 文本子项) |
| `CollectionView` | CollectionView | List + 虚拟化 ListItem 窗口(见决策 3) |

## 验证级别

| 验证 | 级别 | 断言 |
|---|---|---|
| catalog 全量可实例化 | 单测(dsl) | 单测枚举 PrimitiveKind 全部变体→各自 `to_element()` 产非空名+合理 Role |
| CollectionView 虚拟化 | 单测(dsl+engine) | 10_000 行:窗口行数 = 视口/行高 + overscan;滚动后节点数有界且两次滚动相等(回收);键控 `row-{i}` |
| 既有对拍延续 | 单测(dsl) | 令牌/居中/状态机形态与 M8/M11 同源断言 |
| 运行级 | 不在本档 | 挂载/渲染由既有 workspace 测试覆盖;性能门禁等价负载归 E7/E8 |

## 边界与遗留

- DestinationSet 仅强制上界 8 项截断（3 项下界由调用方保证，实现不强制）:落选静默饱和(与 SegmentedSelectionState 的越界饱和纪律一致),`#[must_use]` 语义。
- 计数口径衔接：§3.2 表列 15 个具名原语 ↔ 实现枚举 16 个 kind（SegmentedSelection 在实现中独立成 kind，见 PHASE-2 详设）。
- CollectionView 的行闭包持有 `Box<dyn Fn>`:手写 `Debug`(只打印窗口参数,不打印闭包)。
- CollectionView 滚动条/触摸手势不在本档(手势归 shell/engine 输入层);`scroll_offset` 是受控输入。
- 「约 24」口径差异如实备案于验收计划翻转行。