# 壳层 M5b · Web 输入法端到端（真浏览器组合输入）

> 规范锚点：core-engine §4.1 P0（输入）、§5.2（平台边界）；mobile §4.2（IME）；ADR-008（平台后端）。
> 目标：把 `compositionstart/update/end` 从 DOM 事件一路接到引擎编辑模型，浏览器里可验证「焦点输入框 → 组合提交 → 内容/光标更新」。

## 1. 现象与根因

M8.4 已实现引擎侧组合 API（`begin/update/commit/cancel_composition`），壳层 `apply_event` 也已分发四态事件，但真浏览器里组合输入无效果。定位到两层：

1. **宿主帧循环没有消费壳事件队列**：demo 每帧只 `take_inputs()`，`WebSurface` 的 `ShellEvent` 队列（组合/尺寸/焦点）从未排空，`apply_event` 未被调用。
2. **引擎焦点语义错位**：无障碍焦点落在交互容器（`input` 行容器，携带 Role/AccessibleName），文本叶子是其子节点；`*_to_focus` 直接对焦点节点编辑，容器没有 `LeafText` → 静默返回 `false`。

## 2. 修复

### 2.1 宿主接线（demo）

`crates/forma-shell-web-demo/src/web.rs` 帧循环：

```rust
for event in self.surface.take_events() {
    forma_shell::apply_event(&mut self.engine, &event);
}
let inputs = self.surface.take_inputs();
engine.tick_with_inputs(...)?;
```

`take_events` 为 M5 已提供的公开 API；文档强调「只取 take_inputs 会丢掉组合输入」。

### 2.2 引擎焦点下沉（`crates/forma-engine/src/engine.rs`）

新增私有解析 `text_edit_target(node)`：节点自身是文本叶子则返回自身，否则按子树深度优先找首个文本叶子。所有 `*_to_focus` 编辑入口（组合四态、插入、字符键入、Enter 多行换行、Space 输入空格）统一：

```rust
let Some(node) = self.ax.focus().and_then(|n| self.text_edit_target(n)) else {
    return false;
};
```

新增回归测试：`composition_commits_into_focused_container_leaf`、`space_inserts_into_focused_container_leaf`（焦点为容器、编辑落叶子）。

## 3. 验证（真浏览器）

1. 构建：`cargo build -p forma-shell-web-demo --target wasm32-unknown-unknown --release` + `wasm-bindgen --target web --out-dir crates/forma-shell-web-demo/pkg`，`index.html` 版本参数递增（避免旧模块缓存）。
2. 页面：本地 `python3 -m http.server` 于 `crates/forma-shell-web-demo`，浏览器打开。
3. 序列：canvas `focus()` → 3×Tab（焦点到输入框容器）→ `m.tick()`（处理输入队列）→ 派发 `compositionstart('')/compositionupdate('ni')/compositionend('你')` → 同步 `apply_event` → `tick()`。
4. 结果：`debug_text()` 返回 `content="你ab" caret=Some(3)`；画布显示「你ab」且光标在「你」后，聚焦输入框带 2px 焦点环（截图 `ime-e2e.png`）。
5. 诊断记录（已移除）：临时导出 `debug_queued`/`debug_apply_events` 证明事件确实入队（3 条）并被排空；失败态曾为 `content="ab" caret=None`，根因即 §1.2。

## 4. 已知限制与下一步

- 组合期间预编辑文本按普通字符渲染（未画下划线）：属 L6 呈现细节，后续随富文本 M4b 的装饰能力扩展。
- 可打印字符键入仍需宿主把 `keypress`/`input` 映射为 `insert_text_to_focus`（Web 平台当前只桥接键位导航）；Cocoa 端同理由 ffi 层补。
- 剪贴板/触屏 IME 候选窗定位（`sync_ime_caret_rect`）属平台后端 M7.3+。
