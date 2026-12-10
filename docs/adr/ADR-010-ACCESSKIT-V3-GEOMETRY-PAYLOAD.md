# ADR-010:AccessKit TreeUpdate v3 线格式(逐节点几何)

- 状态:Accepted(2026-12-11)
- 关联:E-M12t;前置 ADR-009(v2 语义载荷);规范锚点 core-engine §4.1 P7、§5.2 桥接契约、platform-design-languages §5.2。

## 背景

E-M12r 把 v2 语义载荷映射成 `NSAccessibilityElement` 时,frame 只能用容器屏幕矩形占位——v2 布局已在 ADR-009 冻结(「追加字段升 v3 走新 ADR」)。VoiceOver 逐元素导航需要真实逐节点几何。

## 决策

1. 引入 v3 线格式,由内核 `TreeUpdate::encode_v3(&AccessibilityTree)` 产出:
   - 版本字节 `3`;头部与 v2 全同(changed u32、removed u32、focus 存在字节)。
   - 每个 changed 节点的语义载荷与 v2 逐字节同构(role u8 + name len u16 + utf8 + states u16 + intent u8),尾部追加几何尾块:存在字节 u8 + (存在时)`x/y/width/height` 4×f32(左上原点,窗口内容逻辑像素,§5.2 坐标约定)。
   - 几何来源:布局树真相源经 `AccessibilityTree::update_rect(node, Rect)` 单向发布镜像;未发布几何写存在字节 0,消费端退回容器矩形占位(E-M12r 语义)。
   - removed 与 focus 仍为纯节点对。
2. v2 `encode_v2` 与 v1 `encode` 原样保留;shell/runtime 现行默认不变,v3 仅供桥接消费端(macOS `decode_tree_update_v3`)显式升级使用。v2/v3 互不兼容:版本字节不符即整体拒绝。
3. 解码端纪律不变:存在字节越界、截断、坏 utf8、尾部多余字节 → 整体 `None`,无部分应用。

## 后果

- macOS AX 元素 frame 支持逐节点落位(`node_screen_frame` y 翻转);`None` 退回容器矩形。
- `AxEntry` 新增 `rect: Option<Rect>` 镜像,`PartialEq` 即可(f32 无 `Eq`);`update_rect` 未知节点报 `StaleNode`,发布即标 changed。
- 几何镜像由消费侧显式发布(引擎 P7 当前未接布局矩形,发布时机属后续里程碑);内核不自行读取布局。
- 后续追加字段继续升版本走新 ADR;v3 布局冻结。
