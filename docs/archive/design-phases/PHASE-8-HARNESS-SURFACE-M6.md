# PHASE-8 · Harness Surface M6(M-13/M-14/M15 批次6 详设)

> SDD 先行(评审修复战役批次6)。来源:`ui-framework-REVIEW-2026-12-13.md` M-13/M-14/M-15;
> 规范锚:ai-native §2.3(18 工具契约)/§2.4(无头 CLI)/§5.3(Doer/Reviewer 分离);
> 类型锚:`forma-kernel/src/extension.rs::AgentToolProvider`(912)/`AgentToolSpec`(866)/`AgentToolCall`(879)。

## 1. 缺口与现状(评审时点 HEAD 6e73f48 复核)

- **M-13**:`forma mcp serve` 经 forma-ax `AxServer` 只暴露 11 个内嵌工具;
  契约表缺 `code_view/symbol_graph/code_edit_atomic/read_docs_local/check_arch/run_tests/checkpoint_create/checkpoint_restore`。
  实现面并不缺:forma-harness 已有 8 个 `AgentToolProvider` 实现(ArchGate/Checkpoint/CodeEdit/CodeView/Docs/RunTests/SymbolGraph/Worktree),
  但 `AxServer::tools()`(server.rs:84)与 `call()`(:170)硬编码内嵌清单,无注入槽;
  forma-ax 与 forma-harness 无依赖边,不能直接引用。
- **M-14**:`forma-harness/src/sandbox.rs:86-104` `default_runner` 仅拼
  `microsandbox run --rm -w <workdir> <image> -- <argv>`;无断网/资源上限/时限/挂载白名单;
  全仓 `sandbox::` 生产调用方为 0(仅测试)。
- **M-15**:`session.rs:301-317` `set_roles` 只做名字比较(相等即拒,无身份证明);
  `record_review(verdict)` 不校验裁决归属——任何调用方可冒充 Reviewer 打回/批准;
  cli `review.rs` `--verdict` 直接取自命令行透传。

## 2. 裁决

### 2.1 M-13:AxServer 外部 provider 注入槽

内核类型已统一(`AgentToolProvider` 及全部参数/返回类型都在 `forma-kernel::extension`),
forma-ax 依赖 kernel,故 **AxServer 直接持有 `Vec<Box<dyn AgentToolProvider>>`** 即可在零依赖违规下桥接 harness:

- `AxServer::with_external_provider(Box<dyn AgentToolProvider>)`(可叠多次);
- `tools()` = 内嵌 11 条 + 逐 provider `list_tools()` 追加;
- `call()` 现有 match 落空后逐 provider `execute_tool(&AgentToolCall{tool,payload}, approval)` 命中即返回;
  全部落空维持 `unknown tool` 拒绝;`--profile readonly` 过滤/越级拦截复用 `transport.rs:303-308`
  既有 `risk_tier == ReadOnly` 通道(server.tools() 已含外部条目,零改动自动生效)。
- cli `dev.rs::run_dev_with` 两分支都组装同一 `harness_providers()` 列表:
  CodeView / SymbolGraph / CodeEdit / Docs / ArchGate / RunTests / Checkpoint 七个 provider;
  checkpoint 家族随 provider 带来 list/diff 两条 ReadOnly 伴随工具(契约表 18 条之外的超集,与 patch_nodes 现状同性质,§2.3 目录本就是超集)。
  **Worktree/Lease provider 本里程碑不接线**(契约表无此族,M-13 清单未点名)。

### 2.2 M-14:sandbox 策略旗标(argv 纯函数化)

- 拆 `default_runner`:新增 `sandbox_argv(spec) -> Vec<String>` 纯函数,executor 只消费 argv;
- `SandboxSpec` 增策略字段(opt-in,缺省与现状逐字节一致,保证向后兼容):
  `network_isolated: bool` → `--no-net`;`memory_limit_mb: Option<u32>` → `-m <N>M`;
  `max_duration_secs: Option<u64>` → `--max-duration <n>s`;`volumes: Vec<(String,String,bool)>` → `-v SRC:DEST[:ro]`。
- 旗标真源:docs.microsandbox.dev `msb run` 常见旗标表(2026-12-13 实查:
  `-c/--cpus`、`-m/--memory`、`-v/--volume`、`-w`、`--max-duration`;网络策略旗标 `--no-net`/`--net-default`/`--net-rule`)。
- 运行期语义不变:二进制缺失仍如实失败(不做假成功)。microsandbox 运行时联调列非目标(宿主无二进制)。

### 2.3 M-15:裁决归属校验

- `session.rs` 新增 `record_review_as(&mut self, reviewer: &str, verdict) -> Result<StepOutcome, FormaError>`:
  trim 后必须与已登记 reviewer 全等,否则 `InvalidOperation("verdict not from registered reviewer")` 且状态不变;
- 旧 `record_review` 保留,doc 注明「宿主已自证身份的受信通道」;
- cli `review.rs`:`--reviewer <name>` 必填,与 `--verdict` 一同透传 `record_review_as`;
  未登记 reviewer 名字先行报错(usage);配对错误 → InvalidOperation 退出码。

## 3. 测试计划(TDD 红→绿)

A(forma-ax):`external_provider_tools_appended_to_catalog` / `external_provider_call_routes_and_unknown_still_denied`。
B(forma-cli):`sandbox_profile_exposes_harness_catalog`(8 名字全在 tools/list)/
`readonly_profile_filters_harness_mutations`(code_edit_atomic 缺席 + 越级 blocked)/
`code_view_roundtrip_via_mcp`(临时 repo 文件滑窗读回)。
C(forma-harness):`sandbox_argv_default_matches_legacy_shape` / `sandbox_argv_encodes_policy_flags` /
`record_review_as_rejects_non_reviewer` / `record_review_as_accepts_registered_reviewer`。
D(cli review):`review_requires_explicit_reviewer`(缺 --reviewer usage 报错)。

## 4. 验证口径

mac:fmt --all --check + clippy --workspace --all-targets --all-features -D warnings + cargo test --workspace
+ arch-lint clean + agents --check + check --fast 全绿;podman rust:1.99-trixie workspace 全量同绿;
e2e:`forma mcp serve --transport stdio` 冒烟,sandbox 档 tools/list 含全部 8 个契约名。

## 5. 非目标

HITL 证明签发链路(内核台账 M2)/microsandbox 运行时联调/HTTP 并发连接/密码学 Reviewer 身份
(M15 只做登记名归属校验,签名链留后续里程碑)/worktree+lease 工具接线/checkpoint_restore 内核态回滚。

## 6. 修订注

- **修订 1(2026-12-13,§2.2 签名落地差异)**:`sandbox_argv` 未按原设计取整个 `SandboxSpec`,
  落地为 `sandbox_argv(policy: &SandboxPolicy, workdir: &Path, image: &str, argv: &[String]) -> Vec<String>` 纯函数——
  executor 侧只持有分散字段时不必临时组 `SandboxSpec`;策略载体独立为
  `VolumeMount{source,dest,read_only}` + `SandboxPolicy{network_isolated,memory_limit_mb,max_duration_secs,volumes}`,
  并作为字段并入 `SandboxSpec`(`policy: SandboxPolicy::default()` 与现状逐字节一致)。原「spec 单参」表述作废。
- **修订 2(2026-12-13,§3 C 组既有断言升级)**:既有测试 `argv_and_workdir_pass_through_unchanged`
  原断言 executor 直收 `spec.argv`;`run()` 改经 `sandbox_argv` 编译后,断言升级为编译层透传不变式
  `run --rm -w /w <image> -- <argv 原样>`(workdir/镜像/argv 三分量逐字节保留,语义未放宽)。
- **验证留痕(2026-12-13)**:mac 八门全绿(fmt/clippy/test 1259 passed·40 suites/arch-lint 19 crates/
  agents 2987-3000/check·test-guard clean);podman rust:1.99-trixie workspace 全量见提交说明;
  e2e 冒烟:`forma review --reviewer rev-a` 署名裁决 exit 0 且 markdown/JSON 信封均含 reviewer 字段、
  缺 `--reviewer` exit 1 且报错点名该旗标;`forma dev`(readonly 档)tools/list 含全部 harness 契约名、
  code_view 端到端读回临时 repo 文件。