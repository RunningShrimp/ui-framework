# SPEC-V4-05: 54 项空转能力批量收割、Fenwick 虚拟列表与 DevEx 真实化

> **状态**：Draft · **日期**：2026-12-30 · **波次**：Wave 40（`P1-5`）  
> **代码基线**：`HEAD` `44aef71`  
> **所属 Crate / 目录**：`crates/forma-rust-dsl/` · `packages/forma-ts/` · `crates/forma-runtime/src/collections.rs` · `crates/forma-cli/src/dev.rs` · `crates/forma-runtime-ts/` · `apps/forma-inspect/` · `examples/{android-e2e,forma-ios-host,forma-ohos-host,forma-shell-web-demo}/`  
> **追踪审计项**：全部 **18 个锚点 / 54 对空转能力**（见 [TASK-CHARTER.md](./TASK-CHARTER.md) §2.4）+ `PC-07`  
> **关联文档**：[TASK-CHARTER.md](./TASK-CHARTER.md) · [ADR-017](../../adr/ADR-017-CODE-IS-A-LIABILITY.md) · [ADR-024](../../adr/ADR-024-ERGONOMIC-V2-RADICAL-REDESIGN.md)

---

## 1. 现状审计（Grounded Current-State Audit）

| 缺陷域 | 精确文件与行号 | 实证问题 |
| --- | --- | --- |
| 54 对高性价比空转能力 | 见 `.audit/cross_redteam.json` `idle_capabilities` | 底层 `T1`–`T5` 已达 `L2`/`L3`（如 `T2-03` 零拷贝 Taffy 0.9、`forma-rust-dsl` ~61 控件、`text_edit`、`accesskit`、`events`），但 Android/iOS/HarmonyOS-PC/HarmonyOS-Mobile/Web/Linux 上层 DSL、宿主示例或契约测试未接通，导致功能域长期停留 `L1` |
| `Forma-TS` 目录落后 | `packages/forma-ts/`, `crates/forma-rust-dsl/src/widgets/` | `Forma-TS` 导出控件少于 Rust DSL，缺跨前端导出清单差集门禁 |
| 虚拟列表退化 `O(N)` | `crates/forma-runtime/src/collections.rs:284-316` | `VirtualWindowState::measured` 无界增长，一旦存在任意测量变高行，`window()` 退化为 `O(N)` / `O(N log M)` 扫描；缺真实节点复用；`sticky_header` 仅装饰性实现 |
| `forma dev` 冒充热重载 | `crates/forma-cli/src/dev.rs:5,375`, `lib.rs:103`, `scaffold.rs:472` | CLI/脚手架宣称热重载，但 `dev.rs` 仅轮询 mtime + 整进程重启，未连接已有的原子 `TsRuntime::reload_script` 与 `SignalSnapshot` |
| `forma-inspect` 假数据与断链 | `apps/forma-inspect/src/{ui/mod.rs:194,query.rs:432,overlay_pane.rs:101,inspect.rs:33}` | `frame_ms = 2.1` 硬编码；`memory.gpu_bytes = null` 硬编码；`render_overlay_buffer` 在 `main.rs` 未接线；`since_gen` 是死参数；缺响应式图与渲染批次探针 |

---

## 2. 破坏性变更与删除清单（ADR-017）

| 删除 / 替换目标 | 位置 | 替代方案 |
| --- | --- | --- |
| `VirtualWindowState::window()` `O(N)` 线性扫描 | `crates/forma-runtime/src/collections.rs:284-316` | Fenwick 树（树状数组）前缀和 `O(log N)` 查询/更新 + 定容槽位池回收 |
| `dev.rs` 盲目整进程重启（针对 TS/DTCG 变更） | `crates/forma-cli/src/dev.rs:375` | 经本地 IPC RPC 触发 `TsRuntime::reload_script` + `SignalSnapshot` 保留状态（仅 Rust 源码变动才触发增量重编译重启） |
| `frame_ms = 2.1` 与 `memory.gpu_bytes = null` 硬编码 | `apps/forma-inspect/src/ui/mod.rs:194`, `query.rs:432` | 接入 `FrameTelemetry` 与 `GpuBackend` 实时分配计数器 |
| `inspect.rs:33` 死参数 `since_gen` | `apps/forma-inspect/src/inspect.rs:33` | 实际按节点世代差分过滤响应 |
| 鸿蒙硬编码 `Standard` 主题 | `examples/forma-ohos-host/` / `crates/forma-platform/src/harmonyos/` | 绑定 OS 外观事件到 `ThemeProvider`（随 `PC-07` 修复） |

---

## 3. 核心架构与精确 API 契约

### 3.1 54 对空转能力统一收割契约

针对 18 个 `cross_ref_tags` 建立单一可执行契约套 `tests/idle_harvest_matrix.rs`，验证以下上层绑定全量打通：
- **核心控件与布局**（`layout_solver_flex_grid`, `widget_catalog_state`, `virtual_scroll_large_list`）：在 Android/iOS/OHOS-PC/OHOS-Mobile/Web 宿主示例导出统一 `showcase` 场景（覆盖 Flex/Grid、~61 控件、`LazyList` 回收）。
- **文本与输入**（`rich_text_editing_selection`, `text_shaping_complex_scripts`, `glyph_atlas_subpixel_render`, `ime_composition_preedit`, `input_multimodal_pointer_key`, `focus_navigation_routing`）：绑定 `TextInput`/`RichEditor`/BiDi/图集预热/焦点环/IME preedit 回调至上层 SDK。
- **外观、窗口与诊断**（`theme_dark_mode_tokens`, `multi_window_lifecycle`, `frameless_titlebar_backdrop`, `heterogeneous_dpi_scaling`, `a11y_semantic_tree_ai`, `perf_memory_zerocopy_footprint`, `gpu_backend_fallback_rendergraph`, `surface_loss_hal_ffi`, `devex_hotreload_inspector_ci`）：
  - 统一 `ThemeProvider` 接入 Linux Portal Settings、OHOS `ConfigurationUpdate`、Android `uiMode`、iOS `UITraitCollection`；
  - Web 暴露 `WebSurface` 上下文丢失/恢复回调与诊断面板（衔接 W36 补齐的 listener）；
  - 非桌面端暴露帧耗/内存水位/渲染阶梯诊断 API；
  - Wayland 暴露 `zxdg_toplevel_decoration_v1` 无边框/拖拽 API。

### 3.2 `Forma-TS` 与 `forma-rust-dsl` 零差集契约

- 在 `forma-cli codegen-ir` 增加 `--check-widget-catalog` 子校验：自动提取 `forma-rust-dsl` 的 `CORE_WIDGET_META` / 公共控件导出集合与 `packages/forma-ts/src/` 导出清单做集合差集检查，差集必须 `== 0`。

### 3.3 Fenwick 树变高虚拟列表与真实 `sticky_header`（`collections.rs`）

```rust
/// O(log N) 变高前缀和索引（替代无界 HashMap 线性扫描，SPEC-V4-05-R3）。
pub struct FenwickHeights {
    tree: Vec<f64>,
    values: Vec<f64>,
    default_height: f64,
}
impl FenwickHeights {
    pub fn set_height(&mut self, index: usize, height: f64); // O(log N)
    pub fn prefix_sum(&self, count: usize) -> f64;          // O(log N)
    pub fn find_offset(&self, scroll_y: f64) -> usize;      // O(log N) 二分抬升
}
```
- `VirtualWindowState` 复用可见窗口 ± overscan 的 `NodeId` 池（零滚入滚出反复 alloc/free），并将当前可见分组的 `sticky_header` 真实钳位到视口顶部 `y = clamp(section_y, scroll_y, next_section_y - header_h)`。

### 3.4 `forma dev` 有状态热重载 RPC

- 在 `forma-cli/src/dev.rs` 启动本地 Loopback / Unix socket RPC 服务（复用 `attach` 端口机制）。
- 文件监控器监听 `.ts`/`.js`/DTCG `.json` 变更时：发送 `{ "method": "dev/reload_script", "params": { "bundle": "..." } }`，宿主执行 `TsRuntime::reload_script` 并通过 `SignalSnapshot` 保留全部响应式信号与进程 PID，返回耗时 `ms` 与错误堆栈。

### 3.5 `forma-inspect` 真实探针与性能剖析视图

- `apps/forma-inspect/src/main.rs` 接线 `overlay_pane::render_overlay_buffer`；
- `query.rs` 用真实 `GpuBackend::allocated_bytes()` 填充 `memory.gpu_bytes`（CPU-only 时显式填 `0` 与 `backend: "cpu"` 而非伪 `null`）；
- `ui/mod.rs` 读取 `FrameTelemetry.last_frame_ms`；
- `inspect.rs` 按 `since_gen` 仅返回 `node.gen > since_gen` 的增量节点；
- 新增 `ProfilerSnapshot { reactive_eval_count, reactive_duration_us, render_batches, draw_calls }` 驱动响应式图与渲染批次视图。

---

## 4. 规范性需求（Normative Requirements）

- **SPEC-V4-05-R1（54 空转收割）**：TASK-CHARTER §2.4 中全部 18 个锚点 / 54 对空转能力 MUST 在对应宿主/DSL/SDK 中暴露真实可调用 API 并纳入自动化契约测试。
- **SPEC-V4-05-R2（双前端目录一致）**：`packages/forma-ts` 导出的控件集合 MUST 与 `forma-rust-dsl` 公共控件清单完全对齐（差集 == `0`），并接入 CI 门禁。
- **SPEC-V4-05-R3（`O(log N)` 虚拟列表）**：`VirtualWindowState` MUST 采用 `FenwickHeights` 实现 `O(log N)` 变高滚动定位，启用 `NodeId` 槽位回收与真实 `sticky_header` 位置钳位，且 10 万条目单帧滚动耗时 `<= 1.0 ms`。
- **SPEC-V4-05-R4（真有状态热重载）**：`forma dev` 对 TS/DTCG 变更 MUST 通过 RPC 调用 `TsRuntime::reload_script` 并经 `SignalSnapshot` 保留状态与进程 PID，严禁整进程重启冒充热重载。
- **SPEC-V4-05-R5（真实 `forma-inspect`）**：`forma-inspect` MUST 清除全部硬编码假指标（`2.1`、`null`）、接线 `render_overlay_buffer`、生效 `since_gen` 差分并提供响应式与渲染批次探针。

---

## 5. 可证伪机检验收标准（Acceptance Criteria）

- **SPEC-V4-05-AC1**：`cargo test --test idle_harvest_matrix` 全绿，断言 18 锚点 / 54 对能力全部有真实非 stub 绑定。
- **SPEC-V4-05-AC2**：`cargo run -q -p forma-cli -- codegen-ir --check-widget-catalog` 退出码 `0`（差集 == `0`）。
- **SPEC-V4-05-AC3**：`cargo test -p forma-runtime virtual_window_100k_variable_height_bench_and_sticky_clamp` 通过；`forma bench` 中 100k 变高列表单帧滚动耗时 `<= 1.0 ms`（且滚动 500 步 `NodeId` 活跃数恒定在窗口大小内）。
- **SPEC-V4-05-AC4**：`forma dev` 热重载集成测试：修改计数 UI 文案并保存后，验证宿主进程 PID 相同、计数器 `Signal` 值保持为变更前（如 `7`）、界面文本已更新。
- **SPEC-V4-05-AC5**：`! rg -n "frame_ms\s*=\s*2\.1|gpu_bytes:\s*None" apps/forma-inspect/src/` 退出码 `0`（零硬编码假指标）。
- **SPEC-V4-05-AC6**：`forma-inspect` 测试验证：`since_gen` 增量查询仅返回新变更节点；`overlay_pane` 渲染出非空像素；`frame_ms` 随人工注入 10ms 延迟从 `<5ms` 升至 `>=10ms`。
- **SPEC-V4-05-AC7**：`ThemeProvider` 单测验证 Linux Portal/OHOS `ConfigurationUpdate`/Android `uiMode`/iOS `UITraitCollection` 深色与高对比切换实时更新 token。
- **SPEC-V4-05-AC8**：统一双系统退出门禁全绿。

---

## 6. 交付产物清单（Deliverables / Artifacts）

| 产物类型 | 精确路径 | 说明 |
| --- | --- | --- |
| 空转能力契约与绑定 | `tests/idle_harvest_matrix.rs`, `crates/forma-rust-dsl/`, `examples/{android-e2e,forma-ios-host,forma-ohos-host,forma-shell-web-demo}/` | 54 对空转能力暴露与宿主契约测试 |
| 双前端目录校验 | `packages/forma-ts/`, `crates/forma-cli/src/codegen_ir.rs` | `Forma-TS` 补齐控件 + `--check-widget-catalog` |
| Fenwick 虚拟列表 | `crates/forma-runtime/src/collections.rs` | `FenwickHeights`、节点槽位复用、真实 `sticky_header` |
| 有状态热重载 RPC | `crates/forma-cli/src/dev.rs`, `crates/forma-runtime-ts/` | `dev/reload_script` RPC + `SignalSnapshot` 保活 |
| 真实 `forma-inspect` | `apps/forma-inspect/src/{main.rs,ui/mod.rs,query.rs,overlay_pane.rs,inspect.rs}` | 实时 `frame_ms`/`gpu_bytes`/overlay/`since_gen`/Profiler |
| 验收证据产物 | `docs/acceptance/wave-40-harvest-and-devex.md` | 100k 滚动基准、PID/Signal 保活日志、Inspector 实时采样 JSON |
