# PHASE-2 · Forma-Rust M5:列表键差量(keyed reconcile)

> 状态:已实现。真相源:core-engine §7.2(声明式视图与差量)、§4.4(布局)。
> M2 的 `update` 只做「同形更新 + 从分歧点整体替换尾部」;M5 引入
> **显式 key**,让列表重排序、插入、删除都复用节点(状态与监听不丢)。

## 1. Key 表面

`Element` / `Text` / `Button` 增 `pub key: Option<String>` 与构建器
`.key("item-1")`;`View::key()` 返回 `Option<&str>`。`ScrollView` 不带 key
(键控列表请用 `Element`/`Text`/`Button`;混入 `ScrollView` 即退回索引语义)。

## 2. 差量选择

`diff_element` 取旧、新子视图列表:

- **键控路径**:两侧所有子项都有 key,且各自列表内 key 唯一;
- **索引路径**:其余情况(含重复 key、任一缺 key)——沿用 M2 语义
  (同 kind 逐位 diff,分歧点起整体替换尾部)。

重复 key 不报错、按索引语义处理(可预测优于静默去重)。

## 3. 键控 reconcile(算法)

1. 旧子节点按 key 建 `BTreeMap<&str, NodeId>`;
2. 依新列表顺序,对每个 key:
   - 命中旧节点 → 递归 `diff_view`(复用节点与已绑监听);
   - 未命中 → `mount_view` 新建(暂挂尾部);
3. 旧表中未被消费的节点 → `remove_subtree`(子树回收);
4. **重排**:维护当前子序 `order`;对 `i in 0..n`,若 `order[i] != desired[i]`
   → `tree.insert_child(node, InsertPos::At(i))`(`insert_child` 先 detach
   再插,可安全移动),同步更新本地 `order`;
5. 布局与语义在下一帧 `tick` 由 P3/P7 增量重算。

复杂度 O(n²) 最坏(重排查找);列表规模在 M1–M5 场景可接受,大列表
改 LIS 优化留 M6(文档标注)。

## 4. 测试(4 个新增)

- `keyed_update_reuses_nodes_and_moves_by_key`:[a,b] → [b,a],节点 id 交换、
  文本原地更新;
- `keyed_insert_and_remove_children`:[a,b] → [a,c],a 复用、b 子树回收;
- `duplicate_keys_fall_back_to_index_semantics`:重复 key 不报错;
- `mixed_keys_fall_back_to_index_semantics`:混入无 key 子项走索引路径。

## 5. 门禁

fmt / clippy `-D warnings` / test / no_std;podman Linux `rust:1.99-trixie`
复跑;提交后白板与交接账本同步。
