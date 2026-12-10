# PHASE-3 · AX-M12 · 语义容器进 `@eN` 紧凑锚点(含对拍 M9)

> 状态:已实现(提交见日志)· 前置:AX-M11(`de9f4d6`)、对拍 M8(`4d16152`)· 规范锚点:core-engine §6.3.1 L516 / §7.3 L767–772

## 1. 契约

| 锚点 | 要求 | 本轮落点 |
| --- | --- | --- |
| core-engine §7.3 L770–772 | 快照条目含 `role: listbox, name: "项目列表"` 与 `role: option, name: "FormaUI Core", selected: true` | 语义容器角色(`List`/`ListItem`/`Navigation`/`TabPanel`/`Dialog`)进锚点;`selected` 状态位随条目输出 |
| core-engine §7.3 L767 | 表头注释「仅输出交互与语义锚点」;下钻提示 `root="@e3"` 指向列表容器 | 容器有条目才有可引用的 `@eN`;`@eN` 反查解析到容器节点 |
| core-engine §6.3.1 L516 | 紧凑模式「仅输出交互节点、语义标题与关键状态文本」,默认上限 `150` 节点 / `≤ 2,500 Tokens` | 规则只扩到**角色自带结构语义**的容器;静态文本、图片、匿名容器不进锚点;熔断逻辑与预算口径不变 |
| core-engine §7.3 L773 | 仅交互条目带 `hit_rect` | 矩形策略不变:语义容器不带 `hit_rect`、不可聚焦 |

## 2. 问题

内核 M2 把投影过滤定为「`is_interactive()` + `Heading`」,于是把容器声明成 `Role::List` 的页面,紧凑快照是 `共 0/3 节点`——没有任何条目。规范样例里列表容器(`listbox`)与列表项(`option`)都是条目,下钻提示 `root="@e3"` 引用的正是容器。按原规则,Agent 既看不到列表里有哪几项,也没有可下钻的容器编号。

两侧行为一致(差距在内核规则,与具体前端无关),由对拍 M8 的探针发现并登记(M8 文档 §9)。

## 3. 决策:锚点 = 交互角色 ∪ `Heading` ∪ 语义容器角色

| 角色 | 进锚点 | 理由 |
| --- | --- | --- |
| 交互角色(`Button`/`TextInput`/`Switch`/`Checkbox`/`Radio`/`Link`/`Slider`/`Tab`) | 是(原有) | §6.3.1「交互节点」 |
| `Heading` | 是(原有) | §6.3.1「语义标题」 |
| `List`、`ListItem` | 是(新增) | §7.3 样例的 `listbox`/`option`;列表项是 Agent 点选的目标 |
| `Navigation`、`TabPanel`、`Dialog` | 是(新增) | 与 `List` 同类——角色自带结构语义,是 `root="@eN"` 下钻与 landmarks 的落点 |
| `Generic`、`Text`、`Image` | 否 | 样例 `共 6/38 节点` 不含静态文本与图片;`Generic` 没有结构语义,放进来等于全量倾倒,违背 §6.3.1 |

判据写成一句话:**角色自带结构语义才算锚点**。`Generic` 即使带名字也只是命名容器(M8 已让两侧「有名才注册」),不改变它不进快照的口径。

「关键状态文本」(§6.3.1)按现有实现理解为条目上的状态位(`disabled`/`selected`/…),不把 `Text` 整体放进来。

### 3.1 矩形与可聚焦策略不变

`hit_rect` 与 `focusable` 仍只属于交互角色。语义容器不带矩形:样例的 `listbox`/`option` 都没有 `hit_rect`;容器几何需要时走 `inspect_node` 的 `bounds`。`render_compact_with` 的矩形提供者因此仍只会被交互角色询问(内核测试断言询问序列)。

### 3.2 对 token 预算的影响

条目变多 → 更早触及 `150` 节点 / `2,500` token 熔断,这是预期的(熔断本身就是为长列表准备的);截断提示给出首个落选节点的 `NodeId`,可定向下钻。预算口径(条目正文 + 表头 + 截断提示行)不变。

### 3.3 工具面影响:`@eN` 可寻址目标随之扩大

`inspect_node` / `patch_nodes` / `dispatch_input` 的 `target: "@eN"` 都经 `node_for_eid` 在当帧快照里反查,语义容器因此自动成为可寻址目标(AX-M9 文档「目标只能是交互角色与 `Heading`」的口径自此作废,以本节为准):

| 工具 | 语义容器作为目标时的行为 |
| --- | --- |
| `inspect_node` | 正常返回角色、名字与 `bounds`(几何取自 `cache.final_layout`,与是否带 `hit_rect` 无关) |
| `patch_nodes` 状态补丁 | 可写条目状态位(`selected`/`disabled`/…),两阶段校验与整批原子性不变;AX-M19 起列表的选择走联动,容器另接受 `selected` 引用补丁 |
| `patch_nodes` 文本补丁 | 写在目标节点**自身**的叶文本上,不递归改子节点——与交互节点的既有行为一致;容器带子文本节点时,改子节点文本应寻址子节点或走前端数据更新 |
| `dispatch_input` | `at` 缺省取节点中心(`node_center` 经 `final_layout`),容器有布局盒即可派发 |

匿名容器(`Generic`)与静态文本(`Text`)仍不是锚点:`@eN` 反查报 `CapabilityDenied`(`not found`),整批补丁不产生半批生效。

## 4. 实现要点

- `crates/forma-kernel/src/compact.rs`:新增 `is_semantic_container(role)`;`is_anchor(role) = role.is_interactive() || role == Role::Heading || is_semantic_container(role)`。矩形/可聚焦分支沿用 `entry.role.is_interactive()`,不改。
- 引擎、`forma-ax`、两前端宿主的代码无需改动:它们都经 `FrameEngine::compact_snapshot()` 这一个投影函数取快照(AX-M11 已收口);但工具面的可达目标随之扩大,见 §3.3。
- 内核红线不动:规则仍是纯角色判定,内核不依赖布局,LOC 增量为个位数行量级。

## 5. 测试

| 层 | 测试 | 断言 |
| --- | --- | --- |
| kernel compact | `semantic_containers_are_anchors` | 五种语义容器入选;`Generic`/`Text`/`Image` 落选;容器均不可聚焦 |
| kernel compact | `semantic_containers_never_carry_hit_rect` | 矩形提供者只被交互角色询问;`list`/`list_item` 条目形制与 `selected: true` |
| engine | `p7_publishes_semantic_container_anchor_without_rect` | 根声明为 `List` 后帧末快照含容器条目(无矩形),其后是带矩形的按钮 |
| forma-ax | `inspect_tree_includes_semantic_containers` | `inspect_tree` 输出容器与列表项条目;`@eN` 反查到容器节点,`inspect_node` 给出容器 `bounds` |
| forma-ax | `patch_nodes_accepts_semantic_containers_and_still_denies_anonymous` | 列表项可作补丁目标(`selected` 落位);未注册节点作目标时整批拒绝且状态不变 |
| forma-parity | `semantic_containers_render_identically_on_both_frontends`(对拍 M9) | 两侧同一棵「列表 + 两项」树,紧凑快照全文相等 |

## 6. 未做(登记)

- **AX-M13 · 容器的 `count` 与 `selected` 引用**:样例的 `listbox … count: 12, selected: "@e4"` 需要语义树知道父子结构与选中项;`AccessibilityTree` 目前只有平铺条目与节点级状态位(`AxStates::SELECTED` 已能表达 `option` 的 `selected: true`)。需先定结构发布口径(由帧循环在 P7 发布父子关系),再做引用渲染。**已由 AX-M13 关闭**(结构直接取内核节点树,语义树保持平铺;`count`、`selected: "@eN"` 引用与 `inspect_tree` 的 `root` 下钻均已落地),见 `PHASE-3-AX-M13-CONTAINER-STRUCTURE.md`。
- `Image` 进不进锚点:样例未覆盖;按 §6.3.1 的 token 约束暂不纳入,等出现带可访问名的图片语义需求时再定。
- role 名沿用内核 `Display`(`list`/`list_item`/`tab_panel`),与样例的 ARIA 名(`listbox`/`option`)不同——快照是自有形制,键名以 `Role` 的显示名为准,不做别名层。
