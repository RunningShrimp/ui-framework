# PHASE-8-DOCS-LLMS-TXT-M2 详设(ai-native §7.3)

## 目标

在 M1 锁文件绑定扁平 API 之上,把各 crate 的 `SKILL.md`(技能卡,§7.3「SKILL.md 汇总」)一并汇入 `.forma/llms-local.txt`,`--verify-sync` 同样覆盖(哈希校验自动生效)。

## 范围(M2)

- 扫描 `crates/<name>/SKILL.md`;存在的 crate 在文档尾部追加 `## SKILL.md 汇总` 节:`### <crate>  (SKILL.md)` + 文件原文(保证尾部换行);无 SKILL.md 的 crate 不出现该节(诚实留缺,不伪造空节)。
- 整节位于全部 crate API 节之后;内容纳入 sha256 → 源 SKILL.md 任何改动都会使 `--verify-sync` 报漂移退出 2。

## 非目标(M3+)

- pnpm-lock.yaml 前端侧绑定、在线 `/llms.txt` 站点与 HTTP 内容协商(`Accept: text/markdown` + `Link: agent-skills`)。

## 验证

- 单测:fixture 含 SKILL.md → 汇总节在列且内容逐字一致;无 SKILL.md → 节缺席;改 SKILL.md 后 verify 报 drift。
- 门禁:全量 cargo test + clippy -D warnings + arch-lint + 双平台。
