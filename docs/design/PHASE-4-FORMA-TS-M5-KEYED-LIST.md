# Phase 4 · Forma-TS M5 键控列表差量 — 详细设计

> 前置:M4 结构 diff(`9aae5d1`);Forma-Rust 对应实现 `ef13719`(键控 reconcile,行为对齐)。
> 规范锚点:总纲 §4.2(Render 面声明式层)/ core-engine §4.4(节点身份稳定)/ ai-native §2.3(Agent 读树稳定)。

## 1. 问题

M3/M4 的 `patchNode` 子节点对齐按**索引**:同下标同 kind 复用,异 kind 删除重建,尾部增删。
列表场景下「插入/删除/重排」会让节点身份随位置漂移——内核 NodeId、语义树焦点、Agent @eN 短引用都会错位,
且每轮重建样式/布局缓存,失去增量渲染的意义。

## 2. 方案

子节点差量升级为**双路径**:

| 条件 | 路径 | 语义 |
| --- | --- | --- |
| 旧/新两侧子节点均非空,且各自 `key` 全唯一 | `patchChildrenKeyed` | 按 key 复用节点,重排用 `insertBefore` 移动,未出现 key 的旧子树 `removeNode` |
| 其余(含无 key、重复 key、空侧) | `patchChildrenByIndex` | 原索引语义(M4),不倒退 |

要点:

1. **key 是 vnode 元数据,不进宿主 props**——`propsJson` 跳过 `key`,`createNode/updateNode` 不感知。
2. **身份复用**:同 key 同 kind → `patchNode` 原地更新(样式变化走 updateNode,结构复用 NodeId)。
3. **顺序收敛**:以旧序为基准做贪心——依次把第 i 个新子节点 `insertBefore(parent, handle, i)`,
   若其已在位置 i 则跳过;复杂度 O(n²) 但 n 为子节点局部规模,且 js 侧无外部依赖。
4. **新节点**按需 `createNode`(含其子树),**消失的 key** 回收整棵子树。

## 3. 实现面

- `crates/forma-runtime-ts/assets/forma.js`
  - `childKey(vnode)` / `allKeyedUnique(nodes)`
  - `patchChildrenByIndex(parentHandle, oldKids, newKids)`(M4 逻辑抽取)
  - `patchChildrenKeyed(parentHandle, oldKids, newKids)`(byKey → kept → remove → 重排)
  - `patchNode` 增加 keyed 判定并委托
- `crates/forma-runtime-ts/src/bridge.rs`:测试/宿主探针 `node_of_handle(f64) -> Option<NodeId>`、`engine() -> Ref<FrameEngine>`。
- `crates/forma-runtime-ts/examples/declarative_demo.rs`:键控三行列表反转帧(alpha/beta/gamma → gamma/beta/alpha)。

## 4. 测试

1. `js_keyed_reorder_reuses_identity_and_swaps_pixels` — 重排后 `children` 为原 NodeId 反序,像素上下互换。
2. `js_keyed_delete_and_insert_keep_survivors` — `[a,b,c] → [b,d]`:b 保留同一 NodeId,d 为新节点,长度 2。
3. `js_duplicate_keys_fall_back_to_index_reconcile` — 重复 key 走索引路径,children 不变、不 panic。

## 5. 门禁

`cargo fmt --all --check`、`cargo clippy --workspace --all-targets --all-features -- -D warnings`、
`cargo test --workspace`、`cargo build -p forma-kernel --no-default-features`,
外加 podman `rust:1.99-trixie` 交叉测试(容器内先装 rustfmt/clippy)。

## 6. 不做(M5 范围外)

- 任意位置的新节点批量 move(当前只保证正确顺序,未做最优最小移动集合与 keyed diff 的 LIS 优化)。
- Fragment/空节点穿透;跨 parent 的 key 迁移。
