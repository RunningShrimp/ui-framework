# Wave 10 核心系统优化研究报告：包体积、响应式、单线程 Reactor、UI/计算分离与增量语法高亮

> **状态**：Accepted（作为 [ADR-023](../adr/ADR-023-SIZE-RESPONSIVE-REACTOR-COMPUTE-HIGHLIGHT.md) 依据） · **日期**：2026-12-27  
> **前置约束**：遵守 [ADR-017](../adr/ADR-017-CODE-IS-A-LIABILITY.md)（每行代码都是负担）、[ADR-018](../adr/ADR-018-RADICAL-REFACTOR-AND-BOUNDARY-CONSOLIDATION.md)（11 核心 crate 单向 DAG）、[ADR-020](../adr/ADR-020-RENDER-ENGINE-PERFORMANCE-ARCHITECTURE.md)（渲染性能优化）与 [ADR-022](../adr/ADR-022-EMBEDDED-LOW-RESOURCE-GRAPHICS.md)（嵌入式图形栈）；**零新增核心 crate、零新增外部依赖**。

本文档覆盖 Wave 10 五大核心系统优化支柱的横向对比、架构契约、实测数据与演进边界。所有仓库体积与基线数据均来自本地真实测量，未测量或受并发构建阻塞的指标显式标注为待测。

---

## 1. 包体积优化（Bundle Size Optimization）

### 1.1 横向对比

| 框架 / 工具链 | 典型最小桌面/嵌入式产物体积模型 | 体积主要来源 | 裁剪机制 |
| --- | --- | --- | --- |
| **Flutter** | 较大（内置引擎 + Skia/Impeller + Dart AOT 运行时） | 独立图形引擎、ICU、运行时、字体资产 | `--tree-shake-icons`、`--split-debug-info`、deferred components |
| **Tauri** | 壳体较小，但运行时强依赖系统 WebView | 系统 WebView（不打包）+ Rust 宿主 + 前端 JS/CSS bundle | 依赖系统运行时 + Cargo LTO/strip |
| **Slint** | 极小（支持 `no_std` + MCU 静态编译器） | 编译期生成静态场景与字模 | `no_std`、后端 feature 选择、软件光栅裁剪 |
| **Qt (Widgets/QML)** | 较大（动态库集合或静态链接大体积核心） | QML/JS 引擎、ICU、多平台插件与字体 | 模块裁剪、`Qt Lite` 配置 |
| **FormaUI（本仓）** | 分层裁剪：MCU 条带渲染 `< 1 MiB`、最小桌面 `< 4 MiB`、全量工作台 `< 16 MiB` | `parley/complex-scripts` ICU4X 字典（`3.08 MB`）、内嵌字体资产（`2.331 MiB`）、QuickJS（可选）、符号与 unwind 表 | `[profile.release-small]` + `cjk-segmentation` / `embedded-latin-font` / `embedded-cjk-font` 三级 feature 门控 |

### 1.2 本仓实测资产与二进制体积

以下数值均为本机（macOS）直接通过 `stat -f%z` 与 `cargo build` 测得：

| 工件 / 资产 | `--release`（字节 / MiB） | `--profile release-small`（字节 / MiB） | 节省量 / 比例 | 预算等级 |
| --- | ---: | ---: | ---: | --- |
| `forma-embedded-demo` | `624,976 B` (`0.596 MiB`) | `435,776 B` (`0.416 MiB`) | `-189,200 B` (`-30.27%`) | `MCU/Embedded (< 1 MiB)` |
| `forma-workbench` | `11,530,400 B` (`10.996 MiB`) | `8,641,008 B` (`8.241 MiB`) | `-2,889,392 B` (`-25.06%`) | `Full Workbench (< 16 MiB)` |
| `forma` (`forma-cli`) | `10,503,232 B` (`10.017 MiB`) | `7,902,464 B` (`7.536 MiB`) | `-2,600,768 B` (`-24.76%`) | `Full Workbench (< 16 MiB)` |
| `NotoSans-Regular.ttf` | `621,572 B` (`0.593 MiB`) | feature `embedded-latin-font` 关：`0 B` | `-621,572 B` | 内嵌拉丁字体 |
| `NotoSansSC-Regular.otf` | `1,822,536 B` (`1.738 MiB`) | feature `embedded-cjk-font` 关：`0 B` | `-1,822,536 B` | 内嵌 CJK 回退字体 |
| 内嵌字体合计 | `2,444,108 B` (`2.331 MiB`) | 两项均关闭：`0 B` | `-2,444,108 B` | 可选资源 |
| `parley/complex-scripts`（ICU4X CJ 词典） | 登记增量 `3.08 MB`（见 `DEPENDENCY-REGISTRY.md`） | feature `cjk-segmentation` 关：剔除 | `-3.08 MB`（文档登记值） | 行内折行退化为逐字符断行 |

补充参考（仓库内已有 WebAssembly 产物快照，仅作现状量级对照，不代表同一组构建参数）：

- `examples/forma-shell-web-demo/pkg/forma_shell_web_demo_bg.wasm`: `9,498,270 B` (`9.058 MiB`)
- `examples/forma-shell-web-demo/pkg12/forma_shell_web_demo_bg.wasm`: `3,538,572 B` (`3.375 MiB`)

### 1.3 优化措施与契约

1. **新增 `[profile.release-small]`（保留 `[profile.release]` 不变）**：
   - `inherits = "release"`、`opt-level = "z"`、`lto = "fat"`、`codegen-units = 1`、`strip = "symbols"`、`panic = "abort"`。
   - 对 `forma-embedded-demo` 实测带来 **30.27%** 的直接体积缩减（`624,976 B -> 435,776 B`）。
2. **内嵌字体 feature 门控（100% 向后兼容默认配置）**：
   - `forma-text`：`default = ["cjk-segmentation", "embedded-latin-font", "embedded-cjk-font"]`；
   - `forma-runtime` 与 `forma-platform` 对外透传同名 feature，且内部依赖均保持 `default-features = false`，确保下游关闭任一 feature 时真正剔除 `include_bytes!` 与 ICU4X 数据表；
   - 关闭字体 feature 后，`TextEngine::register_embedded_noto_sans` 优雅跳过对应二进制注册，回退至系统/`fontique` 字体解析，无 panic、无未使用警告。
3. **`forma-cli size-report` 持续度量入口**：
   - 支持默认扫描 `target/release` 与 `target/release-small` 中的 `forma-embedded-demo`、`forma-workbench`、`forma`，或指定 `--path <binary>` 与 `--json`；
   - 输出精确字节、MiB、内嵌字体资产汇总、三级预算分类（`< 1 MiB` / `< 4 MiB` / `< 16 MiB`）与 profile 对比节省百分比。

---

## 2. 多分辨率响应式设计（Multi-Resolution Responsive Design）

### 2.1 横向对比

| 机制 | 核心抽象 | 优势 | 局限 |
| --- | --- | --- | --- |
| **CSS Media / Container Queries** | `@media`、`@container`、流体 `clamp()`、Grid `auto-fit` | 容器级复用强、声明式直观 | 依赖浏览器样式引擎与重排反馈，缺乏跨端统一的物理/逻辑像素取整契约 |
| **SwiftUI** | `horizontalSizeClass` / `verticalSizeClass`、`GeometryReader` | 语义简洁，易于表达多端壳层切换 | `GeometryReader` 易引发过度重算与布局抖动 |
| **Material 3 Adaptive** | Window Size Classes（Compact/Medium/Expanded） | 与设计令牌体系紧密联动 | 传统仅关注宽度，忽略高度、宽高比与容器嵌套语义 |
| **FormaUI（Wave 10）** | `ViewportMetrics`、`HeightSizeClass`、`AspectCategory`、`ContainerSizeClass`、`FluidScale`、`snap_dp`、`ResponsiveValue`、`AdaptiveShell`、`ResponsiveGrid`、`ContainerQueryBox` | 覆盖视口宽度/高度/宽高比与局部容器查询；与 `forma-design` / `forma-layout` / `forma-rust-dsl` 同构 | 须严守 P3 帧循环不变量（布局阶段禁写 Signal、禁增删节点）与 `LAYOUT_HYSTERESIS_DP = 4.0` 迟滞带 |

### 2.2 核心设计要点

1. **多维分类模型**：
   - **`ViewportMetrics`**：统一承载逻辑宽高、安全区、DPI 缩放、方向等输入快照；
   - **`HeightSizeClass`**：解决横屏手机、超宽带鱼屏与嵌入式扁长条屏（如车载副驾屏）仅看宽度导致的垂直溢出；
   - **`AspectCategory`**：按宽高比划分为 `Ultrawide / Widescreen / Standard / CompactSquare / Portrait`（而 `Orientation` 为 `Portrait / Landscape / Square`），指导导航与主从分栏策略；
   - **`ContainerSizeClass`**：基于父容器可用宽度而非全局窗口尺寸判定子组件形态，使同一组件在侧边栏与主画布下自动切换密度。
2. **连续流体尺度与像素对齐**：
   - **`FluidScale`**：在最小/最大视口区间内平滑插值字号与间距，避免断点跳变撕裂；
   - **`snap_dp`**：将流体计算结果对齐到物理/逻辑像素网格，消除亚像素模糊与边框粗细不一致；
   - **`ResponsiveValue<T>`**：为不同尺寸等级提供类型安全的声明式取值。
3. **标准响应式结构原语**：
   - **`AdaptiveShell`**：根据尺寸等级自动在底部栏 / 导航轨 / 持久侧栏间切换；
   - **`ResponsiveGrid`**：依据容器宽度与最小列宽自动求解列数与间距；
   - **`ContainerQueryBox`**：为子树提供局部容器查询上下文，复用现有布局求解器而不引入额外帧轮次（严格受 `MAX_LAYOUT_PASSES = 4` 约束）。

---

## 3. libuv 风格六阶段单线程 Reactor

### 3.1 横向对比

| 事件循环模型 | 核心机制 | 优点 | 与 UI 帧循环结合的痛点 |
| --- | --- | --- | --- |
| **`epoll` / `kqueue`（裸 OS 多路复用）** | 就绪通知回调 | 高并发 I/O 吞吐极高 | 缺乏帧预算调度、定时器合并、跨平台唤醒与无头确定性时钟抽象 |
| **`winit` 事件循环** | OS 窗口消息泵驱动回调 | 平台窗口集成成熟 | 回调形态分散、测试难以注入虚拟时钟、空闲任务与重绘节拍耦合紧密 |
| **libuv 六阶段循环** | Timers → Pending → Idle/Prepare → Poll → Check → Close | 阶段语义清晰、可预测性高、支持 deferred close 避免重入悬挂 | 原生面向服务端 I/O，需补充 UI 帧预算与高频输入事件合并 |
| **FormaUI Reactor（Wave 10）** | 单线程 6 阶段 + `TimerHeap` + `EventCoalescer` + `CondvarWaiter`/`VirtualWaiter` + 无锁 `AsyncSignal` + 帧预算空闲让出 + deferred close | 确定性单线程、无锁跨线程唤醒、支持 headless 虚拟时钟回放与严格帧预算 | 严禁在异步回调内绕过统一队列直接突变场景树 |

### 3.2 核心组件与阶段契约

1. **`TimerHeap`**：基于最小堆管理定时任务，`TimerId::generation` 防止释放槽位复用时的 ABA 句柄冲突，而单调序列号 `seq` 用于打破同一 deadline 的平局并使陈旧堆条目失效，O(log N) 调度、O(1) 窥视下次唤醒 deadline。
2. **`EventCoalescer`**：在单帧窗口内合并高频同源事件（如指针移动、窗口 resize、滚动增量），只保留必要末态或累计增量，防止慢设备事件积压导致雪崩。
3. **`CondvarWaiter` / `VirtualWaiter`**：
   - `CondvarWaiter`：宿主生产环境的阻塞等待器，在无活跃动画/定时器时零 CPU 空转休眠至下一个 deadline 或唤醒信号；
   - `VirtualWaiter`：确定性测试/无头回放等待器，按虚拟时钟步进推进定时器而不依赖真实 `sleep`，保证 CI 零抖动。
4. **无锁 `AsyncSignal`**：后台计算线程或平台中断通过原子状态位 + 等待器唤醒单线程 Reactor，避免主线程持锁等待后台任务。
5. **帧预算空闲让出（Frame-Budgeted Idle Deferral）**：Idle/Prepare 阶段检查剩余帧预算，超出阈值即刻让出至下一 tick，保障输入响应与渲染截止期。
6. **Deferred Close**：资源/句柄关闭推迟到 Close 阶段统一回收，杜绝当前派发阶段内的重入悬垂引用与迭代器失效。

---

## 4. UI / Compute 线程分离

### 4.1 横向对比

| 模型 | 线程边界与通信 | 优势 | 风险 / 代价 |
| --- | --- | --- | --- |
| **Flutter Isolates** | 独立堆 + 消息传递 | 天然无数据竞争 | 序列化/拷贝开销较大，与同步 UI 状态衔接复杂 |
| **React Concurrent** | 单线程时间切片协作调度 | 无需跨线程同步 | CPU 密集型任务仍受主线程阻塞，依赖手动拆分让出 |
| **Zed GPUI** | 明确区分 foreground UI 线程与 background executor | 低延迟输入响应，重计算完全离线 | 需严谨的取消与过期结果丢弃机制防止竞态覆盖 |
| **FormaUI Compute（Wave 10）** | `ComputePool`（3 通道有界队列）+ `CancellationToken` + epoch 丢弃 + `ComputeBridge::drain_budgeted` | 主线程 P0/P1 预算可控、背压明确、陈旧结果零污染 | 严禁后台线程直接触碰 `forma-kernel` 场景图或写入 Signal |

### 4.2 核心契约

1. **`ComputePool` 三通道有界队列（3-Lane Bounded Queue）**：
   - 按交互紧迫度划分 3 条优先级通道（如交互即时/可见窗口计算/后台批量任务）；
   - 有界队列提供天然背压，防止输入爆发时任务无限堆积导致 OOM 或尾延迟爆炸。
2. **`CancellationToken` 与 Epoch 丢弃**：
   - 每次任务携带协作式 `CancellationToken` 与单调递增 `epoch`；
   - 文档版本变化、视口大幅跳转或组件卸载时立即取消旧任务，且即使旧结果已计算完成在回程队列中，也会在 UI 提交前因 `epoch` 过期被安全丢弃。
3. **`ComputeBridge::drain_budgeted`（P0/P1 阶段提交）**：
   - 后台完成的结果通过无锁/低争用桥接队列回传，并通过 `AsyncSignal` 唤醒 Reactor；
   - 主线程仅在 **P0/P1** 阶段以显式时间预算批量 drain 并提交至 Signal/状态层，严格遵守 [ADR-018](../adr/ADR-018-RADICAL-REFACTOR-AND-BOUNDARY-CONSOLIDATION.md) 中 **P3 布局起到帧末禁写 Signal、禁增删节点** 的帧循环不变量。

---

## 5. IDE 级增量语法高亮（Incremental Syntax Highlighting）

### 5.1 横向对比

| 方案 | 解析/词法模型 | 增量策略 | 内存与性能特征 |
| --- | --- | --- | --- |
| **Tree-sitter** | 增量 GLR 语法树 | 复用未受编辑影响的 AST 子树 | 语义最完整，但需维护 C 运行时/语法包与较重内存模型 |
| **Sublime Text** | 正则上下文栈状态机 | 按行状态比对 | 规则生态丰富，但复杂正则存在回溯性能隐患 |
| **VS Code (TextMate)** | 正则语法 + 后台 token 化 | 行级状态栈缓存 | 通用性强，超大行/复杂嵌套易退化 |
| **Zed** | Tree-sitter 增量解析 + 后台调度 | 异步增量更新 + 区域优先级 | 响应极快，依赖较重的文法依赖图 |
| **FormaUI Highlight（Wave 10）** | 纯 Rust 状态化词法器 + O(1) 状态匹配早停 + `outline_styled` 缓存 + 叠加层 | 行末词法状态一致即刻停止向下重扫 | **零新增外部依赖**、可卸载到 `ComputePool`、无正则回溯 DoS 风险 |

### 5.2 核心契约

1. **状态化词法器（Stateful Lexer）**：
   - 显式建模跨行词法状态：`BlockComment { depth }`（支持 Rust 等嵌套块注释）、`RawString { hashes }`（匹配可变 `#` 数量）、`TripleString`、`TemplateString`；
   - 无正则引擎、无指数回溯风险，单行扫描时间与行长严格线性相关。
2. **O(1) Stop-on-State-Match 增量重扫**：
   - 编辑发生于第 `k` 行时，仅从第 `k` 行（继承第 `k-1` 行末状态）开始重扫；
   - 一旦某一行输出的新行末状态与旧缓存状态相等，**立即停止向下传播**（绝大多数局部编辑仅重扫 1 行）。
3. **多 Span `outline_styled` 缓存与叠加层**：
   - 底层语法 token 样式与上层易变叠加层（诊断波浪线、搜索命中、括号匹配）分离缓存，光标移动或搜索关键字变化无需重跑词法器；
   - 与 `forma-text` 的多 span 轮廓缓存协同，降低富文本每帧塑形与轮廓提取开销。
4. **后台 `ComputePool` 卸载**：
   - 超大文件初始全量词法化或大段粘贴触发的重扫可投递至 `ComputePool` 后台通道；
   - 通过 `CancellationToken` + `epoch` 保证快速连续击键时仅提交最新文档版本的高亮快照，不阻塞 UI 帧循环。

---

## 6. 交叉约束与风险缓解

- **ADR-018 依赖边界**：以上五大优化均收敛在现有 11 核心 crate 内，不新增核心 crate，不引入新外部依赖；`forma-kernel` 保持 `no_std + alloc` 与零外依。
- **零 `unsafe` / 零库内 `unwrap`/`expect`**：`forma-text` 字体门控、`forma-cli size-report` 及新增子系统均维持无 `unsafe` 与统一 `forma_kernel::FormaError`。
- **构建收敛状态**：`forma-embedded-demo`（`624,976 B -> 435,776 B`，`-30.27%`）、`forma-workbench`（`11,530,400 B -> 8,641,008 B`，`-25.06%`）与 `forma` (`forma-cli`)（`10,503,232 B -> 7,902,464 B`，`-24.76%`）均已完成 `--release` 与 `--profile release-small` 实测；`size_report.rs` 的 `FormaError::InvalidInput` 已替换为 `FormaError::InvalidOperation { reason: ... }`，并通过 `target/release/forma size-report` 核对全部条目。
- **验证基线**：
  - `forma-text` 默认特性与 `--no-default-features` 均通过 `cargo test`（33/33）与 `clippy -D warnings`；
  - `forma-embedded-demo` 实测 `624,976 B -> 435,776 B`（`-30.27%`）。
