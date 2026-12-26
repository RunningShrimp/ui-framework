# Forma-TS M5 详设：键控列表差量（keyed children reconcile）

> 规范锚点：core-engine §7.2（defineView/patch 语义）、AI-native §2.3（组件树 API）；前置里程碑 PHASE-4-FORMA-TS-M3（声明式组件层）与 M4（结构 diff：增删/替换）。
> 本文档为 M5 实现级设计，代码 `packages/forma-ts/src/forma.js`（patchChildren；M6 起该文件自 crates/forma-runtime-ts/assets/ 迁出为 npm 包 SSOT）。

## 1. 问题

M3 的 `patchNode` 按**子节点索引**对齐：同索引同 kind 递归 patch，不同则替换。M4 补齐尾部增删。对**列表重排/中间插入**，索引对齐会导致：

- 重排时把 A 节点的内容 patch 成 B 的内容（节点身份漂移，@eN 语义树不稳定）；
- 中间插入时整体后移，每次插入都触发「替换+重建」；
- 删除中间项时，后续节点全部重建。

AI 治理要求语义树稳定（@eN 可引用）与最小重建，因此需要按 **key** 匹配子节点身份。

## 2. 契约

### 2.1 输入

`h(kind, props, ...children)` 的 `props.key`（字符串或数字）作为 **vnode 元数据**：

- 不进入宿主 `createNode`/`patchNode` 的 props JSON（`propsJson` 跳过 `key`）；
- 只在 JS 侧 diff 使用。

### 2.2 判定

```text
keyed(oldChildren, newChildren) =
  oldChildren 非空 && allKeyedUnique(old) && allKeyedUnique(new)
```

- `key` 缺省视为无键（不受 keyed 路径管辖）；
- 任一侧出现重复 key → 退化为**索引路径**（M3/M4 行为），保持兼容。

### 2.3 keyed 差量算法

1. 建 `byKey = Map(key -> oldChild)`；
2. 遍历新子节点：命中 `byKey` 且 kind 相同 → `patchNode(oldNode, newVNode)` 复用并 `kept.add(old)`；否则创建新节点，记录原位插入；
3. 旧节点中未 `kept` 的 → `removeNode`（按文档逆序，索引不漂移）；
4. 重排：把 `current` 数组按新顺序改为 `newOrder`（`current` 必须按**旧序**构建）；
5. 追加：新节点比旧多出的部分 → `insertBefore(parent, newHandle, index)`。

### 2.4 插入语义

- 中间插入用宿主 `insertBefore(parent, child, index)`（`index ∈ 0..=children`）；
- 尾部追加同函数；
- 删除用 `removeNode(handle)`（递归清理句柄、角色表、语义树）。

## 3. 宿主侧

`crates/forma-runtime-ts/src/bridge.rs`：

- 既有 `removeNode`/`insertBefore` 宿主函数不变；
- 为测试可观测性新增只读探针：`node_of_handle(handle) -> Option<NodeId>`（NodeId 的 index）；
- JS 侧 `patchChildren` 通过 `window.__forma.patchChildren` 暴露给测试脚本直接调用。

## 4. 错误与回退

- 键控路径中 `insertBefore` 越界、`removeNode` 未知句柄等错误仍由宿主返回错误码，JS 抛 `lastError()`；
- 重复 key：**不报错**，静默回退索引路径（与 React 的警告不同，M1 阶段以可用性优先，后续可在 dev 模式加告警）。

## 5. 测试

| 测试 | 断言 |
| --- | --- |
| `js_keyed_reorder_reuses_node_identity` | 三个带 key 子节点重排：[a,b,c] → [c,a,b]；NodeId 集合不变，节点顺序反转，颜色像素随 key 移动 |
| `js_keyed_insert_removes_stale_and_adds_new` | [a,b,c] → [b,c,d]；a 被移除（节点数不增），d 新建且键控追加 |
| `js_duplicate_keys_fall_back_to_index_path` | [a,a] 重复 key → 不崩溃且按索引更新 |

所有断言在 `crates/forma-runtime-ts/src/lib.rs` 的 `#[cfg(test)] mod tests`，经 `TsRuntime::new_text` + `tick` + `capture_rgba` 验证。

## 6. 演示

`crates/forma-runtime-ts/examples/declarative_demo.rs` 增加 keyed 帧：

- `keyed-before.png`：alpha(1)/beta(5)/gamma(3) 三行（column）；
- 重排为 gamma/beta/alpha → `keyed-after.png`。

## 7. 能力边界（不承诺）

- key 只支持 string/number；对象 key 忽略（视为无键）；
- 不允许跨父节点 move（vnode 树无节点引用）；
- 动画/过渡不在 M5 范围。
