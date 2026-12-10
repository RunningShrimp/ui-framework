# PHASE-7 · CLI DOCS M1(`forma docs`)

规范锚点:core-engine L146(dev/inspect/audit/bench/fix/docs 命令族)与 AGENTS.md 护栏常量清单。

## 1. 目标与非目标

- **目标**:CLI 侧零依赖打印规范速查——命令族、退出码表、护栏常量,方便 Agent 会话内直接取口径。
- **M1 非目标**:`forma fix` 自动修复(依赖审计违例面,留 M2);文档从 `docs/` 动态解析(内置静态速查即 M1 口径,规范为准)。

## 2. 设计

- `crates/forma-cli/src/docs.rs`:
  - `DocTopic` 枚举 `Commands | ErrorCodes | Constants | All`,缺省 `All`;
  - `run_docs(&DocsConfig) -> Result<String, FormaError>` 按主题渲染内置静态文本:
    - Commands:`checkpoint/bench/inspect/dev/audit/docs` 各一行(旗标 + 退出码语义);
    - ErrorCodes:0 ok / 1 usage / 2 runtime / 4 gate;
    - Constants:`MAX_REACTIVE_DEPTH=64`、`MAX_LAYOUT_PASSES=4`、`LAYOUT_HYSTERESIS_DP=4.0`、`MAX_PENDING_APPROVALS=64`、`MAX_COMPACT_NODES=150`、`MAX_COMPACT_TOKENS=2500`。
- `lib.rs`:`docs [topic]` 位置参数映射主题,未知主题 usage 错。

## 3. 测试

- All 含三节标题;单一主题只含该节;未知主题拒绝;缺省即 All。

## 4. 门禁

fmt/clippy `-D warnings`/`cargo test --workspace` + podman Linux + kernel no_std。
