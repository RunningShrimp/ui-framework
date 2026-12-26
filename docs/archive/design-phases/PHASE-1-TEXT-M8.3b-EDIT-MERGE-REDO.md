# PHASE 1 · 文本 M8.3b：重做栈与连续编辑合并窗口

> 规范锚点：core-engine §3.3（文本编辑面）、§4.1 P3 重排约束。实现位置：`crates/forma-engine/src/engine.rs`。
> 依赖前置：M8.3（插入/退格/撤销）。

## 1. 目标

M8.3 的撤销栈是「每次编辑一个快照」：逐字键入 N 个字符后撤销一次只退一格，体验差；且没有重做。
M8.3b 解决两件事：

1. **重做栈**：撤销后的编辑可 `redo_text` 恢复，双向可逆；
2. **连续编辑合并窗口**：同一节点的连续同类编辑（连续键入 / 连续退格，光标无外部移动、无选区替换）合并为一个撤销步——撤销一次退回这一串输入之前。

## 2. 数据模型

```rust
enum EditKind { Insert, Backspace }

struct FrameEngine {
    text_history: BTreeMap<NodeId, Vec<EditSnapshot>>, // 撤销栈（M8.3）
    text_redo:    BTreeMap<NodeId, Vec<EditSnapshot>>, // 重做栈（M8.3b）
    last_edit:    BTreeMap<NodeId, (EditKind, usize)>, // 合并锚点（M8.3b）
}
```

- `EditSnapshot { content, caret, selection }` 是**编辑前**状态；重做栈里存的是“撤销前状态”。
- 两栈各自上限 `MAX_EDIT_HISTORY = 32`，超出丢最旧。
- **无时钟依赖**：合并判据是「上次编辑类型相同 && 本次编辑前光标 == 上次编辑后光标 && 无选区」，而不是时间窗口——wasm/原生/确定性回放三端同一结果。

## 3. 合并规则

| 场景 | 是否合并 |
| --- | --- |
| 连续键入（每步在上一字后） | 合并 |
| 连续退格（每步在上一字前） | 合并 |
| 中间移动光标 / Home/End / 方向键 | 打断（`last_edit.remove`） |
| 选区替换（插入/退格删除选区） | 不合并（一次独立撤销步） |
| 撤销/重做后 | 打断 |
| 外部 `set_text_caret` | 打断 |

任何**新编辑**只要发生，就清空重做栈（`text_redo.remove`）——重做分支失效。

## 4. API

```rust
impl FrameEngine {
    pub fn redo_text(&mut self, node: NodeId) -> bool;
    pub fn can_undo_text(&self, node: NodeId) -> bool;
    pub fn can_redo_text(&self, node: NodeId) -> bool;
    pub fn redo_text_to_focus(&mut self) -> bool;
}
```

`undo_text` / `redo_text` 在切换后都 `propagate_dirty(TEXT)`，下一帧重新测宽换行；光标/选区随快照恢复。

## 5. 测试（5 条）

- `redo_restores_undone_edit`：撤销后可重做，内容与光标一致；
- `consecutive_insert_edits_form_single_undo_step`：3 次键入 → 一次撤销回空白，不可再撤销；
- `consecutive_backspaces_merge_into_single_undo_step`：连续两次退格 → 一次撤销回原全文；
- `new_edit_clears_redo_stack`：撤销后新编辑使 `can_redo_text` 为假；
- `caret_move_splits_edit_history`：光标移动后再编辑产生独立撤销步。

## 6. 已知限制（留待后续）

- 无时间窗口：文档打开很久后的两次连续键入仍合并；如需“停顿自动断开”，由宿主在输入层插入合成边界（M8.4 输入桥一并处理）。
- 富文本 span 在编辑后清空（M8.3 既有决策），span 级 undo 由 M8.5 处理。
- IME 组合输入（拼音候选）不进入合并：组合提交按一次插入处理（M8.4）。
