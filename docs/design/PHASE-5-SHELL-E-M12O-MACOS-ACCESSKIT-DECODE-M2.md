# PHASE-5 · E-M12o:macOS AccessKit 载荷解码(应用侧状态落地)

规范锚点:platform-design-languages §5.2 桥接契约(v1 线格式)+ core-engine §4.1 P7。

## 1. 现状
E-M12n 已把 `TreeUpdate.encode()` 的 v1 字节流送进 MacShellBridge 队列并在主线程投递
`MacSurface::apply_accesskit`;surface 侧仍是空占位。

## 2. 设计
- `surface.rs` 新增纯函数 `decode_tree_update_v1(&[u8]) -> Option<DecodedTreeUpdate>`,
  `DecodedTreeUpdate { changed: Vec<u64>, removed: Vec<u64>, focus: Option<u64> }`
  (u64 = index<<32|generation,与内核 NodeId 的 le 编码一致)。
- 解码严格按 §5.2 v1 布局:版本字节 != 1、长度不齐、focus 存在字节非法 → `None`
  (桥接载荷不可信,拒绝即丢弃本条,不 panic、不部分应用)。
- `apply_accesskit` 解码并落地:`last_tree_update` 保存最近一次解码结果(测试与
  VoiceCursor 后续用),坏载荷静默忽略并保留旧状态。
- **范围裁剪**:v1 载荷只有节点 id,无 role/name/rect——完整 NSAccessibilityElement
  树映射需要扩展载荷格式(规范 §5.2 需 v2),走后续 ADR,不在本里程碑。

## 3. 测试
1. `decode_roundtrips_deterministic_v1` — 编码再解码恒等(changed/removed/focus 全域)。
2. `decode_rejects_malformed_payloads` — 版本字节 2 / 截断 / focus 字节 2 → None。
3. `apply_keeps_last_good_update_and_ignores_bad` — 好载荷落地、坏载荷保留旧值。
