# PHASE-3-AX · AX-M20b Navigation/TabPanel/Dialog 计数口径

## 1. 背景与规范锚点
白板「已登记差距」:`Navigation/TabPanel/Dialog 的计数口径`。AX-M13 给列表
容器(`Role::List`)加了 `count`(语义子项数,§7.3 L770),AX-M12 把
Navigation/TabPanel/Dialog 纳入语义容器锚点,但它们的条目不带 `count`——
Agent 下钻前无法预估子项规模,违背 §7.3「防强迫性探索」的意图。

## 2. 设计
内核 `compact.rs` 的 `ListFacts` 计算放宽(私有计算循环):

- 容器判定从 `slot.role != Role::List` 放宽为**全部语义容器**
  (`List` / `ListItem` / `Navigation` / `TabPanel` / `Dialog`,
  即 `is_semantic_container` 同一口径;`ListItem` 无语义子项口径,实际
  自然不产 count)。
- `count` = 语义子项数(`semantic_child_eids` 口径不变),`>0` 才输出。
- **`selected` 引用不变**:仍只有列表系(`List`)产 `selected: "@eN"`
  /数组引用(AX-M19 选择联动口径不动);Navigation/TabPanel/Dialog 的
  `selected_eid`/`selected_eids` 恒空。
- 输出次序不变(count 在 intent 之后、selected 之前;§7.3 L770)。

## 3. 测试
1. `navigation_tabpanel_dialog_report_semantic_counts`:三个容器各带
   不同子项数的 `count`;无子项的 Dialog 无 `count`。
2. `non_list_containers_do_not_emit_selected_refs`:选中位打在
   TabPanel 子项上也不产 `selected`(选择引用仍是列表专属)。
3. 既有列表 count/selected 断言不动(AX-M13/M19 回归)。

## 4. 非目标
- 选择联动放宽(AX-M20a 初稿已作废的方案,不复活)。
- `@eN` 下钻行为(AX-M13 已有,口径不变)。
- TS/DSL 侧(结构事实内核派生,自动跟随)。
