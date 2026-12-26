# Phase 2 · 表单控件跨端一致性(M8)实现设计

> 规范锚点:platform-design-languages §5.1(EI 红线)、core-engine §2.2(P2 校验)、§3.2(SelectionControl)、§7.2(示例 B 组件面)。目标:同一份表单元数据在 Forma-TS 与 Forma-Rust 两侧产出相同的 `(Role, Name, States)` 指纹与视觉结构;文本编辑/IME 归 M8.2。

## 1. 范围

| 控件 | Role | 状态位 | Rust DSL | TS `createNode` |
| --- | --- | --- | --- | --- |
| 输入框 | `TextInput` | `DISABLED` | `Input::new(name, value)` | `kind="input"`, `{name,value,disabled}` |
| 复选框 | `Checkbox` | `CHECKED`/`DISABLED` | `Checkbox::new(label).checked(..).disabled(..)` | `kind="checkbox"`, `{name,checked,disabled}` |
| 单选框 | `Radio` | `CHECKED`/`DISABLED` | `Radio::new(label).checked(..).disabled(..)` | `kind="radio"`, `{name,checked,disabled}` |

结构约定(两侧一致):容器行 + 文本子节点(value/label);Checkbox/Radio 额外带 16×16 视觉标记(选中 accent、未选 surface、禁用 muted)。所有交互节点必须携带非空名(P2 校验,`MissingAccessibleName`)。

## 2. 实现落点

- `forma-kernel`:沿用 `AxStates`(`union/minus/bits`)与 `AccessibilityTree::{register,update_states}`;无语义改动。
- `forma-rust-dsl/src/view.rs`:新增 `Input/Checkbox/Radio` 组件与 `View` 变体、`From` 转换;`Element` 增 `states: AxStates` 字段与 `.states()` 构建器;`Semantic.states` 贯通 `mount{,_view}/diff_view` 三处字面量。
- `forma-runtime-ts/src/bridge.rs`:`Props` 增 `value/checked/disabled/name`;`create_node` 支持三 kind(容器 + 文本子节点 + 语义注册 + 状态位);输入框名取 `name`,缺省回退 `value`。
- 宿主示例:`crates/forma-rust-dsl/examples/form_demo.rs`(PNG 证据 `target/form-demo/form-default.png`)。

## 3. 契约测试

`crates/forma-parity/tests/parity.rs` 新增 `form_controls_match_roles_names_and_states_on_both_frontends`:两侧同一表单树 → 交互节点 `(Role, Name, States.bits())` 文档序逐项相等,且三族齐备、`CHECKED`/`DISABLED` 位正确。

## 4. Out of scope(留 M8.2)

文本编辑(光标/选择/IME)、表单提交聚合、校验错误样式、Android/Win32 原生控件映射。

## 5. M8.1 · Tab traversal contract(补充)

`FrameEngine::apply_key_action` 已按文档序(无障碍树条目顺序)实现 Tab / Shift+Tab 焦点遍历:
只收集 `Role::is_interactive()` 且不带 `DISABLED` 的节点,首尾回绕;Enter/Space 对聚焦节点派发 `Click`。
`collect_scene` 对聚焦节点绘制 2px 聚焦环(`focus_ring_color`,默认 accent),与滚动偏移/过渡 alpha 叠加。

验证:`form_demo` 合成一次 `EngineInput{KeyDown, Key::Tab}`(原生键路径示例),快照 `form-tab-default.png`
显示输入框获得聚焦环;单元测试 `focus_ring_drawn_for_focused_interactive_node` 覆盖渲染面。
