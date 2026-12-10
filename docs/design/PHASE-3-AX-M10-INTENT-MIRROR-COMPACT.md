# PHASE-3 · AX-M10 · 动作意图镜像与 @eN 快照暴露(含对拍 M6)

> 状态:已实现(提交见 git log)。上游:E-M6(`PHASE-2-ENGINE-M6-EI07-DEFAULT-COMMIT-GUARD.md`)。

## 1. 契约

| 锚点 | 要求 | 本轮落点 |
| --- | --- | --- |
| core-engine §7.3 L773 | `"@e6": { role: button, name: "归档项目 FormaUI Core", intent: destructive, hit_rect: […] }` | `@eN` 快照条目在 `name` 之后输出非默认意图键 |
| core-engine §7.2 L651/L667 | `intent: "destructive"` / `"secondary"` 两种非默认值 | 渲染为 `intent: destructive` / `intent: secondary`;默认 `primary` 不输出(保持紧凑) |
| core-engine §4.1 P7 行 | 语义同步与遥测相位产出 `@eN` 快照 | 意图镜像在 P7 快照之前发布 |

**真相源划分**(本设计的核心决定):

- 行为真相源仍是 `FrameEngine.action_intents`(E-M6):P0 的默认提交拦截读它,首帧即可生效。
- 语义树条目 `AxEntry.intent` 是 **P7 发布的只读镜像**,单写者为帧循环末尾的
  `AccessibilityTree::sync_action_intents(&action_intents)`;`@eN` 快照、MCP `inspect_tree` / `inspect_node`
  与平台适配器只读镜像。

**为什么不让语义树直接当真相源**:Forma-Rust DSL 的语义登记是宿主侧两阶段
(`mount` 产出 `Semantic` → 宿主调用 `sync_semantics` 注册),挂载期节点可能尚未登记进语义树;
把意图写进语义树会让「登记顺序」决定首帧是否拦截。引擎意图表不依赖登记顺序。

**为什么不用 `AxStates` 位**: `update_states` 是整掩码覆盖,不知情的调用方用「从零计算的掩码」
会清掉该位——这是假阴性方向(漏标破坏性按钮);且意图是三值枚举,单bit 表达不了 `secondary`。

## 2. 实现

### 2.1 内核 `crates/forma-kernel/src/accesskit.rs`

- `AxEntry` 增 `intent: ActionIntent`(`register` 时为默认 `Primary`)。
- **不提供单节点写入口**:帧循环宿主下语义树意图是会被 P7 覆盖的镜像,对外暴露 `set_action_intent`
  等于给出一个「写了下一帧就被复位」的陷阱;唯一写入口是帧末的批量发布,宿主一律写 `FrameEngine::action_intents`。
- `action_intent(node) -> Result<ActionIntent, FormaError>`。
- `sync_action_intents(&mut self, intents: &BTreeMap<NodeId, ActionIntent>) -> usize`:
  按内部存储迭代(不克隆条目),期望值 = 表中值,缺省 `Primary`;仅写入差异并登记 `changed`,返回变更数;
  表中未登记的节点静默跳过(等宿主登记后下一帧补齐)。

### 2.2 内核 `crates/forma-kernel/src/compact.rs`

- `CompactEntry` 增 `intent: ActionIntent`,`render_compact` 从条目复制。
- `format_entry_body`:在 `name` 之后输出 `, intent: destructive` 或 `, intent: secondary`。
- `render_diff` 以 `CompactEntry` 整体相等比较,意图变化自然进入 `changed`。

### 2.3 引擎 `crates/forma-engine/src/engine.rs`

P7 相位、`render_compact` 之前:`self.ax.sync_action_intents(&self.action_intents)`。
两个前端与 MCP 补丁面写引擎意图表的入口不变。

### 2.4 MCP `crates/forma-ax/src/server.rs`

`inspect_node` 的返回补 `intent` 字段(字符串 `primary` / `secondary` / `destructive`);
`inspect_tree` 走 `render_compact`,自动带出。

### 2.5 附带修复:文本编辑目标只认 `TextInput`(对拍 M6 暴露)

M6 的键盘用例在「按钮带内联文本标签」的真实表单形态下失败:破坏性按钮上 Enter 被拦,
Space 却既不拦截也不激活。根因在 `FrameEngine::text_edit_target`:它对焦点节点的**任意**
后代叶子文本都返回编辑目标,于是 `apply_key_action` 的 Space 分支先把空格插进按钮标签
(`insert_text`)并提前返回,排在 EI-07 判定之前。同一入口也承接键入、输入法、方向键与退格,
焦点在带标签的按钮上时这些输入都会改写标签。

修复:`text_edit_target` 仅当焦点节点自身的角色是 `Role::TextInput` 才继续解析
(自身或后代叶子);其余角色一律无编辑目标,Enter/Space 回到 core-engine §2.2-4 的键盘激活路径。
不引入 `READONLY` 判定(本轮无需求,避免扩大行为变更面)。

## 3. 测试

| 层 | 用例 | 行为 |
| --- | --- | --- |
| kernel accesskit | `action_intent_rejects_unregistered_node` | 读未登记节点 → `StaleNode` |
| kernel accesskit | `sync_action_intents_writes_only_differences` | 写差异、复位缺省、跳过未登记;变更节点进 P7 增量包 `changed` |
| kernel compact | `non_default_intent_is_rendered_after_name` | `intent: destructive` 紧跟 `name`;primary 不输出 |
| kernel compact | `intent_change_appears_in_diff` | 意图翻转进 `changed` |
| engine | `p7_publishes_intent_mirror_and_resets_default` | 帧末镜像与引擎表一致;改回 Primary 复位 |
| engine | `space_on_labeled_button_activates_and_keeps_label` | 带内联标签的按钮上空格派发一次点击,标签内容不变 |
| engine | `destructive_intent_blocks_space_on_labeled_button` | 带内联标签的破坏性按钮上空格被拦,标签内容不变 |
| ax | `inspect_node_reports_destructive_intent` | 引擎表声明 + 一帧后,MCP 节点查询带出 `intent: destructive` |
| ax | `inspect_node_intent_waits_for_frame_publish` | 声明后首帧之前读到上一帧镜像(`primary`),P7 发布后才可见 |
| parity M6 | `destructive_intent_blocks_default_commit_on_both_frontends` | Enter/Space 默认提交两侧同样被拦;主操作的 Enter/Space 两侧同样激活 |
| parity M6 | `pointer_click_reaches_destructive_button_on_both_frontends` | 指针点击两侧同样放行 |
| parity M6 | `compact_snapshot_exposes_destructive_intent_on_both_frontends` | 两侧 `@eN` 快照同样带 `intent: destructive` |

## 4. 边界

- 镜像只在帧末刷新:同一帧 P7 之前读语义树意图(含 MCP `inspect_node` / `inspect_tree`),得到的是上一帧的值;
  行为侧的默认提交拦截不受此影响——P0 读的是引擎意图表,声明当帧即生效。
- 意图不沿祖先继承(沿用 E-M6)。
- `hit_rect` 属 L1/L2 布局数据,仍由上层投影层补齐,不在本轮。
- `@eN` 中的意图只用于**观测**;Agent 对破坏性节点的合成点击仍由审批盾(EI-07 / `arm_approval_shield`)拦截,两套机制互不替代。
