# PHASE-7 · CLI DEV HEADLESS M1(`forma dev --headless --mcp-stdio`)

规范锚点:`docs/architecture/ai-native-harness-and-governance.md` §7.4(L756 Reproduce First 引用)与 `core-engine-and-ergonomic-api.md` L146(dev 命令);`docs/adr/ADR-006`(MCP 传输)。

## 1. 目标与非目标

- **目标**:CLI 以无头模式启动内嵌引擎 + MCP stdio 服务,让外部 Agent 通过标准输入输出直接使用 `forma/*` 工具面(§7.4 复现优先工作流的第一入口)。
- **M1 非目标**:热重载文件监听、`--root @eN` 下钻解析面(inspect M2)、HTTP/WS 传输复用、多会话。

## 2. 设计

- `crates/forma-cli/src/dev.rs`:
  - `pub struct DevConfig`(M1 无参数,占位 `#[derive(Default)]`);
  - `pub fn run_dev<R: BufRead, W: Write>(reader: R, writer: W) -> Result<(), CliError>`:
    1. 复用 `inspect::build_scene`(改为 `pub(crate)`)构造确定性示例场景;
    2. `engine.tick(&graph, root)` 一帧(P7 发布语义树);
    3. 组装 `forma_ax::AxContext { graph, engine, root, hitl, actions }`;
    4. `forma_ax::AxServer::default().serve(&mut ctx, &mut StdioTransport::new(reader, writer))`,流结束(EOF)即退出。
- `main.rs`:`Dev` 分支传 `std::io::stdin().lock()` / `std::io::stdout().lock()`。
- 依赖:`forma-ax`(workspace 内部路径依赖,无新外部 crate,不涉 AGENTS 外部依赖登记)。

## 3. 测试

- 传输注入:测试经 `StdioTransport` 喂内存字节(Cursor),验证 initialize → tools/list → inspect_tree 三步往返;EOF 干净退出。
- 行为命名,单测各验一事。

## 4. 门禁

fmt/clippy `-D warnings`/`cargo test --workspace` + podman Linux + kernel no_std,全绿后提交。
