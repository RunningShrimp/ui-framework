# PHASE-6 · 双前端对拍 M1 详设(Forma-TS ↔ Forma-Rust 一致性清单)

> 规范出处:core-engine §7.2(双前端同一语义面)、§7.3(@eN 稳定引用)、ADR-004(Forma-TS 默认)。
> 目标:把「同构前端」从口头承诺变成**可编译、可回归的契约测试**;本轮只做清单与最小对拍,不做跨端运行时统一。

## 1. 对拍口径

两端各自由独立入口构建同一棵组件树:

| 面 | Forma-TS | Forma-Rust |
| --- | --- | --- |
| 构建 | `forma.createNode/appendChild/setText/setAccessible/finish`(QuickJS) | `Element/Text/Button` + `mount()`/`update()` |
| 语义 | `engine.ax`(Role/Name/States) | 同左(`sync_semantics` 把 `Mounted.semantics` 注册进 `engine.ax`) |
| 渲染 | `TsRuntime::render()`(CPU 光栅) | `FrameEngine::capture_rgba()`(CPU 光栅) |

**语义序列按文档序**(先序遍历)对比,不按 `NodeId` 升序——重排后新节点会拿到更大的
`NodeId`,按创建序对比会把「重排」误判为「未重排」(本轮踩坑)。

## 2. 清单(4 条,`crates/forma-parity/tests/parity.rs`)

1. `declare_produces_same_named_semantics_on_both_frontends`
   — 同一「标题 + 正文 + 按钮(带标签)」树,两端命名节点 `(Role, Name)` 文档序完全一致。
2. `keyed_reorder_keeps_semantic_order_on_both_frontends`
   — gamma 从尾部移到头部:TS 走「删除+插入」,Rust 走索引差量;两端文档序一致。
3. `in_place_text_patch_keeps_named_nodes_on_both_frontends`
   — 就地改文本:命名节点数不变、语义名更新、两端补丁后序列一致。
4. `accent_rect_and_title_pixels_match_byte_for_byte`
   — 强调色矩形 + Title 文本,两端 CPU 光栅输出**逐字节相等**(160×100 视口)。

## 3. 已知差异(不进像素对拍)

- 排版常量:TS 走 `Tokens.type_scale`(body 14/行高 19.6,title 20/28,caption 12/16.8),
  Rust DSL 走 `TextKind::style()`(14/20、20/28、12/18)。只有 **Title 完全一致**,
  其余文本只做语义对拍;像素对拍限定「矩形 + Title」。
- `Forma-TS` 在 `finish` 前不建语义;Rust 侧需宿主把 `Mounted.semantics` 注册进 `ax`
  (与 P7 宿主接线一致),本清单在测试内显式调用 `sync_semantics`。

## 4. 探针

- `TsRuntime::root_node()`:`finish` 后的根 `NodeId`,供文档序遍历与宿主工具使用
  (与既有 `node_of_handle` 同类,不推进帧循环)。

## 5. 下一步

- 把对拍清单接入 CI 门禁(workspace `cargo test` 已覆盖);
- 扩展第二组:滚动偏移、焦点、HITL 审批盾在两端的一致性;
- 排版常量收敛(让 TS 的 `type_scale` 派生自 design 层,消除 0.4px 差)。
