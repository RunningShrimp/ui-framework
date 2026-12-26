# 对拍 M8 · 双前端注册面对齐(详细设计)

> 状态:已实现(提交见日志)
> 规范锚点:core-engine §4.1 P2 行(所有新建**交互节点**须通过 `Role` + 非空 `AccessibleName` 校验)、§7.3(紧凑模式仅输出交互节点、语义标题与关键状态文本,节点 ID 压缩为 `@e1 .. @eN`)。
> 前置设计:`PHASE-3-AX-M11-HIT-RECT-PROJECTION.md`(M7)、`PHASE-4-FORMA-TS-M1…M5`、`PHASE-2-FORMA-RUST-M3…M5`。

## 1. 背景与范围

对拍 M7 在 `PHASE-3-AX-M11-HIT-RECT-PROJECTION.md` §5 记录了三处双前端差异。本轮逐条复核并处理:

| # | 差异(M7 记录) | 复核结论 | 本轮处理 |
| --- | --- | --- | --- |
| 1 | 注册面分母:TS 宿主为匿名 `view` 容器注册 `Role::Generic` 空名,DSL 不注册 | 成立(同构表单快照表头 `共 2/5` 与 `共 2/4`) | 对齐(§3) |
| 2 | flex 收缩默认:DSL 子项 `flex_shrink = 0`,TS 子项默认收缩 | **不成立,原结论作废** | 更正并补回归(§4) |
| 3 | 意图声明模型:DSL 以视图为唯一真相,TS `updateNode(intent)` 是持久属性 | 成立,属两侧声明模型的契约差异 | 保持,记为契约(§5) |

范围:只动 TS 宿主的注册时机与对拍测试;不改内核、引擎、DSL 布局与任何规范常量。

## 2. 规范依据

- core-engine §4.1 P2 行:校验对象是「新建**交互节点**」;匿名容器不是交互节点,不在强制注册之列。
- core-engine §7.3:紧凑模式「仅输出交互节点、语义标题与关键状态文本」,表头 `共 N/M 节点` 的分母 M 是已注册节点数。匿名容器进语义树只会抬高 M、稀释分母含义,并让同一棵树在两侧得到不同表头。
- Forma-Rust DSL `mount_element`:`if !element.name.is_empty()` 才产出 `Semantic`,即「有名才注册」——与上述两条一致。
- Forma-TS M1 设计在 `create_node` 时对一切非文本节点注册(容器记 `Role::Generic` 空名),当时是为了先占位再由 `setAccessible` 补名;该行为对**按钮**仍必要(见 §8),对**匿名容器**则属于多余注册。

## 3. 决策一:匿名容器不进语义树(TS 向规范与 DSL 对齐)

- `forma.createNode("view", props)`:**不再**无条件注册。
  - `props.name` 非空 → 注册 `Role::Generic` + 该名称,成为具名语义节点(对应 DSL 的 `Element::new(Role::Generic, "卡片")`);
  - `props.name` 缺省或为空 → 不注册(对应 DSL 的匿名 `Element::column(..)`)。
- 已创建的匿名 `view` 仍可经既有接口 `forma.setAccessible(handle, "generic", name)` 追加为具名语义节点,语义不变。
- 取舍:反向对齐(让 DSL 注册匿名容器)会让快照分母包含无语义节点,违背 §7.3 的「仅输出交互与语义锚点」,故不采用。
- 影响:同构树两侧快照**全文**相等(含表头分母);`@eN` 只分配给已注册节点,匿名容器在两侧都不可按 `@eN` 寻址(与 DSL 现状一致,需要时按 `NodeId` 查询)。

## 4. 更正:收缩口径(原结论作废)

- **作废对象**:`PHASE-3-AX-M11-HIT-RECT-PROJECTION.md` §5 第二条、提交 `de9f4d6` 的提交说明中「三处既有双前端差异」里的收缩一项,以及同期交接账本与白板里的「DSL 子项 `flex_shrink = 0` 而 TS 默认收缩」。
- **作废原因**:该结论把 ScrollView 专用规则当成了 DSL 通用默认。`crates/forma-rust-dsl/src/mount.rs` 的 `pin_children_against_shrink`(直属子项 `flex_shrink: 0`)只被 ScrollView 内容调用(滚动内容反压缩,ADR-007);通用样式入口 `element_style` 用的是 `..Style::default()`,收缩默认值与 TS 宿主相同。
- **实测**(本轮探针,两侧根 200×60、padding 10、gap 8、两个 100×40 按钮,内容高 88 超过内容区 40):TS 与 DSL 的按钮矩形同为 `[10, 10, 100, 20]` 与 `[10, 38, 100, 20]`,收缩行为逐项相等。
- M7 首版两侧高度不同的真实原因:当时 DSL 侧用了 `Button::new`(无定宽、交叉轴拉伸、高度由内容决定),TS 侧按钮定宽定高——是声明不同构,不是收缩默认不同。M7 改用同构的 `form_button` 后已消除。
- 处理:AX-M11 设计文档 §5 同步更正;本轮新增对拍回归把「超高收缩逐项相等」固化下来。

## 5. 契约:意图声明模型(保持差异)

- Forma-Rust DSL:视图是唯一真相,`mount` / `update` 每次按 `element.intent` 复位意图表(Primary 即移除)。命令式写入的意图会在下一次 `update` 时被视图覆盖,更新视图时必须把意图声明写进视图(`.intent(..)` / `Button::destructive()`)。
- Forma-TS:`forma.updateNode(handle, '{"intent":"destructive"}')` 是节点上的持久属性,更新别的节点不影响它。
- 两侧**声明同构**(`{"intent":"destructive"}` 对应 `.intent(ActionIntent::Destructive)`),行为面已由对拍 M6 证明一致;差异只在「真相放在哪」,属各自的声明模型契约,不改。

## 6. 实现要点

- `crates/forma-runtime-ts/src/bridge.rs` `create_node`:`kind == "view"` 时按 `props.name` 决定是否注册;其余分支(文本叶、表单控件、按钮占位)不变。
- `remove_node` 对未注册节点调用 `unregister` 本就忽略结果,无需改动。
- `crates/forma-parity/tests/parity.rs`:M7 身份测试升级为快照**全文**相等;新增超高收缩与具名容器两条对拍。

## 7. 测试

| crate | 测试 | 验证行为 |
| --- | --- | --- |
| runtime-ts | `anonymous_view_is_not_registered` | `createNode("view", "{}")` 不进语义树;带 `name` 的 view 注册为 `Generic` + 名称 |
| runtime-ts | `set_accessible_turns_anonymous_view_into_anchor` | 匿名 view 经 `setAccessible` 后成为具名锚点 |
| parity | `hit_rect_identical_on_both_frontends`(升级) | 两侧快照全文相等(含表头分母),矩形逐项相等 |
| parity | `overflow_shrinks_identically_on_both_frontends` | 内容超高时两侧按钮同为 `[10, 10, 100, 20]` / `[10, 38, 100, 20]` |
| parity | `named_containers_register_identically_on_both_frontends` | DSL `Element::new(Generic, 名)` 与 TS 带 `name` 的 view:带名节点序列与快照全文两侧一致 |

## 8. 边界

- TS 按钮在 `createNode` 时仍按 `Role::Generic` 空名占位(M1 设计:交互角色缺名会触发 P2 校验,名称由 `setAccessible` / `setText` 补齐)。始终未命名的按钮会以空名 `Generic` 留在语义树里,属 M1 既有契约,本轮不改。
- TS 文本叶在 `createNode` 时以空名注册、`setText` 时补名;空文本叶同样会留在语义树里,同上。
- 匿名容器不再有 `@eN`;MCP `inspect_tree` 需要「展开某容器」时,该容器必须是已注册的语义节点(规范 §7.3 示例 `root="@e3"` 即列表容器)。
- 「具名」只决定是否注册;是否作为**紧凑锚点**输出由内核规则决定(见 §9)。

## 9. 本轮新发现:语义容器角色不进紧凑锚点(规范与实现的差距)

- 现象:两侧把容器声明为 `Role::List`(名称「项目列表」)并挂一个标题文本时,紧凑快照为 `共 0/3 节点`,没有任何条目。
- 原因:内核 `crates/forma-kernel/src/compact.rs` 的 `is_anchor(role) = role.is_interactive() || role == Role::Heading`(`PHASE-0-KERNEL-M2-DETAILED-DESIGN.md`:投影过滤「仅交互节点 + Heading」),而 `Role::is_interactive()` 不含 `List` / `ListItem` / `Navigation` / `TabPanel` / `Dialog` / `Image`。
- 规范样例(core-engine §7.3 L770–772)把 `role: listbox, name: "项目列表"` 与 `role: option` 作为条目输出,下钻提示里的 `root="@e3"` 指向的正是列表容器。按现行规则该容器没有条目,Agent 无从得知可下钻的容器 `@eN`。
- 两侧行为一致(差距在内核规则,不在某个前端),不影响对拍结论。
- 处理:不在本轮范围(本轮只动 TS 注册时机与对拍测试,不改内核)。列为下一里程碑 AX-M12:扩展锚点规则,补预算与增量 Diff 回归,设计文档先行。
- 后续:**已由 AX-M12 关闭**(锚点 = 交互角色 ∪ `Heading` ∪ `List`/`ListItem`/`Navigation`/`TabPanel`/`Dialog`,对拍 M9 两侧全文相等),见 `PHASE-3-AX-M12-SEMANTIC-CONTAINER-ANCHORS.md`;容器的 `count` 与 `selected: "@eN"` 引用登记为 AX-M13,现已关闭,见 `PHASE-3-AX-M13-CONTAINER-STRUCTURE.md`。
