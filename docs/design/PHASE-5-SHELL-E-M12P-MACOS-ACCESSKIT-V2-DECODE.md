# PHASE-5-SHELL E-M12p:macOS AccessKit v2 载荷解码

规范锚点:platform-design-languages §5.2 桥接契约(v2 线格式)+ core-engine §4.1 P7;ADR-009(v2 布局定义);沿 E-M12o v1 解码纪律。

## 1. 背景

E-M12o 完成内核 `TreeUpdate::encode()` v1(纯节点 id)的 macOS 严格解码,并确认 NSAccessibility 元素映射需要节点级语义载荷。ADR-009 定义 v2:changed 节点对后追加 `role u8 + name len u16 + utf8 + states u16 + intent u8`。

## 2. 设计

- 内核(accesskit.rs):`TreeUpdate::encode_v2(&AccessibilityTree) -> Vec<u8>`(已实现,2 个内核测试);v1 `encode()` 保留。
- mac surface.rs:纯函数 `decode_tree_update_v2(&[u8]) -> Option<DecodedTreeUpdateV2>`;
  - `DecodedTreeUpdateV2 { changed: Vec<DecodedNodeV2>, removed: Vec<u64>, focus: Option<u64> }`,
    `DecodedNodeV2 { id: u64, role: u8, name: String, states: u16, intent: u8 }`(id 仍 `index<<32|generation`)。
  - 解码纪律:版本字节 ≠2、任一长度截断、name len 越界、utf8 非法、尾部多余字节 → `None`,无部分应用。
- `apply_accesskit` 挂点改走 v2:载荷前缀为 2 时 v2 解码,1 时沿用 v1,其余保留旧状态。
- NSAccessibility 元素树实装仍留 E-M12q(本里程碑只交付载荷通路)。

## 3. 测试

1. `decode_v2_roundtrips_kernel_encoding` — 内核 encode_v2 字节流解码还原 role/name/states/intent/removed/focus。
2. `decode_v2_rejects_malformed_payloads` — 版本字节 1/3、name len 截断、坏 utf8、尾部多余字节 → None。

## 4. 门禁

fmt + clippy `-D warnings` + 全 workspace 测试(macOS)+ podman Linux 全量 + kernel no_std。
