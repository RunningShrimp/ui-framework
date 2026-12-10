# PHASE-5-SHELL-E-M12U · 引擎 P7 布局矩形自动发布(闭合 ADR-010 v3 链路)

## 1. 背景
ADR-010 定义 AccessKit v3 逐节点几何载荷,几何来源规定为"布局真相源经 `update_rect` 单向发布镜像"(§2 决策 1),但当前发布仍需调用方手工 `update_rect`。本里程碑让引擎在 P7 自动完成发布,全链路闭环:布局 → AxEntry.rect → encode_v3 → macOS decode → NSAccessibilityElement frame。

## 2. 设计
- **内核**新增 `AccessibilityTree::sync_layout_rects(&mut self, rects: impl FnMut(NodeId) -> Option<Rect>) -> usize`:对每个已注册节点调用闭包取布局矩形;与 `entry.rect` 逐字段相等则跳过(不标 changed),否则 `update_rect` 发布(未知节点返回 StaleNode 短路)。返回实际变更数。闭包式避免红线 4 的借用迭代器。
- **引擎**在 P7 的 `sync_action_intents` 之后调用:闭包仅捕获 `&self.cache`(字段级拆分借用,`ax` 可变借用不冲突),取 `final_layout` 四值 `round() as f32`,与 `hit_rect` 同源取整语义(AX-M11 §4 不变量:同源发布)。
- 不变式:P7 发布语义树镜像为只读消费源;矩形发布属于镜像丰富,不改相位、不新增写窗口。
- 非目标:桥接推送时机变化(ShellRuntime.push_accesskit_update 维持现状)、@eN 快照增列 rect、模糊/亚像素策略变化。

## 3. 验收
1. tick 后语义节点的 `entry.rect` 等于取整后布局盒(同 hit_rect)。
2. 布局未变的下一帧:同步跳过,`encode_v3` 不再携带该节点 changed(几何稳定不洪泛)。
3. 移动节点后 tick:rect 更新且标 changed。
4. 未布局节点闭包返回 None,rect 保持 None;未知节点不注册不受影响。
5. 双平台门禁全绿,内核 no_std 绿。
