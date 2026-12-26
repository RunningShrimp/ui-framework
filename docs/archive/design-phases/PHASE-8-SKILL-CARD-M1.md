# PHASE-8 · 首张 SKILL.md 技能卡 M1（ai-native §7.2）

## 1. 目的

Round 231 的 `forma docs --skills-index` 已就绪但零卡；本里程碑落 §7.2 正文模板并产出
首张真实技能卡（kernel 冻结语义速查），验证索引/预算门端到端闭环。

## 2. SKILL.md 模板（§7.2 分级切片）

```markdown
# <id>
## When to use
一句话触发摘要(索引 summary 取此行)。
## Contract
契约/护栏要点(常量、退出码、红线)。
## Commands
可直接执行命令。
```

预算:全文 ≤ 2,000 字符;`--check` 超限阻断。

## 3. 交付物

- `crates/forma-kernel/SKILL.md`:内核冻结语义卡(红线 1/3/5 常量、no_std 线、LOC 预算命令)。
- 验证:`forma docs --skills-index --check` exit 0 且 summary=`When to use` 标题;
  `forma docs --skills-index` 生成 index.json 含 1 条。

## 4. 测试

既有 skills-index 5 用例不变;新增集成冒烟走真实仓库(手测,不入 CI 以免仓库内容耦合);
无代码改动,门禁跑全量回归确认零破坏。
