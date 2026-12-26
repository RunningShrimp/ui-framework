# Forma-Rust 前端 M1 详细设计

> 层级:L4 前端(消费 L2 引擎与 L0 内核;不依赖 L6)
> 规范锚点:core-engine §7.2「示例 B」、§7.1 Flat Rust for Agents、总纲 L220
> 对应 crate:`crates/forma-rust-dsl`
> 状态:已实现(M1),M2 差量与事件回调待做

## 1. 范围

M1 把 §7.2 示例 B 的**可运行子集**落成 crate:反应原语(`Scope`)、声明式
视图树(`Element`/`Text`/`Button`)、一次性挂载(`mount`)。**不做**动态差量、
事件回调、`agent_action` 运行时、`AppScaffold` 等复合拓扑件(均属 M2+)。

分层理由:ax 语义树由宿主登记(与 `forma-runtime-ts` 一致),前端只产出
`Semantic` 表,避免 L4→L6 反向依赖;DSL 依赖 `kernel + layout + engine`,
与 Forma-TS 宿主的依赖面同构。

## 2. 公开 API

```rust
use forma_rust_dsl::prelude::*;

let graph = ReactiveGraph::new();
let cx = Scope::new(&graph);
let count = cx.signal(0u32)?;                 // Binding<u32>
let label = cx.computed(move |_| Ok(count.get()? + 1))?;

let view = Element::column(8.0)
    .padding(12.0)
    .push(Text::title("计数器"))
    .push(Text::new("正文"))
    .push(Button::new("加一"));

let mounted = mount(&mut engine, Some(root), &view)?; // Mounted { root, semantics }
for s in &mounted.semantics { engine.ax.register(s.node, s.role, &s.name)?; }
```

- `Scope::signal<T: PartialEq + Clone + 'static>` → `Binding<T>`(Clone,
  `get/set/update`);
- `Scope::computed<T, F: FnMut(&ReactiveContext) -> Result<T, FormaError>>`
  → `MemoBinding<T>`;
- `Scope::effect` / `Scope::flush`(引擎 P1 相位复用同一入口);
- `TextKind::{Title 20/600/28, Body 14/400/20, Caption 12/400/18}` 为 §3.3
  阶梯的 M1 固化档,M2 接 DLP `TypeScale`;
- `Semantic { node: NodeId, role: Role, name: String }`(owned,无泄漏)。

## 3. 挂载映射

| DSL | NodeArena | StyleTable | 其他 |
| --- | --- | --- | --- |
| `Element` | `create_node` + `insert_child(Append)` | `display: Flex`、`flex_direction`、`gap`、`padding`、`size` | `fill` → `colors`;非空名 → `Semantic` |
| `Text` | 叶子节点 | 默认(由测量桥定尺寸) | `set_leaf_text(content, size, weight, Some(line_height))`;`color` → `colors`;`Semantic{Role::Text}` |
| `Button` | 展开为「容器 + 文本」 | 容器 padding 10 | 强调底色 + 白字;`Semantic{Role::Button, label}` |

语义表深度优先、先父后子;空名容器不登记(宿主只登记非空名与交互角色)。

## 4. 测试(10)

- `signal_binding_round_trips_value`(等值写入不判变)
- `computed_pulls_latest_signal_value`
- `effect_runs_once_per_flush_after_change`(flush 后一次;变化后一次;无变化不跑)
- `column_builder_keeps_order_and_gap`
- `button_expands_to_container_with_label_text`
- `text_kinds_carry_distinct_type_scale`
- `mount_column_appends_children_in_order`
- `mount_sets_flex_gap_padding_and_fill`
- `mount_text_writes_leaf_payload`
- `mount_button_maps_to_button_role_with_label`

## 5. 门禁

`cargo fmt --all --check`、`cargo clippy --workspace --all-targets
--all-features -- -D warnings`、`cargo test --workspace`、`cargo build -p
forma-kernel --no-default-features`、podman Linux(rust:1.99-trixie)
`cargo test --workspace`。

## 6. M2 待办

动态差量(视图树 diff → `NodeArena` 增量)、事件回调(经 `EventBus` 派发
到 DSL 闭包)、`agent_action` 运行时、DLP `TypeScale` 接入、示例工程
(`examples/` 渲染 PNG 验证)。
