# forma-rust-dsl

## When to use
用 Rust 写 FormaUI 界面(声明式视图树+反应信号)时,先读本卡对齐 API 形状与挂载流程。

## Contract
- `Scope` 包装 kernel Push-Pull 反应图:`signal`/`computed`/`effect` 与
  Forma-TS 语义同构、API 形状不同;菱形依赖仅算一次、闭环写入熔断同内核不变量。
- 视图树:`Element`(容器,`.column/.row/.direction`)/`Text`/`Button`;
  交互节点必带 Role + 非空 AccessibleName(`Text::new(role, name)`);
  列表键差量用 `.key(...)`(M5)。
- 挂载流程:`mount` 一次性写入 NodeArena+样式表+叶子文本,返回语义登记表;
  宿主经 `sync_semantics` 登记 AX,前端不直接依赖 L6;增量更新走 `update`,
  事件回传走 `bind`(闭包经引擎 `tick_with_inputs` 派发)。
- Flat Rust:公共句柄 Copy 代际,禁借用迭代器;错误统一 `FormaError`。

## Commands
- 测试:`cargo test -p forma-rust-dsl`
- API 面:`grep -n 'pub fn' crates/forma-rust-dsl/src/{mount,view,scope}.rs`
