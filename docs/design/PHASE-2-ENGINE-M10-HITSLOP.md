# PHASE-2-ENGINE-M10 — HitSlop 命中热区扩展(EI-01)

规范锚点:`core-engine-and-ergonomic-api.md` §4.1 P4(Ergonomic Geometry Guard:求解 EI-01 HitSlop/Voronoi 热区)、L169/138;`platform-design-languages-and-adaptive-architecture.md` §5 EI-01(触控 ≥44pt/48dp、间距 ≥8dp;指针 ≥24px;小于阈值的交互节点注入不可见热区扩展);`FORMAUI-ARCHITECTURE-MASTER.md` L39。

## 1. 现状与差距

- 命中求解 `FrameEngine::hit_test_node`(`crates/forma-engine/src/engine.rs:830` 起)按**视觉布局盒**判定;交互节点小于物理下限时无法补足。
- 最小目标常量在 `crates/forma-design/src/environment.rs:155`(COARSE 48 / FINE 24),但引擎不依赖 design 层(红线 2)。
- 内核 `extension.rs` 已有 `AdaptiveEnvironment.primary_pointer: PointerPrecision` 与 `Role::is_interactive`(`accesskit.rs:70`)。
- 审计层 `forma-ax` 已有相邻热区间距告警(`audit.rs` `MIN_TARGET_GAP_PX=8`)与按指针精度的最小目标审计,但**只告警不改命中**。

## 2. 设计决策

### 2.1 常量收口在内核(护栏非配置)

`forma-kernel/src/extension.rs` 新增:

```rust
pub const COARSE_MIN_HIT_DP: f32 = 48.0;
pub const FINE_MIN_HIT_DP: f32 = 24.0;

impl PointerPrecision { pub fn min_hit_px(self) -> f32; }
```

design 层 `environment.rs` 的 u16 常量改为从内核对齐(再导出语义),消除双真源。规范常量未变(48/24 本就是规范值),不走 ADR。

### 2.2 slop 矩形(纯派生,不动布局)

引擎新增 `slop_rect(node) -> Option<Rect>`:

- 仅对 `Role::is_interactive()` 节点;
- 布局盒每边外扩 `max(0, (min_hit_px - w)/2)` / 高度同理——即把热区**中心对齐地**扩到最小目标,不改变视觉盒、不参与布局;
- 非交互节点 `None`;未布局 `None`。

`hit_test_node` 判定处:交互节点用 `slop_rect` 替代视觉盒做点包含(子节点优先级、clip、滚动不变——slop 只扩自身判定,不越过 clip)。`hit_rect()`(compact 投影)**保持视觉盒**,@eN 快照语义不变。

### 2.3 碰撞告警(延伸既有审计)

引擎新增 `hit_slop_overlaps(root) -> Vec<[NodeId; 2]>`:收集交互节点 slop 矩形,同父兄弟两两判定相交(不跨父,避免全树 O(n²)),按 `(a,b)` 节点 id 升序去重。`forma-ax::audit_ergonomics` 在 EI-01 段消费它:有重叠时给出 `hit_slop_overlap` 违例(与既有 gap 违例并列)。自动补足间距(改布局)不做——布局是求解器职权,引擎注入间距会破坏声明式不变量;留待 Layout Lint 里程碑。

### 2.4 环境联动

`set_adaptive_environment` 后无需重算:slop 是查询期派生(`hit_test_node`/`slop_rect` 现读 `adaptive_env.primary_pointer`),无缓存字段,零失效路径。

## 3. 工具与前端面

- 无新 MCP 工具(命中行为变化即能力,`inspect_node.hit_rect` 语义不变)。
- TS/DSL 无新 API:slop 是内核护栏自动生效(Pit of Success)。
- 对拍不新增:像素面/行为面均不感知 slop(视觉不变;指针命中属引擎侧行为测试)。

## 4. 验收

1. 20×20 交互按钮(默认 Fine,阈值 24)在按钮外 2px 内的指针按下仍命中该按钮;非交互节点同位置不命中。
2. Coarse 环境(48)下外扩至 14px;Fine 下外扩 2px。
3. `hit_rect`/compact 快照/渲染像素三者均不因 slop 改变。
4. 两个相邻小按钮 slop 重叠时 `audit_ergonomics` 报 `hit_slop_overlap`;间距足够时不报。
5. clip(overflow hidden)内子节点的 slop 不越出裁剪盒。
6. 全门禁 + podman 双绿。

## 5. 实现留痕(实现后补)

- 实际改动:`extension.rs`(COARSE/FINE_MIN_HIT_DP + `PointerPrecision::min_hit_px`,design 层 environment.rs u16 常量改为内核对齐)、`engine.rs`(`slop_contains` 进 `hit_test_node`、`slop_rect`、`hit_slop_overlaps` 同父兄弟判定)、`audit.rs`(EI-01 段新增 hit_slop 重叠违例,与视觉盒间距告警并列,同用审计入参 min_target_px 基线)。
- 测试:引擎 5 个(热区命中、非交互无热区、档位矩形、重叠检出、达标不报)+ 内核 min_hit_px 档位断言 + 审计 1 个(重叠报/达标不报)。
- 偏差:①碰撞告警落在 `forma-ax::audit`(消费审计基线)而非独立 Layout Lint;引擎的 `hit_slop_overlaps` 保留为程序化查询。②审计测试教训:样式直写后须 `invalidate_layout()` 再 tick(R-M3 指纹看不到 StyleTable 直写,同 E-M11 教训)。
