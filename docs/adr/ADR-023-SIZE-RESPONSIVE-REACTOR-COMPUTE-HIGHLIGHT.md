# ADR-023 包体积裁剪、响应式布局、六阶段 Reactor、UI/计算分离与增量语法高亮契约

> **状态**：Accepted（Wave 10 实施） · **日期**：2026-12-27  
> **依据**：[WAVE10-CORE-SYSTEMS-OPTIMIZATION.md](../research/WAVE10-CORE-SYSTEMS-OPTIMIZATION.md) · [ADR-017](./ADR-017-CODE-IS-A-LIABILITY.md) · [ADR-018](./ADR-018-RADICAL-REFACTOR-AND-BOUNDARY-CONSOLIDATION.md) · [ADR-020](./ADR-020-RENDER-ENGINE-PERFORMANCE-ARCHITECTURE.md) · [ADR-022](./ADR-022-EMBEDDED-LOW-RESOURCE-GRAPHICS.md)

## 背景

在完成 ADR-018（11 核心 crate 单向 DAG 收敛）、ADR-020（渲染性能优化路线）与 ADR-022（嵌入式低资源图形栈）后，FormaUI 在生产级交互密度、跨端分辨率适配与极小产物体积方面仍缺少五项成体系的架构契约：

1. **二进制与字体资产体积缺乏显式构建档位与持续度量门禁**：内嵌 `NotoSans-Regular.ttf`（`621,572 B`）与 `NotoSansSC-Regular.otf`（`1,822,536 B`）合计 `2,444,108 B`（`2.331 MiB`），在无需要或使用系统字体的目标上无条件进入二进制；缺少专用的体积优先 profile 与 CLI 报告命令。
2. **响应式设计缺少统一多维分类与容器级原语**：仅按全局宽度断点的做法无法妥善应对横屏手机、超宽屏、扁长嵌入式屏以及复杂侧栏/主画布嵌套组件。
3. **事件驱动缺少可测试、低抖动、帧预算感知的统一单线程循环**：需要兼具 libuv 清晰阶段生命周期与 UI 帧预算约束，并支持确定性虚拟时钟测试。
4. **重计算任务与 UI 帧循环缺少正式线程隔离与背压契约**：需要优先级调度、协作取消、过期 epoch 丢弃以及仅在 P0/P1 安全提交的桥接协议。
5. **代码/文本编辑场景缺少低开销、无回溯风险的增量语法高亮模型**：需要避免引入重型 C 解析器或正则表达式引擎，同时支持嵌套块注释、原始字符串等真实语言词法状态。

## 决策

在不突破 ADR-018 的 **11 核心 crate** 边界、**零新增核心 crate、零新增外部依赖、零新增 `unsafe`、库代码零 `unwrap`/`expect`** 的红线下，锁定以下五项契约：

### 1. 包体积优化与 `size-report` 度量契约

- **新增 `[profile.release-small]`（根目录 `Cargo.toml`，保持 `[profile.release]` 原样不变）**：
  - `inherits = "release"`、`opt-level = "z"`、`lto = "fat"`、`codegen-units = 1`、`strip = "symbols"`、`panic = "abort"`。
- **内嵌字体 feature 门控（默认全开，100% 向后兼容）**：
  - `forma-text`：`default = ["cjk-segmentation", "embedded-latin-font", "embedded-cjk-font"]`；
  - `embedded-latin-font` 门控 `assets/NotoSans-Regular.ttf`（`621,572 B`），`embedded-cjk-font` 门控 `assets/NotoSansSC-Regular.otf`（`1,822,536 B`）；
  - `forma-runtime` 与 `forma-platform` 透传同名 feature 且保持对下游 crate 的 `default-features = false` 依赖写法，确保关闭后真正剔除二进制数据与 ICU4X 分词表（`cjk-segmentation`，登记增量 `3.08 MB`）；
  - 对应 feature 关闭时，`TextEngine::register_embedded_noto_sans` 跳过该字体注册，优雅回退至系统/`fontique` 字体解析，无 panic、无编译告警。
- **CLI 度量命令 `forma size-report`**：
  - 位于 `crates/forma-cli/src/size_report.rs`，支持 `--path <binary>`、`--repo <dir>`、`--json`；
  - 报告精确字节、MiB、内嵌字体汇总、`release` → `release-small` 节省量与百分比，并按三级预算分类：`MCU/Embedded (< 1 MiB)`、`Minimal Desktop (< 4 MiB)`、`Full Workbench (< 16 MiB)`、`Over Budget (>= 16 MiB)`。
- **首批实测基线（`release` → `release-small`）**：
  - `forma-embedded-demo`：`624,976 B` → `435,776 B`（`-30.27%`）
  - `forma-workbench`：`11,530,400 B` → `8,641,008 B`（`-25.06%`）
  - `forma`（`forma-cli`）：`10,503,232 B` → `7,902,464 B`（`-24.76%`）

### 2. 多分辨率响应式契约

- 统一提供 `ViewportMetrics`、`HeightSizeClass`、`AspectCategory`、`ContainerSizeClass`、`FluidScale`、`snap_dp`、`ResponsiveValue`、`AdaptiveShell`、`ResponsiveGrid` 与 `ContainerQueryBox`。
- **不变量**：
  - `snap_dp` 对齐结果必须有限且避免亚像素撕裂；
  - 响应式重排受既有 `MAX_LAYOUT_PASSES = 4` 与 `LAYOUT_HYSTERESIS_DP = 4.0` 约束，防止边界尺寸往复抖动；
  - 遵守帧循环不变量：P3 布局起到帧末严禁写入 Signal 或增删节点。

### 3. libuv 风格六阶段单线程 Reactor 契约

- 单线程事件循环采用明确六阶段生命周期（`LoopPhase`：`Timers` → `PendingAsync` → `IdlePrepare` → `PollWait` → `CheckFrame` → `Close`），核心组件包括：
  - `TimerHeap`：最小堆 + 单调序列号防 ABA；
  - `EventCoalescer`：帧内高频输入事件合并；
  - `CondvarWaiter`（生产阻塞等待）与 `VirtualWaiter`（确定性测试/无头虚拟时钟等待）；
  - 无锁 `AsyncSignal`：后台线程/中断安全唤醒主循环；
  - 帧预算空闲让出（Frame-Budgeted Idle Deferral）与 Deferred Close（阶段末安全回收，杜绝重入悬挂）。

### 4. UI / Compute 线程分离契约

- `ComputePool` 采用 **3 通道有界队列**（优先级分层 + 天然背压），不引入外部异步运行时。
- 每项离线任务绑定协作式 `CancellationToken` 与单调 `epoch`；任务完成回传前/提交前若 `epoch` 已过期必须丢弃。
- `ComputeBridge::drain_budgeted` **仅在帧循环 P0/P1 阶段按时间预算执行 UI 线程提交**，严禁后台线程直接操作场景图或跨线程写入 Signal。

### 5. IDE 级增量语法高亮契约

- 采用纯 Rust 状态化词法器，显式覆盖跨行状态 `BlockComment { depth }`、`RawString { hashes }`、`TripleString` 与 `TemplateString`（零正则回溯风险，零外部解析器依赖）。
- 增量更新遵循 **O(1) Stop-on-State-Match**：自编辑行重扫，行末词法状态与旧缓存一致即刻停止向下传播。
- 支持多 span `outline_styled` 缓存，与易变叠加层（诊断、搜索命中、括号匹配）解耦；大文件全量或批量重扫通过 `ComputePool` 卸载，结合 `CancellationToken` / `epoch` 回传最新快照。

## 权衡与后果

- **正向收益**：
  - 形成可复现的包体积分级预算与 CLI 自动化度量工具，使 `forma-embedded-demo` 在不改业务代码下即缩减 `30.27%`，关闭字体/分词 feature 可进一步按需卸除最多 `2.331 MiB` 字体与 `3.08 MB` ICU4X 字典；
  - 响应式、Reactor、Compute 与增量高亮统一建立在现有 crate 分层之上，保持零新外部依赖与零 `unsafe` 扩张；
  - 虚拟时钟（`VirtualWaiter`）与帧预算 submit（`drain_budgeted`）强化了确定性 headless 测试与帧时间稳定性。
- **代价与风险及缓解**：
  - *`release-small` 构建耗时与性能折中*：`opt-level = "z"` + `lto = "fat"` + `panic = "abort"` 编译更慢且禁用栈展开；因此保留 `[profile.release]` 不变，仅在体积敏感交付时选用 `--profile release-small`。
  - *关闭内嵌字体后的跨平台度量一致性*：关闭 `embedded-latin-font` / `embedded-cjk-font` 后，度量依赖宿主系统字体，仅建议在明确提供系统字体或仅需最小体积的部署中启用；默认构建仍保持全开以确保跨平台逐位一致。
  - *状态化词法器不提供完整 AST*：增量语法高亮聚焦编辑器即时着色与线性性能，若未来需语义重构/类型高亮，可在独立可选工具链中演进而非污染核心框架。

## 验收与门禁标准

1. **包体积与特性矩阵**：
   - `cargo build -p forma-text --no-default-features` 与 `cargo test -p forma-text --no-default-features` 通过且零告警；
   - `cargo test -p forma-text`（默认全开）通过（33/33）；
   - `cargo build --profile release-small -p forma-embedded-demo` 产出 `< 1 MiB` 二进制（实测 `435,776 B`）；
   - 三个目标的 `release` → `release-small` 实测体积均经 `forma size-report` 校验达标：`forma-embedded-demo` `624,976 B` → `435,776 B`（`-30.27%`）、`forma-workbench` `11,530,400 B` → `8,641,008 B`（`-25.06%`）、`forma`（`forma-cli`）`10,503,232 B` → `7,902,464 B`（`-24.76%`）。
2. **CLI 与全仓不变量**：
   - `cargo test -p forma-cli` 覆盖 `size-report` 预算边界、节省百分比、文本/JSON 输出及缺失路径错误处理；
   - `cargo clippy -p forma-text -p forma-cli --all-targets -- -D warnings` 通过；
   - `cargo fmt --all --check`、`cargo test --workspace`、`cargo run -q -p forma-cli -- arch-lint`（11 核心 crate、零未登记外依、零非法跨层依赖）在合拢后全绿。
