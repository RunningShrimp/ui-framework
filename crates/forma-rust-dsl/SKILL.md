# forma-rust-dsl

## When to use
用 Rust 写 FormaUI 界面(声明式视图树+反应信号)时,先读本卡对齐 API 形状与挂载流程。

## Contract
- `ViewContext` 包装 kernel Push-Pull 反应图(零借用生命周期):提供 `signal`/`memo`/`effect`/`env_get`
  与分离的临时渲染回调表/持久回调与命令处理器表;菱形依赖仅算一次、闭环写入熔断同内核不变量。
- 视图树:2 变体 `View` 枚举(`View::Element` / `View::Text`),配套自由构造函数
  (`column`/`row`/`stack`/`scroll`/`text`/`title`/`caption`/`button`/`input`/`checkbox`/`radio`)、
  链式 `View` 修饰方法、正交 `Modifier` 与 `ModifierExt`(`.on_click`/`.on_input`/`.on_click_persistent`/`.padding_all`/`.background_role`);
  交互节点必带 Role + 非空 AccessibleName;列表键差量用 `.key(...)`。
- 挂载流程:统一 `mount`/`update`/`unmount` 经 `UiCommandExecutor` 写入引擎;
  应用入口优先使用 `MountedApp::mount(engine, cx, build)` 自动清理过期渲染回调并分发事件与手势结果;
  `sync_mounted`/`sync_overlays` 负责 AX 校验与 Portal 浮层栈同步。
- Flat Rust:零借用生命周期公共 API;错误统一 `FormaError`。

## Commands
- 测试:`cargo test -p forma-rust-dsl --lib`
- API 面:`grep -n 'pub fn' crates/forma-rust-dsl/src/{mount,view,context,app}.rs`
