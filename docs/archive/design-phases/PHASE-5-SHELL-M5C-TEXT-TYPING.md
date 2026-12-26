# M5c · 可打印字符键入(Web / Cocoa 统一路径)

## 目标

无输入法组合的普通单字符键入,与组合输入共用同一条编辑路径:
平台键事件 → `ShellEvent::TextInput` → `apply_event` → `FrameEngine::insert_text_to_focus`。

不新增引擎 API:插入语义、光标推进、撤销合并窗口全部沿用文本 M8.3/M8.3b/M8.4。

## 契约

`ShellEvent` 新增变体(壳层 M1 事件模型扩展,向后兼容):

```rust
TextInput { id: WindowId, text: String }
```

`apply_event` 处理:调用 `engine.insert_text_to_focus(&text)` 后返回 `false`(不退出)。
文本目标解析仍走 `text_edit_target`(容器焦点 → 文本叶,壳层 M5b),因此:

- 焦点在输入框 → 字符插入光标处;
- 焦点在按钮等无文本叶节点 → 静默忽略(不误写);
- 输入法组合期间,平台后端不派发 `TextInput`(预编辑由组合事件负责)。

## 平台映射

- **Web**(`forma-shell-web`):`keydown` 中满足「单字符、非空格、无 ctrl/alt/meta」
  且非组合态时,除 `EngineInput::KeyDown` 外追加一条 `TextInput`。
  空格继续走 P0 `Space` 路径(输入框内插空格 / 按钮激活),避免双路径重复插入。
- **Cocoa**(`forma-shell-native-macos`):`KeyDown` 若 `map_key` 无命中(非 Tab/Enter/
  方向键等),取 `charactersIgnoringModifiers`;长度 1 且非空格 → `TextInput`。
  其余仍翻译为 `NativeEvent::KeyPressed`。

## 测试

- `forma-shell`:`text_input_event_inserts_character_at_focused_text_leaf`
  (焦点叶、光标 0、插入后 `aab`、caret=1)。
- 手工浏览器验证:Tab 聚焦 → `keydown 'a'` → tick 后内容 `aab`。

## 范围外

- 组合期间字符回退(由浏览器/输入法负责);
- 剪贴板、拖放、输入源切换;
- Win32/Android 键位映射(M7.3 平台后端一并处理)。
