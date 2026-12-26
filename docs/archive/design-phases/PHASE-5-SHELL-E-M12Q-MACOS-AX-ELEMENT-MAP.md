# PHASE-5-SHELL E-M12q:macOS 无障碍元素映射(v2 载荷 → AX 属性表)

前置:E-M12p(267b55a + cf9a71e)已落 ADR-009 v2 载荷通路——内核 `TreeUpdate::encode_v2(&AccessibilityTree)` 与 `crates/forma-shell-native-macos/src/surface.rs` 的 `decode_tree_update_v2` / `apply_accesskit` 版本分流。本里程碑消费 v2 载荷,产出可测的 AX 属性映射表;真实 NSAccessibilityElement 挂接需要活动窗口与辅助功能会话,留下一里程碑。

## 1. 目标

`apply_accesskit` 收到 v2 载荷后,把 `DecodedNodeV2{id, role, name, states, intent}` 映射为 macOS 无障碍属性(role 字符串、状态摘要、默认动作),在表面维护一张元素表;提供 owned 查询入口(红线 4:不返回借用)。

## 2. 设计

1. 纯函数(`surface.rs`,可脱离 AppKit 测试):
   - `ax_role_string(role: u8) -> &'static str`——内核 `Role as u8` 闭集映射:Button→`AXButton`、TextInput→`AXTextField`、Switch→`AXSwitch`、Checkbox→`AXCheckBox`、Radio→`AXRadioButton`、Link→`AXLink`、Slider→`AXSlider`、Tab→`AXRadioButton`(页签项即单选语义)、TabPanel→`AXTabGroup`、Dialog→`AXGroup`(AppKit 无对话框角色,容器回退)、Image→`AXImage`、Text→`AXStaticText`、Heading→`AXHeading`、List→`AXList`、ListItem→`AXGroup`、Navigation→`AXGroup`、Generic→`AXGroup`;越界值回退 `AXGroup`。
   - `ax_states_summary(states: u16) -> String`——按 `AxStates` 位序(focused,disabled,checked,expanded,selected,required,readonly,multiselectable)拼接;空位集返回空串;u16 高 8 位未定义位静默忽略。
   - `ax_intent_action(intent: u8) -> &'static str`——Primary→`AXPress`、Secondary→`AXShowMenu`、Destructive→`AXPress`(破坏性确认由内核 HITL 侧处理,平台只暴露按压动作);越界回退 `AXPress`。
2. 表面状态:`MacSurface` 新增 `ax_elements: Vec<AxElementV2>`;`AxElementV2 { id: u64, role: &'static str, label: String, states: String, action: &'static str }`。
3. `apply_accesskit` v2 分支:解码成功后重建 `ax_elements = changed.map(...)`(removed 由重建天然淘汰);v1 分支不动元素表。
4. 查询入口:`accessibility_elements(&self) -> Vec<AxElementV2>`(clone,owned 返回)。

## 3. 测试(行为化,mod tests)

- `ax_role_covers_closed_role_set` 全表 + 越界回退。
- `ax_states_summary_orders_bits_and_empty_is_blank` 位序/空/高位忽略。
- `ax_intent_maps_three_intents_with_fallback`。
- `apply_v2_rebuilds_ax_elements_and_drops_removed`:注册两节点 + remove 一个 + apply → 表内仅存活节点,属性正确。

## 4. 非目标

NSAccessibilityElement 真实挂接与 VoiceOver 会话验证;v1 载荷的元素表构建;Web/Win32 平台。
