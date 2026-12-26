# Forma-Rust 前端 M2 详细设计:增量更新与事件回传

> 层级:L4 前端(消费 L2 引擎与 L0 内核;不依赖 L6)
> 规范锚点:core-engine §7.2「示例 B」、§4.1 P0 输入派发、§7.1 Flat Rust for Agents
> 对应 crate:`crates/forma-rust-dsl`(M1 之上)
> 状态:已实现;M3(动态组件/列表差量/agent_action)待做

## 1. 范围

M2 在 M1「构建 + 一次性挂载」之上补齐两件事:

1. **增量更新**([`update`]):同一视图形状变化时复用节点、就地改写
   样式/文本/底色;子节点形状变化时从分歧点整体替换子树。
2. **事件回传**([`bind`]):`Button::action(name)` 产出行动表
   (`ActionRef{name,node}`),宿主用 `bind` 把闭包挂到按钮容器的**冒泡相位**
   `Click` 监听器;引擎 `tick_with_inputs` 派发时经命中→冒泡触达回调。

不做:M3 范围(动态组件、列表键差量、`agent_action` 运行时、TS 同构事件面)。

## 2. API

```rust
let mut mounted = mount(&mut engine, Some(root), &view)?;
let action = mounted.actions[0].clone();
let count_in = count.clone();
bind(&mut engine, &action, move || { let _ = count_in.set(count_in.get().unwrap_or(0) + 1); })?;

engine.tick(&graph, root)?;                      // 首帧布局(命中测试依赖上一帧)
engine.tick_with_inputs(&graph, root, &[click])?; // 点击经冒泡触达回调
update(&mut engine, &mut mounted, &new_view)?;    // 节点复用改写
```

- `Mounted { root, semantics, actions }` 保留视图快照(私有)供差量比对;
- `update` 重建语义/行动表(宿主每次更新后按新表登记/解绑);
- `bind(engine, &ActionRef, Fn()) -> Result<ListenerId, FormaError>`;

## 3. 差量规则

| 情形 | 行为 |
| --- | --- |
| 同形(文本↔文本/容器↔容器/按钮↔按钮) | 原地改写:样式表整条替换、`set_leaf_text`、底色插入/删除、语义名刷新 |
| 子项同形 | 递归差量(`diff_view`) |
| 子项形状不同(分歧点 k) | `children[k..]` 全部 `remove_subtree`,`new.children[k..]` 全部重新挂载 |
| 子项数变化 | 前缀差量后,多余旧子项删除、多余新子项追加 |
| 根形状不同 | 调用方负责(删除旧子树 + `mount` 新树);`diff_view` 防御性报 `InvalidOperation` |

复杂度 O(min(旧,新) 前缀 + 变化段);常见「文案/样式更新」不触碰 `NodeArena`。

## 4. 事件路径

1. `Button` 展开为「容器(Role::Button,填充强调色)+ 文本叶」,容器为行动节点;
2. `bind` 在容器上注册 `EventType::Click` + `EventPhase::Bubble`;
3. 引擎 P0:`hit_test` 命中子文本 → `dispatch` 捕获/目标/冒泡三段;
4. 冒泡经过容器 → 回调执行(闭包只触达前端信号,不触达树/总线,零重入)。

## 5. 测试(15,新增 5)

- `update_rewrites_text_in_place`(同节点、字号档位随 `TextKind` 变)
- `update_rewrites_element_style_and_fill`(方向/gap 改写、无色清除旧底色)
- `update_appends_and_removes_children`(1→3→1 子项)
- `update_replaces_child_when_shape_changes`(文本→容器,节点换代)
- `bind_click_reaches_callback_through_bubble`(首帧布局→点击→回调计数 1)

## 6. 演示与门禁

`crates/forma-rust-dsl/examples/counter_demo.rs`:信号计数 → 挂载 → 绑定 →
模拟点击 → 增量更新文案 → 渲染 `target/rust-dsl-demo/counter.png`。

门禁:fmt / clippy `-D warnings` / `cargo test --workspace` / 内核 no_std /
podman Linux `cargo test --workspace`。
