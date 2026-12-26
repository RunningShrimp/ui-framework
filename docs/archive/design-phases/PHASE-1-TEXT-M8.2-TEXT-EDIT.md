# PHASE-1 文本 M8.2 · 编辑输入状态机

> 规范锚点：core-engine §2.2-4（焦点/键盘语义）、§4.1 P0、ADR-007（滚动）、文本 M4b/M4c（选区/光标）。
> 状态：已实现，提交见 git log（feat(text): M8.2）。

## 1. 范围

| 项 | 内容 |
| --- | --- |
| 键位 | `Key::ArrowLeft` / `ArrowRight` 按 UTF-8 字符边界移动；`Home` / `End` 到行首/行尾（单行叶子） |
| 选区 | `Shift` + 方向键从锚点扩展；无 Shift 时清空选区、光标即锚点 |
| 集成 | `tick_with_inputs` P0 的 `KeyDown` 分支：Tab/Enter/Space 走焦点动作；方向/Home/End 走文本编辑 |
| 非目标 | 退格/输入字符落盘（M8.3）、多行上下移动（M8.4）、IME（M8.5）、浏览器/原生事件桥（已有键位映射，无需改动） |

## 2. API（引擎）

```rust
pub fn apply_text_key(&mut self, node: NodeId, key: Key, shift: bool) -> bool;
pub fn apply_text_key_to_focus(&mut self, key: Key, shift: bool) -> bool;
pub text_edit_anchor: BTreeMap<NodeId, usize>; // Shift 扩展锚点
```

- `set_text_caret` 同时重置锚点（点击落位后 Shift 从这里出发）。
- 选区写回 `selection: BTreeMap<NodeId, (usize, usize)>`（字节区间，M4b 语义不变）。
- 文本叶子来自 `leaf_texts`；非文本节点返回 `false`（不消费）。

## 3. 边界与坑

- 字符边界而非字节/字素：中文按字符正确；emoji ZWJ 组合跨簇移动属已知限制（M8.4）。
- 越界光标先钳制到 `text.len()` 再移动；`Home/End` 对单行即 `0/len`。
- `Key::Home/End` 是内核枚举扩展（tick_with_inputs 之外无其他 match 需要改，web mapping 未映射 Home/End 字符串——M8.5 随输入桥补齐）。

## 4. 验收

- `text_edit_arrow_keys_move_caret_by_char_boundaries`：`ab中c` 上 1→2→5→2。
- `shift_arrow_extends_selection_from_anchor`：选区 (1,2)→(1,5)，取消 Shift 后清空。
- `home_and_end_jump_to_text_bounds`：End→6、Home→0。
- `p0_arrow_key_updates_caret_on_focused_text_leaf`：合成 KeyDown 经 P0 生效。
- 演示：`cargo run -p forma-rust-dsl --example text_edit_demo` → `target/text-edit-demo/text-edit-default.png`（焦点环 + 选区 + 光标）。

## 5. 后续

- M8.3 字符输入/退格：`EventType::Input` 文本落盘 + 编辑历史。
- M8.4 多行光标：按行跳跃与 grapheme 边界。
- M8.5 输入桥：web `keydown` 映射 Home/End、IME 组合事件（`is_composing`）。
- 对拍：M4 双前端文本编辑行为一致（需 TS 桥暴露同编辑原语）。
