# PHASE-8 Governance E7 M1:阻断级风险关闭(K7–K10)

验收锚点:`docs/acceptance/FORMAUI-8-PLATFORM-ACCEPTANCE-PLAN.md` E7 行(:202,K7–K10 关闭标准 :59–:62)。
规范锚点:ai-native §2.4(MCP profile/transport)、§7.4(dev 复现工作流)、core-engine L146;
既有详设:PHASE-7-CLI-DEV-HEADLESS-M1 / PHASE-7-CLI-MCP-SERVE-M1 / PHASE-7-CLI-MCP-HTTP-M1 / AX-M7(治理会话)。

## 1. K7 治理门默认旁路 → 所有 profile 统一走治理门

- 现状:`crates/forma-cli/src/dev.rs:84-98` 仅 `Some(SessionProfile::ReadOnly)` 包
  `GovernedSession`;`None`(缺省)与显式 Sandbox 均落裸 `AxServer::serve`——无审计、无事务检查点、无风险登记。
- 关闭标准(K10 表 :59):所有 profile 统一走治理门;sandbox = 治理门全集,readonly = 子集。
- 设计:`run_dev_with` 把 `None` 归一为 `SessionProfile::Sandbox`,四个分支收敛为一个
  `GovernedSession::new(dev_ax_server(), 0).with_profile(profile)`。Sandbox 不过滤目录、不拦截调用,
  但 `tools/call` 一律经 `call_governed`(风险登记 + 审计 + 可逆事务 + 破坏性 HITL 拒绝)。
- `forma mcp serve` 的 `run()` 已把 profile 映射进 `run_dev_with`,随之自动修复。
- 行为影响:既有 dev/serve 测试的 inspect_tree(ReadOnly 工具)经治理门放行,响应形态不变。

## 2. K8 MCP HTTP 无鉴权 → loopback + token + 并发/超时治理

- 现状:`crates/forma-cli/src/mcp_serve.rs:132-140` 绑 127.0.0.1(回环已保证),
  但无 token、无 Origin/Host 校验、读无超时、串行 accept(慢连接占住事件循环)。
- 关闭标准(:60):默认关闭 HTTP;开启需 loopback + token;并发与超时治理。
- 设计:
  1. `McpServeConfig` 增 `token: Option<String>`;`--transport http` 无 `--token` → usage 错。
     stdio 不需要 token(进程间管道即信任边界)。
  2. `forma_ax::http` 请求解析捕获头部;新增纯守卫:
     `check_bearer(headers, token)`(Authorization: Bearer 精确匹配,常数时间比较)、
     `check_origin(headers, port)`(Origin 若存在仅允许 127.0.0.1/localhost 同端口——浏览器跨源;
     Host 头必须回环——DNS rebinding 防护)。违例 401/403,先于会话执行。
  3. 每连接一线程;`MAX_HTTP_CONNS = 16` 原子上限,超限 503 即关;
     `HTTP_IO_TIMEOUT = 10s` 读写超时,慢连接不再占住服务。
  4. 保持单请求单连接语义(响应即关,详设 PHASE-7-CLI-MCP-HTTP-M1 契约不破)。

## 3. K9 审计仅内存 → 落盘 + 身份 + 密码学摘要 + 哈希链 + 保留期

- 现状:`crates/forma-ax/src/governance.rs:20-107` AuditLog 内存 ring(1024 淘汰最旧),
  记录无 actor/session、无密码学摘要、无防篡改;进程退出即失。
- 关闭标准(:61):append-only 落盘 + actor/session + 密码学摘要 + 哈希链 + 保留期。
- 设计(新模块 `crates/forma-ax/src/journal.rs`,零外部依赖——forma-ax 登记面仅 serde_json):
  1. **SHA-256 自实现**(NIST FIPS 180-4;RFC 6234 向量测试:'abc'/空串/百万 'a')。
  2. **台账行**:`{actor, session, prev_hash, hash, record:{seq,tick_ns,tool,risk,verdict,checkpoint,params_digest}}`;
     `hash = SHA-256(canonical_json(前四段 + record))`;params 仍只入 FNV 摘要(不扩散敏感面)。
  3. **Journal**:`AuditJournal::open(dir)`;段文件 `audit-<起始seq>.jsonl`,`OpenOptions::append`
     append-only;段满 `SEGMENT_MAX_BYTES = 64 KiB` 封段开新段;保留最近 `RETENTION_SEGMENTS = 8` 段,
     轮转时删更旧段(尺寸制保留期,上界 512 KiB/会话目录)。
  4. **接线**:`GovernedSession` 增 `.with_actor/.with_session/.with_journal(AuditJournal)`;
     每次 `tools/call` 治理门落审计后,按 seq 水位增量导出新记录进 journal(密封链跨段连续)。
     `forma dev` / `forma mcp serve` 增 `--audit-dir <path>`,缺省 `.forma/audit`;actor 缺省 `local`,
     session 缺省 `stdio`。
  5. **对账校验**:`forma audit-verify --dir <p>`:按起始 seq 排序遍历段文件,逐行重算 hash、
     校验 prev_hash 链连续、seq 连续;报告记录数与首处破坏;破坏/不可解析 → `EXIT_RUNTIME`(1)。
     (§11 :306 审计导出与对账工具,验收口径:链校验 + 连续性对账;线上重放对账留 E8 备案。

## 4. K10 门禁未上 CI → bench/audit 入 CI + PR 级 E2E 冒烟

- 现状:`.github/workflows/ci.yml` 已有 arch-lint/verify/g2(E6 已入);缺 bench --gate、audit;
  E2E 仅每日 cron。
- 关闭标准(:62):CI 必跑 fmt/clippy/test/arch-lint/bench/audit + PR 级 E2E 冒烟。
- 设计:
  1. **audit 入 CI**:`forma audit` 现状刻意注入确定性违例源(audit.rs:65-80,10×10 小按钮,
     恒 1 条 EI-01)——默认形态 exit 3,直接挂 CI 无意义。新增 `forma audit --gate`:审计器自检门,
     期望恰好 1 条 EI-01 违例(锚定注入源);计数漂移(审计器漏报/多报)= exit 3。这把「审计器灵敏度」
  2. **bench 入 CI(E7-F4 实测推翻,不入)**:原设想 gates 矩阵 Linux 腿跑 `bench --gate`
      固定小负载档。实测(2026-12-14,本机):2000 项/120/100 帧 P95=23.65ms;最小档
      40 项/12/4 帧 P95=25.98ms;复核独立复现 28.88ms——均远超红线 6.5ms;
      GPU Submit/Headless 相位 ~9ms/帧为地板,缩负载不改变每帧成本。结论:绝对红线在本机
      任意档位均红,共享 CI runner 更不可比(M-11);护栏常量不降、重裁须走 ADR。bench 维持
      本地发布纪律(证据面 metrics report),**不入 CI**(数字为本机实测,未存档证据文件,
      由独立复核复现背书)。
  3. **PR 级 E2E 冒烟**:新脚本 `scripts/e2e-governance-smoke.sh`:stdio 治理会话全链——
      `forma mcp serve --transport stdio --profile sandbox --audit-dir <tmp>` 喂 initialize + tools/list +
      tools/call forma/inspect_tree → 断言三响应;`forma audit-verify --dir <tmp>` exit 0 且记录数 ≥1。
      一步同时覆盖 K7(治理门真走)、K9(落盘+链)、E2E 冒烟。入 CI gates 矩阵。
      (E7-F1 更正:实现态治理入口为 `mcp serve`;`forma dev` 无 --profile 面,初稿 dev 形态
      不可运行——实测 `forma: unknown flag: --profile`。)

## 5. 非目标

- EI-05/06/07 审计扩充、snapshot-a11y、capture --baseline(§11 其余行,归 E8)。
- HTTP TLS(回环 + token 为验收口径;TLS 需外部依赖,违反零依赖登记面)。
- Journal 与远端聚合/多机对账;审计参数全文入日志(维持 FNV 摘要口径)。
- bench 预算常量改动(45s 红线不动;CI 用负载档适配机器差,不改护栏)。

## 6. 验证计划

- 红基线:`/tmp/e7_red_baseline.log` 存四道口现状证据(旁路分支、无 token 即可通、内存审计无落盘、CI 缺步)。
- 单测:sha256 向量 3、journal 轮转/保留/跨段链 3、audit-verify 破坏检测 2、http 守卫 4+、
  audit --gate 2、dev 全 profile 治理 2、K8 socket 集成 1(401/200)。
- 门禁:fmt/clippy/workspace test/arch-lint/agents/check + 全量 scripts/gate.sh;先提交后跑(净树 drill)。
- 收口:计划 :202 翻 ✅ + :302/:303/:306 现状列如实更新;独立 Reviewer 复核;记忆链。