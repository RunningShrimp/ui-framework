# 文本 M8.4 详细设计 · 输入法组合与多行编辑

> 状态:实现完成(2026-12-10)· 提交待记
> 上层依据:core-engine §4.1 P0/§7.2、mobile-and-harmonyos §「IME」、总纲 L77/L213-216
> 前序:PHASE-1-TEXT-M8.1/M8.2/M8.3/M8.3b(编辑输入、光标/选区、撤销/重做)

## 1. 目标与范围

把中文输入法的「预编辑 → 提交」流程接进引擎编辑模型,并把多行文本的 Enter/Space 从「按钮激活」中区分出来:

- 输入法组合态:预编辑文本实时内联显示,提交时整体替换并**只记一个撤销步**,取消时零历史还原;
- 多行文本(P0 Enter 插 `\n`,独立撤销步);
- 文本节点上 Space 是输入字符,不再触发激活;
- 壳层事件桥(`ShellEvent` 组合四事件)与 Web 平台监听(`compositionstart/update/end`)。

非目标:候选窗口定位(`OsShellBridge::update_ime_caret_rect` 留给 shell 后端)、组合期 AppKit/Android 的候选 UICC 细节、逐字选区换行排版。

## 2. 引擎契约(forma-engine)

### 2.1 组合态

```rust
struct CompositionState {
    snapshot: EditSnapshot, // 组合前内容/光标/选区
    start: usize,           // 预编辑区间起点(字节)
    end: usize,             // 预编辑区间终点(不含)
}
```

预编辑文本**内联进叶子内容**,更新时按 `[start, end)` 原位替换,不压历史、不触碰合并锚点与重做栈。

### 2.2 API

| 方法 | 语义 |
| --- | --- |
| `begin_composition(node)` | 记录快照与区间(选区或光标处);已有组合先丢弃 |
| `update_composition(node, preedit)` | 原位替换预编辑区间,光标落区间尾 |
| `commit_composition(node, text)` | 区间替换为最终文本;压入组合前快照为**唯一**撤销步;清合并锚点与重做栈 |
| `cancel_composition(node)` | 还原快照(内容/光标/选区),零历史 |
| `*_to_focus()` 四个 | 宿主无节点句柄时按当前焦点分发 |

直接编辑(`insert_text`/`backspace`/`apply_text_key`)会结束组合态(预编辑保留为内容),避免组合与普通编辑交错。

### 2.3 P0 键位语义

- `Key::Enter`:焦点叶子 `multiline == true` → 插 `\n`(先清合并锚点,换行单独撤销);否则维持激活(`Click` 派发);
- `Key::Space`:焦点在文本叶子 → 插空格;否则激活;
- Tab/方向键/Home/End 行为不变(M8.2 状态机)。

## 3. 壳层事件桥(forma-shell)

`ShellEvent` 新增四变体,`apply_event` 路由到焦点叶子:

| 事件 | 引擎调用 |
| --- | --- |
| `CompositionBegan{id}` | `begin_composition_to_focus` |
| `CompositionUpdated{id,text}` | `update_composition_to_focus(text)` |
| `CompositionEnded{id,text}` | `commit_composition_to_focus(text)` |
| `CompositionCancelled{id}` | `cancel_composition_to_focus()` |

`event_id` 一并覆盖新变体;`ShellRuntime::pump` 无需特判(与其它事件同一路径)。

## 4. Web 平台(forma-shell-web)

- `web_surface::attach` 在画布上监听 `compositionstart/update/end`(需 `CompositionEvent` 特性),翻译为上述 `ShellEvent`;
- 组合期间(`composing` 标志)的 `keydown` 不进入应用键位,避免候选操作触发 Tab/Enter;
- `compositionend` 读取 `CompositionEvent::data()` 作为最终文本;浏览器不派发取消事件,取消留给平台后端(M7.2 Cocoa 的 `insertText`/`doCommandBySelector` 路径扩展)。

## 5. 确定性与不变量

- 组合更新/提交/取消不依赖时钟或平台句柄,同输入序列同输出;
- 提交 = 一个撤销步;取消 = 零历史;直接编辑清空组合态;
- 组合期间不写 `last_edit`,不污染连续键入合并窗口。

## 6. 测试

- engine(5):`enter_inserts_newline_in_multiline_text`、`space_inserts_space_in_text_node`、`composition_commit_pushes_single_history_entry`、`composition_cancel_restores_content_without_history`、`composition_update_replaces_preedit_in_place`;
- shell(1):`composition_events_apply_to_focused_text_node`(泵 → 焦点叶子 → 提交可撤销);
- 演示:`examples/text_composition_demo.rs` 输出 `target/text-composition-demo/text-composition-default.png`(两行「你好 / 世界」+ 光标)。

## 7. 验收与门禁

- 全 workspace 四门禁 + podman Linux 交叉验证 + no_std + wasm32 构建全绿;
- 新增依赖:无(CompositionEvent 为既有 web-sys crate 的特性开关);
