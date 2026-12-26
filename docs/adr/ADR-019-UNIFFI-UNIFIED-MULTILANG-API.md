# ADR-019 UniFFI 统一多语言 API 与跨语言布局引擎

> **状态**：Accepted（已落地验证） · **日期**：2026-12-27  
> **依据**：[UNIFFI-MULTILANG-LAYOUT-DESIGN.md](../research/UNIFFI-MULTILANG-LAYOUT-DESIGN.md) · [ADR-017](./ADR-017-CODE-IS-A-LIABILITY.md) · [ADR-018](./ADR-018-RADICAL-REFACTOR-AND-BOUNDARY-CONSOLIDATION.md)  
> **关联范围**：外置绑定包 `bindings/forma-uniffi/`；不修改 [ADR-018](./ADR-018-RADICAL-REFACTOR-AND-BOUNDARY-CONSOLIDATION.md) 锁定的 `crates/` 11 核心 crate 分层与拓扑。

## 背景

ADR-018 将 FormaUI 收敛为 11 个核心 Rust crate，并完成了 `forma-layout`（Taffy 0.9.2 零拷贝适配器）、`forma-text`（Parley 0.14.0）、`FUIC` v1 二进制 `UiCommand` IR 与 `FrameEngine` 聚合根的边界固化。当前外部宿主（Swift / Kotlin / Python）以及 C++/C#/Go/Dart/React Native JSI 社区生态仍缺少单一、强类型、低维护成本的多语言导出面；同时，跨语言 UI 框架在 FFI 边界长期受制于三大工程瓶颈：逐节点调用放大、高频文本测量回调、以及非 `Send` 响应式/命令运行时（内部含 `Rc<RefCell<...>>`）与多线程宿主应用的冲突。

遵循 [ADR-017](./ADR-017-CODE-IS-A-LIABILITY.md)「每一行代码都是负担」，禁止为每种语言各自维护手写 C-ABI 胶水或引入第二套 `.udl` 描述真源。

## 决策

### 1. 外置 `bindings/forma-uniffi/` 拓扑，保持 11 核心 Crate 不变

- 在工作区根目录新增外置成员 `bindings/forma-uniffi/`（`cdylib` + `staticlib` + `rlib`），与 `examples/`、`tests/` 同级，**严禁放入 `crates/`**。
- `crates/` 下核心 crate 数量严格维持 **11**，`forma-kernel` 保持零外部依赖与 `no_std`。
- `uniffi` 外部依赖仅允许出现在 `bindings/forma-uniffi/`，并须在 `docs/design/DEPENDENCY-REGISTRY.md` 登记。

### 2. 采用 Rust 2024 proc-macro UniFFI + 内置 `uniffi-bindgen`，零 `.udl`

- 统一使用 Mozilla UniFFI proc-macro 注解作为多语言契约唯一真源，**禁用 `.udl` 文件**，杜绝 Rust 实现与接口描述双源漂移。
- 通过包内 `uniffi-bindgen` CLI 与 `uniffi.toml`、`scripts/gen-uniffi-bindings.sh` 生成一等目标绑定（Swift / Kotlin / Python），并为社区生成器（C++ / C# / Go / Dart / React Native JSI）保留统一脚手架入口。

### 3. 双模式 `FormaLayoutEngine` + `ForeignTextMeasurer`

- 独立导出对标 Yoga / Taffy C 绑定的 `FormaLayoutEngine`（内部以 `Mutex<LayoutEngineInner>` 保护 `NodeArena`、`StyleTable`、`LayoutCacheTable` 与可选测量器）。
- **Mode A（默认）**：内置 `forma-text`（Parley 0.14.0）测量，零跨语言回调，保证跨端排版确定性一致；透传 `cjk-segmentation` 特性以支持瘦身（关闭可省约 `3.08 MB`）。
- **Mode B（可选）**：允许宿主注入 `#[uniffi::export(with_foreign)]` 的 `ForeignTextMeasurer: Send + Sync`（如 Swift `CoreText`、Kotlin `StaticLayout`），在当前调用线程原地同步回调（零线程跳转），并由 `LayoutCacheTable` 缓存与脏子树裁剪抑制重复测量。
- 布局输出提供 `compute_all_layouts` 扁平 `Vec<FfiNodeLayout>` 单次返回，节点句柄复用 `((generation as u64) << 32) | (index as u64)` 双射编码。

### 4. 单线程 Actor `FormaSession` + `FUIC` v1 双轨批处理

- 因 `ReactiveGraph` 与 `UiCommandExecutor` 持有 `Rc<RefCell<...>>`（`!Send + !Sync`），`FormaSession` 采用**单线程 Actor 隔离**（专属 `std::thread` + `sync_channel`）：外部句柄 100% `Send + Sync`，零 `unsafe impl Send/Sync`，`close()` 与 `Drop` 保证线程确定性回收。
- 变更路径采用双轨批处理消除逐节点 FFI 放大：
  - **热路径**：`apply_command_batch(bytes)` 直通 `forma_runtime::decode_batch`（`FUIC` v1 二进制 `UiCommand` IR）；
  - **易用路径**：`mount_view(FfiViewNode)` 单次声明式挂载。
- 完整暴露生命周期、DLP/主题切换、W3C DTCG 2025.10 JSON 注册（`DlpRegistry::register_dtcg_json`）、指针/键盘/滚动输入、`tick()`（返回含 `fired_actions` 的 `FfiFrameReport`）、RGBA/PNG 渲染、AX JSON 快照、`hit_test`、`action_center`（基于 `world_rect` 合成）以及顶层辅助函数（`forma_uniffi_version`、`contrast_ratio`、`safe_area_insets`）。

### 5. 错误映射、安全边界与 `arch-lint` 同步约束

- 统一将 `forma_kernel::FormaError` 映射为扁平枚举 `FormaFfiError`（`Result<T, FormaFfiError>`），库内零 `unwrap`/`expect`，所有公共导出项附 `///` 文档注释。
- 业务与封装代码严禁手写 `unsafe` 或暴露公有裸指针。
- 实施 `bindings/forma-uniffi/` 时必须同步更新 `crates/forma-cli/src/arch_lint.rs`：将 `"forma-uniffi"` 加入 `OUTER_MEMBERS`，并将源码扫描目录从 `["crates", "examples", "tests"]` 扩展至包含 `"bindings"`；若 UniFFI proc-macro 展开的内部脚手架产生 `unsafe` token，仅允许以最小豁免备案且绝不放开业务模块。

## 后果与备选方案

- **正向收益**：一套 Rust 契约同步产出 Swift / Kotlin / Python 与社区语言 SDK；`FormaLayoutEngine` 可独立作为跨语言布局引擎复用；Actor 隔离与 `FUIC` v1 批处理同时解决线程安全与 FFI 调用放大问题；核心 11 crate 图与 `forma-kernel` 零污染。
- **代价与风险**：
  - 每次 `FormaSession` 方法调用包含一次轻量的同进程线程通信（`sync_channel`），高频细粒度修改应一律走 `apply_command_batch` 或 `mount_view`；
  - `uniffi` proc-macro 引入少量编译期依赖与脚手架体积，但严格隔离在 `bindings/forma-uniffi/`。
- **已否决备选方案**：
  - *手写 C-ABI / `cbindgen`*：缺少安全错误/Callback Trait/生命周期自动映射，每新增接口需多端同步手写胶水，违反 ADR-017 且易引入 UB；
  - *`.udl` 描述文件路线*：与 Rust 源码构成双份真源，维护漂移成本高；
  - *`flutter_rust_bridge`*：强绑定 Dart/Flutter 工具链假设，不适合作为通用的 Swift/Kotlin/Python 统一导出层；
  - *`unsafe impl Send for FrameEngine`*：直接导致跨线程 `Rc`/`RefCell` 数据竞争与 UB，绝对禁止。
