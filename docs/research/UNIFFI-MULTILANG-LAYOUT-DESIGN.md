# UniFFI 统一多语言 API 与跨语言布局引擎设计研究

> **状态**：设计研究（Wave 7A-1，配套 [ADR-019](../adr/ADR-019-UNIFFI-UNIFIED-MULTILANG-API.md)） · **日期**：2026-12-27  
> **范围**：外部边界包 `bindings/forma-uniffi/`（不改 `crates/` 下 11 个核心 crate 拓扑，严格遵循 [ADR-018](../adr/ADR-018-RADICAL-REFACTOR-AND-BOUNDARY-CONSOLIDATION.md)）  
> **真源对齐**：`forma-kernel`、`forma-layout`（`taffy 0.9.2`）、`forma-text`（`parley 0.14.0`）、`forma-render`、`forma-design`、`forma-runtime`（`FUIC` v1）、`forma-rust-dsl`、`forma-ax`、`forma-cli/src/arch_lint.rs`。

---

## 1. 执行摘要与设计目标

FormaUI 已通过 ADR-018 收敛为 **11 个核心 Rust crate**（L0–L4 单向 DAG），并具备：

- 基于 `taffy 0.9.2` 的零拷贝布局适配器（`crates/forma-layout/src/world.rs`）；
- 基于 `parley 0.14.0` 的文本塑形与断行引擎（`crates/forma-text`，可经 `cjk-segmentation` 特性裁剪约 `3.08 MB`）；
- 确定性小端二进制 `FUIC` v1 `UiCommand` IR（`crates/forma-runtime/src/ir.rs`）；
- 单一世界坐标真源 `GeometryIndex`、`FrameEngine` 聚合根与确定性 CPU 光栅 / PNG 导出（`forma-render::encode_png`）。

为使 Swift（iOS / macOS）、Kotlin（Android / JVM）、Python（自动化 / AI Agent / 测试）以及社区生成器覆盖的语言（C++ / C# / Go / Dart / React Native JSI）能够以**单一 Rust 契约**消费 FormaUI，本文设计外置包 `bindings/forma-uniffi/`，达成四项核心目标：

1. **统一多语言 API**：以 Mozilla UniFFI（Rust 2024 proc-macro，零 `.udl`）为唯一绑定描述真源，自动生成强类型、带错误枚举与生命周期管理的宿主语言 SDK。
2. **独立可嵌入的跨语言布局引擎（对标 Yoga / Taffy C 绑定）**：暴露 `FormaLayoutEngine`，支持纯 Rust `forma-text`（Parley 0.14）内置测量与宿主原生文本测量回调（如 Swift `CoreText`、Kotlin `StaticLayout`、Python 自定义度量）双模式。
3. **完整的无头/混合会话运行时**：暴露 `FormaSession`，覆盖生命周期、DLP / 主题切换、W3C DTCG 2025.10 JSON 热加载、声明式视图树挂载、`FUIC` v1 二进制批提交、指针/键盘/滚轮输入、帧循环推进、RGBA/PNG 渲染、AX 语义快照、命中测试与 `action_center`。
4. **严守 ADR-017 / ADR-018 边界**：零手写 `unsafe`、零库内 `unwrap`/`expect`、`crates/` 核心 crate 数量锁定 **11**，不向 `forma-kernel` 引入任何外部依赖。

---

## 2. 跨语言绑定方案对比矩阵

| 维度 | Mozilla UniFFI（proc-macro，Rust 2024） | 手写 C-ABI | `cbindgen` | `flutter_rust_bridge` | `Diplomat` |
| --- | --- | --- | --- | --- | --- |
| **类型安全** | 高（Record / Enum / Object / Error 全强类型映射，Rust 编译器校验） | 低（裸指针、`*mut c_void`、手工长度与空指针检查） | 中（仅生成 C 头文件，宿主需二次手写封装） | 高（面向 Dart/Flutter 强类型） | 高（面向 C/C++/JS/Kotlin/Dart 零拷贝切片） |
| **Callback Trait（反向回调）** | 原生支持 `#[uniffi::export(with_foreign)]`（`Arc<dyn Trait>`，跨语言实现 `ForeignTextMeasurer`） | 需手写函数指针 + `user_data` + 释放钩子，易 UAF | 仅函数指针原型，无自动生命周期托管 | 支持闭包/回调，但绑定 Flutter 调度假设 | 对复杂多态 Trait/回调生态支持弱于 UniFFI |
| **Async / 错误映射** | `Result<T, FormaFfiError>` 自动映射为 Swift `throws` / Kotlin `throws` / Python 异常；支持可选 `async` | 整数错误码 + TLS `last_error` 字符串 | 仅 `#[repr(C)]` 结构体/返回码 | 强绑定 Dart `Future` 与异步线程池 | 支持 `Result` 到宿主错误类型，无通用 `async` 协议 |
| **维护成本（ADR-017）** | **最低**：单份 proc-macro 注解，零 `.udl`，增改 API 一处同步多端 | 极高：每新增方法需同步改 Rust extern + C header + 3 端胶水 | 高：C 头文件之外仍需维护 Swift/Kotlin/Python 包装层 | 中高：引入 Dart/codegen 体系与额外运行时假设 | 中：需遵循受限 API 子集，生态工具链成熟度低于 UniFFI |
| **工具链重量** | 轻：纯 Cargo 依赖 + 内置 `uniffi-bindgen` 二进制（无需 Node/Dart/Python 构建期介入） | 无外依，但人工与测试成本极高 | 轻（仅生成 `.h`） | 重（绑定 Flutter/Dart 工具链） | 轻中（需独立 CLI，社区语言生成不如 UniFFI 成熟） |
| **二进制体积与开销** | 小：仅薄 RustBuffer 编解码脚手架；热路径可用字节数组（`FUIC`）与扁平数组规避开销 | 最小，但极易引入 UB / 泄漏 | 最小（同手写 C-ABI） | 中（含 Dart/桥接运行时） | 小（接近手写 C-ABI） |
| **多语言覆盖** | 一等：Swift / Kotlin / Python（官方）；社区：C++ / C# / Go / Dart / RN JSI | 理论全语言（但各端手写成本不可接受） | 仅 C/C++（其余需 C 互操作） | 主要面向 Dart / Flutter | C / C++ / JS / Dart / Kotlin（Python 支持较弱） |

**结论**：选定 **Mozilla UniFFI（proc-macro 模式）** 作为 FormaUI 多语言统一 API 方案；不采用 `.udl` 文件（消除双份接口定义漂移，符合 ADR-017），并针对高频热路径补充二进制与扁平 DTO 批处理策略。

---

## 3. 三大跨语言 UI & 布局 FFI 瓶颈与 FormaUI 解法

### 3.1 瓶颈一：逐节点 FFI 调用放大（Per-Node Call Amplification）

- **问题**：若照搬传统 C-ABI（如 `node_create` / `node_set_width` / `node_append_child` / `node_get_x` 逐个跨边界调用），一棵 1,000 节点、每节点 8 属性的 UI 树单帧将产生 `~10,000` 次 FFI 往返与参数编解码，Swift/Kotlin/Python 边界开销迅速吞噬帧预算。
- **FormaUI 双轨批处理解法**：
  1. **二进制 `FUIC` v1 `UiCommand` IR 直通**：直接复用 `crates/forma-runtime/src/ir.rs` 的小端字节帧（`BATCH_MAGIC = b"FUIC"`，`BATCH_VERSION = 1`，7 条命令标签 `TAG_CREATE_NODE=1`..`TAG_COMMIT=7`，以及扩展属性位掩码 `BIT_EXT = 1 << 31`）。宿主在本地内存一次打包整批增删改查，通过单次 `FormaSession::apply_command_batch(bytes: Vec<u8>)` 跨界提交，后端交 `decode_batch` + `UiCommandExecutor::execute_batch` 执行，避免逐节点 JSON/FFI 往返。
  2. **声明式 `FfiViewNode` 单次挂载**：面向 Swift / Kotlin / Python 的易用入口提供扁平 `FfiViewNode` 树结构，单次 `mount_view_tree(root: FfiViewNode)` 在 Rust 侧编译为 `forma-rust-dsl::View` 并经 `mount` / `update` 一次性落地。
  3. **扁平数组一次性回传布局结果**：`FormaLayoutEngine::compute_all_layouts` 单次返回 `Vec<FfiNodeLayout>`（每节点打包 `node_id`、局部/世界矩形、尺寸、overflow/padding），把 N 次 getter 调用压缩为 1 次 FFI 返回。

### 3.2 瓶颈二：高频文本测量回调（Text Measure Callback Overhead & Thread Hop）

- **问题**：Flexbox / Grid 在 `MinContent` / `Definite` / 折行试算阶段会对同一叶子多次触发 `measure`。若强制切线程调用宿主测量器（如主线程 dispatch），会产生死锁风险或毫秒级延迟；而纯 JS/Python/JVM 回调又可能因缺少原生字体栈导致排版偏差。
- **FormaUI 双模式解法**：
  - `FormaLayoutEngine` 内部以 `Mutex<LayoutEngineInner>` 保护纯 Rust 的 `NodeArena`、`StyleTable`、`LayoutCacheTable`、`Option<TextEngine>` 以及可选 `Option<Arc<dyn ForeignTextMeasurer>>`。
  - **模式 A（内置 Parley 模式）**：不注入外国测量器时，直接使用 `forma-text`（`parley 0.14.0`）经 `TextBridgeAdapter` 驱动 `forma_layout::run_layout_with_text`，**零跨语言回调**，跨端排版 100% 确定性一致。
  - **模式 B（宿主原生测量回调模式）**：宿主传入实现 `ForeignTextMeasurer: Send + Sync` 的对象（例如 Swift `CoreText`、Kotlin `StaticLayout`、Python 测试桩）。适配器在当前调用线程**原地同步回调**（零线程跳转），同时依赖 `LayoutCacheTable` 的 `MeasureCache` 与 `dirty_roots` 子树裁剪（`crates/forma-layout/src/world.rs::collect_dirty_nodes`）避免对未变更兄弟节点重复测量。

### 3.3 瓶颈三：非 `Send` 运行时状态与多线程宿主并发安全

- **问题**：`forma-kernel::ReactiveGraph` 内部使用 `Rc<RefCell<...>>`（`crates/forma-kernel/src/reactive.rs`），`UiCommandExecutor` 内部持有 `Rc<RefCell<BTreeMap<ActionId, RustActionHandler>>>` 与 `Rc<RefCell<Vec<ActionId>>>`（`crates/forma-runtime/src/ir.rs`）。因此 `FrameEngine` + `ReactiveGraph` + `UiCommandExecutor` 整体是 **`!Send + !Sync`**，无法直接放入 `Mutex<T>` 导出给 UniFFI（UniFFI 导出对象要求 `Send + Sync + 'static`）。
- **FormaUI 单线程 Actor 隔离解法**：
  - `FormaSession` 在 `new()` 时启动**一条专属工作线程**（`std::thread::spawn`），该线程独占 `FrameEngine`、`ReactiveGraph`、`UiCommandExecutor`、`DlpRegistry` 与 `Mounted` 快照（全程不离开所属线程，无任何 `unsafe impl Send/Sync`）。
  - 外部 `FormaSession` 句柄仅持有 `std::sync::mpsc::SyncSender<SessionCmd>`（或 `Sender` + `Mutex<Option<JoinHandle<()>>>` 供确定性 `shutdown`/`Drop` 回收），天然满足 **`Send + Sync`**。
  - 每次方法调用构造单次应答通道（`sync_channel(1)`），投递命令并阻塞等待结果；若线程已关闭或发生异常退出，返回 `Err(FormaFfiError::SessionClosed)` / `Err(FormaFfiError::Internal { .. })`，保证 **0 手写 `unsafe`**、**0 UB**、多线程 Swift Task / Kotlin Coroutine / Python 并发调用安全。

---

## 4. 分层 API 规范（与真实 FormaUI 符号一一对齐）

### 4.1 架构分层图

```mermaid
flowchart TD
    subgraph Hosts["多语言宿主（一等 / 社区）"]
        SW["Swift (iOS / macOS)"]
        KT["Kotlin (Android / JVM)"]
        PY["Python (Automation / AI / Test)"]
        COMM["Community: C++ / C# / Go / Dart / RN JSI"]
    end

    subgraph Binding["bindings/forma-uniffi (工作区外围成员，非 crates/)"]
        U["UniFFI Scaffolding (proc-macro, 零 .udl)"]
        DTO["Flat DTOs & FormaFfiError"]
        LE["FormaLayoutEngine (Mutex<LayoutEngineInner>)"]
        SESS["FormaSession (Actor: std::thread + sync_channel)"]
        FN["Top-level Helpers (version / contrast_ratio / safe_area_insets)"]
    end

    subgraph Core["crates/ (ADR-018 锁定 11 核心 Crate)"]
        K["L0: forma-kernel (NodeId / FormaError / ReactiveGraph)"]
        L["L1: forma-layout (Taffy 0.9.2 / LeafTextBridge)"]
        T["L1: forma-text (Parley 0.14.0)"]
        R["L1: forma-render (vello_cpu / encode_png)"]
        D["L2: forma-design (DlpRegistry / DTCG / Platform / SafeAreaInsets)"]
        RT["L3: forma-runtime (FrameEngine / FUIC v1 / UiCommandExecutor)"]
        DSL["L3: forma-rust-dsl (View / mount / update)"]
        AX["L4: forma-ax (Compact @eN / AxServer)"]
    end

    SW & KT & PY & COMM --> U
    U --> DTO & LE & SESS & FN
    LE -->|"Mode A: Parley"| T
    LE -->|"run_layout_with_text"| L
    LE -.->|"Mode B: 同步回调 (零线程跳)"| Hosts
    SESS --> RT & DSL & D & R & AX & K
    FN --> D
```

### 4.2 错误枚举：`FormaFfiError`

将 `forma_kernel::FormaError`（17 个变体）无损扁平化为 UniFFI `#[derive(uniffi::Error)]` 枚举（不泄漏内部 `Rc`/句柄/借用引用）：

```rust
#[derive(Debug, Clone, uniffi::Error)]
pub enum FormaFfiError {
    /// 对应 FormaError::StaleNode / Disposed
    StaleNode { message: String },
    /// 对应 FormaError::NodeCycle
    NodeCycle { message: String },
    /// 对应 FormaError::ReactiveCycleDetected { cycle }
    ReactiveCycleDetected { cycle: Vec<u32> },
    /// 对应 FormaError::LayoutThrash { passes }
    LayoutThrash { passes: u32 },
    /// 对应 FormaError::GuardViolation / PhaseSkipped
    PhaseViolation { message: String },
    /// 对应 FormaError::InsertIndexOutOfBounds
    OutOfBounds { index: u32, child_count: u32 },
    /// 对应 FormaError::MissingAccessibleName { node }
    MissingAccessibleName { node_index: u32, node_generation: u32 },
    /// 对应 FormaError::HitlApprovalRequired / SyntheticInputBlocked
    PolicyBlocked { message: String },
    /// 对应 FormaError::CapabilityDenied
    CapabilityDenied { extension: String, reason: String },
    /// 对应 FormaError::InvalidOperation（含 DTCG/FUIC 解码失败）与外部输入校验
    InvalidInput { message: String },
    /// Actor 线程已停止或通信通道断开
    SessionClosed,
    /// 未预期内部错误（ReactiveComputeFailed / ListenerLimitReached 等）
    Internal { message: String },
}
```

### 4.3 扁平 DTO（UniFFI `Record` / `Enum`）

所有 DTO 均为 owned 平面值类型，映射为 Swift `struct`（可启用 `Codable`）/ Kotlin `data class` / Python `@dataclass`：

| DTO 类型 | 字段 / 变体要点 | 对应 Rust 真源 |
| --- | --- | --- |
| `FfiRect` | `x: f32, y: f32, width: f32, height: f32` | `forma_kernel::Rect` |
| `FfiSize` | `width: f32, height: f32` | `forma_layout::Size<f32>` |
| `FfiEdgeInsets` | `top: f32, right: f32, bottom: f32, left: f32` | `forma_rust_dsl::EdgeInsets` / `forma_design::SafeAreaInsets` |
| `FfiColor` | `r: u8, g: u8, b: u8, a: u8`（非预乘 RGBA8） | `[u8; 4]` / `ColorSpec::Literal` |
| `FfiLayoutStyle` | `display`、`flex_direction`、`flex_wrap`、`align_items`、`justify_content`、`width`/`height`/`min_*`/`max_*` (`Option<f32>`)、`padding: FfiEdgeInsets`、`gap: f32`、`flex_grow: f32`、`flex_shrink: f32` | `forma_layout::Style` / `NodePropPatch` |
| `FfiNodeLayout` | `node_id: u64`（packed `NodeId { index, generation }`）、`rect: FfiRect`（父局部坐标）、`world_rect: FfiRect`（世界坐标）、`content_size: FfiSize`、`padding: FfiEdgeInsets` | `taffy::Layout` + `GeometryIndex` |
| `FfiViewNode` | 扁平描述 `kind`（`View`/`Text`/`Button`/`Input`/`Checkbox`/`Radio`/`ScrollView`）、`key`、`text`、`role`、`accessible_name`、`action_name`、`style: FfiLayoutStyle`、`background`/`foreground: Option<FfiColor>`、`disabled`/`checked`/`selected: bool`、`children: Vec<FfiViewNode>` | `forma_rust_dsl::View`（避免跨语言深层 enum payload 兼容性限制） |
| `FfiFrameReport` | `frame: u64`、`layout_passes: u32`、`scene_items: u32`、`scene_changed: u32`、`scene_reused: bool`、`blocked_actions: u32`、`reactive_errors: u32`、`damage: Vec<FfiRect>`、`fired_actions: Vec<u32>` | `forma_runtime::TickReport` + `UiCommandExecutor::drain_fired_actions()` |
| `FfiPixelBuffer` | `width: u32, height: u32, rgba: Vec<u8>`（行主序 RGBA8，`len == width * height * 4`） | `forma_kernel::PixelBuffer` |
| `FfiResolvedTokens` | `dlp_id: String`、`color_scheme: String`、`background`/`surface`/`elevated`/`text`/`text_muted`/`accent`/`on_accent`/`danger`/`border`/`focus_ring: FfiColor`、`corner_radius_md: f32`、`spacing_md: f32`、`body_font_size: f32` | `forma_kernel::ResolvedTokenSet` / `forma_design::Tokens` |
| `FfiPlatform` | `MacOs` / `Windows` / `LinuxGnome` / `HarmonyPc` / `Ios` / `Android` / `HarmonyMobile` / `Web` | `forma_design::Platform` |

> 注：`node_id: u64` 采用与 `crates/forma-layout/src/world.rs::pack` 完全一致的双射位布局：`((generation as u64) << 32) | (index as u64)`，确保跨语言节点句柄与 Taffy / `NodeArena` 代际安全对齐。

### 4.4 独立布局引擎：`FormaLayoutEngine` + `ForeignTextMeasurer`

```rust
/// 宿主可实现的跨语言文本测量回调（Mode B，原地同步调用，零线程跳转）。
#[uniffi::export(with_foreign)]
pub trait ForeignTextMeasurer: Send + Sync {
    /// available_width == None 表示自然宽度测量；Some(w) 表示折行约束宽。
    fn measure_text(
        &self,
        text: String,
        font_size: f32,
        weight: u16,
        line_height_px: Option<f32>,
        available_width: Option<f32>,
    ) -> FfiSize;

    /// 最窄可断行宽（对应 LeafTextBridge::measure_min_content）。
    fn measure_min_content(
        &self,
        text: String,
        font_size: f32,
        weight: u16,
        line_height_px: Option<f32>,
    ) -> FfiSize;
}
```

`FormaLayoutEngine`（内部 `Mutex<LayoutEngineInner>`）：

| 方法签名 | 语义与底层映射 |
| --- | --- |
| `new() -> Self` | 内置 Parley 0.14 文本测量（Mode A，零回调） |
| `with_text_measurer(measurer: Arc<dyn ForeignTextMeasurer>) -> Self` | 注入宿主测量器（Mode B，如 `CoreText` / `StaticLayout`） |
| `create_node(style: FfiLayoutStyle) -> u64` | 在 `NodeArena` 创建节点并写入 `StyleTable` |
| `set_style(node_id: u64, style: FfiLayoutStyle) -> Result<(), FormaFfiError>` | 更新样式并标记节点 dirty |
| `set_text(node_id: u64, text: String, font_size: f32, weight: u16, line_height_px: Option<f32>) -> Result<(), FormaFfiError>` | 设置叶子文本载荷（`LeafText`） |
| `append_child(parent_id: u64, child_id: u64) -> Result<(), FormaFfiError>` | 追加子节点（底层检查环路） |
| `insert_child(parent_id: u64, child_id: u64, index: u32) -> Result<(), FormaFfiError>` | 指定位置插入 |
| `remove_subtree(node_id: u64) -> Result<u32, FormaFfiError>` | 移除子树并同步清理 `StyleTable` / `LayoutCacheTable` / 文本表 |
| `compute_layout(root_id: u64, viewport: FfiSize, dirty_roots: Option<Vec<u64>>) -> Result<(), FormaFfiError>` | 调用 `forma_layout::run_layout_with_text`（支持增量脏子树裁剪） |
| `get_layout(node_id: u64) -> Result<FfiNodeLayout, FormaFfiError>` | 读取单节点取整后布局与世界坐标 |
| `compute_all_layouts(root_id: u64, viewport: FfiSize) -> Result<Vec<FfiNodeLayout>, FormaFfiError>` | **批处理热路径**：单次计算并返回整树扁平布局数组 |
| `reset()` | 清空树、样式与缓存 |

### 4.5 会话运行时：`FormaSession`（Single-Thread Actor）

| 类别 | 方法签名 | 底层映射 / 说明 |
| --- | --- | --- |
| **生命周期** | `new(width: f32, height: f32, platform: FfiPlatform) -> Result<Self, FormaFfiError>` | 启动专属线程，初始化 `FrameEngine` + `ReactiveGraph` + `UiCommandExecutor` + `DlpRegistry::with_builtins()` |
| | `resize(width: f32, height: f32) -> Result<(), FormaFfiError>` | `FrameEngine::set_viewport` + `on_backend_resize` |
| | `close()` | 发送停机消息并 `join` 线程（`Drop` 自动兜底） |
| **DLP / 主题 / DTCG** | `set_dlp(dlp_id: String) -> Result<FfiResolvedTokens, FormaFfiError>` | 经 `DlpRegistry` 解析；未知 ID 显式报错 |
| | `set_theme(mode: FfiThemeMode) -> Result<(), FormaFfiError>` | `AdaptiveEnvironment.color_scheme` → `set_adaptive_environment` |
| | `load_dtcg_theme_json(json: String) -> Result<String, FormaFfiError>` | `DlpRegistry::register_dtcg_json`（零外依 W3C DTCG 2025.10 解析器），返回规范包 ID |
| | `resolved_tokens() -> Result<FfiResolvedTokens, FormaFfiError>` | 返回当前生效语义令牌快照 |
| **挂载与批更新** | `mount_view_tree(root: FfiViewNode) -> Result<u64, FormaFfiError>` | 编译为 `forma-rust-dsl::View`，经 `mount` / `update` 一次性落地，返回根 `node_id` |
| | `apply_command_batch(bytes: Vec<u8>) -> Result<u64, FormaFfiError>` | **热路径**：`forma_runtime::decode_batch`（`FUIC` v1）→ `UiCommandExecutor::execute_batch` |
| **输入注入** | `dispatch_pointer(kind: String, x: f32, y: f32, from_agent: bool) -> Result<(), FormaFfiError>` | 映射到 `EngineInput { event_type: Click/PointerDown/PointerUp/PointerMove, source: Human/Agent, at }` |
| | `dispatch_key(key: String, down: bool, shift: bool, from_agent: bool) -> Result<(), FormaFfiError>` | 映射到 `Key`（`Tab`/`Enter`/`Space`/`Escape`/方向键等） |
| | `dispatch_scroll(x: f32, y: f32, delta_y: f32) -> Result<(), FormaFfiError>` | 映射到 `EventType::Wheel` |
| **帧循环** | `tick() -> Result<FfiFrameReport, FormaFfiError>` | 调用 `FrameEngine::tick`，并经 `UiCommandExecutor::drain_fired_actions()` 填入 `report.fired_actions` |
| **渲染输出** | `render_rgba(region: Option<FfiRect>) -> Result<FfiPixelBuffer, FormaFfiError>` | `FrameEngine::readback_rgba` |
| | `render_png(region: Option<FfiRect>) -> Result<Vec<u8>, FormaFfiError>` | `readback_rgba` → `forma_render::encode_png` |
| **AX 与查询** | `export_ax_tree_json() -> Result<String, FormaFfiError>` | 基于 `FrameEngine::ax()` 与 `forma_ax::compact` 导出结构化 JSON（含 `@eN`、角色、名称、状态、世界坐标） |
| | `hit_test(x: f32, y: f32) -> Result<Option<u64>, FormaFfiError>` | `FrameEngine::hit_test_scrolled(root, point)` |
| | `action_center(node_id: u64) -> Result<Option<FfiPoint>, FormaFfiError>` | 由 `FrameEngine::world_rect(node)` 计算中心点 `(x + width/2, y + height/2)`（`FrameEngine` 当前无同名方法，在绑定层合成） |

### 4.6 顶层辅助函数

- `forma_uniffi_version() -> String`：返回绑定层与工作区版本（`env!("CARGO_PKG_VERSION")` + `FUIC` 协议版本）。
- `contrast_ratio(a: FfiColor, b: FfiColor) -> f32`：直接转发 `forma_design::contrast_ratio([a.r, a.g, a.b, a.a], [b.r, b.g, b.b, b.a])`。
- `safe_area_insets(platform: FfiPlatform) -> FfiEdgeInsets`：直接转发 `forma_design::SafeAreaInsets::for_platform(platform)`（iOS 54/0/34/0、Android 28/0/20/0、HarmonyMobile 44/0/24/0、桌面/Web 全零）。

---

## 5. 多语言导出矩阵与惯用调用示例

### 5.1 语言导出矩阵

| 层级 | 目标语言 / 生态 | 生成方式 | 适用场景 |
| --- | --- | --- | --- |
| **一等（官方）** | **Swift**（iOS 18+ / macOS 15+） | `uniffi-bindgen --language swift` + `uniffi.toml`（可配置 `generate_immutable_records` / `Codable`） | 原生 Apple App 嵌入、SwiftUI 桥接、`CoreText` 测量回调 |
| **一等（官方）** | **Kotlin**（Android API 35 / JVM） | `uniffi-bindgen --language kotlin` + JNA | Android 原生 App 嵌入、`StaticLayout` 测量回调、JVM 服务 |
| **一等（官方）** | **Python**（3.10+） | `uniffi-bindgen --language python` + `ctypes` | UI 自动化、AI Agent 闭环、跨端回归测试与 PNG/AX 断言 |
| **社区路径** | C++ / C# / Go / Dart / React Native JSI | `uniffi-bindgen-cpp` / `uniffi-bindgen-cs` / `uniffi-bindgen-go` / `uniffi-bindgen-dart` / `uniffi-bindgen-react-native` | 复用同一份 Rust 脚手架与二进制，零修改内核 |

### 5.2 构建与生成流水线

建议在 Wave 7B 落地以下最小构建资产（均位于 `crates/` 之外）：

- `bindings/forma-uniffi/Cargo.toml`：`crate-type = ["cdylib", "staticlib", "rlib"]`，开启 `uniffi` 依赖（`features = ["cli"]` 挂可选 feature 或独立 `uniffi-bindgen` binary target）。
- `bindings/forma-uniffi/uniffi.toml`：配置 Swift 模块名（`FormaUI`）、Kotlin 包名（`dev.formaui.uniffi`）、Python 包名（`formaui`）及 Swift `Codable` 派生选项。
- `scripts/gen-uniffi-bindings.sh`：编译 `forma-uniffi` 动态/静态库，并依次调用内建 `cargo run --manifest-path bindings/forma-uniffi/Cargo.toml --bin uniffi-bindgen -- generate --library <lib> --language {swift,kotlin,python} --out-dir <out>`，产物输出至忽略目录 `target/uniffi/`。

### 5.3 惯用调用示例

#### Swift（iOS / macOS）

```swift
import FormaUI

let session = try FormaSession(width: 390, height: 844, platform: .ios)
let insets = safeAreaInsets(platform: .ios) // top=54, bottom=34
try session.setTheme(mode: .dark)

let root = try session.mountViewTree(root: FfiViewNode(
    kind: .view, key: "root", text: nil, role: "generic",
    accessibleName: "", actionName: nil, style: defaultStyle(),
    background: nil, foreground: nil,
    disabled: false, checked: false, selected: false,
    children: [/* Button / Text ... */]
))
let report = try session.tick()
for actionId in report.firedActions { handleAction(actionId) }
let pngBytes = try session.renderPng(region: nil)
```

#### Kotlin（Android / JVM）

```kotlin
import dev.formaui.uniffi.*

val engine = FormaLayoutEngine.withTextMeasurer(object : ForeignTextMeasurer {
    override fun measureText(
        text: String, fontSize: Float, weight: UShort,
        lineHeightPx: Float?, availableWidth: Float?
    ): FfiSize = androidStaticLayoutMeasure(text, fontSize, weight, lineHeightPx, availableWidth)

    override fun measureMinContent(
        text: String, fontSize: Float, weight: UShort, lineHeightPx: Float?
    ): FfiSize = androidStaticLayoutMinContent(text, fontSize, weight, lineHeightPx)
})
val root = engine.createNode(flexColumnStyle())
engine.computeAllLayouts(root, FfiSize(width = 412f, height = 915f)).forEach { layout ->
    placeNativeChild(layout.nodeId, layout.worldRect)
}
```

#### Python（自动化 / AI Agent / 测试）

```python
from formaui import FormaSession, FfiPlatform, contrast_ratio

session = FormaSession(1280.0, 720.0, FfiPlatform.LINUX_GNOME)
session.apply_command_batch(build_fuic_v1_batch())
report = session.tick()
assert report.reactive_errors == 0
ax_json = session.export_ax_tree_json()
png = session.render_png(None)
```

---

## 6. 治理、安全与性能预算

### 6.1 工作区拓扑：为什么必须放在 `bindings/forma-uniffi/`

- [ADR-018](../adr/ADR-018-RADICAL-REFACTOR-AND-BOUNDARY-CONSOLIDATION.md) 锁定 `crates/` 下恰好 **11 个核心 crate**，`crates/forma-cli/src/arch_lint.rs::CRATE_RULES` 与单测 `clean_workspace_passes` 会对任何新增的 `crates/*` 未登记成员直接报错退出。
- 将绑定包置于 `bindings/forma-uniffi/`（工作区外围成员，与 `examples/`、`tests/` 同级）：
  - 核心 11 crate 图保持零变化；
  - `uniffi` 外部依赖严格局限在 `bindings/forma-uniffi`，绝不进入 `forma-kernel` 或 L1–L3 任何库 crate；
  - 核心依赖方无需编译 UniFFI 脚手架与 bindgen。

### 6.2 `arch-lint` 与依赖登记清单（已同步）

> **现状核查（Wave 7 已落地）**：`crates/forma-cli/src/arch_lint.rs` 现已将 `"bindings"` 纳入源码安全扫描目录（`["crates", "examples", "tests", "bindings"]`），并将 `"forma-uniffi"` 加入 `OUTER_MEMBERS`（共 6 个外置包：`forma-android-e2e`、`forma-acceptance-app`、`forma-shell-web-demo`、`forma-workbench`、`forma-parity`、`forma-uniffi`）。

落地 `bindings/forma-uniffi/` 的三项治理接线已完成：

1. 在根 `Cargo.toml` 的 `members` 中加入 `"bindings/forma-uniffi"`；
2. 在 `crates/forma-cli/src/arch_lint.rs` 中将 `"forma-uniffi"` 加入 `OUTER_MEMBERS`，并将源码安全扫描目录从 `["crates", "examples", "tests"]` 扩展为 `["crates", "examples", "tests", "bindings"]`（确保 `bindings/` 同样受零 `unsafe` 与禁公有裸指针门禁约束）；
3. 在 `docs/design/DEPENDENCY-REGISTRY.md` 登记 `uniffi`（宿主：`bindings/forma-uniffi`，理由：ADR-019 多语言绑定与跨语言布局导出；注意 proc-macro 生成的脚手架不代表手写 `unsafe`）。

### 6.3 安全不变量与性能预算

- **零手写 `unsafe`**：`bindings/forma-uniffi/src/lib.rs` 及全部子模块禁止出现手写 `unsafe` 块或公有裸指针；注意 UniFFI `setup_scaffolding!()` 展开的内部 C-ABI 符号可能包含宏生成的 `unsafe`，落地时须实测 `arch-lint` token 扫描与 `#![forbid(unsafe_code)]` 的兼容边界（若宏在 crate 根展开 `unsafe`，需以最小模块隔离并在 ADR-019/arch-lint 显式备案，严禁放开业务代码 `unsafe`）。
- **零 `unwrap` / `expect`**：遵循工作区 `[workspace.lints.clippy]`，所有可失败路径映射为 `FormaFfiError`。
- **公共项文档**：所有导出的 struct/enum/trait/fn 均带 `///` 文档注释（`missing_docs = "warn"`）。
- **性能预算目标**：
  - `FUIC` v1 批提交 1,000 节点创建+样式+Commit：单次 FFI 跨界（非 1,000×N 次）；
  - `compute_all_layouts` 1,000 节点树：单次 FFI 返回扁平数组；
  - `FormaLayoutEngine` Mode A（内置 Parley）：0 跨语言回调；Mode B（宿主测量器）：同线程调用 + `LayoutCacheTable` 缓存命中，稳态无变更兄弟节点 0 次重复回调；
  - 包体积敏感端（如移动端/嵌入）：提供可转发 `cjk-segmentation` 特性开关（关闭时省约 `3.08 MB` ICU 词典数据）。
