# AX-M20 · inspect_node 按节点 DLP 令牌透出(实现级详设)

规范锚点:`ai-native-harness-and-governance.md` §2.2(内嵌 MCP 工具面让 Agent 检视运行态)、§4/EI-02(令牌契约);`platform-design-languages-and-adaptive-architecture.md` §4 DLP `resolve_tokens`。
前序:引擎 `set_resolved_tokens`(E-M8)+ `bind_color_role`(DLP-M1)+ `node_color`(令牌/字面取色已有单一出口);`inspect_node` 目前只报 role/name/intent/states/对比度,Agent 看不到「这个节点是什么颜色、来自令牌还是字面值」。

## 1. 缺口

Agent 调 `inspect_node` 得不到节点级颜色语义:①绑定 `ColorRole` 的节点不知道命中的是哪个角色、解析出的 RGBA;②用字面色的节点不知道「未走令牌」——这正是 EI-02 与 `FORMA_DS_RAW_STYLE_VALUE` 静态规则想拦的运行时事实。

## 2. 设计

引擎新增单一出口:

```rust
pub struct NodeTokenInfo { pub color_role: Option<ColorRole>, pub color_rgba: [u8; 4] }
pub fn node_token_info(&self, node: NodeId) -> Option<NodeTokenInfo>
```

- `color_role = self.color_roles.get(&node).copied()`;
- `color_rgba = self.node_color(node)?`(复用既有口径:角色+令牌 → 令牌色,否则字面色)。

`forma-ax::server::entry_for_eid` 追加(在对比度段同层,AX-M14 单一出口纪律):

```json
"color": { "role": "text" | null, "rgba": "#RRGGBBAA",
           "source": "token" | "literal" }
```

- `source=token` 当且仅当 `color_role` 非空且引擎持有解析令牌集(`resolved_tokens().is_some()`);
- `source=literal`:有生效色但无角色绑定;无色节点整个 `color` 字段省略(与对比度字段同一省略纪律)。

`ColorRole` 名称沿用 snake_case(Debug 名转小写),RGBA 用 `#RRGGBBAA`(与 overlay/audit 的十六进制口径一致)。

## 3. 测试(行为化,`server.rs` tests)

1. `inspect_node_reports_token_role_and_resolved_rgba`:绑定 `ColorRole::Text` + 注入令牌集 → `color.role=text`、`rgba` 等于令牌值、`source=token`;
2. `inspect_node_marks_literal_color_without_role`:仅 `set_color` 字面色 → `role=null`、`source=literal`、rgba 等于字面值;
3. `inspect_node_omits_color_for_uncolored_node`:无色节点响应无 `color` 键。

## 4. 门禁

照旧四门禁 + no_std + kernel LOC;podman Linux 双绿(持久卷 + 容器内补组件)。工具目录数不变(inspect_node 增字段,非新工具)。

## 5. 明确不做

- 不透出整张令牌表(`query_telemetry`/快照面已有全局视图;节点级只要生效事实);
- 不改 `patch_nodes` 的补丁面(颜色不属于 14 个状态位,引入即扩治理面,另立里程碑);
- TS/DSL 前端不动(引擎层出口已同源)。

## 6. 实现留痕(2026-12-10)

- 引擎出口落位 `crates/forma-engine/src/engine.rs`:`NodeTokenInfo{color_role,color_rgba}` 紧挨 `FrameEngine` 定义之前;首版插在 FrameEngine 文档注释之后,抢走其 `///` 被 clippy missing-docs 打回——**新结构体要放在目标结构体的文档注释之前**。
- ax 消费落位 `crates/forma-ax/src/server.rs`:`role_name`(PascalCase Debug→snake_case,逐字符转写,避免依赖 Debug 输出格式)放在 `entry_for_eid` 之前;`color` 段插在 focusable 之后、对比度段之前。clippy useless-conversion 打回一次 `role_name(role).into()`(返回值已是 String)。
- 测试踩坑三条:①紧凑锚点只收交互节点——夹具注册 `Role::Text` 时 `@e1` 报 "not found (0 of 1 nodes)",改 `Role::Button` 后通(与 AX-M12/M13 锚点口径一致);②紧凑快照须由持有 owner 守卫的同一 `ReactiveGraph` 在 `tick` 时发布——先 `tick(&ReactiveGraph::new(),…)` 再另建 owner 得到空快照;③`ResolvedTokenSet` 真身在 `forma-kernel::extension.rs:524`(`from_colors` 10 色表),不是 forma-engine/forma-design 的重导出路径。
- RGBA 断言口径:测试 1 同时验证字面 `#FFFFFFFF` 与 `engine.node_color` 一致性(防令牌表序漂移)。
- 门禁:fmt 0、clippy 0、no_std 绿、kernel LOC 8083;`cargo test -p forma-ax inspect_node` 8/0(全量双端见提交说明)。
