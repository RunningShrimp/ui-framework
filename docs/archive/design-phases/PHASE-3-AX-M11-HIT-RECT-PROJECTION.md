# PHASE-3 · AX-M11 · @eN 紧凑快照的 `hit_rect` 投影(含对拍 M7)

> 状态:已实现(提交见日志)· 前置:AX-M10(`8938d1b`)· 规范锚点:core-engine §7.3 / §6.3.1 / §4.1 P7

## 1. 契约

| 锚点 | 要求 | 本轮落点 |
| --- | --- | --- |
| core-engine §7.3 L773 | `"@e6": { role: button, name: "归档项目 FormaUI Core", intent: destructive, hit_rect: [340, 128, 168, 36] }` | 交互锚点在 `intent` 之后输出 `hit_rect: [x, y, w, h]` |
| core-engine §6.3.1 L516 | 单次上限 `150` 节点 / `≤ 2,500 Tokens`,超出自动截断 | `hit_rect` 计入既有 token 估算,熔断逻辑不变 |
| core-engine §6.3 KPI L838 | 默认页面快照 `< 1,500 Tokens` | 仅交互角色带矩形(标题不带),默认页面增量 ≈ 7 tok/锚点 |
| core-engine §4.1 P7 行 | 语义同步相位产出 `@eN` 快照与增量 Diff | 矩形在 P7 取**帧末取整布局**,位移进 Diff 的 `changed` |
| PHASE-0-KERNEL-M2 §延迟项 | 「hit_rect 等布局派生字段投影:依赖 forma-layout」 | 内核不知布局,矩形由引擎以闭包注入(红线 1/2 不动) |

## 2. 问题

AX-M10 之后 `@eN` 快照已有 `role / name / intent / focusable / 状态位`,但没有几何。Agent 要对某个锚点做指针点击,必须先 `inspect_node` 拿 `bounds` 再自己算中心——每个点击目标多一次往返;规范示例里的 `hit_rect` 一直缺席(内核 M2 设计把它列为延迟项:「布局派生字段属 L1/L2,内核镜像不含」)。

真正的约束在分层:`AccessibilityTree`(内核,零依赖)不可能知道布局;布局结果在引擎的 `LayoutCacheTable`。所以矩形不能写进内核镜像,只能**在投影时由上层注入**。

## 3. 设计

### 3.1 矩形表示:`[i32; 4]` = `[x, y, w, h]`

- 取帧末**取整后布局** `LayoutCacheTable::final_layout(node)`(`location.x/y`、`size.width/height`),四值 `round()` 成整数。
- 为什么整数:渲染确定性(不随平台浮点格式化变化)、短(每项 7 个估算 token)、点击中心用整数足够;坐标相对根节点(视口原点),允许负值(滚出视口的节点仍如实报告)。
- 记录的是**布局盒**,不建模裁剪、遮挡与滚动容器的可见性(见 §5)。

### 3.2 内核 `crates/forma-kernel/src/compact.rs`

- `CompactEntry` 增 `hit_rect: Option<[i32; 4]>`。
- 新增投影入口 `render_compact_with(tree, rect_of)`,`rect_of: impl FnMut(NodeId) -> Option<[i32; 4]>`;原 `render_compact(tree)` 等价于 `render_compact_with(tree, |_| None)`(行为不变)。
- **策略在内核**:只有交互角色才向 `rect_of` 取矩形,`Heading` 永远不带——保证任何调用方得到同一套键规则,而不是各自决定。
- 渲染键序:`role → name → intent → hit_rect → focusable → 状态位`(§7.3 L773 的键序)。
- `CompactProjector::snapshot_with(tree, rect_of)` 与 `snapshot` 同理;`CompactEntry` 的相等比较含矩形,**矩形变化进 Diff 的 `changed`**。
- token 熔断不变:`hit_rect` 让交互锚点每条多 28 字符(7 个估算 token)。上限内的交互锚点容量从约 147 降到约 100(名称长度才是现实中的主因);截断后的钻取提示照旧。

### 3.3 引擎 `crates/forma-engine/src/engine.rs`

- `pub fn hit_rect(&self, node: NodeId) -> Option<[i32; 4]>`:`final_layout` 存在即取整返回。
- `pub fn compact_snapshot(&self) -> CompactSnapshot`:`render_compact_with(&self.ax, |n| self.hit_rect(n))`——**唯一的投影函数**。
- P7 改为调用 `compact_snapshot()`,`TickReport.compact_rendered / compact_diff` 因此自带矩形。

### 3.4 MCP `crates/forma-ax/src/server.rs`:`@eN` 解析单一来源

矩形会改变 token 截断点,从而改变 `@eN` 的编号空间。如果帧末快照带矩形、MCP 的 `@eN` 反查不带,同一个 `@e12` 在两处可能指向不同节点——Agent 读到的快照与它随后的点击会对不上。因此 `node_for_eid / entry_for_eid / node_center / inspect_tree` 全部改走 `engine.compact_snapshot()`(或 `projector.snapshot_with(…, |n| engine.hit_rect(n))`),与帧末发布的是同一份投影。

### 3.5 对拍 M7 暴露并修复的宿主缺陷:TS `updateNode` 改样式后不重排

`crates/forma-runtime-ts/src/bridge.rs` 的 `update_node` 直接写 `engine.styles`,却没有调用 `invalidate_layout()`。引擎的重排判定是 `layout_dirty || 布局输入指纹变化`,而指纹只含树修订号 / 视口 / 文本叶 / 样式表**长度**(`crates/forma-engine/src/engine.rs` 的 `LayoutInputs`):样式内容变了、条目数没变,下一帧沿用旧几何,`padding / width / height / gap / direction / align / justify` 静默不生效。此前的对拍只覆盖结构变化(插入 / 删除走树 API,自带失效)与文本变化(进指纹),所以一直没暴露。

修复:`update_node` 写完样式表后调用 `self.engine.invalidate_layout()`,与 `forma_rust_dsl::mount / update`「样式表由本层直写,显式失效布局(R-M3)」是同一契约。不改引擎指纹:每帧全量哈希样式表不属于本轮,直写方负责失效的契约不变。

## 4. 测试

| 层 | 用例 | 行为 |
| --- | --- | --- |
| kernel compact | `hit_rect_rendered_after_intent_for_interactive_roles` | 交互角色在 `intent` 之后输出 `hit_rect: [x, y, w, h]` |
| kernel compact | `heading_never_carries_hit_rect` | 提供者对 `Heading` 给了矩形也不输出(策略在内核) |
| kernel compact | `hit_rect_change_appears_in_diff` | 仅矩形变化 → `changed` 一条 |
| kernel compact | `rects_count_against_token_budget` | 150 个带矩形锚点不超 `MAX_COMPACT_TOKENS` 且被截断 |
| engine | `p7_hit_rect_matches_final_layout` | 帧末快照矩形 == `final_layout` 取整值 |
| engine | `layout_shift_marks_anchor_changed` | 上方插入兄弟使锚点下移 → Diff `changed` 含该节点 |
| ax | `inspect_tree_renders_hit_rect` | MCP 树查询文本带 `hit_rect` |
| ax | `eid_lookup_shares_frame_projection` | 每个 `@eN` 反查到的节点与帧末快照一致 |
| runtime-ts | `update_node_style_change_relayouts` | `updateNode` 改 padding 后下一帧矩形随之更新(§3.5 回归) |
| parity M7 | `hit_rect_identical_on_both_frontends` | 同一棵树两侧矩形逐项相等,且等于已知几何 |
| parity M7 | `hit_rect_follows_relayout_on_both_frontends` | 重排后两侧矩形同步更新、文本一致 |

## 5. 边界

- `capture_frame` 的 `region="@e6"` 局部裁剪与 `overlay="hit_rects"` 诊断叠加(治理规范 §2.3)不在本轮;后续已由 AX-M14 落地(`PHASE-3-AX-M14-CAPTURE-REGION-OVERLAY.md`),其数据源即本轮的投影函数。
- 矩形是布局盒:不扣除滚动容器裁剪、不表示遮挡;视口外的节点照常输出。
- 动画位移会让 Diff 每帧报告该节点(如实反映变化),高频动画场景应由调用方按需取 Diff。
- 对拍 M7 顺带记录的三处**既有**双前端差异(条目矩形一致,不属本轮)。**2026-12-10 更正**(对拍 M8 复核,详见 `PHASE-3-PARITY-M8-FRONTEND-ALIGNMENT.md`):
  - 注册面分母:TS 宿主为 `view` 容器注册 `Role::Generic`(空名),DSL 不注册匿名容器 → 同一棵表快照表头 `共 2/5` 与 `共 2/4` 不同。**已由对拍 M8 对齐**(TS 匿名容器不再注册),现在两侧表头同为 `共 2/4`;
  - ~~flex 收缩默认:DSL 内容子项 `flex_shrink = 0`,TS 子项默认收缩 → 内容超高时两侧高度不同~~ **此条作废**:把 ScrollView 专用的反压缩规则(`pin_children_against_shrink`)误当成 DSL 通用默认。实测内容超高时两侧按钮同为 `[10, 10, 100, 20]` / `[10, 38, 100, 20]`(对拍 `overflow_shrinks_identically_on_both_frontends`)。M7 首版高度不同的真实原因是两侧声明不同构(DSL `Button::new` 无定宽、交叉轴拉伸);
  - 意图声明模型:DSL 以视图为唯一真相(`mount.rs` 每次挂载 / 更新按 `element.intent` 复位),TS 的 `updateNode(intent)` 是持久属性;两侧声明同构(`{"intent":"destructive"}` ↔ `.intent(..)`)。**复核为两侧声明模型的契约差异,保持不改**。
- 不新增外部依赖,AGENTS.md 依赖登记不变;内核 LOC 仍远低于 15000。

## 6. 门禁

`cargo fmt --all --check && cargo clippy --workspace --all-targets --all-features -- -D warnings && cargo test --workspace`、`cargo build -p forma-kernel --no-default-features`、内核 LOC 预算、podman Linux 交叉验证(树冻结后启动,结果回填日志)。
