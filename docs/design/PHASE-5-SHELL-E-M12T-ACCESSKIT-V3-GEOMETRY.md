# PHASE-5-SHELL-E-M12T — AccessKit v3 逐节点几何(ADR-010)

- 状态:已实现(2026-12-11)
- 前置:E-M12p(v2 载荷)、E-M12q/r(AX 元素映射与挂接)
- 规范锚点:core-engine §4.1 P7、§5.2;`docs/adr/ADR-010-ACCESSKIT-V3-GEOMETRY-PAYLOAD.md`

## 1. 目标

VoiceOver 逐元素导航需要真实逐节点几何。v2 布局已冻结,按 ADR-009 预告升 v3:changed 节点语义载荷尾部追加几何尾块。

## 2. 设计

### 2.1 内核(`crates/forma-kernel/src/accesskit.rs`)

- `AxEntry` 新增 `rect: Option<Rect>` 镜像(derive 退为 `PartialEq`,f32 无 `Eq`);`register` 初始 `None`。
- `AccessibilityTree::update_rect(node, rect) -> Result<(), FormaError>`:未知节点 `StaleNode`;发布即标 changed(下一帧 P7 携带几何重推)。
- `TreeUpdate::encode_v3(&tree)`:版本字节 3;changed 载荷 = v2 载荷 + 存在字节 u8 + (存在时)x/y/width/height 4×f32 LE;removed/focus 纯节点对。同输入恒同字节。

### 2.2 macOS(`crates/forma-shell-native-macos/src/surface.rs`)

- `decode_tree_update_v3`:与 v2 全同 + 几何尾块;存在字节 >1、截断、坏 utf8、尾部多余字节整体 `None`。`DecodedNodeV2.rect` 复用(v2 恒 `None`)。
- `apply_accesskit` 版本分支:`3 → v3`、`2 → v2`、`1 → v1`。
- `AxElementV2.rect: Option<[f32;4]>`(窗口内容左上原点逻辑像素);`node_screen_frame(container, rect)` 做 macOS y 翻转落位,`None` 退回容器矩形;`build_ax_children` 逐元素设 frame。

## 3. 测试

- 内核:`update_rect_marks_node_changed_and_rejects_stale`、`encode_v3_embeds_rect_payload_after_semantics`、`encode_v3_writes_absent_rect_marker_without_geometry`。
- mac:`decode_v3_roundtrips_rect_payload`、`decode_v3_rejects_malformed_payloads`(含 v2/v3 互拒)、`node_screen_frame_flips_y_and_falls_back_to_container`。

## 4. 非目标

- 引擎 P7 自动发布布局矩形(发布时机 = 帧末镜像,属后续里程碑;当前消费侧可显式 `update_rect`)。
- VoiceOver 会话手测、逐元素 AXActions(perform-press)。
