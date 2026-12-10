# PHASE-5-SHELL E-M12r:macOS 无障碍元素挂接(NSAccessibility children)

前置:E-M12q(5b0abad)已落 `ax_elements` 属性表(role/label/states/action 纯映射)。本里程碑把表挂接到活动窗口,让 VoiceOver 能看到元素。

## 1. 目标

`apply_accesskit` 收到 v2 载荷并成功解码后,把 `ax_elements` 转成 `NSAccessibilityElement` 实例并挂到活动窗口容器视图的 `accessibilityChildren`;空表时清除挂接。

## 2. 设计

1. `build_ax_children(mtm, elements, frame) -> Retained<NSArray<NSAccessibilityElement>>`:每个元素 alloc/init 后 `setAccessibilityRole(role)`、`setAccessibilityLabel(label)`、`setAccessibilityFrame(frame)`(窗口容器换算到屏幕坐标,当前 v2 载荷无逐节点 rect,统一用容器屏幕矩形占位——逐节点 rect 随 v2 载荷扩展再加);action(`AXPress`/`AXShowMenu`)需要 perform-press 块协议,留非目标。
2. `apply_accesskit` v2 分支:重建 `ax_elements` 后,取 `self.active` 对应窗口,`convertRectToScreen(container.bounds())` 得 frame,`container.setAccessibilityChildren(Some(&array))`;`active`/窗口缺失只保表不挂接;`ax_elements` 为空时 `setAccessibilityChildren(None)`。
3. 测试:主线程标记测试(`MainThreadMarker::new()` 为 None 时跳过断言)验证数组计数与 role/label 落位。

## 3. 非目标

逐节点 frame(载荷扩展)、动作 perform-press、焦点同步、VoiceOver 会话手测。
