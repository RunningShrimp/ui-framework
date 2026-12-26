# E-M10b · HitSlop 碰撞自动补足间距(查询期推挤)详设

规范锚点:`platform-design-languages-and-adaptive-architecture.md` §5.1 EI-01(「若相邻热区发生碰撞则触发 Layout Lint 告警**并自动补足间距**」);`core-engine-and-ergonomic-api.md` §4.1 P4。前序:`PHASE-2-ENGINE-M10-HITSLOP.md`(热区注入 + 同父碰撞告警已落地,提交 327ab58;其详设明确把「自动补足」留给本里程碑)。

## 1. 问题与裁决

E-M10 后现状:交互节点热区(`slop_rect`)在相邻过近时互相重叠,`hit_slop_overlaps` 能报对、`audit_ergonomics` 能告警,但**命中判定仍按未补偿的热区**——重叠区内的点位会被先序遍历到的兄弟独占,后序按钮热区实际缺失。规范要求碰撞时「自动补足间距」。

裁决:**推挤在查询期派生,不进布局、不进渲染**。理由与 E-M10 相同:布局是求解器职权,引擎/命中层改写布局会破坏声明式不变量(R-M3 指纹、脏矩形、像素对拍都依赖「布局输出 = 声明输入的解」)。热区本就是查询期派生的不可见几何,推挤只改这张派生表,视觉盒与布局输出零变化。Layout Lint 告警(审计层)保留——补偿是命中安全性兜底,布局违例仍应被开发者看见。

## 2. 算法

`resolve_slop_push(root) -> BTreeMap<NodeId, [f32; 2]>`:每父分组,兄弟热区两两判定(复用 `collect_slop_overlaps` 的遍历),对每对重叠:

1. 取 x/y 两轴重叠量 `ox = min(ra.right, rb.right) - max(ra.x, rb.x)`、`oy` 同理;
2. 沿**重叠量较小的轴**推挤(动最小几何;相等取 x);
3. 各推 `overlap / 2`:id 较小者取负方向,较大者取正方向——固定按 `a.x <= b.x`(该轴左/上者)负向,确定性不依赖遍历序;
4. 累加进该节点的偏移表。

偏移消费点:`slop_contains` / 新增 `slop_rect_pushed(node)`(= `slop_rect` + 偏移)参与命中判定;`hit_slop_overlaps` 与审计**继续看未推挤矩形**(报的就是布局事实)。布局、渲染、capture 全不动。

边界:重叠 ≤ 0 不推;非交互节点无热区不参与;循环无——单遍两两处理,不迭代到不动点(多对重叠时单遍近似可接受,文档注明)。

## 3. 接口

| 项 | 签名 | 说明 |
|---|---|---|
| 方法 | `pub fn slop_push_offsets(&self, root: NodeId) -> Result<BTreeMap<NodeId, [f32; 2]>, FormaError>` | 全树热区推挤偏移(根相对) |
| 方法 | `pub fn slop_rect_pushed(&self, node: NodeId, root: NodeId) -> Option<Rect>` | 含推挤的热区(供工具面/调试) |
| 改动 | `slop_contains` 增带偏移参数;`hit_test_node` 顶层建偏移表一次 | 每次命中一次 O(n·pairs),不复算 |

## 4. 测试(行为化,进 `engine.rs` tests)

1. `slop_collision_pushes_brothers_apart_on_thinner_axis`:竖排两 20×20 按钮(Fine,热区 24×24,行距 10 → oy=14,ox=24 全宽重叠 → 走 y 轴),偏移 ±7;
2. `pushed_slop_zones_no_longer_overlap`:推挤后两热区不相交(对 `slop_rect_pushed` 判交);
3. `hit_in_pushed_zone_routes_to_pushed_node`:点位落在原重叠区、推挤后归属后序按钮——`hit_test` 返回该按钮而非先序兄弟;
4. `healthy_spacing_yields_zero_offsets`:达标兄弟(30×30)偏移表为空。

门禁照旧:fmt / clippy -D warnings / test 全绿 / no_std / kernel LOC;podman Linux 双端(rustup 持久卷)。

## 5. 明确不做

- 不改布局输出与渲染(capture/像素对拍不受影响,由测试 3 间接验证命中而非画面);
- 审计违例不因补偿消失(布局违例仍告警,文档写明语义分层);
- 跨父重叠不推(同 E-M10:祖先布局裁决);
- 多对重叠的迭代收敛留待真实需要时再做(单遍 + 文档注明)。

## 6. 实现留痕

- 实际改动集中 `crates/forma-engine/src/engine.rs`:新增 `slop_push_offsets` / `collect_slop_pushes`(两两推挤,`pushes.entry(..).or_insert([0.0,0.0])[axis] ±= half`)与 `slop_rect_pushed`;`hit_test_scrolled` 入口建一次推挤表,`hit_test_node`/`slop_contains` 加 `pushes` 参数,命中热区先加偏移再判含。
- 测试夹具 `two_buttons_tree(engine, [(w,h);2])`(200×60 row 根 + 注册 Button 兄弟)。测试 1 实际用 40+20 相邻制造 x 轴薄重叠(ox=2 < oy=24)验证「取较薄轴」;测试 3 用 x=40.5 验证路由从先序 A 换到 B(A 未推挤热区右缘 42 覆盖该点,推挤后右缘 39 只剩 B)。
- 波折:①首版 `slop_contains` 误从根相对 `slop_rect` 反推 origin 平移——废弃,回到「以命中 rect 为基准展开热区再加偏移」;②修正时漏掉交互判定前置,`non_interactive_node_has_no_slop` 红一次后补回;③引擎公共命中入口是 `hit_test_scrolled`(无裸 `hit_test`),测试随之改名。
- 门禁:macOS 与 podman Linux 双端(fmt/clippy -D warnings/test/no_std/LOC)结果见提交信息。
