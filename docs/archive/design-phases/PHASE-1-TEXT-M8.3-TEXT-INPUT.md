# PHASE-1 文本 M8.3 · 字符输入与编辑历史

> 规范锚点：core-engine §2.2-4（键盘/IME 输入）、§4.1 P0；前置 M8.2（光标/选区）。
> 状态：已实现（引擎层；宿主事件桥复用既有 Input 派发，字符内容由宿主调用引擎 API）。

## 1. 范围

| 项 | 内容 |
| --- | --- |
| 插入 | `insert_text(node, text)`：光标处插入；有选区时替换选区；光标前移 `text.len()` 字节 |
| 退格 | `backspace(node)`：有选区删选区，否则删光标前一个 UTF-8 字符 |
| 撤销 | `undo_text(node)`：按快照栈回滚全文/光标/选区；深度 `MAX_EDIT_HISTORY=32`（丢最旧） |
| 焦点便捷 | `insert_text_to_focus` / `backspace_to_focus` / `undo_text_to_focus` |
| 非目标 | 重做（M8.3b）、IME 组合预编辑（M8.4）、多行（M8.4）、富文本 span 随编辑迁移（M8.5，当前编辑清空 span 视为纯文本） |

## 2. 语义

- 编辑 = 纯文本操作：插入/退格后清空该叶子的 `spans`（字节区间失效），宿主需要时重设样式。
- 一次编辑入栈一份快照（全文 + 光标 + 选区），undo 弹栈恢复；清空文本不产生快照（空退格返回 `false`）。
- 编辑后 `tree.propagate_dirty(node, DirtyFlags::TEXT)`，下一帧布局重新测宽/换行。
- 选区方向：写入前统一按 `(start<=end)` 归一；替换后清空选区。

## 3. 验收

- `insert_text_replaces_selection_and_advances_caret`：选区 (0,2) 插 "X" → `X中c`，光标 1，选区清空。
- `backspace_deletes_previous_char_at_caret`：`ab中c` 光标 5 退格 → `abc`，光标 2。
- `undo_restores_previous_content_and_caret`：插 "X" 后 undo → 原文与光标 0。
- 演示：`cargo run -p forma-rust-dsl --example text_input_demo` → `target/text-input-demo/text-input-default.png`；stdout 打印 `backspace→… | undo→…`。

## 4. 已知限制 / 后续

- 富文本编辑：span 不随插入/删除平移，编辑即退化为纯文本（M8.5 做 span 变换）。
- 无重做与多级撤销合并（M8.3b：redo 栈 + 连续输入合并窗口）。
- 输入桥：web `beforeinput`/`compositionstart/end` 与原生 `insertText` 映射到 `insert_text_to_focus`（M8.4）。
