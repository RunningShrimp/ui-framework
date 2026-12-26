# PHASE-8 · SKILL.md 索引与 2,000 字符预算门 M1（ai-native §7.1/§7.2/§7.3）

## 1. 规范锚点与范围

- §7.1 阶段 2「能力挂载」：极简 `/.well-known/skills/index.json` + 分级 `SKILL.md`
  索引，仅暴露一句话触发摘要，命中后再懒加载正文。
- §7.2/§7.3：切片局部 `SKILL.md` 严格 **≤ 2,000 字符**（CI 校验，超出告警/阻断）。
- 现状：`forma docs --llms-txt` 已做 SKILL.md 汇总（M1–M3），但**无索引文件、无预算门**。
- 本里程碑新增 `forma docs --skills-index`（生成）与 `--skills-index --check`（预算校验）。
  仓库当前没有任何 SKILL.md：命令必须优雅处理空集（产出空 skills 数组），不伪造条目。

## 2. CLI 面

```
forma docs --skills-index [--check] [--out <path>]
```

- 扫描根：`<workspace_root>/crates/*/SKILL.md` + `<workspace_root>/features/*/SKILL.md`
  （§7.2「切片子目录」与 §7.3「packages/dlp-packs/*/SKILL.md」目录在仓库中尚不存在，
  M1 只扫 crates 与 features 两处；后续目录出现即自动纳入，无需改码）。
- `index.json` 契约（手工拼接，保持项目"手工 JSON 渲染"惯例，与 metrics.rs 一致）：

```json
{ "version": 1, "budget_chars": 2000, "skills": [
  { "id": "forma-kernel", "path": "crates/forma-kernel/SKILL.md",
    "summary": "<首个 `## ` 标题行;无则首非空行>", "chars": 812 } ] }
```

- 缺省输出 `<root>/.well-known/skills/index.json`（目录自动创建）；`--out` 覆盖。
- `--check`：不写盘；任一 SKILL.md 超 2,000 字符 → 逐条 WARN + **exit 3**；
  全部合规 → exit 0。零文件 → exit 0 且输出 "no SKILL.md found"。

## 3. 实现落点

- `docs.rs`：`SkillsIndexConfig { workspace_root, check, out: Option<PathBuf> }` +
  `run_skills_index(&config) -> SkillsIndexOutcome { text, exit }`；
  `DocsConfig` 增 `skills_index: Option<...>`；`run_docs` 分派。
- `lib.rs`：`--skills-index` 旗标（`--check`/`--out` 复用 VecDeque 模式）；执行臂把
  `outcome.exit` 作为返回码。

## 4. 测试（行为化命名，tempdir 造盘）

1. `skills_index_writes_json_with_summary_and_chars`。
2. `skills_index_check_passes_under_budget`（构造 1,999 字符文件）。
3. `skills_index_check_fails_over_budget_with_exit_3`（2,001 字符）。
4. `skills_index_empty_workspace_is_exit_0_no_entries`。
5. `skills_index_summary_takes_first_h2_heading`。
6. CLI 冒烟：真实仓库 `--check` exit 0（当前零 SKILL.md）+ tempdir 超 budget exit 3。
