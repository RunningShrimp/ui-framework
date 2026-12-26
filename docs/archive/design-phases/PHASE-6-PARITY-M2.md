# Phase 6 · 双前端对拍 M2:行为面契约(滚动偏移 / 焦点 / 审批盾)

> 目标:把「同构前端」从**声明面**扩展到**行为面**——同一棵组件树,Forma-TS(QuickJS)
> 与 Forma-Rust(DSL)构建后,经同一组 P0 输入,滚动、焦点与审批盾的行为结果一致。
> 规范锚点:core-engine §4.1 P0/P3、§6.3(EI-07)、ADR-007(溢出裁剪/滚动步进)。

## 1. 对拍口径

| 面 | TS 侧 | Rust 侧 | 断言 |
| --- | --- | --- | --- |
| 滚动偏移 | `TsRuntime::tick_with_inputs([Wheel])` | `FrameEngine::tick_with_inputs` | 两侧 `engine.scroll[容器]` 相等且等于滚轮步进(40px) |
| 焦点 | `TsRuntime::set_focus` + `ax.focus()` | `ax.set_focus` + `ax.focus()` | 焦点指针落在语义等价节点(同 Role/Name),FOCUSED 位由适配器设定,不在此层断言 |
| 审批盾 | `TsRuntime::arm_approval_shield` + `tick_with_inputs` | `engine.bus.arm_approval_shield` + `tick_with_inputs` | Agent 合成点击返回 `SyntheticInputBlocked{node}`(两侧同变体) |

**关键实现事实**
- 滚动翻译发生在 P5 场景录制(读取 `engine.scroll`),不在 taffy 布局输出里;对拍滚动看偏移表与最终像素,不能看 `final_layout.location`。
- 审批盾匹配的是**精确派发目标**;合成点击若命中子节点(如按钮内文本)而盾只保护父节点,不会拦截——测试用按钮角点(5,5)命中按钮本身。
- 焦点是语义树持久状态(`ax.focus` 指针 + 增量集),`FOCUSED` 状态位由平台适配器翻译,不在内核层自动写入。

## 2. 实现面

### 2.1 forma-runtime-ts 宿主补强

`BridgeState` 的 `createNode` 属性新增两个布局字段(ADR-007):

- `overflow: "hidden"` → `Style.overflow = Point { x: Hidden, y: Hidden }`(滚动容器必需);
- `shrink: false` → `Style.flex_shrink = 0.0`(滚动内容防 taffy 默认收缩)。

`TsRuntime` 新增宿主集成方法(供组合根与对拍测试):

- `tick_with_inputs(&self, inputs: &[EngineInput]) -> Result<TickReport, FormaError>`
  (取 root 后交 `FrameEngine::tick_with_inputs`,桥接状态字段级拆分借用);
- `set_focus(&self, node: Option<NodeId>) -> Result<(), FormaError>`;
- `arm_approval_shield(&self, nodes: &[NodeId])` / `disarm_approval_shield(&self)`。

### 2.2 forma-parity 新增三条契约测试

1. `wheel_scroll_shifts_content_identically_on_both_frontends`
   - 树:160×100 滚动根(overflow hidden)+ 200 高内容(shrink false)+ 两行文本;
   - 首帧 warm tick 后投递 `Wheel@(20,20) delta=40`;
   - 断言两侧 `scroll[根] == Some(40.0)` 且相等。
2. `focus_lands_on_same_semantic_node_on_both_frontends`
   - 两侧同一 `Button("Go")` 树;各自 `set_focus(Some(按钮))`;
   - 断言 `ax.focus()` 指向各自按钮,且 `(Role, Name)` 一致。
3. `approval_shield_blocks_agent_click_on_both_frontends`
   - 两侧 `Button("Pay")`,各自武装审批盾;
   - `Click@(5,5)` + `InputSource::Agent` → 两侧均 `SyntheticInputBlocked{node == 各自按钮}`。

## 3. 门禁

- `cargo fmt --all --check`
- `cargo clippy --workspace --all-targets --all-features -- -D warnings`
- `cargo test --workspace`(parity 7 条)
- `cargo build -p forma-kernel --no-default-features`
- podman Linux:`rust:1.99-trixie` 内 `cargo test --workspace`

## 4. 非目标

- 平台实际滚动条/焦点环视觉(平台适配器职责);
- HITL 审批 UI 流程(内核 hitl 台账 + ax 工具面已覆盖);
- 滚动惯性/阻尼(平台事件合成层)。
