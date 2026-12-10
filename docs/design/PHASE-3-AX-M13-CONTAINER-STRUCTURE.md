# PHASE-3 · AX-M13 · 容器结构发布:`count` / `selected: "@eN"` 引用与 `root` 下钻

状态:已实现(提交见工作日志)。前序:AX-M11(hit_rect 投影)、AX-M12(语义容器进锚点)。

## 1. 契约(规范依据,不改规范)

| 规范锚点 | 原文要点 | 本里程碑的落点 |
| --- | --- | --- |
| `docs/architecture/core-engine-and-ergonomic-api.md:770` | `"@e3": { role: listbox, name: "项目列表", count: 12, selected: "@e4" }` | 列表容器条目带条目数与选中项引用 |
| `docs/architecture/core-engine-and-ergonomic-api.md:771` | `"@e4": { role: option, name: "FormaUI Core", selected: true }` | 子项自身的 `selected: true`(AX-M10 已有) |
| `docs/architecture/core-engine-and-ergonomic-api.md:767` | 表头注释「如需展开某容器请传 `root="@e3"`」 | `inspect_tree` 的 `root: "@eN"` 下钻 |

角色命名沿 AX-M12 口径:样例的 `listbox` / `option` 对应内核 `Role::List`(`list`)与 `Role::ListItem`(`list_item`),不改角色名。

## 2. 问题

1. AX-M12 之后容器能进快照,但只有 role / name / 状态位。样例里 Agent 靠 `count: 12` 知道列表长度、靠 `selected: "@e4"` 一步定位选中项,这两项目前都没有。
2. `AccessibilityTree` 是平铺登记表(按 `NodeId` 排序的条目),不知道谁是谁的子节点——内核紧凑模块此前拿不到任何结构事实。
3. `inspect_tree` 的 `root` 参数自 AX-M1 起是占位:传入即返回 `root drill-down is AX-M2`。表头注释也被改写成「如需展开请按 NodeId 查询」,与规范表头不一致。

## 3. 决策

### 3.1 结构来源:内核节点树,不是语义树

父子关系的唯一真相源是内核节点树 `NodeArena`(`crates/forma-kernel/src/tree.rs` 的 `children` / `is_ancestor`;引擎的 `FrameEngine.tree` 就是它)。语义树不新增 parent 字段:`register` 的调用点(engine、Forma-TS 宿主、DSL mount、测试)全都不用改签名。

内核新增带结构的投影入口 `render_compact_from(arena, tree, root, rect_of)`;原有 `render_compact` / `render_compact_with` 语义不变(没有结构就没有 `count` / `selected` 引用),内部走同一个投影函数。

### 3.2 语义父子:跳过未登记的包装节点

容器的「语义子项」= 沿节点树向下,每一层只看**已登记且是锚点**的后代;未登记的匿名包装(匿名 `Generic` / `view`)不阻断,取其下最近的锚点后代。

依据:未登记节点不在语义树里(AX-M8 起 Forma-TS 匿名 `view` 不注册),ARIA 的 presentational children 规则同样把这类节点当透明。效果:列表项外包一层匿名行容器时 `count` 仍然是条目数,不会数成 0。

节点树无环(`insert_child` 做成环判定),遍历每个节点至多一次。

### 3.3 `count` 的口径

- 仅 `Role::List` 条目输出。`Navigation` / `TabPanel` / `Dialog` 是容器但不是条目列表,规范样例也没有给它们 `count`,不输出。
- 值 = 语义子项个数,**包含因截断未发布的子项**。Agent 看到截断提示时仍知道列表总长度。
- 为 0(没有任何已登记子项)时省略。

### 3.4 `selected: "@eK"` 引用的口径

- 语义子项中**恰有一个**带 `SELECTED` 状态位时输出,K 是该子项的 eid。
- 0 个或 ≥2 个(多选)时省略;多选信息由各子项自身的 `selected: true` 表达(规范只有 `multiselectable` 状态位,没有多引用样例)。
  - **更正(AX-M19,2026-12-10)**:容器声明了 `MULTISELECTABLE` 时现输出数组引用 `selected: ["@e2", "@e4"]`(最多 8 个,其余以 `selected_more` 计数),单引用仍只在未声明多选且恰有一个选中子项时输出。上句「≥2 个时省略」只对未声明多选的容器成立。详见 `PHASE-3-AX-M19-SELECTION-LINKAGE.md` §2.2。
- 引用目标必须在本快照内已发布:截断导致目标未发布时不输出悬空引用。
- 容器条目自身若同时带 `SELECTED` 状态位,引用存在时不再重复输出 `selected: true`(同一行不能出现两个 `selected` 键)。

### 3.5 eid 编号:全局序,不随视图重排

eid 仍是「全部锚点按 `NodeId` 顺序」的序号(不截断、不分视图)。`root` 下钻视图里条目保留全局 eid,于是:

- 全量视图、下钻视图、`selected: "@eK"` 引用、MCP 的 `@eN` 反查四者指向同一节点;
- 下钻不改变任何已有条目的编号,Agent 跨调用记忆的 `@eN` 不会失效。

### 3.6 `root` 下钻的口径

- `inspect_tree(root="@eN")`:`@eN` 先按全量投影反查为节点(与 `node_for_eid` 同一来源),再只发布该节点子树内的锚点(含该节点自身)。
- 节点上限(150)与 token 预算(2,500)在下钻视图内重新计算;`共 k/total 节点` 的 total 仍是全量登记数,k 是本视图发布数。
- `root` 与 `diff` 同时出现时忽略 `diff`(下钻视图不参与增量 Diff)。
- 目标不是锚点、或节点已脱离节点树 → `CapabilityDenied`,不静默退化成全量。

### 3.7 键序

`role → name → intent → count → selected → hit_rect → focusable → 状态位`。样例容器行没有 intent,两种键序在该行文本相同;把 `count` / `selected` 放在 intent 之后,是为了不破坏 AX-M10 定下的「非默认意图紧跟 name」。

### 3.8 表头注释回到规范原文

全量:`nodes: # 仅输出交互与语义锚点(共 6/38 节点;如需展开某容器请传 root="@eN")`。
下钻:`nodes: # 仅输出交互与语义锚点(共 2/38 节点;root="@e3")`。
表头仍计入 token 预算。

### 3.9 Forma-TS 声明面

- props 增 `selected: true`,与既有 `checked` / `disabled` 同一处理路径(登记后写状态位):TS 写 props,DSL 写 `.states(AxStates::SELECTED)`。
- `view` 的 `role` prop 落为无障碍角色(`list` / `listitem` / `navigation` …,取值与 `setAccessible` 同一张表),于是角色、名、选中位**一次声明**,与 DSL 的 `Element::new(role, name).states(..)` 同构。
- 为什么不走「先 `createNode` 再 `setAccessible`」:内核 `register` 是重登记,会把状态位重置为默认;后到的 `setAccessible` 留不住 `selected`。
- 控件(`input` / `checkbox` / `radio`)同样接受 `selected`。
- `updateNode` 不动。

### 3.10 工具面其余不变

`inspect_node` 不加 `count` / `selected`(单节点查询,结构信息在快照);`patch_nodes`、`dispatch_input`、`@eN` 反查不变。

## 4. 实现要点

- `crates/forma-kernel/src/accesskit.rs`:新增 crate 私有的回调式遍历 `each_entry`,让投影只对需要发布的条目做克隆(公共 API 仍不返回借用)。
- `crates/forma-kernel/src/compact.rs`:
  - `CompactEntry` 增 `count: Option<u32>`、`selected_eid: Option<u32>`;`CompactSnapshot` 增 `scope: Option<u32>`(根的 eid);`render_diff` 比较整条条目,两字段自动参与增量。
  - 投影分三步:①一遍扫描定锚点、eid 与作用域(只保留前 150 个作用域内条目的完整内容);②对 `List` 容器算语义子项数与选中项;③按预算发布。token 截断后去掉指向未发布条目的引用并重算一次——去掉引用只会让文本变短,截断点只会后移,重算一次即一致。
  - 新增 `render_compact_from` 与 `CompactProjector::snapshot_from`。
- `crates/forma-engine/src/engine.rs`:`compact_snapshot()` 改走带结构的投影(结构取自 `self.tree`)。P7 帧末快照与 MCP 继续共用这一个投影函数。
- `crates/forma-ax/src/server.rs`:`inspect_tree` 去掉 `root` 占位,实现下钻;工具 schema 增 `root`;输出 map 增 `root` 回显;下钻视图既不读也不写投影器的增量基线;全量路径的投影器改走带结构的投影。
- `crates/forma-runtime-ts/src/bridge.rs`:`create_node` 识别 `selected`,`view` 的 `role` 直接落到无障碍角色。
- `crates/forma-parity/tests/parity.rs`:对拍 M10。

## 5. 测试

| 层 | 测试 | 验证点 |
| --- | --- | --- |
| kernel | `list_container_renders_count_and_selected_reference` | `count: 3, selected: "@eK"`,子项 `selected: true` |
| kernel | `count_skips_unregistered_wrappers` | 匿名包装层不阻断计数 |
| kernel | `multi_selection_omits_selected_reference` | 两个选中项 → 无引用,子项各自 `selected: true` |
| kernel | `count_counts_items_beyond_node_cap` | 200 项截断:count 仍为 200,不输出悬空引用 |
| kernel | `scoped_view_keeps_global_eids` | `root` 下钻只出子树,eid 与全量一致,表头带 `root="@eN"` |
| kernel | `without_structure_count_is_omitted` | 无结构投影不输出 count |
| kernel | `selection_move_appears_in_diff` | 选中项迁移 → 容器与两个子项进 `changed` |
| engine | `p7_publishes_container_count_and_selection` | 帧末快照含 `count: 3, selected: "@e3"`(根 `@e1`,选中第二个按钮 `@e3`) |
| runtime-ts | `create_node_accepts_selected_prop` | TS 声明 `selected: true` 落为状态位 |
| ax | `inspect_tree_root_drills_into_container` | 下钻视图只含子树,`root` 回显 |
| ax | `inspect_tree_rejects_unknown_root` | 未知 `@eN` / 脱离节点树的根 → `CapabilityDenied` |
| parity | `list_selection_renders_identically_on_both_frontends` | 同构列表两侧全文相等且含 `count` / `selected` |

## 6. 未做(登记)

- ~~多选容器的引用表达:规范只有 `multiselectable` 状态位,没有多引用样例;当前靠子项自身的 `selected: true`。~~ **更正(AX-M19,2026-12-10)**:已由 `PHASE-3-AX-M19-SELECTION-LINKAGE.md` 落地——数组引用、`selected_more` 与选择联动;本条不再是未做项。
- `Navigation` / `TabPanel` / `Dialog` 的条目计数:规范样例未给,暂不输出。
- `forma inspect --compact --max-nodes 80`(CLI 的 `--max-nodes`):属 PHASE-7 CLI 里程碑,尚未开始。
