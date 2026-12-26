# SPEC-02：微内核纯化、引擎聚合根封装与统一 `UiCommand` IR

> **覆盖波次**：Wave 2 · **上游决策**：[ADR-018](../adr/ADR-018-RADICAL-REFACTOR-AND-BOUNDARY-CONSOLIDATION.md) · **任务映射**：`W2-T1`–`W2-T7`（[IMPLEMENTATION-PLAN.md](./IMPLEMENTATION-PLAN.md)）  
> **关闭的历史缺陷**：P0 子树卸载泄漏、P0 列表几何错乱、P0 多窗失身份、P0/五路坐标分裂、P1 循环不回滚、P1 双前端不等价、P1 缓存/收敛死代码。

---

## 1. 纯化 `forma-kernel` 规格（`SPEC-02-R1`）

- **`SPEC-02-R1.1`（职责收敛与 LOC 预算）**：
  - `crates/forma-kernel/src/` `MUST` 仅保留：`id`、`dirty`、`error`、`tree`、`reactive`、`schedule`、`events`、`determinism` 及精简纯端口 Trait（`RenderTarget`/`DesignLanguagePack`/`SurfaceRole` 值对象）。
  - 迁出：`compact.rs`、`hitl.rs`、`transaction.rs`、`PayloadValue`、`AgentToolProvider` → `forma-ax`；`AccessKit` 线编码器 → `forma-platform`（三套合并为 1 套版本化编码器，修复缺 payload 先写头部的流错位 Bug）；`telemetry.rs` → `forma-runtime`。
  - 删除 0 调用死代码：`registry.rs`、`ServicePlugin`、`CustomElement`。
  - 纯化后 `forma-kernel/src` 生产代码 `SHOULD ≤ 2,200` 行，零外部依赖，`--no-default-features` 编译通过。
- **`SPEC-02-R1.2`（`NodeArena` 不变量）**：
  - `InsertPos::Append` `MUST` 利用 `last_child` 实现 O(1) 追加。
  - `insert_child` `MUST` 在 `detach_internal` **之前**完成越界与环校验，失败时树结构 100% 不变。
  - `clear_flags` `MUST NOT` 递增 `scene_epoch`。
  - `collect_subtree` `MUST` 为迭代实现（防深树栈溢出），零每节点临时 `Vec` 分配。
- **`SPEC-02-R1.3`（`ReactiveGraph` 与帧前回滚）**：
  - `flush()` `MUST` 按拓扑深度执行 Effect，禁止因槽位复用倒置父子 Effect 顺序。
  - `flush()` `MUST NOT` 吞掉 Effect 内 `pull` 错误，必须向上返回完整 `FormaError::ReactiveCycleDetected { cycle }`。
  - 引擎在 P1 入口 `MUST` 记录脏 Signal 事务快照（写前日志）；当单帧重入达 `MAX_REACTIVE_DEPTH (64)` 触发熔断时，**`MUST` 将本帧写入的业务 Signal 回滚至 P1 前状态**，解除帧写限制，并保留诊断详情供查询（修复 `0 → 64` 脏状态残留问题）。
- **`SPEC-02-R1.4`（`EventBus` 安全与内存）**：
  - 监听器 `MUST` 按 `NodeId` 索引存储（派发复杂度为 O(链深 × 节点监听数)）。
  - `remove_listener` / `remove_node_listeners` `MUST` 立即 `Option::take` 丢弃 `Rc<dyn Fn>` 闭包，禁止悬空保活。
  - Agent 合成事件保护盾 `MUST` 检查 **`target` 及其全部祖先链**，严禁点击受保护按钮的子标签通过冒泡绕过。
- **`SPEC-02-R1.5`（`VirtualClock` 语义）**：修复为 `Rc<Cell<u64>>` 或显式 `&mut VirtualClock`，禁止 doc 写共享实则值拷贝。

---

## 2. `forma-runtime` 与 `FrameEngine` 聚合根规格（`SPEC-02-R2`）

合并原 `forma-engine` + `forma-shell` + `forma-shell-native` 为 `forma-runtime`：

### 2.1 六个内聚聚合/服务 + 零 `pub` 内部表门面

```rust
// 目标架构示意（非完整实现）
pub struct FrameEngine {
    scene: SceneGraph,            // 私有：唯一节点树 + 紧凑按 NodeId.index 存储的节点数据
    geometry: GeometryIndex,      // 私有：单次遍历产出的世界坐标、裁剪区与绘制序
    layout: LayoutSubsystem,      // 私有：真正调用 taffy::compute_cached_layout
    text: TextEditorService,      // 私有：caret / selection / history / redo / IME
    visual: VisualThemeService,   // 私有：ResolvedTokenSet / AdaptiveEnvironment / SurfaceMaterial
    motion: MotionRuntime,        // 私有：scroll / inertia / fades
    input: InputRouter,           // 私有：逆序命中 / pointer capture / HitSlop / focus
    scheduler: FrameScheduler,    // 私有：P0–P7 状态机
    bus: EventBus,                // 私有
}
```

- **`SPEC-02-R2.1`（零 `pub` 内部表）**：`FrameEngine` `MUST NOT` 暴露任何 `pub` 的 `BTreeMap`/`Vec`/子系统字段；8 个外部 crate `MUST` 仅通过聚合根命令方法与只读查询接口访问。
- **`SPEC-02-R2.2`（原子 `unmount_subtree`）**：
  - `FrameEngine::unmount_subtree(&mut self, root: NodeId) -> Result<(), FormaError>` `MUST` 在树仍可遍历时收集完整子树（含 `root`），一次性清理：`tree`、`styles`、`leaf_texts`、`visual` 颜色/角色/材质、`scroll`/`inertia`/`fades`、`text` 编辑态/历史/组合态、`layout` 缓存、`ax` 节点、`action_intents`、`bus` 监听器；若 `focus` 落于被删子树，`MUST` 自动清除焦点并触发失焦。
  - 删除后对任意已卸载句柄的查询 `MUST` 返回 `None` 或 `Err(FormaError::Disposed)`。
- **`SPEC-02-R2.3`（单一世界坐标 `GeometryIndex`）**：
  - 每帧 P3 排版结束后 `MUST` **单次遍历**生成 `GeometryIndex`，每活节点保存：
    `world_rect: Rect`（累加祖先偏移 + `fade` − 祖先 `scroll`）、`clip_rect: Option<Rect>`（同时裁剪 `overflow.x` 与 `overflow.y`）、`paint_order: u32`。
  - **以下 5 个消费者 `MUST` 全部只读 `GeometryIndex`**：
    1. `PaintRecorder`（绘制）
    2. `InputRouter::hit_test`（**按 `paint_order` 降序**命中顶层元素，修复重叠兄弟点中底层 Bug）
    3. `HitSlopGuard`（按需惰性检测，取消每鼠标移动全树 O(N²) 预扫）
    4. `AccessibilitySync`（AccessKit v3 输出世界坐标 + 真正增量 `changed`/`removed`）
    5. `CompactSnapshot`（`@eN` `hit_rect`）
- **`SPEC-02-R2.4`（真 `DirtyFlags`、真 Taffy 缓存与真收敛循环）**：
  - 删除 `layout_inputs()` / `scene_input_digest()` 全表 FNV 指纹哈希；一切节点/样式/文本/`glass_opacity`/`fade` 写入均由 `SceneGraph` / `VisualThemeService` 精确置位 `DirtyFlags`。
  - `forma-layout` `MUST` 在 `compute_child_layout` 内真正调用 `taffy::compute_cached_layout`，`dirty_roots` 失效 `MUST` 向上传播至祖先链；删除坏掉的 `forma-layout::hit_test`。
  - 修复 P3 首轮排版返回 `Changed(0.0)` 的死代码：首轮测量后若任意节点（含后代）最大尺寸变动 `> LAYOUT_HYSTERESIS_DP (4.0)` `MUST` 触发下一轮（上限 `MAX_LAYOUT_PASSES = 4`）。
  - `scene_reused == true` 时 `MUST NOT` 调用 `refresh_glyphs`、**`MUST NOT` 克隆 `prev_scene`**。
  - P7 `@eN` 快照构建 `MUST` 为惰性/按需（仅在语义脏且有 MCP 客户端请求时构建，稳态 60/120fps 零 YAML 开销）。
- **`SPEC-02-R2.5`（输入、编辑与多窗身份）**：
  - `PointerDown` 记录 `captured_target`；`PointerUp` 仅当命中同一目标或处于合法捕获态才合成 `Click`。`Wheel` 仅执行一次命中测试。
  - `set_leaf_rich_text` `MUST` 保留节点既有 `multiline` 属性；修复 `text_edit_target` 逆序 DFS Bug。
  - `WindowSession` 独立持有 `FrameEngine`、`PresentPlanner`、`AccessibilityMirror` 与 `ImeState`；`PresentTarget::present` 签名 `MUST` 为 `present(&mut self, window: WindowId, frame: &PixelBuffer, damage: &[Rect]) -> Result<(), FormaError>`。

---

## 3. `forma-ax` 拆分与安全契约（`SPEC-02-R3`）

- **`SPEC-02-R3.1`（三层拆解）**：将 `forma-ax/src/server.rs`（5,715 行）拆分为：
  1. `transport`：合并 `AxServer::handle_line` 与 `GovernedSession::handle_line` 为唯一 JSON-RPC 2.0 主循环；
  2. `use_cases`：只读查询（`inspect_tree`/`inspect_node`/`audit_ergonomics`/`capture_frame`）**仅接受不可变 `&SceneSnapshot` 值**；变更工具仅经授权 `CommandSink` 提交；
  3. `governance`：`GovernanceGate` + 单份 SHA-256 `AuditJournal`。
- **`SPEC-02-R3.2`（清理死模块）**：删除 0 生产调用的 `ws.rs` 与 `genui.rs`；将 `injection.rs` 对抗语料迁至 `crates/forma-ax/tests/`。
- **`SPEC-02-R3.3`（不可伪造 HITL 凭证）**：`HitlApprovalProof` 与 `CapabilityToken` 的内部字段 `MUST` 为私有，仅可由 `HitlLedger::issue(...)` 构造，且执行高危工具时 `MUST` 调用 `HitlLedger::redeem` 一次性核销（防重放）。
- **`SPEC-02-R3.4`（主题切换单路径无静默回退）**：`set_adaptive_env` `MUST` 委托 `forma-design` 统一解析；传入未知 DLP ID 时 `MUST` 返回显式 `Err(FormaError::InvalidOperation)`，**严禁**静默回退 `DefaultPack` 或用 `..EnvironmentInput::default()` 静默固定平台为 macOS。

---

## 4. 统一 `UiCommand` IR 与双前端真对拍（`SPEC-02-R4`）

### 4.1 共享 `UiCommand` IR（消灭双端维护与每帧 JSON）

```rust
pub enum UiCommand {
    CreateNode { id: TempOrNodeId, kind: NodeKind, key: Option<String> },
    UpdateProps { id: TempOrNodeId, patch: NodePropPatch }, // 覆盖 layout/color_role/surface/ax/checked/disabled/value/name/overflow
    SetText { id: TempOrNodeId, text: String, multiline: bool },
    InsertChild { parent: TempOrNodeId, child: TempOrNodeId, index: usize },
    RemoveSubtree { id: TempOrNodeId },                     // 调用唯一 FrameEngine::unmount_subtree
    BindAction { id: TempOrNodeId, action: ActionId },      // 直接绑定 ActionId(u32)
    Commit { root: TempOrNodeId },
}
```

- **`SPEC-02-R4.1`**：`Forma-Rust`（`forma-rust-dsl`）与 `Forma-TS`（`forma-runtime-ts`）`MUST` 均通过 `UiCommandExecutor` 提交 `Vec<UiCommand>`；两者均 `MUST NOT` 直接读写 `FrameEngine` 内部表。
- **`SPEC-02-R4.2`（TS 二进制批量通道）**：QuickJS 与 Rust 之间 `MUST` 使用 `ArrayBuffer` 批量提交 `UiCommand`，消除每节点三次 `JSON.stringify`/`parse` 往返；`FormaTS` 内部 keyed diff `MUST` 使用 `Map`（禁止 `{}` 原型链碰撞），修复 `defineView` 双重渲染。
- **`SPEC-02-R4.3`（单份内核响应式与 ESM DX）**：
  - QuickJS `signal`/`memo`/`effect`/`Owner` `MUST` 绑定 `forma-kernel::ReactiveGraph`（暴露 `.value` getter/setter 与自动 `Owner` 释放），删除 `packages/forma-ts/src/forma.js` 独立响应式克隆。
  - JS 动作分发 `MUST` 使用 `ActionId(u32)` → JS 回调表（支持 `onTrigger: () => count.value++`），**废除**按按钮中文文本轮询 `pollActions()`。
  - `oxc_*` TS 剥型/转译改为可选 `transpile` feature（不再仅放 `dev-dependencies`），提供 `"forma/ui"` 标准 ESM 模块导出与 `.d.ts` 编译契约测试。
- **`SPEC-02-R4.4`（修复 `CollectionView` 列表几何）**：占位项（top/bottom spacer）与逻辑数据项 `MUST` 具有**稳定且互不冲突的身份 key**，固定行高不可被 flex 压缩，滚动偏移仅应用一次；10,000 行场景下首末可见逻辑 ID、绝对 `y`、半行滚动与焦点跟随均精确正确。

---

## 5. 可证伪验收标准（Acceptance Criteria）

| ID | 验收测试 | 断言条件 |
| --- | --- | --- |
| `SPEC-02-AC1` | `unmount_subtree_returns_all_tables_to_baseline` | Rust 与 TS 分别插入/卸载单按钮 **1,000 轮**后，子节点/styles/leaf_texts/colors/ax/listeners/scroll/focus 计数全部精确回到初始基线，旧 `NodeId` 查询失败 |
| `SPEC-02-AC2` | `collection_view_10k_rows_geometry_exact` | 10,000 行 × 40dp 高 × `360×320` 视口：偏移 `0`、`20`（半行）、`396,000` 时首末逻辑行高恒为 `40.0`、绝对 `y` 精确、占位与数据项无复用 |
| `SPEC-02-AC3` | `geometry_index_unifies_paint_hit_ax_and_slop` | 嵌套按钮全局 `x=60,y=40` 时，绘制、`hit_rect`、AccessKit v3、`slop_rect` 与命中测试四方返回值误差 `<= 0.01dp` |
| `SPEC-02-AC4` | `overlapping_siblings_hit_top_painted_node` | 后绘制的兄弟节点重叠覆盖前者时，点击重叠区命中后者（顶层） |
| `SPEC-02-AC5` | `reactive_cycle_rolls_back_frame_state_and_reports_error` | 自写信号 `0→64` 熔断后，返回 `ReactiveCycleDetected`，信号值**回滚为 `0`**，下一合法帧可正常运行 |
| `SPEC-02-AC6` | `taffy_cache_hit_and_multipass_convergence` | 仅改单一叶子文本时未受影响兄弟子树 Taffy 缓存命中 `> 0`；构造需第二轮收敛的内容确切执行 `pass_count == 2` |
| `SPEC-02-AC7` | `event_bus_shield_blocks_bubbled_child_click` | Agent 合成点击受保护按钮的子 `Text` 节点时，保护盾仍拦截并返 `SyntheticInputBlocked` |
| `SPEC-02-AC8` | `hitl_proof_cannot_be_forged_or_replayed` | 外部包无法结构体字面量构造 `HitlApprovalProof`；同一凭证第二次执行高危工具返回 `Err` |
| `SPEC-02-AC9` | `two_windows_same_size_never_cross_present` | 两扇同尺寸窗口分别绘红/蓝，交替焦点、最小化、关闭首窗后次窗像素仍纯蓝 |
| `SPEC-02-AC10` | `parity_exercises_high_level_forma_ts_and_rust_dsl` | `tests/parity/` 通过 `"forma/ui"` 与 `forma-rust-dsl` 运行动态改文案/勾选/禁用/keyed 重排/主题切换，逐步断言可见字、AX 名、状态、节点复用与像素一致 |
