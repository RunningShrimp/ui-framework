# AX-M15 详设 · 补丁面接 ActionTrigger 意图 + dispatch_input 键盘与文本参数

状态:已实现(提交见工作日志)。规范锚点:`ai-native-harness-and-governance` §2.3 工具表
(`dispatch_input` 的 `key("Tab")`、`type("@e2","foo")`;族 3 状态写入面)、§3 EI-07
(`FORMA_EI07_DESTRUCTIVE_DEFAULT_ENTER`,Error 级不可豁免)、`platform-design-languages` §5.1
EI-07 与 ActionTrigger 意图枚举;前序:`PHASE-3-AX-M9-BATCH-PATCH`(文本+状态补丁)、
`PHASE-2-ENGINE-M6`(内核级默认提交拦截)、`PHASE-3-AX-M10`(意图镜像进快照)。

## 1. 问题:三个同根缺口

读 `crates/forma-ax/src/server.rs` 得到的现状(三处的根因相同:工具面没有把 Agent 的
意图声明和键盘/文本输入真正送到引擎):

1. **`patch_nodes` 没有 `intent`**。破坏性意图只能由前端视图声明(TS 宿主 `createNode` /
   `updateNode`、Rust DSL `Element::intent`);Agent 经工具面无法把节点声明为
   `destructive` / `secondary`,EI-07 守卫与 P7 镜像对 Agent 是只读的。AX-M9 §5 把这项
   登记为后续。
2. **`dispatch_input` 的 `key` 恒为 `None`**。AX-M1 契约列了 `key`(`key("Tab")`),实现构造
   `EngineInput { key: None, .. }`,引擎只在 `Some(Key::Tab | Enter | Space | 方向 | Home |
   End)` 时动作 —— 经工具发 `key_down` 是静默空操作。
3. **`kind: "input"` 不带文本**。AX-M1 契约列了 `text`,实现只派发一个空的 `Input` 事件;
   `type("@e2","foo")` 实际不落字。

## 2. 契约

### 2.1 `patch_nodes` 补丁项新增 `intent`

```json
{ "patches": [
    { "target": "@e3", "intent": "destructive" },
    { "target": "@e4", "text": "存为草稿", "state": "enabled", "intent": "secondary" }
] }
```

- `intent`(可选):`"primary" | "secondary" | "destructive"`,与 TS 宿主 `parse_intent`、
  内核 `ActionIntent` 同一枚举。未知取值整批拒绝。
- 一项至少带 `text` / `state` / `intent` 之一;`target` 仍必填。
- 返回值不变:`{ "applied": n }`,`n` 为生效的写入步数(文本、状态、意图各计一步)。

### 2.2 `dispatch_input` 新增 `key` / `shift` / `text`

| 参数 | 适用 `kind` | 取值 | 缺省或非法时 |
| --- | --- | --- | --- |
| `key` | `key_down`、`key_up` | `Tab` `Enter` `Space` `Escape` `ArrowUp` `ArrowDown` `ArrowLeft` `ArrowRight` `Home` `End` | 缺失 → 拒绝;未知 → 拒绝 |
| `shift` | `key_down`、`key_up` | 布尔 | 省略即 `false` |
| `text` | `input` | 非空字符串 | 缺失或空串 → 拒绝 |

- 键名用内核 `Key` 的十个变体的规范名(与规范的 `key("Tab")` 一致;空格是 `Space`,
  不沿用 DOM 的 `" "`)。其余 `kind` 忽略 `key` / `shift` / `text`。
- 返回值在 `frame` / `passes` / `executed` 之外增加两项:
  - `blocked_actions`(数):本帧被 EI-07 拦截的默认键盘激活次数。没有它,Agent 分不清
    「Enter 被吞掉」和「监听器没挂」。
  - `applied`(布尔,仅 `kind: "input"`):是否真的把文本插进了焦点文本节点。

## 3. 语义与算法

### 3.1 意图写入:Primary 等价于「无条目」

内核意图表 `FrameEngine::action_intents` 只存非默认项 —— TS 宿主(`bridge.rs` 创建与
`update_node` 两处)和 Rust DSL(`mount.rs` 的 `element.intent`)都保持这条不变量。
补丁沿用同一口径:`primary` 执行 `remove`,其余 `insert`。写法与前端一致,P7 的
`sync_action_intents` 才能按「期望值 = 表中值,不在表中即默认」统一发布。

### 3.2 目标资格:角色须能承载动作意图

目标必须是已注册节点(经 `node_for_eid`,与其它 `@eN` 工具同源),且角色满足
`role.is_interactive() && role != Role::TextInput`。`TextInput` 的 Enter/Space 是编辑
行为,引擎的 `text_edit_target` 判定先于意图判定,给它写意图是无效写入。容器、图片、
标题一律拒绝。

### 3.3 安全口径:只加保护,不减保护

**拒绝「当前为 `destructive`、请求的不是 `destructive`」的补丁**(整批拒绝,错误文案
`cannot downgrade destructive intent on @eN via patch_nodes`)。

理由:EI-07 是 Error 级、不可豁免的不变量,守的是「破坏性动作不得绑定默认 Enter 提交」。
若 Agent 可以把 `destructive` 改回 `primary`,等价于把一个破坏性动作重新绑回 Enter/Space ——
绕过的正是这条不变量。`destructive` 是视图的语义声明(「语义先于样式」),运行期补丁面
只允许在此基础上**提高**保护等级。

解除途径(都不经本工具):视图重新声明(前端 `createNode` / `updateNode` / DSL `update`
以视图为准,会把补丁覆盖回去),或宿主用治理门的检查点回滚。

### 3.4 生效时机与有效期

- **P0 守卫立即生效**:下一次 Enter/Space 输入即被拦截。
- **P7 镜像下一帧生效**:`inspect_tree` / `inspect_node` 的 `intent` 是帧末发布的镜像
  (AX-M10 口径,`inspect_node_intent_waits_for_frame_publish` 已固定该行为),本工具不额外
  跑帧。
- **有效期至下一次视图挂载或更新**:与状态补丁一致,视图是意图的真相源。

### 3.5 两阶段执行

沿用 AX-M9:先把全部补丁项解析成 `Step`(文本 / 状态 / 意图),校验目标、意图取值、
目标资格、降级禁令;**任一条非法整批拒绝,不产生半批生效**;通过后统一写入,最后
`invalidate_layout()`。

### 3.6 键盘输入

`key_down` / `key_up` 解析出 `Key` 与 `shift`,填进 `EngineInput.key` / `shift` 后走原有
`tick_with_inputs`。引擎既有行为不变:`Tab`/`Shift+Tab` 遍历焦点,`Enter`/`Space` 激活焦点
(破坏性意图节点被 EI-07 拦截并计入 `blocked_actions`),方向键与 `Home`/`End` 在焦点文本
叶子内移动光标,`Escape` 与上下方向键只派发事件。`source` 仍恒为 `InputSource::Agent`。

### 3.7 文本输入

`kind: "input"` 调 `FrameEngine::insert_text_to_focus(text)` —— 与 `forma-shell` 的
`ShellEvent::TextInput` 完全同一个引擎入口(文本 M8.3),随后照常跑一帧(派发 `Input`
事件、重排布局)。没有焦点文本节点时返回 `applied: false`,不报错:这是「无目标」而非
非法参数。

## 4. 治理

`patch_nodes` 与 `dispatch_input` 的 `RiskTier::ReversibleMutation` 不变(执行前自动开具
事务检查点)。所有拒绝走 `FormaError::CapabilityDenied { extension: "forma-ax" }`,经
`call_governed` 时由治理门落审计。破坏性意图本身不是工具风险等级:它提高节点在 P0 的
保护,不改变工具面能做什么。

## 5. 测试(`crates/forma-ax/src/server.rs`)

| 用例 | 验证的行为 |
| --- | --- |
| `patch_nodes_sets_destructive_intent_and_enter_is_blocked` | 补丁后对焦点按钮发 Enter:点击 0 次、`blocked_actions == 1` |
| `patch_nodes_secondary_then_primary_removes_the_entry` | `secondary` 入表;`primary` 出表(Primary = 无条目) |
| `patch_nodes_refuses_to_downgrade_destructive_intent` | `destructive` → `primary` 整批拒绝,连同批内的文本补丁一起不生效 |
| `patch_nodes_rejects_unknown_intent_for_whole_batch` | 未知取值整批拒绝,已解析的补丁不落盘 |
| `patch_nodes_rejects_intent_on_text_input` | `TextInput` 目标拒绝,意图表不变 |
| `patch_nodes_intent_publishes_on_next_frame` | 补丁后 `inspect_node` 先读到上一帧的 `primary`,跑帧后读到 `destructive` |
| `patch_nodes_mixes_text_state_and_intent` | 同一项带三种写入,`applied == 3` |
| `dispatch_input_tab_moves_focus` / `dispatch_input_shift_tab_moves_focus_backwards` | `key` 透传后焦点前进 / 反向 |
| `dispatch_input_enter_activates_focused_button` | Enter 激活非破坏性按钮:点击 1 次、`blocked_actions == 0` |
| `dispatch_input_rejects_missing_or_unknown_key` | `key_down` 无 `key`、未知键名均拒绝 |
| `dispatch_input_text_inserts_into_focused_text_input` | `kind: "input"` 落字到焦点文本节点,`applied == true` |
| `dispatch_input_text_without_text_target_reports_unapplied` | 无焦点文本节点:`applied == false`,不报错 |

## 6. 边界与未做

- 不做手势序列(`drag`、多步 `key` 序列):AX-M1 的边界不变,等 gesture arena 接线。
- `key_up` 单独无语义(引擎只在 `KeyDown` 动作),保留它是为了对称派发事件。
- EI-07 的**静态审计**仍未做:它需要「表单默认提交按钮」这个概念,引擎里没有;
  现有守卫在运行时(E-M6)。`audit_ergonomics` 不新增行。
- 意图补丁不跨前端对拍:它直接写引擎意图表,与前端无关,对拍面没有新增可比较的输出。

## 7. 文档联动

- `PHASE-3-AX-M9-BATCH-PATCH` §5 的后续条指向本文。
- `PHASE-3-AX-M5-ERGONOMICS-AUDIT` 的 EI-07 行改写:意图模型与运行时守卫已落地,
  静态审计未做。
- `PHASE-3-AX-M1-DETAILED-DESIGN` 的 `dispatch_input` 细节补注:`key` / `text` 于 AX-M15 落地。
- 工具目录里 `patch_nodes`、`dispatch_input` 的描述与 schema 同步新参数。
