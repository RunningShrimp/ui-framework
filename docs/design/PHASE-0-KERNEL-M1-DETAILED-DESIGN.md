# FormaUI Phase 0 / 内核 M1 详细设计(实现规范)

> 状态:已评审可实施 · 上游依据:`docs/architecture/FORMAUI-ARCHITECTURE-MASTER.md`、
> `core-engine-and-ergonomic-api.md`(§2/§4/§5/§6)、`docs/adr/ADR-001~004`
> 范围:Phase 0 工作区脚手架 + `forma-kernel` 里程碑 M1(响应式 DAG、保留节点树、脏标记与调度守卫)。

## 1. 里程碑与范围

| 里程碑 | 内容 | 出口判据 |
| --- | --- | --- |
| **M0 脚手架** | Cargo workspace、5 个 crate 骨架、AGENTS.md(≤3000 字符)、rustfmt/clippy 配置 | `cargo build && cargo test && cargo fmt --check && cargo clippy -- -D warnings` 全绿 |
| **M1 内核核心** | `forma-kernel`:error / id / dirty / tree / reactive / schedule / extension(契约) / determinism(时钟) / events(占位) | M1 测试集(≥25 条行为化单测)全绿;kernel 零外部依赖、零 `unsafe`、LOC ≤ 15k |
| **M2+(后续)** | 事件总线与焦点、扩展注册表落地、ErrorBoundary 子树、checkpoint 回放、Taffy/Parley 接入、podman Linux 验证矩阵 | 各自另行设计 |

不在本设计内:GPU 渲染、TS 前端、DLP、MCP Harness(Phase 2+)。

## 2. 工作区布局与依赖红线

```
crates/
  forma-kernel    # 微内核。依赖:无(仅 core + alloc)。no_std-friendly(std 特性默认开,供 catch_unwind 隔离)
  forma-layout    # 占位(M2):Taffy 接入。仅依赖 forma-kernel
  forma-text      # 占位(M2):Parley/字体缓存。仅依赖 forma-kernel
  forma-render    # 占位(M2):Vello/wgpu。仅依赖 forma-kernel
  forma-design    # 占位(M2):DLP 解析。仅依赖 forma-kernel
```

红线(来自 core §2.2/§5 与 ADR-001,后续用 `forma-arch-lint` 机器化):
1. `forma-kernel` 禁止依赖任何 OS/GPU/网络/线程设施与任何 sibling crate;
2. layout/text/design/render 仅依赖 kernel,互相之间禁依赖;
3. 全 workspace `unsafe_code = deny`;
4. 公共 API 禁 `unwrap/expect`(clippy deny),错误一律 `FormaError`。

## 3. 核心类型设计(与规范逐字对齐)

### 3.1 身份句柄

- `NodeId { index: u32, generation: u32 }`(规范 §4.3 原文):`Copy + Clone + Debug + Eq + PartialEq + Hash`,64-bit 代际稳定句柄,是渲染树/AccessKit/MCP `@eN` 的 SSOT。
- 响应式图内部句柄 `RxId`(私有,同形状);对外只暴露 `Signal<T>/Memo<T>/Effect` 类型化句柄。

### 3.2 DirtyFlags(规范 §4.3 代码原样,手写位掩码,不引 bitflags)

```text
STYLE=1<<0  LAYOUT=1<<1  TEXT=1<<2  PAINT=1<<3
TRANSFORM_ONLY=1<<4  SEMANTICS=1<<5  SUBTREE_DIRTY=1<<6
NODE_DIRTY_ALL=0x003F          // 六个节点位
UPDATE_FLAGS=0x000F            // 上行传播掩码 = STYLE|LAYOUT|TEXT|PAINT
```
便捷判定:`style_changed/needs_layout/needs_text_shaping/needs_repaint/transform_only/is_dirty`。

### 3.3 错误分类(`FormaError`,`Display + core::error::Error`)

`StaleNode / Disposed / NodeCycle / ReactiveCycleDetected / ReactiveComputeFailed /
GuardViolation(FramePhase) / PhaseSkipped{expected,got} / LayoutThrash{passes} /
InsertIndexOutOfBounds{index,child_count}`。
注:规范 §3.3 完整分类含 RendererUnavailable 等,M1 只需子集;`GuardViolation` 为 §4.1
"渲染期禁写 Signal/布局期禁增删节点"守卫的落点,命名在 M2 收敛到规范全表。

## 4. forma-kernel 模块详设

### 4.1 `tree.rs` — SoA 保留节点树

存储:`slots: Vec<Slot{gen,row}>` + `free: Vec<u32>` 代际槽;`NodeRow{parent,prev,next,first_child,last_child,child_count,flags}` 兄弟链表(保插入序,O(1) 首尾)。森林模型(M1 无唯一根,UI 层 M2 包根)。

操作与复杂度:
- `create_node() -> NodeId`(复用 free 槽,gen+1);
- `insert_child(parent, child, InsertPos{Append,At(u32)})`:校验代际 → `child==parent` 或 `is_ancestor(child,parent)` → `Err(NodeCycle)`;先 detach 旧父再挂新位,`At` 越界 → `Err(InsertIndexOutOfBounds)`;
- `remove_subtree(id) -> Result<u32>`:先从父链摘除,再递归回收后代+自身槽(gen+1,入 free),返回回收数;删除后旧句柄 `get -> Err(StaleNode)`;
- `propagate_dirty(id, flags)`:叶上直接 OR;向祖先上行 `SUBTREE_DIRTY | (flags & UPDATE_FLAGS)`,祖先已含同等位则剪枝停止(TRANSFORM_ONLY 不上行,但祖先仍得 SUBTREE_DIRTY 供自顶向下剪枝遍历);
- 只读:`get/parent/children()/child_count/next_sibling/is_ancestor`。

### 4.2 `reactive.rs` — Push-Pull 三态 DAG(规范 §4.2)

结构:图 = 代际槽 arena + `Rc<RefCell<SlotNode>>` 节点;`SlotNode{core, compute, eq_fn, value}`;`NodeCore{id,tag:Source|Memo|Effect,state:Clean|Check|Dirty,version:u64,computing:Cell<bool>,disposed:Cell<bool>,deps,subs}`。`deps` 持 `Weak`(反向保活断环),`subs` 持 `Weak` 防循环引用。

算法(逐条对应规范):
1. **Push 零计算**:`Signal::set` 先 `PartialEq` 判变;值变才 version+1 并沿 subs 标记——直接订阅者 Effect→`Dirty`,Memo→`Check`(已是 `Dirty` 不降级),递归上行;全程不求值。
2. **Pull 惰性**:`Memo::get` 对 `Check/Dirty` 重算;重算前 `clear_deps` 断旧边 → 置 `computing=true`、`current=node` → 用户闭包内所有 `get()` 自动记录依赖边 → 算毕比对 `eq_fn`:值变才 version+1 并 `mark_downstream`,值不变版本号不动(下游剪枝)。
3. **Glitch-Free 菱形**:`A→{B,C}→D` 中 D 为 Effect,P1 冲刷按 arena 序拉取 D → 递归先稳定 B、C 各一次,再算 D 一次。
4. **熔断**:节点 `computing=true` 时再次被 pull(自引用/互引用)→ `ReactiveCycleDetected`;嵌套深度 ≥ `MAX_REACTIVE_DEPTH=64` 同错误;Effect 链闭环自写导致冲刷轮次 > 64 → 同错误并中止当轮。
5. **batch**:`batch(f)` 直接执行 f——Push 阶段本就不求值、标记幂等,合并语义天然成立(设计注:M1 惰性模型下无需批缓冲,M2 若引入同步通知再加)。
6. **Owner 生命周期**:Owner 树(Rc 共享 cell),`signal/memo/effect` 均登记;`dispose()` 递归:子 Owner → 逐节点 `disposed=true`、双向摘边、槽回收入 free;此后任何句柄操作 → `Err(Disposed)`。
7. **panic 隔离**:std 特性下用 `catch_unwind(AssertUnwindSafe)` 包住 compute,panic → 记 `ReactiveComputeFailed`、保留旧值、图持续可用;no_std 目标直接传播(错误经 Result 路径)。错误统一入 `graph.errors`,`drain_errors()` 供宿主消费。
8. **写守卫**:图持 `write_guard: Cell<Option<FramePhase>>`;守卫期内 `Signal::set` → `Err(GuardViolation)`(不重复入错误日志)。

### 4.3 `schedule.rs` — 帧状态机与重入守卫(规范 §4.1)

- `FramePhase` 八相 `P0 InputEnvIngestion … P7 SemanticSyncTelemetry`,`index()` 0..8,`name()` 对应规范表英文列。
- `FrameScheduler`:`begin_frame`(进 P0)→ `advance_to`(必须严格 +1,否则 `PhaseSkipped{expected,got}`)→ `end_frame`(任意相位可中止,清守卫)。
- 守卫接入:进入 P3 即对所附 `ReactiveGraph` 置写守卫,P3 期间 `check_tree_mutation()` → `Err(GuardViolation)`(布局期禁增删节点);`end_frame` 统一解除。M1 取保守区间 [P3, P7],细粒度按相区间在 M2 收敛(设计注)。
- `run_layout_passes(pass_fn)`:至少 1 轮;`PassOutcome::Stable` 或 `Changed{delta_dp ≤ LAYOUT_HYSTERESIS_DP=4.0}` 即收敛;变更超迟滞继续下一轮;超过 `MAX_LAYOUT_PASSES=4` → `Err(LayoutThrash{passes:4})`。

### 4.4 `extension.rs` / `determinism.rs` / `events.rs`

- `extension.rs`:按规范 §5.2 定义 6 大契约 Trait 骨架(`RenderBackend/OsShellBridge/CustomElement/DesignLanguagePack/ServicePlugin/AgentToolProvider`)+ `RiskTier{ReadOnly,ReversibleMutation,Destructive}` + `HitlApprovalProof/CapabilityToken`;M1 只定契约不实现(编译期锁定签名,M2 落注册表)。
- `determinism.rs`:`VirtualClock{now_ns,advance_ns}` 单调虚拟时钟(回放/录屏确定性)、`CheckpointId(u64)` 占位;TransactionLog 在 M2。
- `events.rs`:`EventPhase{Capture,Target,Bubble}` 类型占位,M2 实现三段派发与焦点栈。

## 5. 测试计划(行为化命名,`#[cfg(test)]` 模块内;测试模块允许 unwrap/expect)

响应式(11):`set_marks_and_flush_runs_effect_once` / `diamond_dependency_evaluates_each_node_once` / `memo_skips_downstream_when_output_equal` / `batched_writes_trigger_single_flush_pass` / `self_referential_memos_report_cycle` / `effect_write_loop_hits_depth_fuse` / `write_during_render_guard_rejected` / `panicking_effect_is_isolated_and_recorded` / `memo_error_keeps_last_good_value` / `dispose_owner_stops_effect_and_rejects_handles` / `disposed_slot_is_reusable_and_handles_stay_typed`。

树(9):插入序 / 定位插入 / 子树回收+槽复用 / reparent / 祖先成环拒绝 / Stale 句柄 / 脏标记上行+SUBTREE_DIRTY / TRANSFORM_ONLY 不上行只标记 / 常量与便捷判定对齐规范。

调度(5):相位严格递增 / 迟滞内收敛 / 超 4 轮熔断 / 写守卫覆盖 [P3,帧结束] / 布局期树变更被拒。

## 6. 验证门禁(每轮提交前必须全绿)

```bash
cargo fmt --all --check
cargo clippy --workspace --all-targets --all-features -- -D warnings
cargo test --workspace
# LOC 预算:find crates -name '*.rs' | xargs wc -l  (kernel ≤ 15000)
```

## 7. 跨平台验证(podman 6.1.4 已安装)

Phase 1 出口前接入 Linux 容器矩阵:`podman machine start` 后
`podman run --rm -v "$PWD:/work" -w /work docker.io/library/rust:1.99-trixie cargo test --workspace`。
已知阻塞(2026-12-09):`podman machine list` 在沙箱内创建 VM 锁文件被拒
(`~/.config/containers/podman/machine/applehv/*.lock: operation not permitted`)——
容器验证需要脱离 workspace 沙箱的授权,留待用户批准后执行;M1 先以 macOS 本机 rustc 1.99.1 验证。

## 8. 与规范的映射自查表

| 设计点 | 规范出处 |
| --- | --- |
| NodeId/DirtyFlags 逐字 | core §4.3 代码块(L291-311) |
| Push-Pull 三态/Glitch-Free | core §4.2(L274-287) |
| MAX_REACTIVE_DEPTH=64 → ReactiveCycleDetected | core L287 |
| 8 相状态机与不变量 | core §4.1 表(L263-272) |
| 布局 ≤4 轮 | core §4.1 P3 行 |
| Owner dispose 递归断边 | core §4.2(L282-284) |
| SoA 分表 | core §4.3(L314) |
| kernel 零依赖红线 | core §2.2 + ADR-001 |
