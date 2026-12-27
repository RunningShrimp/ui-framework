# SPEC-V2-01: 微内核作用域环境、统一事件驱动宿主循环与状态表重构

> **状态**：Draft · **日期**：2026-12-27  
> **代码基线**：`HEAD` `00dd255` + 工作区未提交 Wave 10（`ADR-023`）  
> **所属 Crate**：`forma-kernel`（L0，`no_std + alloc`，0 外依）· `forma-runtime`（L3）· 协作适配 `forma-layout`（L1）/ `forma-design`（L2）/ `forma-ax`（L4）  
> **分层检查**：严格保持 `ADR-018` 11 核心 crate 单向 `L0 → L4` DAG；**0 新增核心 crate、0 新增外部依赖、0 新增 `unsafe`、库代码 0 `unwrap`/`expect`**  
> **关联文档**：[ADR-017](../../adr/ADR-017-CODE-IS-A-LIABILITY.md) · [ADR-018](../../adr/ADR-018-RADICAL-REFACTOR-AND-BOUNDARY-CONSOLIDATION.md) · [ADR-020](../../adr/ADR-020-RENDER-ENGINE-PERFORMANCE-ARCHITECTURE.md) · [ADR-021](../../adr/ADR-021-COMPONENT-ECOSYSTEM-FOUNDATIONS.md) · [ADR-023](../../adr/ADR-023-SIZE-RESPONSIVE-REACTOR-COMPUTE-HIGHLIGHT.md) · [FUTURE-DIRECTION-AND-ROADMAP.md](../../research/FUTURE-DIRECTION-AND-ROADMAP.md)

---

## 1. 现状审计（Grounded Current-State Audit）

以下事实全部核对自当前工作树（`00dd255`）与主仓 Wave 10 未提交文件（`ADR-023`）：

### 1.1 宿主循环与平台呈现断层

| 子系统 | 精确文件与符号定位 | 当前问题 |
| --- | --- | --- |
| 三套竞争宿主模型 | `crates/forma-runtime/src/runtime.rs:51` `ShellRuntime<S: Surface>`（`pump()` / `tick_with_inputs()`）、`crates/forma-runtime/src/platform.rs:248` `AppRunner<H: AppHandler>`、`crates/forma-runtime/src/native/scheduler.rs:27` `native::FrameScheduler` | 各自持有窗口映射与重绘驱动逻辑，互不组合 |
| Wave 10 Reactor 孤岛 | 主仓 `crates/forma-runtime/src/reactor/mod.rs:97` `Reactor<W: ReactorWaiter>`（467 LOC，含 `coalesce.rs` 300、`timer.rs` 365、`waiter.rs` 340；总计 1,472 LOC） | 仅在单元测试内使用，**0 生产调用方** |
| Wave 10 ComputePool 孤岛 | 主仓 `crates/forma-runtime/src/compute.rs:193` `ComputePool`、`compute.rs:321` `ComputeBridge<T>`（682 LOC） | `drain_budgeted` 未接入 `FrameEngine` P0/P1；缺少面向 UI 的声明式异步状态原语 |
| 轮询 + `sleep` 主循环 | `examples/forma-workbench/src/main.rs:303-337`（macOS 2ms）、`:362-396`（Windows 8ms）、`:405-454`（Linux 8ms）；`crates/forma-runtime-ts/examples/window_demo.rs:135`；`examples/android-e2e/src/host.rs:288,308,336` | 依赖 `POLL_INTERVAL`（`forma-platform/src/{macos,win32,linux,ios,android,harmonyos}/surface.rs`）空转唤醒 CPU，无帧预算感知与虚拟时钟等待 |
| `PresentTarget` 强绑 CPU | `crates/forma-runtime/src/present.rs:29` `PresentTarget::present(&mut self, window: WindowId, frame: &PixelBuffer)` | 强制传入 CPU `&PixelBuffer`，在契约层阻断零回读 GPU 交换链直通（`present_frame`） |

### 1.2 作用域上下文、命令系统与响应者链缺失

| 子系统 | 精确文件与符号定位 | 当前问题 |
| --- | --- | --- |
| `Owner` 无环境槽 | `crates/forma-kernel/src/reactive.rs:845` `Owner` / `OwnerCell`（`depth`, `children`, `nodes`, `disposed`） | `Owner::dispose()`（`:998-1025`）可级联释放子作用域与响应槽，但无作用域键值表；`BrandOverlay`/`Density`/`Disabled`/`Locale`/`ResolvedTokenSet` 无法沿组件树隐式响应式传播 |
| 全局静态环境快照 | `crates/forma-kernel/src/extension.rs:640` `AdaptiveEnvironment`；`crates/forma-runtime/src/visual.rs:24` `VisualThemeService::adaptive_env` | 全窗共享单份环境，无法在局部子树覆写 `BrandOverlay`/`Density`/`Disabled`/`Locale` |
| 静态菜单命令树 | `crates/forma-kernel/src/extension.rs:365-425` `CommandItem` / `CommandTree`（`id: String`, `enabled: bool`, `shortcut: Option<String>`） | 缺少强类型 `CommandId`、`RiskTier`、响应式 `enabled: Memo<bool>`、撤销/重做钩子与聚焦响应者链；UI 按钮、全局菜单、快捷键与 `forma-ax` MCP 各自维护动作映射 |
| 无声明式异步原语 | 无 `Resource<T>` / `AsyncBoundary` | `AxStates::BUSY`（`accesskit.rs:199`）已定义，但无原语自动绑定加载态、防竞态 `epoch` 与 `P0/P1` 提交约束 |

### 1.3 `FrameEngine` 侧表碎片化与状态持久化断层

经全仓 grep 核对，`crates/forma-runtime/src/` 内共有 **26 个 `BTreeMap<NodeId, _>`** 侧表（另加 `forma-kernel` 2 个、`forma-layout` 4 个，总计 **32 个**）：

- `scene.rs:19,21`（2 个）：`leaf_texts`、`action_intents`
- `ir.rs:336,341`（2 个）：`reverse_nodes`、`listeners`
- `text_edit.rs:92-110`（10 个）：`selection`、`selection_rects`、`caret`、`caret_rects`、`text_edit_anchor`、`text_history`、`text_redo`、`last_edit`、`composition`、`glyphs`
- `geometry.rs:38`（1 个）：`entries`
- `visual.rs:26-46`（8 个）：`colors`、`color_roles`、`surface_roles`、`surface_materials`、`corner_radii`、`borders`、`shadows`、`custom_paint`（其中后 4 个未计入 `engine.rs:124` `TableCounts`！）
- `motion.rs:284-288`（3 个）：`scroll`、`scroll_inertia`、`fades`
- 外围 L0/L1（6 个）：`forma-kernel/src/accesskit.rs:401`（`entries`）、`events.rs:245`（`node_listeners`）、`forma-layout/src/cache.rs:20-22`（`unrounded`/`final_layout`/`measure`）、`world.rs:22`（`StyleTable`）

同时，`engine.rs:1047` `unmount_subtree` 需手写十余行逐表 `remove_node`；`overlay_stack`（`engine.rs:703`）、`DragSession`（`input.rs:34`）、`IncrementalHighlighter`（`forma-text/src/highlight.rs:82`）与 `VirtualWindowState`（`forma-design/src/state/collections.rs:118`）缺少统一的按 `NodeId` 持久化挂载点，导致 `CodeView`/`LogViewer` 每帧重建状态而失效。

---

## 2. 破坏性变更与删除清单（ADR-017: Code is a Liability）

FormaUI v2 采用**先删重复、再建唯一真相源**策略，明确允许破坏性 API 变更：

| 删除 / 替换目标 | 所在位置 | 替代方案 | ADR-017 理由 |
| --- | --- | --- | --- |
| `ShellRuntime<S>` 独立泵循环 | `crates/forma-runtime/src/runtime.rs` | 并入 `UnifiedHostLoop<S, W>` | 消除三套宿主循环并存与重复的 `windows` 表/IME/AX 推送逻辑 |
| `native::FrameScheduler` | `crates/forma-runtime/src/native/scheduler.rs`（62 LOC） | 删除；由 `UnifiedHostLoop` 取代 | 仅是 `runtime.pump()` 的冗余薄包装，且与 `forma_kernel::FrameScheduler` 同名易混淆 |
| `AppRunner<H>` 独立事件循环抽象 | `crates/forma-runtime/src/platform.rs:248` | 删除或仅保留 `AppHandler` 作为 `UnifiedHostLoop` 的适配 trait | 消除与 `Reactor` 的双重控制权入口 |
| 各端 `POLL_INTERVAL` + `loop { poll(); sleep(...) }` | `forma-platform/src/*/surface.rs`、`examples/forma-workbench/src/main.rs`、`window_demo.rs`、`android-e2e/src/host.rs` | `UnifiedHostLoop::run()`（`CondvarWaiter` / OS wake + `VirtualWaiter` 测试） | 彻底消灭空转轮询与固定 2ms/8ms 唤醒抖动 |
| 静态 `CommandItem` / `CommandTree` 动作模型 | `forma-kernel/src/extension.rs:365-425` | `CommandRegistry` + `CommandSpec` + 只读输出 DTO `CommandTree`（OS 菜单栏快照投影） | 单一命令真相源，消除 UI / 菜单 / 快捷键 / MCP 四处漂移 |
| 26 个 `BTreeMap<NodeId, _>` 侧表 | `forma-runtime/src/{scene,ir,text_edit,geometry,visual,motion}.rs` | `forma_kernel::NodeTable<T>`（代际稠密槽位数组） | O(1) 索引替代 O(log N) 指针追踪，内存局部性提升并统一 `retain`/`remove` |
| `PresentTarget::present(&PixelBuffer)` 唯一必需方法 | `crates/forma-runtime/src/present.rs:29` | `PresentTarget::present_frame(&PresentFrame)`（支持 `SceneDirect` 与 `CpuPixels` 双变体） | 解耦 GPU 交换链零回读直通路径，保留 CPU 回退 |
| `TableCounts` 手写遗漏字段 | `crates/forma-runtime/src/engine.rs:124-179` | 由 `NodeTable<T>::len()` 与 `NodeStateStore::len()` 完整汇总 | 修复 `corner_radii`/`borders`/`shadows`/`custom_paint` 未被原子卸载测试覆盖的盲区 |

---

## 3. 核心架构与精确 API 契约

### 3.1 统一事件驱动宿主循环（`UnifiedHostLoop`）

将 `Reactor`（Wave 10）、`ComputeBridge::drain_budgeted` 与 `FrameEngine` P0–P7 收敛为**唯一事件驱动主循环**，零 `poll() + sleep(...)`。

#### 3.1.1 六阶段 Reactor × P0–P7 帧循环精确接线

```text
Reactor LoopPhase                      FrameEngine P0–P7
─────────────────────────────────      ─────────────────────────────────────────
1. Timers (TimerHeap 最小堆)     ───►  标记动画/防抖/Resource 重试定时器到期
2. PendingAsync (AsyncSignal)   ───►  触发 ComputeBridge 唤醒标记（无锁）
3. IdlePrepare (预算 ≤ 2ms)     ───►  仅在非重帧预算内运行低优预热/微任务
4. PollWait (Condvar/Virtual)   ───►  零自旋阻塞至 min(timer, vsync, async_wake)
5. CheckFrame (EventCoalescer)  ───►  排空合并输入后开启单一 FrameEngine 帧：
                                        ┌─ P0 InputEnvIngestion:
                                        │    (a) 排空 EnvironmentSignal & Surface 事件
                                        │    (b) ComputeBridge::drain_budgeted(budget)
                                        │        仅提交 epoch 匹配结果到 Signal/Resource
                                        │    (c) 经 Scoped Responder Chain + EventBus 派发
                                        ├─ P1 ReactiveFlush:
                                        │    Glitch-Free 冲刷（≤64 轮，闭环回滚）
                                        │    同步 EnvironmentScope & Command enabled Memo
                                        ├─ P2 TreeAdaptiveResolve:
                                        │    校验交互节点 Role + 非空 AccessibleName
                                        │    同步 Resource Pending → AxStates::BUSY
                                        ├─ P3 LayoutTextCoPass:
                                        │    [写守卫开始] 禁写 Signal、禁增删节点
                                        │    run_layout_passes（≤4 轮，迟滞 ±4dp）
                                        ├─ P4 ErgonomicGeometryGuard:
                                        │    构建 GeometryIndex（命中/裁剪/热区守卫）
                                        ├─ P5 IncrementalPaintScene:
                                        │    增量绘制 + Overlay 栈合成
                                        ├─ P6 GpuSubmitHeadless:
                                        │    PresentTarget::present_frame(SceneDirect | CpuPixels)
                                        └─ P7 SemanticSyncTelemetry:
                                             推送 AccessKit v3 / IME CaretRect / Live MCP diff
                                             [写守卫解除]
6. Close (Deferred Close)       ───►  安全回收已关闭窗口、Owner::dispose() 与延迟卸载子树
```

#### 3.1.2 `PresentTarget` 解耦契约（`forma-runtime/src/present.rs`）

```rust
/// 帧提交载荷：解耦 CPU 回读像素与零拷贝 GPU 场景直通（ADR-020 R3）。
pub enum PresentFrame {
    /// 场景直通（GPU 交换链 / `vello_hybrid` / `wgpu` 后端首选，零回读，兼容异步提交队列）。
    SceneDirect {
        scene: alloc::sync::Arc<RecordedSceneFrame>,
        damage: Vec<Rect>,
        viewport: Size<f32>,
        scale_factor: f32,
    },
    /// CPU 光栅像素（Headless / 条带渲染器 / 兼容旧平台后端）。
    CpuPixels {
        pixels: alloc::sync::Arc<PixelBuffer>,
        damage: Vec<Rect>,
    },
}

/// 呈现目标契约：支持直通场景的后端返回 `supports_scene_direct() == true`。
pub trait PresentTarget {
    fn size(&self, window: WindowId) -> Option<Size<f32>>;

    /// 后端是否支持零回读 `SceneDirect` 提交（默认 `false`，走 CPU 光栅回退）。
    fn supports_scene_direct(&self) -> bool {
        false
    }

    /// 统一帧提交入口（取代旧版仅收 `&PixelBuffer` 的 `present`）。
    fn present_frame(
        &mut self,
        window: WindowId,
        frame: PresentFrame,
    ) -> Result<PresentOutcome, FormaError>;
}

#[derive(Copy, Clone, Debug, Eq, PartialEq)]
pub enum PresentOutcome {
    PresentedFull,
    PresentedPartial { rects: u32 },
    SkippedStatic,
}
```

> 说明：`PresentFrame` 仅作为入参短暂借用（不违反公共 API **禁止返回** `<'a>` 借用/迭代器的 Flat Rust 规则）。

#### 3.1.3 `UnifiedHostLoop` Rust API（`forma-runtime/src/host.rs`）

```rust
pub struct HostLoopConfig {
    pub reactor: ReactorConfig,        // frame_budget_ns (默认 8_333_333), idle_budget_ns (默认 2_000_000)
    pub compute_budget_ns: u64,        // P0 单帧 ComputeBridge 提交预算（默认 1_500_000）
    pub vsync_interval_ns: Option<u64>,
}

pub struct HostTickReport {
    pub reactor: ReactorTickStats,
    pub compute_committed: usize,
    pub compute_dropped_stale: usize,
    pub frames_ticked: usize,
    pub exited: bool,
}

pub struct UnifiedHostLoop<S: Surface, W: ReactorWaiter> {
    // 私有字段：surface, reactor, windows (BTreeMap<WindowId, WindowSlot>),
    // compute_pool, compute_drain_hooks, bridge: Option<Arc<dyn OsShellBridge>>,
    // commands: CommandRegistry, clock: VirtualClock
}

impl<S: Surface, W: ReactorWaiter> UnifiedHostLoop<S, W> {
    pub fn new(surface: S, waiter: W, config: HostLoopConfig, clock: VirtualClock) -> Self;

    /// 共享计算线程池句柄，供 `Resource<T>` 提交后台任务。
    pub fn compute_pool(&self) -> Arc<ComputePool>;

    /// 注册类型化 `ComputeBridge<T>` 在 P0 按帧预算排空（返回句柄用于关闭/清理）。
    pub fn register_compute_bridge(&mut self, hook: Box<dyn ComputeDrainHook>) -> BridgeHandle;

    /// 访问统一命令注册表。
    pub fn commands(&self) -> &CommandRegistry;
    pub fn commands_mut(&mut self) -> &mut CommandRegistry;

    /// 绑定窗口、`FrameEngine` 与可选 `PresentTarget`。
    pub fn open_window(&mut self, spec: &WindowSpec) -> Result<WindowId, FormaError>;
    pub fn attach_window(
        &mut self,
        id: WindowId,
        engine: FrameEngine,
        root: NodeId,
        graph: ReactiveGraph,
        target: Box<dyn PresentTarget>,
    ) -> Result<(), FormaError>;

    /// 执行单轮事件驱动循环（确定性：测试中配合 `VirtualWaiter` 零睡眠驱动）。
    pub fn step_once(&mut self) -> Result<HostTickReport, FormaError>;

    /// 生产主循环：零 sleep 空转，直至关窗或错误。
    pub fn run(&mut self) -> Result<(), FormaError>;
}

/// 面向确定性无头测试的虚拟时钟构造函数。
impl<S: Surface> UnifiedHostLoop<S, VirtualWaiter> {
    pub fn headless(surface: S, start_ns: u64, config: HostLoopConfig) -> Self;
    pub fn advance_clock_ns(&mut self, delta_ns: u64) -> Result<HostTickReport, FormaError>;
}
```

**L1 一站式体验 vs 深定制逃生舱**：
- **L1（应用开发者）**：调用 `UnifiedHostLoop::new(surface, CondvarWaiter::new(), HostLoopConfig::default(), clock).run()` 即可自动获得事件合并、定时器、后台计算 P0 提交、IME/AX 推送与零空转睡眠。
- **深定制（引擎/嵌入式/测试）**：注入自定义 `ReactorWaiter`（如 bare-metal WFI 中断唤醒或 `VirtualWaiter`）、自定义 `PresentTarget`（DRM/KMS、Metal 直通、条带渲染器）或逐帧调用 `step_once()` 与宿主自有事件循环协同。

---

### 3.2 作用域环境（`EnvKey<T>` / `EnvironmentScope`）

在 `forma-kernel`（L0，`no_std + alloc`，0 外依）的 `Owner` 上构建强类型、响应式的词法作用域环境，零借用生命周期。

#### 3.2.1 核心类型（`forma-kernel/src/env.rs`）

```rust
/// 强类型环境键：无运行时字符串哈希冲突，支持编译期静态声明。
pub struct EnvKey<T: Clone + PartialEq + 'static> {
    name: &'static str,
    default_fn: fn() -> T,
    _marker: PhantomData<fn() -> T>,
}

impl<T: Clone + PartialEq + 'static> EnvKey<T> {
    pub const fn new(name: &'static str, default_fn: fn() -> T) -> Self {
        Self { name, default_fn, _marker: PhantomData }
    }

    pub const fn name(&self) -> &'static str { self.name }
    pub fn default_value(&self) -> T { (self.default_fn)() }
    pub fn type_id(&self) -> core::any::TypeId { core::any::TypeId::of::<T>() }
}

/// 内部键标识：使用 `(TypeId, &'static str)` 区分同类型不同语义键（如多个 `bool` 键）。
/// 外部不可伪造；支持任意用户自定义 `EnvKey<T>`。
#[derive(Copy, Clone, Debug, Eq, PartialEq, Ord, PartialOrd, Hash)]
pub struct EnvKeyId {
    type_id: core::any::TypeId,
    name: &'static str, // 按值比较，规避跨 codegen unit 指针未合并风险
}

/// 作用域环境句柄（Clone，非 Copy，与 `Owner` 同生命周期语义，符合 ADR-013）。
/// 公共 API 返回 owned 值或 `Signal<T>`/`Memo<T>`，**零 `<'a>` 借用生命周期**。
#[derive(Clone)]
pub struct EnvironmentScope {
    owner: Owner, // 强绑定到 `OwnerCell`；`Owner::dispose()` 自动释放本层全部槽位
}
```

#### 3.2.2 `Owner` 扩展与语义

```rust
impl Owner {
    /// 获取当前 Owner 对应的环境作用域视图（O(1)，无分配）。
    pub fn env(&self) -> EnvironmentScope { EnvironmentScope { owner: self.clone() } }
}

impl EnvironmentScope {
    /// 在本作用域提供/覆写某个 `EnvKey<T>` 的响应式 Signal。
    /// 若本层已存在该键，则返回 `FormaError::InvalidOperation` 或使用 `provide_or_update`。
    pub fn provide<T: Clone + PartialEq + 'static>(
        &self,
        key: &EnvKey<T>,
        initial: T,
    ) -> Result<Signal<T>, FormaError>;

    /// 绑定派生环境值（例如根据父级 `ResolvedTokenSet` 派生 `BrandOverlay`）。
    pub fn provide_derived<T, F>(
        &self,
        key: &EnvKey<T>,
        compute: F,
    ) -> Result<Memo<T>, FormaError>
    where
        T: Clone + PartialEq + 'static,
        F: FnMut(&ReactiveContext) -> Result<T, FormaError> + 'static;

    /// 沿 `OwnerCell` 父链向上解析最近覆写值（无覆写时回落 `key.default_value()`）。
    /// 在 `Memo`/`Effect` 闭包内读取时，自动记录对对应 `Signal`/`Memo` 的依赖边！
    pub fn get<T: Clone + PartialEq + 'static>(
        &self,
        ctx: &ReactiveContext,
        key: &EnvKey<T>,
    ) -> Result<T, FormaError>;

    /// 获取最近祖先作用域的只读句柄（用于调试/检查覆写来源）。
    pub fn lookup_signal<T: Clone + PartialEq + 'static>(
        &self,
        key: &EnvKey<T>,
    ) -> Option<Signal<T>>;

    /// 创建一个隔离的子作用域并立即绑定多项环境覆写。
    pub fn child(&self) -> Result<EnvironmentScope, FormaError>;
}
```

#### 3.2.3 内置标准环境键（零外依、`no_std`）

| 键常量 | 值类型 | 所属 Crate | 作用 |
| --- | --- | --- | --- |
| `ENV_RESOLVED_TOKENS` | `ResolvedTokenSet` | `forma-kernel` | 当前子树生效的 13 角色语义色与描边宽度 |
| `ENV_DISABLED` | `bool` | `forma-kernel` | 级联禁用态（子控件只需读 `ENV_DISABLED`，免层层透传） |
| `ENV_LOCALE` | `alloc::string::String`（默认 `"en-US"`） | `forma-kernel` | 当前 BCP-47 区域标识 |
| `ENV_DENSITY` | `Density`（`Compact \| Comfortable \| Spacious`） | `forma-kernel` | 控件间距与行高密度档位 |
| `ENV_BRAND_OVERLAY` | `BrandOverlay` | `forma-design`（L2） | 品牌覆盖层（强调色/圆角/字体缩放）；避免 L0 依赖 L2 |
| 用户自定义键 | 任意 `T: Clone + PartialEq + 'static` | 应用 / Kit | `static MY_KEY: EnvKey<MyState> = EnvKey::new("app.my_state", MyState::default);` |

#### 3.2.4 复杂度、失效传播与回收契约

- **查找复杂度**：沿 `OwnerCell` 父链线性向上查找，单层为 `BTreeMap<EnvKeyId, EnvSlot>`（`O(log k)`，典型每层 `k ≤ 8`，树深 `d ≤ 16`，总计 `O(d · log k)`）；`provide`/`get` 均为 `O(1)` 额外分配。
- **响应式失效语义**：读取 `env.get(ctx, &KEY)` 实际通过 `ReactiveContext` 订阅提供层的 `Signal<T>` 或 `Memo<T>`；当祖先调用 `sig.set(new_val)` 时，Push-Pull DAG 自动仅标脏**真实读取过该键**的下游 `Memo`/`Effect`，未读取该键的兄弟子树零计算。
- **中间层遮蔽动态变更**：若子层首次 `get` 绑定到祖父层键，当中间父层新建同键覆写时，推荐通过 `provide` 时递增 `OwnerCell::env_epoch: Cell<u64>` 并按子作用域依赖重新绑定，**或规定 `provide` 必须在子树构建前完成**（运行期改值通过 `Signal::set`，结构覆写在挂载期完成）。v2 规范采用**挂载期 `provide` + 运行期 `Signal::set`**，简单可预测且零隐式重绑抖动。
- **清理语义**：`Owner::dispose()` 在回收节点前清空本层 `env_slots`（同时释放其持有的 `Signal`/`Memo` 槽位），此后对已销毁作用域的 `env.get` 一律返回 `Err(FormaError::Disposed)`。

#### 3.2.5 代码示例（Rust + Forma-TS 同构）

```rust
// L1 一站式：子树级联禁用 + 紧凑密度 + 自定义环境键
static TENANT_ID: EnvKey<String> = EnvKey::new("app.tenant", || String::from("default"));

let scope = owner.env().child()?;
let _disabled = scope.provide(&ENV_DISABLED, true)?;
let _density = scope.provide(&ENV_DENSITY, Density::Compact)?;
let tenant = scope.provide(&TENANT_ID, String::from("acme-prod"))?;

// 任意深层后代无需层层传参：
let is_disabled = child_owner.env().get(&ctx, &ENV_DISABLED)?; // true
let current_tenant = child_owner.env().get(&ctx, &TENANT_ID)?; // "acme-prod"
// 运行期动态切换，自动精准标脏订阅者：
tenant.set(String::from("acme-staging"))?;
```

```ts
// Forma-TS 同构镜像（由 Rust Schema 自动生成绑定，ADR-019）
const TenantKey = defineEnvKey<string>("app.tenant", () => "default");

export function SettingsPanel() {
  return (
    <EnvironmentProvider provide={[
      [ENV_DENSITY, "compact"],
      [TenantKey, tenantSignal],
    ]}>
      <DangerZone /> {/* 自动继承密度与 tenant */}
    </EnvironmentProvider>
  );
}
```

---

### 3.3 统一 `CommandRegistry` 与作用域响应者链

建立全框架**唯一命令真相源**：按钮、原生菜单栏、`CommandPalette`、键盘快捷键与 `forma-ax` Live MCP 全部消费同一个 `CommandRegistry`。

#### 3.3.1 核心契约（`forma-kernel/src/command.rs`）

```rust
/// 稳定强类型命令标识（`Copy` 值句柄，对齐 `FUIC` v2 与 `FfiActionHandler::on_command(u64)`）。
#[derive(Copy, Clone, Debug, Eq, PartialEq, Ord, PartialOrd, Hash)]
pub struct CommandId(pub u64);

impl CommandId {
    /// 由稳定语义名确定性派生（FNV-1a 64-bit，零堆分配，可用于 `const` 常量）。
    #[must_use]
    pub const fn from_name(name: &str) -> Self {
        let bytes = name.as_bytes();
        let mut hash: u64 = 0xcbf2_9ce4_8422_2325;
        let mut i = 0;
        while i < bytes.len() {
            hash ^= bytes[i] as u64;
            hash = hash.wrapping_mul(0x0000_0100_0000_01b3);
            i += 1;
        }
        Self(hash)
    }

    #[must_use]
    pub const fn raw(self) -> u64 {
        self.0
    }
}

/// 快捷键绑定（跨平台语义化，平台层将 `Primary` 映射为 macOS `Cmd` / Win+Linux `Ctrl`）。
#[derive(Copy, Clone, Debug, Eq, PartialEq, Hash)]
pub struct KeyChord {
    pub primary: bool,
    pub shift: bool,
    pub alt: bool,
    pub key: Key,
}

/// 单条命令规格（单一真相源，投影至 UI、OS 菜单、CommandPalette 与 MCP）。
pub struct CommandSpec {
    pub id: CommandId,
    pub name: alloc::string::String,
    pub title: alloc::string::String,
    pub description: alloc::string::String,
    pub input_schema: Option<alloc::string::String>,
    pub category: Option<alloc::string::String>,
    pub shortcut: Option<KeyChord>,
    /// 与 `forma-ax` / HITL 审批盾同源：`Destructive` 强制人类独占审批证明。
    pub risk_tier: RiskTier,
    /// 响应式启用态；为 `None` 时恒为 `true`。
    pub enabled: Option<Memo<bool>>,
    /// 人类可读的禁用原因（供 UI Tooltip 与 MCP 诊断返回）。
    pub disabled_reason: Option<Memo<Option<alloc::string::String>>>,
    /// 是否可撤销/重做。
    pub supports_undo: bool,
}

/// 执行上下文：明确区分输入来源（EI-07 防护）与可选 HITL 审批证明。
pub struct CommandContext {
    pub source: InputSource,
    pub approval: Option<HitlApprovalProof>,
    pub payload: PayloadValue,
    pub target_node: Option<NodeId>,
}

/// 命令执行器与可选撤销/重做钩子。
pub trait CommandHandler: 'static {
    fn execute(&mut self, ctx: &CommandContext) -> Result<CommandOutcome, FormaError>;
    fn undo(&mut self) -> Result<(), FormaError> { Err(FormaError::InvalidOperation { reason: "undo not supported".into() }) }
    fn redo(&mut self) -> Result<(), FormaError> { Err(FormaError::InvalidOperation { reason: "redo not supported".into() }) }
}

pub enum CommandOutcome {
    Done(PayloadValue),
    /// 标记本次调用已压入撤销栈（由 Registry 自动记录）。
    DoneUndoable(PayloadValue),
}

/// 统一命令注册表（Single Source of Truth）。
pub struct CommandRegistry { /* BTreeMap<CommandId, CommandEntry>, undo_stack, redo_stack */ }

impl CommandRegistry {
    pub fn register(
        &mut self,
        spec: CommandSpec,
        handler: impl CommandHandler,
    ) -> Result<(), FormaError>;
    pub fn unregister(&mut self, id: &CommandId) -> bool;

    /// 评估当前是否可执行（拉取 `enabled: Memo<bool>`）。
    pub fn is_enabled(&self, id: &CommandId, ctx: &ReactiveContext) -> Result<bool, FormaError>;

    /// 执行命令：统一强制校验 `require_hitl_approval(spec.risk_tier, ...)` 与 `enabled`。
    pub fn invoke(
        &mut self,
        id: &CommandId,
        rctx: &ReactiveContext,
        cmd_ctx: CommandContext,
    ) -> Result<PayloadValue, FormaError>;

    pub fn undo(&mut self) -> Result<bool, FormaError>;
    pub fn redo(&mut self) -> Result<bool, FormaError>;

    /// 按快捷键查找命中命令（结合作用域响应者链仲裁）。
    pub fn match_shortcut(&self, chord: KeyChord) -> Vec<CommandId>;

    /// 投影：OS 菜单栏快照（替换旧静态 `CommandTree`）。
    pub fn project_menu_tree(&self, root_label: &str, ctx: &ReactiveContext) -> CommandTree;
    /// 投影：CommandPalette 搜索列表。
    pub fn project_palette(&self, query: &str, ctx: &ReactiveContext) -> Vec<CommandSummary>;
    /// 投影：forma-ax MCP `AgentToolSpec` 目录（零重复声明）。
    pub fn project_agent_tools(&self) -> Vec<AgentToolSpec>;
}
```

#### 3.3.2 作用域响应者链（Scoped Responder Chain，`forma-runtime`）

```text
焦点节点 (focus) → parent → ... → 当前 Overlay 栈顶 → Window Root → Global Registry
```

- 节点可通过 `FrameEngine::bind_command_handler(node, cmd_id, handler_id)` 挂接局部响应者（随 `unmount_subtree(node)` 自动卸载）。
- 当 `KeyChord` 或 `CommandId` 触发时，从当前 `focus` 沿保留树祖先链向上查找**首个**能处理且 `enabled == true` 的响应者；若为 `Modal` 浮层，响应链在浮层根截断（不穿透到底层窗口）。
- `Destructive` 命令无论经由快捷键、UI 按钮、CommandPalette 还是 `forma-ax` MCP 触发，一律经过 `require_hitl_approval()`（EI-07）；键盘默认 Enter/Space 仍被内核阻止触发破坏性动作。

---

### 3.4 声明式 `Resource<T>` 与 `AsyncBoundary`

建立在 Wave 10 `ComputePool` / `ComputeBridge` 之上的 UI 异步数据原语（`forma-runtime/src/resource.rs`），严守「**后台线程仅算纯数据，UI 线程仅在 P0/P1 提交**」。

#### 3.4.1 核心类型与状态机

```rust
/// 声明式异步资源五态模型。
#[derive(Clone, Debug, PartialEq)]
pub enum ResourceState<T> {
    /// 尚未触发首次加载。
    Idle,
    /// 首次加载进行中（无旧值）；自动向关联节点写入 `AxStates::BUSY`。
    Pending { progress: Option<u8>, message: Option<String> },
    /// 数据已就绪且新鲜。
    Ready(T),
    /// 持有旧值且后台正在刷新（避免界面闪烁）；仍置位 `AxStates::BUSY`。
    Stale(T),
    /// 最近一次请求失败（保留可选旧值以便降级展示或重试）。
    Error { error: FormaError, last_value: Option<T>, attempt: u32 },
}

/// 可配置重试策略。
#[derive(Copy, Clone, Debug, Eq, PartialEq)]
pub struct RetryPolicy {
    pub max_attempts: u32,
    pub backoff_ms: u64,
}

/// 声明式异步资源句柄（Clone，非 Copy；绑定 `Owner` 自动取消在途任务）。
pub struct Resource<T: Clone + PartialEq + Send + 'static> {
    // 内部持 Signal<ResourceState<T>>, epoch 计数器, CancellationToken,
    // 绑定 NodeId 列表（自动同步 `AxStates::BUSY`）, ComputePool 引用
}

impl<T: Clone + PartialEq + Send + 'static> Resource<T> {
    /// 读取响应式状态（在 Memo/Effect 内自动建依赖边）。
    pub fn state(&self, ctx: &ReactiveContext) -> Result<ResourceState<T>, FormaError>;

    /// 显式刷新：递增 `epoch`、取消旧在途任务；若已有 `Ready(v)` 则先转 `Stale(v)`。
    pub fn refetch(&self, priority: TaskPriority) -> Result<JobHandle, FormaError>;

    /// 标脏并按需触发刷新。
    pub fn invalidate(&self) -> Result<(), FormaError>;

    /// 取消当前在途任务（不改变已有 `Ready` 数据）。
    pub fn cancel(&self);

    /// 乐观更新：返回回滚令牌，若后续后台请求失败则自动恢复旧值。
    pub fn optimistic_update(&self, next: T) -> Result<OptimisticRollback<T>, FormaError>;

    /// 手动重试（受 `RetryPolicy` 约束）。
    pub fn retry(&self) -> Result<JobHandle, FormaError>;
}

/// 异步边界描述：声明 Loading / Error / Stale 降级行为与自动 `AxStates::BUSY` 绑定节点。
pub struct AsyncBoundarySpec {
    pub host_node: NodeId,
    /// 为 `true` 时，在 `Pending | Stale` 状态自动置位 `host_node` 的 `AxStates::BUSY`。
    pub auto_busy_ax: bool,
    pub retry_policy: RetryPolicy,
}
```

#### 3.4.2 严格防竞态与 P0/P1 提交保证

1. 每次 `refetch()` 单调递增 `epoch`，立即调用旧任务的 `CancellationToken::cancel()`。
2. 后台工作线程绝不接触 `ReactiveGraph`、`NodeArena` 或 `FrameEngine`；结果封装为 `ComputeEvent<Result<T, FormaError>>` 推入 `ComputeBridge`，通过 `AsyncSignal` 唤醒 `UnifiedHostLoop`。
3. `UnifiedHostLoop` **仅在 P0 阶段**调用 `drain_budgeted`；若 `event.epoch < resource.current_epoch`，直接丢弃并计入 `compute_dropped_stale`。
4. P2 阶段检查关联 `AsyncBoundary` 节点：当状态处于 `Pending | Stale` 时置位 `AxStates::BUSY`，进入 `Ready | Idle | Error` 时清除，并标记 `DirtyFlags::SEMANTICS`。
5. `Owner::dispose()` 自动取消该作用域创建的所有 `Resource<T>` 的在途任务并摘除 `ComputeDrainHook`。

---

### 3.5 `FrameEngine` 瘦身与 `NodeTable<T>` / `NodeStateStore`

#### 3.5.1 `NodeTable<T>` 代际稠密槽位数组（`forma-kernel/src/table.rs`）

零外部依赖、`no_std + alloc`，替代全仓 **26 个 `BTreeMap<NodeId, _>`**（及 L0/L1 另外 6 个）：

```rust
/// 与 `NodeId` 同域的代际稠密二次表（O(1) get/insert/remove，零指针追踪）。
pub struct NodeTable<T> {
    slots: Vec<Option<(u32, T)>>, // 下标 = NodeId.index，元组首项 = generation
    len: usize,
}

impl<T> NodeTable<T> {
    #[must_use] pub const fn new() -> Self;
    #[must_use] pub fn with_capacity(cap: usize) -> Self;
    #[must_use] pub fn len(&self) -> usize;
    #[must_use] pub fn is_empty(&self) -> bool;

    /// O(1) 读取；generation 不匹配自动返回 `None`（防御陈旧句柄）。
    #[must_use] pub fn get(&self, id: NodeId) -> Option<&T>;
    #[must_use] pub fn get_mut(&mut self, id: NodeId) -> Option<&mut T>;

    /// 插入或覆写（同 slot 若为旧代际则视为替换并保持 len 准确）。
    pub fn insert(&mut self, id: NodeId, value: T) -> Option<T>;

    /// 仅当 generation 匹配时移除；不匹配时返回 `None`（绝不误删复用槽位新节点）。
    pub fn remove(&mut self, id: NodeId) -> Option<T>;

    pub fn clear(&mut self);
    pub fn retain(&mut self, f: impl FnMut(NodeId, &mut T) -> bool);
}
```

#### 3.5.2 类型化持久化节点状态存储（`NodeStateStore`，`forma-runtime/src/state_store.rs`）

在不破坏 `ADR-018`（`forma-runtime` 不依赖 `forma-design`）的前提下，为组件与引擎提供统一的按 `NodeId` 持久化钩子，**彻底根除 `CodeView`/`LogViewer` 每帧重建状态**：

```rust
/// 强类型节点持久化状态键（归属 L0 `forma-kernel::table`，供 L1/L2/L3 零反向依赖声明静态键）。
pub struct NodeStateKey<T: 'static> {
    name: &'static str,
    _marker: core::marker::PhantomData<fn() -> T>,
}

impl<T: 'static> NodeStateKey<T> {
    pub const fn new(name: &'static str) -> Self {
        Self {
            name,
            _marker: core::marker::PhantomData,
        }
    }
}

/// 运行时统一节点状态存储（L3 `forma-runtime/src/state_store.rs`）：
/// 底层为 `BTreeMap<TypeId, Box<dyn AnyNodeTable>>`，每个类型槽内部是 O(1) 的 `NodeTable<T>`。
pub struct NodeStateStore { /* ... */ }

impl NodeStateStore {
    pub fn get_or_insert_with<T: 'static>(
        &mut self,
        node: NodeId,
        key: &NodeStateKey<T>,
        init: impl FnOnce() -> T,
    ) -> &mut T;

    pub fn get<T: 'static>(&self, node: NodeId, key: &NodeStateKey<T>) -> Option<&T>;
    pub fn get_mut<T: 'static>(&mut self, node: NodeId, key: &NodeStateKey<T>) -> Option<&mut T>;
    pub fn remove<T: 'static>(&mut self, node: NodeId, key: &NodeStateKey<T>) -> Option<T>;

    /// 由 `FrameEngine::unmount_subtree` 原子调用：回收该节点在所有已注册类型表中的状态。
    pub fn remove_all_for_node(&mut self, node: NodeId);

    /// 返回全部持久化条目总数（并入 `TableCounts::state_store_entries`）。
    pub fn total_entries(&self) -> usize;
}
```

**四大核心消费者标准接线**：
1. **`overlay_stack`**（`forma-runtime`）：保留 `Vec<OverlayEntry>` 有序栈用于 z-order，将浮层元数据/返回焦点移入 `NodeStateStore`，`unmount_subtree` 同步弹出并释放。
2. **`DragSession`**（`forma-runtime`）：迁移为 `NodeStateKey<DragSession>` + 活跃指针槽，节点卸载即刻清除悬挂拖拽。
3. **`IncrementalHighlighter`**（`forma-text` / `forma-rust-dsl`）：`static HIGHLIGHTER_STATE: NodeStateKey<IncrementalHighlighter>`，彻底修复 `crates/forma-rust-dsl/src/widgets/text_code.rs:283-284` 每次 `to_element()` 新建实例导致 O(1) 增量缓存失效的 bug。
4. **`VirtualWindowState`**（`forma-design` / `forma-rust-dsl`）：`static VIRTUAL_WINDOW_STATE: NodeStateKey<VirtualWindowState>`，使 `LogViewer`/`DataTable` 跨帧保留滚动窗口状态。

> [!IMPORTANT]
> 因 `NodeStateKey<T>` 是零外依泛型键，`forma-design`、`forma-text`、`forma-rust-dsl` 可各自声明静态键，而 `forma-runtime` **无需增加任何向 L2 的非法依赖**。

---

## 4. 规范性要求（Normative Requirements）

使用 RFC 2119 关键词（`MUST` / `MUST NOT` / `SHOULD`）：

- **SPEC-V2-01-R1（单一宿主循环）**：生产与示例宿主 **MUST** 使用 `UnifiedHostLoop<S, W>` 驱动事件与帧循环；库与官方示例 **MUST NOT** 新增 `loop { poll(); thread::sleep(...); }` 轮询循环。
- **SPEC-V2-01-R2（P0/P1 提交隔离）**：所有 `ComputeBridge` 与 `Resource<T>` 后台结果 **MUST** 仅在帧相位 `P0` 或 `P1`（`P3` 写守卫开启前）提交至 `ReactiveGraph` / `NodeArena`；工作线程 **MUST NOT** 直接持有或修改 `FrameEngine`、`Signal` 或 `NodeArena`。
- **SPEC-V2-01-R3（确定性虚拟时钟）**：`UnifiedHostLoop` **MUST** 支持 `VirtualWaiter` 与 `VirtualClock` 注入，确保在无显示设备 Linux/macOS 容器内运行相同输入与时钟序列产出逐位一致的 `HostTickReport` 与 `TickReport`。
- **SPEC-V2-01-R4（PresentTarget 解耦）**：`PresentTarget` **MUST** 通过 `PresentFrame` 区分 `SceneDirect` 与 `CpuPixels`；未覆盖 `supports_scene_direct()` 的后端 **MUST** 安全回退至 `CpuPixels`。
- **SPEC-V2-01-R5（作用域环境无借用与生命周期）**：`EnvKey<T>` 与 `EnvironmentScope` **MUST** 置于 `forma-kernel`（`no_std + alloc`、0 外依），公共 API **MUST NOT** 返回 `<'a>` 借用或借用迭代器；`Owner::dispose()` **MUST** 回收其名下全部环境槽位且旧句柄读取返回 `Err(FormaError::Disposed)`。
- **SPEC-V2-01-R6（统一命令真相源与 EI-07）**：UI 控件、全局菜单栏、`CommandPalette`、快捷键路由与 `forma-ax` MCP **MUST** 从同一 `CommandRegistry` 投影；`RiskTier::Destructive` 命令 **MUST** 强制通过 `require_hitl_approval()`，`InputSource::Agent` 缺失有效证明时 **MUST** 返回 `Err(FormaError::HitlApprovalRequired)`。
- **SPEC-V2-01-R7（异步防竞态与无障碍忙态）**：`Resource<T>` 的每次 `refetch()` **MUST** 递增 `epoch` 并取消旧在途任务；过期 `epoch` 结果 **MUST** 被丢弃而不得覆盖新状态。关联 `AsyncBoundary` 在 `Pending | Stale` 状态时 **MUST** 自动置位 `AxStates::BUSY` 并在退出忙态时清除。
- **SPEC-V2-01-R8（代际稠密表与原子卸载）**：`FrameEngine` 及其子系统 **MUST** 用 `NodeTable<T>` 替换全部 26 个 `BTreeMap<NodeId, _>`；`NodeTable::remove(stale_id)` **MUST NOT** 误删复用同一槽位的新代际节点；`unmount_subtree(root)` **MUST** 同时清空 `NodeTable<T>` 与 `NodeStateStore` 中该子树全部节点的条目（`TableCounts` 全部归零）。
- **SPEC-V2-01-R9（帧循环红线）**：本规范所有改动 **MUST** 保持 `MAX_REACTIVE_DEPTH=64`、`MAX_LAYOUT_PASSES=4`、`LAYOUT_HYSTERESIS_DP=4.0`、`P3..=P7` 禁写 Signal 与禁增删节点，且交互节点强制携带 `Role` + 非空 `AccessibleName`。
- **SPEC-V2-01-R10（零新增外依与零 unsafe）**：本规范实施 **MUST NOT** 新增外部 crate 依赖，**MUST NOT** 在 `forma-kernel` / `forma-runtime` 引入 `unsafe` 或库代码 `unwrap`/`expect`。

---

## 5. 可证伪验收标准（Falsifiable Acceptance Criteria）

| 编号 | 测试名称（行为化） | 输入 / 场景 | 预期输出 |
| --- | --- | --- | --- |
| **SPEC-V2-01-AC1** | `unified_host_loop_runs_reactor_and_drains_compute_in_p0` | 用 `VirtualWaiter::new(0)` 驱动 `UnifiedHostLoop`，向 `ComputePool` 提交 3 项结果并在 `run_once` 推进时钟 | `HostTickReport.compute_committed == 3`，全部状态变更发生在 P0/P1（写守卫开启前），无 `GuardViolation`，全程 0 次 `thread::sleep` |
| **SPEC-V2-01-AC2** | `present_target_accepts_scene_direct_without_pixel_readback` | 实现 `supports_scene_direct() == true` 的 mock `PresentTarget` 并执行 1 帧 `tick` | `present_frame` 收到 `PresentFrame::SceneDirect`，`RenderBackend::readback_rgba` 调用次数 == `0` |
| **SPEC-V2-01-AC3** | `env_scope_propagates_reactively_and_disposes_cleanly` | 根 `Owner` 提供 `ENV_DENSITY=Comfortable`，子 `Owner` 覆写 `Compact` 并创建自定义 `EnvKey<String>`；修改根键、再 `child.dispose()` | 仅读取根键的节点重算；子子树读到 `Compact`；`dispose()` 后读取子键返回 `Err(FormaError::Disposed)` |
| **SPEC-V2-01-AC4** | `command_registry_projects_single_source_and_blocks_destructive_agent` | 注册 1 个 `ReversibleMutation` 命令（带 `enabled: Memo<bool>`）和 1 个 `Destructive` 命令 | `project_menu_tree`、`project_palette`、`project_agent_tools` 返回一致 id/title；`enabled` 切换后实时反映；`Agent` 无证明调用 `Destructive` 返回 `Err(FormaError::HitlApprovalRequired)` |
| **SPEC-V2-01-AC5** | `scoped_responder_respects_modal_trap_and_unmount` | 根与 Modal 节点均绑定同一 `CommandId`，Modal 活跃时派发 `KeyChord`；随后 `unmount_subtree(modal)` 再派发 | Modal 活跃时由 Modal 处理（不穿透至根）；卸载后回退至根处理，无陈旧句柄错误 |
| **SPEC-V2-01-AC6** | `resource_drops_stale_epoch_and_toggles_ax_busy` | 连续两次 `refetch()`，手动先完成 epoch=1 再完成 epoch=2 | 状态序列为 `Idle → Pending (AxStates::BUSY 置位) → Ready(v2) (BUSY 清除)`，`compute_dropped_stale == 1`，`v1` 永不闪回覆盖 `v2` |
| **SPEC-V2-01-AC7** | `node_table_rejects_stale_generation_and_unmount_clears_all` | 创建节点挂载 `styles`/`colors`/`corner_radii`/`shadows`/`custom_paint`/`NodeStateStore`（含 `IncrementalHighlighter` 与 `VirtualWindowState`），再 `unmount_subtree` 并复用槽位 | 旧句柄 `get`/`remove` 全返回 `None`；`table_counts()` 全部字段与 `state_store_entries` 均为 `0` |
| **SPEC-V2-01-AC8** | `no_std_kernel_and_arch_lint_stay_green` | 执行 `cargo build -p forma-kernel --no-default-features && cargo run -q -p forma-cli -- arch-lint` | 均退出码 0；11 核心 crate、0 未登记外依、0 非法跨层依赖 |

---

## 6. L0–L4 分层与依赖校验表

| 层级 | Crate | 本规范新增 / 修改模块 | 依赖变更 | `no_std` |
| --- | --- | --- | --- | --- |
| **L0** | `forma-kernel` | 新增 `table.rs`（`NodeTable<T>`）、`env.rs`（`EnvKey<T>`, `EnvironmentScope`, 内置标准键）、`command.rs`（`CommandId`, `CommandSpec`, `CommandRegistry`, `KeyChord`）；`OwnerCell` 挂载 `env_slots` | **无**（保持 0 外依） | 是（`core + alloc`） |
| **L1** | `forma-layout` | 将 `StyleTable` / `LayoutCacheTable` 迁移为 `forma_kernel::NodeTable<T>` | **无**（仅依 `forma-kernel`） | 是 |
| **L1** | `forma-text` / `forma-render` | 不变；`IncrementalHighlighter` 仅作为泛型类型存入 `NodeStateStore` | **无** | 保持现状 |
| **L2** | `forma-design` | 可选声明 `ENV_BRAND_OVERLAY: EnvKey<BrandOverlay>`、`VIRTUAL_WINDOW_STATE: NodeStateKey<VirtualWindowState>` | **无**（仅依 `forma-kernel`，0 外依） | 是 |
| **L3** | `forma-runtime` | 新增 `host.rs`（`UnifiedHostLoop`）、`resource.rs`（`Resource<T>`, `ResourceState<T>`, `AsyncBoundary`）、`state_store.rs`（`NodeStateStore`；键 `NodeStateKey<T>` 归属 L0 `forma-kernel::table`）；更新 `present.rs`（`PresentFrame`）；合并 Wave 10 `reactor/` 与 `compute.rs`；迁移 26 个 `BTreeMap<NodeId, _>` 至 `NodeTable<T>` | **无**（仅依 `kernel+layout+text`） | 否（`std`） |
| **L3** | `forma-platform` | 删除轮询常量 `POLL_INTERVAL` 强制路径，提供 OS `ReactorWaker` 适配器与 `PresentTarget::present_frame` 实现 | **无** | 否 |
| **L3** | `forma-rust-dsl` / `forma-runtime-ts` | 消费 `EnvironmentScope`、`CommandRegistry`、`Resource<T>`、`NodeStateKey<T>` | **无** | 否 |
| **L4** | `forma-ax` / `forma-cli` | `forma-ax` 从 `CommandRegistry::project_agent_tools()` 投影 Live MCP 工具，消除硬编码动作表 | **无** | 否 |

---

## 7. 跨规范接口契约（导出给 `SPEC-V2-02`..`05`）

| 导出符号 | 所属 Crate | 稳定签名 / 语义 | 消费规范 |
| --- | --- | --- | --- |
| `NodeTable<T>` | `forma-kernel` | 代际稠密 O(1) 二次表，`no_std + alloc` | `SPEC-V2-02`（渲染/布局）、`SPEC-V2-03` |
| `EnvKey<T>` / `EnvKeyId` | `forma-kernel` | 编译期类型安全环境键 | `SPEC-V2-02`、`SPEC-V2-03`（DSL/主题）、`SPEC-V2-04` |
| `EnvironmentScope` | `forma-kernel` | `Owner::env()` 返回的响应式作用域句柄（`Clone`，无 `<'a>`） | `SPEC-V2-03`、`SPEC-V2-04` |
| `ENV_RESOLVED_TOKENS` / `ENV_DISABLED` / `ENV_LOCALE` / `ENV_DENSITY` | `forma-kernel` | 标准内置环境键 | `SPEC-V2-03`（设计系统）、`SPEC-V2-04`（组件） |
| `CommandId` / `KeyChord` / `CommandSpec` / `CommandHandler` / `CommandContext` / `CommandOutcome` / `CommandRegistry` | `forma-kernel` | 统一命令注册表与 `project_menu_tree` / `project_palette` / `project_agent_tools` 投影 | `SPEC-V2-03`（OS 菜单/Palette）、`SPEC-V2-04`、`SPEC-V2-05`（`forma-ax` Live MCP） |
| `Resource<T>` / `ResourceState<T>` / `RetryPolicy` / `AsyncBoundarySpec` | `forma-runtime` | 基于 `ComputePool` 的五态防竞态异步原语（自动 `AxStates::BUSY`） | `SPEC-V2-03`（DSL `create_resource`）、`SPEC-V2-04` |
| `NodeStateKey<T>` / `NodeStateStore` | `NodeStateKey<T>` in `forma-kernel::table` (L0, ~20 LOC, `no_std + alloc`); `NodeStateStore` in `forma-runtime::state_store` (L3) | 跨 crate 强类型节点状态持久化键与统一卸载存储；键控列表重排由 `UiCommandExecutorV2` 保留原 `NodeId`，因此统一以 `NodeId` 索引 | `SPEC-V2-02`（Highlighter）、`SPEC-V2-03`（`Controllable<T>` / `VirtualWindowState`）、`SPEC-V2-04`（`DragSession`） |
| `UnifiedHostLoop<S, W>` / `HostLoopConfig` / `HostTickReport` / `PresentFrame` / `PresentTarget` / `PresentOutcome` | `forma-runtime` | 唯一事件驱动宿主循环与场景直通呈现契约（`PresentFrame::SceneDirect(Arc<RecordedSceneFrame>)` 支持异步 GPU 提交队列） | `SPEC-V2-02`（GPU 直通）、`SPEC-V2-05`（`forma attach` Live MCP） |

---

## 8. 变更前/后 LOC 与复杂度估算

| 模块 | 当前非测试 LOC（核对值） | v2 目标非测试 LOC | 净变化 | 说明 |
| --- | ---: | ---: | ---: | --- |
| `forma-kernel`（新增 `table`/`env`/`command` + 删旧静态冗余） | 4,648 | ~5,150 | +500 | 零外依 `no_std` 基础设施，支撑 L1–L4 |
| `forma-runtime/src/runtime.rs` + `platform.rs` + `native/scheduler.rs` | ~2,760 | ~1,350 | **−1,410** | 删除三套竞争宿主循环与重复样板 |
| `forma-runtime/src/host.rs`（合并 `reactor/` + `compute` 接线） | 2,154（未接线孤岛） | ~1,900 | **−250** | 消除孤岛并统一调度 |
| `forma-runtime/src/resource.rs` + `state_store.rs` | 0 | ~520 | +520 | `Resource<T>` + `NodeStateStore` |
| `forma-runtime/src/{scene,visual,text_edit,motion,geometry,ir}.rs`（侧表迁移） | ~1,800 | ~1,350 | **−450** | 26 个 `BTreeMap` 收敛至 `NodeTable<T>` |
| 各端与示例轮询循环（`forma-workbench`/`window_demo`/`android-e2e`） | ~450 | ~90 | **−360** | 移除 `POLL_INTERVAL` + `sleep` 样板 |
| **合计净变化** | — | — | **≈ −1,450 LOC** | 符合 ADR-017 净瘦身方向，同时消灭 3 个重大代码孤岛 |

### 已收敛的跨规范对齐决议（SSOT）

1. **`NodeStateKey<T>` 归属（`SPEC-V2-01` × `03`）**：**已定案**——`NodeStateKey<T>`（~20 LOC 零外依结构体）下沉至 `forma-kernel::table`（L0），`forma-design`（L2）可直接声明 `VIRTUAL_WINDOW_STATE`；`NodeStateStore` 保留在 `forma-runtime`（L3）。
2. **`forma-ax` Live MCP 挂载协议（`SPEC-V2-01` × `05`）**：**已定案**——`LiveAx` 通过 `Reactor::create_async_signal` + 有界命令通道向 P0 注入 `InputSource::Agent` 命令并唤醒主循环，不持有跨帧 `AxContext<'a>` 借用、不阻塞 `CondvarWaiter`。
3. **GPU `PresentFrame::SceneDirect` 所有权（`SPEC-V2-01` × `02`）**：**已定案**——统一使用 `PresentFrame::SceneDirect(Arc<RecordedSceneFrame>)`，兼容 `vello_hybrid` / `wgpu` 异步管线提交且零借用生命周期泄漏。
4. **`forma-kernel` 内 `CommandItem`/`CommandTree` 过渡**：**已定案**——保留为 `CommandRegistry::project_menu_tree()` 的**只读输出 DTO**，供 macOS `NSMenu` 等宿主消费，禁止业务层手工构造。
5. **移动端/Web `UnifiedHostLoop` 驱动模式**：**已定案**——Web `requestAnimationFrame` 与 iOS/Android 推送回调直接调用 `UnifiedHostLoop::step_once()`，不进入阻塞式 `run()`。
