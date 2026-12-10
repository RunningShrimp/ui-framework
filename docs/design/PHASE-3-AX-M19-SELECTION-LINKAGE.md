# PHASE 3 · AX-M19 · 多选容器的引用表达与选择联动详设

状态:已实现(提交见工作日志)
规范锚点:`core-engine-and-ergonomic-api.md` L770–771(紧凑快照样例:容器 `selected: "@e4"`、子项 `selected: true`)、L584–635 与 L692–751(人机工程 API 的选择模型 `selectedId = signal<string | null>`、`onSelect: (id) => selectedId.set(id)`)、§7.3;`ai-native-harness-and-governance.md` 的 `patch_nodes` 工具行与 `multiselectable` 状态位;AX-M13 详设 §3.4 与 §6 登记本项。
前序:`PHASE-3-AX-M13-CONTAINER-STRUCTURE.md`(恰有一个选中子项时输出单引用)。

## 1. 背景与缺口

| 规范要求 | 本轮之前的现状 |
| --- | --- |
| 容器带 `selected: "@e4"`,子项带 `selected: true`(L770–771) | 只有单引用;多选容器不出引用,靠 Agent 逐条读子项状态 |
| 人机工程 API 是单选模型(`selectedId` 一个值) | 三个写入方(两个前端、`patch_nodes`)都直接写 `SELECTED` 位,单选容器可以被写成多个选中 |
| `multiselectable` 状态位 | 内核有位;Forma-TS 无法声明,`patch_nodes` 只会原样改位 |
| 选择集合可整体读写 | `patch_nodes` 只会叠加状态位;多选容器的选择集合要逐项读写 |

调研发现三条:

1. **选择状态是散位。** `patch_nodes` 给单选列表的第二个子项打 `state: "selected"`,结果是两个子项同时 `selected: true`,容器引用随之消失(AX-M13 规则:恰有一个才输出)。Agent 要表达「选中第二项」必须先知道旧选中项、分两条补丁取消再选中。
2. **多选没有引用表达。** 规范只给了单引用样例,AX-M13 因此决定「多选时省略」。一个 12 项多选列表里选了 5 项,Agent 需要读 5 个子项条目才能还原选择集合。
3. **创建时刻看不到容器。** Forma-TS 允许先 `createNode`(可带 `selected: true`)再 `appendChild`,创建时节点没有父节点,互斥不可能在创建路径上判定。

更正:本详设初稿把「引用目标未发布时仍会输出悬空引用」列为缺陷。复核 `project` 的两遍发布(`publish(valid_ref)`)与既有测试 `count_counts_items_beyond_node_cap` 后撤回——单引用已经保证不悬空,该缺陷不存在;本轮只是让数组引用沿用同一保证。

## 2. 详设

### 2.1 语义子项:内核唯一口径

紧凑投影里的「语义子项」判定(AX-M12)抽到节点树上,供引擎与投影共用:

```rust
// crates/forma-kernel/src/tree.rs
pub fn semantic_children(
    arena: &NodeArena,
    parent: NodeId,
    is_semantic: impl FnMut(NodeId) -> bool,
) -> Vec<NodeId>
```

- 算语义边界的**直接**子节点即语义子项;不算的子节点(匿名包装层)透明,取它下面最近的语义后代;结果按文档序;`parent` 自身不计。
- 投影用「已登记为锚点」回答 `is_semantic`(`compact::is_anchor` 转 `pub` 并从 crate 根再导出);引擎用「已登记且角色是锚点」。两边同一定义,联动与发布不会对「谁算子项」产生分歧。

### 2.2 多选容器的引用表达(规范空白的补全)

规范只有单引用样例。本详设把表达定成「类型即模式」,不加新键名:

| 容器状态 | 容器条目输出 | `CompactEntry` |
| --- | --- | --- |
| 非多选,恰有 1 个选中子项 | `selected: "@e4"`(字符串,不变) | `selected_eid = Some(4)`、`selected_eids = []` |
| 多选(`multiselectable`),有选中子项 | `selected: ["@e4", "@e7"]`(数组,文档序,最多 8 个)+ `selected_more: N` | `selected_eid = None`、`selected_eids = [4, 7]`、`selected_more = N` |
| 任意模式,0 个选中子项 | 两个键都省略 | 全空 |

- 新常量 `MAX_SELECTED_REFS: usize = 8`(护栏,不是配置)。超出部分计入 `selected_more`,Agent 仍知道选择集合的总数。
- **引用目标必须在快照内已发布。** 数组引用沿用单引用已有的两遍发布保证(AX-M13 文档 §3.4 第三条):排在第 150 位之后的选中子项不进引用,`selected_more` 同样只计已发布的选中子项。
- 容器条目自身带 `SELECTED` 位时沿用 AX-M13 规则:引用存在则不再重复输出 `selected: true`。
- 键序:字符串/数组引用占据原 `selected` 的位置;`selected_more` 紧随其后,位于状态位之前。

### 2.3 引擎:选择联动的单点

联动不放在内核(内核不认识节点树结构),也不放在工具层(两个前端也要用)。引擎是唯一同时持有节点树与语义树的地方,新增一组公共方法:

```rust
// crates/forma-engine/src/engine.rs
pub fn selection_container(&self, node: NodeId) -> Result<Option<NodeId>, FormaError>
pub fn selection_items(&self, container: NodeId) -> Result<Vec<NodeId>, FormaError>
pub fn selection(&self, container: NodeId) -> Result<Vec<NodeId>, FormaError>
pub fn is_multiselectable(&self, container: NodeId) -> Result<bool, FormaError>
pub fn set_multiselectable(&mut self, container: NodeId, multiselectable: bool)
    -> Result<(), FormaError>
pub fn set_selection(&mut self, node: NodeId, selected: bool) -> Result<(), FormaError>
pub fn replace_selection(&mut self, container: NodeId, items: &[NodeId])
    -> Result<(), FormaError>
pub fn normalize_selection(&mut self, container: NodeId) -> Result<usize, FormaError>
pub fn normalize_selections(&mut self) -> Result<usize, FormaError>
```

- **选择容器**:沿祖先上溯,未登记的节点与已登记但不是锚点的节点(`generic`/`text`)透明;最近的锚点祖先是 `Role::List` 才算选择容器,遇到其他锚点角色即不属于列表选择。
- **`set_selection(node, on)`**:有选择容器且容器单选、`on = true` 时,先把兄弟语义子项的 `SELECTED` 清掉再置位;多选容器只改自身;没有选择容器时只写自身状态位(与行为一致,既有调用方不受影响)。
- **`replace_selection(container, items)`**:`items` 必须都是该容器的语义子项,且单选容器至多一项;按文档序落位。
- **`set_multiselectable(container, false)`**:已有 ≥2 个选中子项时拒绝(`InvalidOperation`),提示先收敛选择——只加保护不减保护的取向与 AX-M15 一致。
- **`normalize_selection(container)`**:声明式同步用。单选容器有多个选中子项时按文档序保留第一个,返回清除个数;`normalize_selections()` 遍历全部已登记 `list` 容器。
- **不做逐帧扫描。** 万级列表每帧扫描会顶到 §7 的帧时红线;`appendChild` 这类结构变更不产生语义变更,无法用脏标记收窄。归一放在宿主的同步点(§2.5)。
- 容器参数不是 `Role::List` 时统一返回 `InvalidOperation`,诊断文案带节点 id。

### 2.4 `patch_nodes` 契约扩展

保持两阶段(全量校验 → 应用)与 `applied` 计数不变,新增四条规则:

1. **子项选择走联动。** `state: "selected" | "unselected"` 的目标最近锚点祖先是 `list` 时,改走 `set_selection`;单选容器里给第二项打 `selected` 的结果是选择**移动**,不再是两个选中。
2. **容器引用补丁。** 新增 `selected` 键,目标是 `list` 容器:
   `"selected": "@e5"` 或 `["@e5", "@e7"]` 或 `null`(清空),整体替换容器的选择集合,走 `replace_selection`。
3. **容器自身不打选择位。** 目标是 `list` 容器而 `state` 为 `selected`/`unselected` → 整批拒绝,提示改用 `selected` 引用。
4. **模式切换走联动。** 目标是 `list` 容器且 `state` 为 `multiselectable`/`single-select` 时走 `set_multiselectable`;其他角色保持原样写位。

拒绝情形(都在校验阶段,文案进 `CapabilityDenied.reason`):

| 情形 | 文案 |
| --- | --- |
| `selected` 引用补丁的目标不是列表容器 | `` @eN is not a list container; `selected` references patch the container `` |
| 引用不是该容器的子项 | `` @eK is not an item of @eN `` |
| 单选容器一次选多项 | `` @eN is single-select; patch `state: "multiselectable"` first or select one item `` |
| 同一批里对同一单选容器两次 `selected: true` | `` @eN is single-select; select one item per batch `` |
| 容器自身打选择位 | `` @eN is a list container; patch it with `selected`, not a state bit `` |
| `single-select` 时已有 ≥2 个选中子项 | `` @eN has K selected items; clear them before `single-select` `` |
| `selected` 值类型不合法 | `` `selected` takes "@eN", an array of "@eN", or null `` |

输出在 `applied` 之外新增 `selection`:对象,键是本批触及的每个选择容器的 `@eN`,值是应用后仍选中的子项引用数组(文档序)。子项补丁触及的容器、容器补丁的目标都会出现;没有选择容器的子项不产生条目。

### 2.5 两个前端

- **Forma-TS**:`Props` 新增 `multiselectable: Option<bool>`(带 `role` 的 view 生效,落为容器的 `MULTISELECTABLE` 位)。`updateNode` 开始处理 `selected`(→ `set_selection`,容器在挂接后才可见)与 `multiselectable`。`finish(root)` 调用 `normalize_selections()`——创建路径看不到容器,归一放在声明完成点。
- **Forma-Rust DSL**:新增 `pub fn sync_semantics(engine: &mut FrameEngine, semantics: &[Semantic]) -> Result<(), FormaError>`,作为 DSL 写语义树的唯一入口:注册、写状态位、逐列表归一。DSL 本身已能声明 `AxStates::MULTISELECTABLE` 与 `AxStates::SELECTED`,不改声明面。
- 声明式的归一规则两端一致:单选列表里声明了多个选中子项时,按文档序保留第一个。

### 2.6 行为变更与兼容

| 调用方 | 变化 |
| --- | --- |
| `patch_nodes` 给单选列表子项打 `selected` | 由「叠加」变为「移动」(行为变更) |
| `patch_nodes` 给非列表子项(按钮、Tab 等)打选择位 | 不变,仍直接写位 |
| 非多选容器有 ≥2 个选中子项 | 不变(不出引用);引擎联动与归一负责不让它出现 |
| 多选容器条目 | 由「不出引用」变为数组引用(新增信息) |
| 非 `list` 角色的 `multiselectable`/`single-select` 补丁 | 不变 |

## 3. 测试

| 层 | 测试名 | 断言 |
| --- | --- | --- |
| kernel | `multi_selection_lists_published_selected_references` | 多选列表输出数组引用,`selected_eid` 为空 |
| kernel | `multi_selection_caps_references_and_reports_the_rest` | 10 个选中子项 → 8 个引用 + `selected_more: 2` |
| kernel | `semantic_children_skips_unregistered_wrappers` | 匿名包装层透明,文档序不变 |
| engine | `set_selection_is_exclusive_in_single_select_lists` | 单选容器里选第二项,第一项被清 |
| engine | `set_selection_accumulates_in_multiselectable_lists` | 多选容器里两项并存 |
| engine | `set_selection_without_list_ancestor_writes_the_raw_bit` | 无列表祖先时只写自身位 |
| engine | `replace_selection_validates_items_and_mode` | 非子项、单选多项均 `InvalidOperation` |
| engine | `set_multiselectable_refuses_while_multiple_items_are_selected` | 两个选中时单选化被拒,清到一个后成功 |
| engine | `selection_lists_items_in_document_order` | 返回顺序 = 文档序 |
| engine | `normalize_selection_keeps_the_first_item` | 三个选中 → 只剩文档序第一个,返回 2 |
| ax | `patch_nodes_item_selection_moves_inside_a_single_select_list` | 子项补丁移动选择,回传 `selection` |
| ax | `patch_nodes_container_references_replace_the_selection_set` | 数组引用整体替换;`null` 清空 |
| ax | `patch_nodes_multiselectable_state_switches_the_list_mode` | `single-select` / `multiselectable` 切换容器模式 |
| ax | `patch_nodes_rejects_invalid_selection_patches_for_the_whole_batch` | 容器打选中位、单选多项、容器外引用、单选容器数组多项、非法值类型 → 整批拒绝,状态不变 |
| runtime-ts | `multiselectable_requires_list_role` | 非 `list` 角色带 `multiselectable` → 创建失败 |
| runtime-ts | `finish_keeps_first_selected_item_in_single_select_lists` | 声明两个选中 → `finish` 后只剩文档序第一个 |
| runtime-ts | `update_node_selection_follows_list_mode` | `updateNode` 走联动:单选互斥,切到多选后累加 |
| rust-dsl | `sync_semantics_keeps_one_selected_item_in_single_select_lists` | 同步后只剩文档序第一个 |
| rust-dsl | `sync_semantics_accumulates_in_multiselectable_lists` | 多选容器的选中位全部保留 |
| parity | `multi_select_list_publishes_identical_references` | 多选列表两端全文相等且含数组引用 |
| parity | `selection_linkage_matches_between_frontends` | 单选联动(TS 走 `updateNode`、DSL 走声明更新)与切到多选后的选择集,两端全文一致 |

## 4. 门禁

`cargo fmt --all --check`、`cargo clippy --workspace --all-targets --all-features -- -D warnings`、`cargo test --workspace`(macOS 与 podman Linux 命名卷各一遍)、`cargo build -p forma-kernel --no-default-features`、内核 LOC ≤ 15000。

## 5. 边界与登记差距

- **`listbox`/`option` 角色**:规范样例用的是 `listbox`/`option`,内核与两个前端目前用 `list`/`list_item`。角色名对齐属语义角色映射,不在本轮;本轮所有规则只认 `Role::List`。
- **`Navigation`/`TabPanel`/`Dialog` 的选择联动**:规范未给样例,保持直接写位。
- **结构变更后的归一时点**:Forma-TS 在 `finish` 与 `updateNode` 归一;`appendChild` 之后再无 `finish` 的用法要等下一次同步点才归一。
- **声明式覆盖命令式**:联动移动选择之后,前端下一次按声明重同步会把选择写回声明值——声明是应用状态的镜像,这是预期。
- **既有示例与其他宿主**(`forma-shell-*`、`forma-ax` 的示例)各自循环写语义树,未切换到 `sync_semantics`;它们不声明多选,行为不变。
