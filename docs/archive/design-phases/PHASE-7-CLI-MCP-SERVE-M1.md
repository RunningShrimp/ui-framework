# PHASE-7 · CLI MCP SERVE M1(H-M7)

规范锚点:ai-native §2.4 `forma mcp serve --transport stdio|http --profile readonly|sandbox --app-target <bin>`。

## 1. 目标与非目标

- **M1 目标**:`forma mcp serve --transport stdio [--profile <p>]`——stdio 无头 MCP 会话入口(§2.4 命令名落地);profile 参数解析与校验(`readonly|sandbox`,未知值 usage 退出 1)。
- **M1 非目标**:profile 实际过滤(readonly 需在 `GovernedSession` 加工具分级钩子,M2);http/ws 传输(M2);`--app-target` 挂载运行态应用(M3,需壳层进程管理)。

## 2. 设计

- `crates/forma-cli/src/mcp_serve.rs`:`McpServeConfig { profile: Option<McpProfile> }`,`McpProfile { ReadOnly, Sandbox }`;`run(reader, writer)` 复用 `dev::run_dev` 同一场景服务(§7.4 复现链同口径)。
- `lib.rs`:`mcp` 分支 `--transport stdio`(仅 stdio,M2 前其他值报 usage)与 `--profile`。

## 3. 测试

- stdio 往返(initialize 应答)经 Cursor 注入;未知 profile 拒绝;未知 transport 拒绝。

## 4. 门禁

fmt/clippy `-D warnings`/`cargo test --workspace` + podman Linux + kernel no_std。
