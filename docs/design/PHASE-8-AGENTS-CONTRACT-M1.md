# PHASE-8-AGENTS-CONTRACT-M1 · `forma agents --check` 详设

规范锚点:ai-native-harness-and-governance.md §7.2(标准仓库 `AGENTS.md` 模板,
严格 ≤ 3,000 字符 / ~750 Tokens;CI 自动校验字符上限,**超出即告警**)。
前置:PHASE-8-DOCS-LLMS-TXT-M1…M3 已落(`forma docs` 面已存在)。

## 目标(M1)

新增 CLI 子命令 `forma agents --check`:

1. 读取 `<workspace-root>/AGENTS.md`(workspace root = 当前工作目录;找不到文件
   报 `InvalidOperation`,exit 1)。
2. 计量三档:`chars`(Unicode 标量数,规范口径)、`bytes`(UTF-8 字节数, informational)、
   `lines`。
3. 判级(§7.2 是告警语义,不是红线阻断):
   - `chars <= 3000` → `agents: ok (N chars, budget 3000)`,exit 0;
   - `chars > 3000`  → 逐项列出超出量与按 §7.2 四段模板(Mandatory 4-Step Workflow /
     Hard Boundaries / Inner & Outer Loop / Zero-Hallucination Docs)的存在性提示,
     exit **0**(告警不打回)。
4. `--strict` 时超预算从告警升级为违例:exit `EXIT_ERGONOMIC`(3),供 CI 选择性接入。

## 非目标(M1)

- 不自动裁剪 / 生成 AGENTS.md(`forma init` 全量脚手架属后续里程碑)。
- 不做子目录 SKILL.md ≤2,000 字符扫描(M2;扫描器复用本模块计量函数)。
- 不做语义质量校验(四段是否"高杠杆"由人审)。

## 实现面

- `crates/forma-cli/src/agents.rs`(新):
  - `pub struct AgentsConfig { pub strict: bool }`;
  - `pub fn run_agents(config: &AgentsConfig) -> Result<(String, i32), CliError>`:
    读 `./AGENTS.md`,计量,输出报告 + 退出码;
  - `pub fn measure(text: &str) -> (usize, usize, usize)`(chars, bytes, lines)
    纯函数,供 M2 复用;
  - `pub const AGENTS_BUDGET_CHARS: usize = 3000;`(规范常量,注释锚 §7.2)。
- `lib.rs`:`pub mod agents;` + `Command::Agents(AgentsConfig)` + 解析
  (`--check` 必选,`--strict` 可选)+ dispatch。
- kernel / L2…L5 零改动;外部依赖零新增。

## 测试

- `measure_reports_chars_bytes_lines`(混合 ASCII + 中文 + 换行)。
- `run_agents_passes_under_budget` / `run_agents_warns_but_exits_zero_over_budget`
  (临时目录 fixture,复用 `testsupport::unique_temp_dir`;调用
  `run_agents_in(显式路径)` 变体以规避并行测试共享进程 cwd 的
  `set_current_dir` 竞态)。
- `strict_mode_exits_ergonomic_over_budget`。

## 门禁

`cargo fmt --all --check && cargo clippy --workspace --all-targets --all-features
-- -D warnings && cargo test --workspace && cargo run -q -p forma-cli -- arch-lint`;
mac + podman 双跑;CLI 冒烟:本仓库 AGENTS.md(5,641 字节/4,092 字符)预期输出
告警 exit 0,`--strict` exit 3。注意预算按 **字符** 计(chars,中文一字一符),
字节/行数仅入报告。
