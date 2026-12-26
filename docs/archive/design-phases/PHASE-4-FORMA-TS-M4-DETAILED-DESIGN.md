# PHASE-4 · Forma-TS M4:结构 diff(删除与重排)

> 状态:已实现。真相源:core-engine §7.2(声明式组件契约)、ai-native §2.3。
> M3 的 patch 只支持「同形更新 + 增长」;M4 补齐**删除与重排**,宿主侧
> 仅增两个桥函数,不引入键控 diff 优化(留 M5/性能迭代)。

## 1. 宿主桥扩展

| 函数 | 语义 | 内核 |
| --- | --- | --- |
| `removeNode(handle)` → 0/-1 | 回收以 handle 为根的整棵子树;桥接句柄表、文本角色表、语义树条目一并清理 | `NodeArena::remove_subtree` + `AccessibilityTree::unregister` |
| `insertBefore(parent, child, index)` → 0/-1 | 先摘出 child(自动 detach),再插到 index(0 基,≤ count) | `NodeArena::insert_child(InsertPos::At(index))` |

错误经 `lastError()` 回传:非法句柄、`index<0`、越界(`InsertIndexOutOfBounds`)。
`removeNode` 之后旧句柄失效,后续调用返回 -1(invalid node handle)。

## 2. JS 侧结构 diff(patchNode)

给定旧树 `oldKids` 与新 vnode 列表 `newKids`:

1. 公共前缀逐位比较 `vnode.kind`:
   - 同 kind → 递归 `patchNode`(属性/文本增量);
   - 异 kind → `removeNode(oldKids[i])` + `insertChildAt(parent, newKids[i], i)`;
2. 旧列表尾部多余项以降序 `removeNode` 摘除(子树回收);
3. 新列表尾部新增项以 `insertChildAt(parent, newKids[k], k)` 追加
   (`insertBefore` 的 `At(count)` 即尾插,复用同一路径)。

无键控:同 kind 子节点按索引对齐,靠「属性 patch」表达内容变化;顺序整体
变化由逐位替换/尾插完成。键控 diff(按 key 复用子树)列入 M5。

## 3. 测试(21 个,新增 3)

- `js_insert_before_moves_child_to_front`:两个色块,`insertBefore(root, b, 0)`
  后首行颜色由 accent 变 dark(像素级断言);
- `js_remove_node_frees_subtree_and_repaints_background`:`removeNode(b)` 后
  原暗色区域不再绘制(透明),且旧句柄失效;
- `js_defineview_shrinks_children_on_state_switch`:条件子节点收回后重绘。

既有 18 个 M1–M3 测试保持全绿(含跨 eval 持久上下文用例)。

## 4. 演示

`declarative_demo` 增加第三帧:`done.set(false)` 触发子节点收回,
输出 `target/declarative-demo/declarative-removed.png`(对比 after 帧)。

## 5. 门禁

fmt / clippy `-D warnings` / test / no_std;podman Linux `rust:1.99-trixie`
复跑;提交后白板与交接账本同步。
