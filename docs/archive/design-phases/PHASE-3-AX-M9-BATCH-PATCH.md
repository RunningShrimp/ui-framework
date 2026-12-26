# AX-M9 · 批量补丁 `patch_nodes`（M1）

> 规范锚点：`ai-native-harness-and-governance.md` §2.3（工具族 3 状态写入面）、§6.2（一次 Agent 回合的原子性）；
> `core-engine-and-ergonomic-api.md` §5.2（扩展写入经治理门）；`platform-design-languages-and-adaptive-architecture.md` §5.1（EI-08 非空名不因补丁破坏）。

## 1. 目标与边界

单节点工具（`dispatch_input`/`invoke_agent_action`）之后，Agent 仍需要「一次改一片」：
例如列表项文本批量更新、勾选态批量切换。逐个调用工具既慢又无法保证原子性——
中途失败会留下半批状态。

**M1 提供一个两阶段批补丁**：先校验**全部**条目，再统一应用；任何一条非法则整批拒绝，
不产生半批生效。补丁只覆盖**文本内容**与**四个状态位**，不触碰结构（增删节点）与样式。

## 2. 契约

工具名：`forma/patch_nodes`（`TOOL_PATCH_NODES`），`RiskTier::ReversibleMutation`。

```json
{
  "patches": [
    { "target": "@e3", "text": "已勾选", "state": "checked" },
    { "target": "@e7", "state": "disabled" }
  ]
}
```

| 字段 | 必填 | 语义 |
| --- | --- | --- |
| `target` | ✅ | `@eN` 短引用（当前帧紧凑投影锚点，与 `inspect_node` 同源） |
| `text` | ⬜ | 改写叶子文本；保留既有 `font_size`/`weight`/`line_height_px`（无则 Body 档 14/400/20） |
| `state` | ⬜ | 见 §2.1 状态名表（对 `AxStates` 位做 union/minus） |

### 2.1 状态名表

| 状态名 | 位置位 | 清位 |
| --- | --- | --- |
| `checked` / `unchecked` | `CHECKED` | ✅ |
| `disabled` / `enabled` | `DISABLED` | ✅ |
| `selected` / `unselected` | `SELECTED` | ✅ |
| `expanded` / `collapsed` | `EXPANDED` | ✅ |
| `required` / `optional` | `REQUIRED` | ✅ |
| `readonly` / `writable` | `READONLY` | ✅ |
| `multiselectable` / `single-select` | `MULTISELECTABLE` | ✅ |

> **补充(AX-M19,2026-12-10)**:目标在列表容器内时 `selected` 不再是纯位运算——单选列表里
> 选中一个子项会清掉兄弟子项的 `SELECTED`;`multiselectable` / `single-select` 只接受
> `list` 角色目标;容器另接受 `selected: "@eN" | ["@eN"] | null` 整体读写选择集合。
> 详见 `PHASE-3-AX-M19-SELECTION-LINKAGE.md` §2.4。

> ~~`@eN` 锚点只覆盖交互角色与 `Heading`（`compact::is_anchor`），所以 `patch_nodes` 的目标
> 只能是这类节点；非锚点节点（如纯 `ListItem`）不可作 `target`，这是紧凑投影的既有边界。~~
>
> **作废（AX-M12）**：上面两行不再成立——锚点规则已扩到语义容器（`List`/`ListItem`/`Navigation`/`TabPanel`/`Dialog`），
> `ListItem` 现在可作 `target`。作废原因：内核锚点规则漏了规范 §7.3 样例的列表条目（见对拍 M8 文档 §9 的登记）。
> 现行边界：未注册节点、匿名 `Generic`、静态 `Text` 仍不可作 `target`。详见 `PHASE-3-AX-M12-SEMANTIC-CONTAINER-ANCHORS.md` §3.3。

- `patches` 长度上限 `MAX_BATCH_PATCHES = 64`（常量护栏，不随配置变化）。
- 每条至少给 `text` 或 `state` 之一；同一条可同时给两者（先文本、后状态）。
- 返回 `{ "applied": <u32> }`（已应用步数；文本+状态同条计 2）。
- 全部应用后调用 `FrameEngine::invalidate_layout()`，下一帧按既有内容指纹重排。

## 3. 错误语义

| 场景 | 结果 |
| --- | --- |
| `patches` 缺失/非数组 | `CapabilityDenied{reason:"`patches` must be an array"}` |
| 条目数 > 64 | `CapabilityDenied`（附实际条数） |
| 条目非对象 | `CapabilityDenied` |
| `target` 非 `@eN` 格式 | `CapabilityDenied`（`parse_eid`） |
| `@eN` 不存在于当前投影 | `CapabilityDenied`（`node_for_eid`） |
| 条目既无 `text` 也无 `state` | `CapabilityDenied` |
| `state` 取值未知 | `CapabilityDenied`（回显原值） |
| `target` 不是锚点（未注册节点、匿名 `Generic`、静态 `Text`） | `CapabilityDenied`（`@eN not found`） |

**原子性**：上述错误都发生在应用循环之前，因此失败时布局与语义树均未改动；
状态补丁的 `states()` 读失败（节点未注册）同样在应用前整批拒绝。

## 4. 验证

- `patch_nodes_applies_text_and_state_in_one_call`：同一条目文本+状态、两条目批处理；
  断言叶子 `content` 更新、`AxStates::CHECKED` 置位。
- `patch_nodes_rejects_whole_batch_when_any_item_invalid`：首条合法 + 次条 `@e9999` 非法 →
  整批 Ok 变 Err，且首条文本**未**写入（无半批生效）、状态保持空。
- `patch_nodes_sets_and_clears_selection_and_expansion_bits`：`Tab` 角色节点上
  `selected`/`expanded` 置位、`unselected`/`collapsed` 清位（状态名表全量覆盖的回归样例）。
- 工具目录数量断言 9 → 10（`server.rs`、`transport.rs` 三处）。
- 全量：workspace **504** 测试 macOS+podman 双绿；fmt/clippy 0。

## 5. 边界与后续

- 不做结构补丁（增删/移动节点）：结构变更继续走 `patchNodes` 前端 diff 或 `dispatch_input`，
  避免工具面出现两套树编辑语义。
- 不做样式补丁：样式属于 DLP/Tokens 域，绕过设计语言直接改色会破坏 EI-02 对比度红线。
- 后续「把『文本+状态』扩展为『文本+状态+`ActionTrigger`』」已于 AX-M15 落地：补丁项新增 `intent`（`primary|secondary|destructive`），与 EI-07 的运行时守卫同批设计，见 [PHASE-3-AX-M15](PHASE-3-AX-M15-PATCH-INTENT-AND-KEYBOARD-INPUT.md)。
