# PHASE-7-CLI-FIX-M1 · `forma fix` 确定性迁移引擎

规范锚点:ai-native-harness-and-governance.md L262(`forma fix --edition 2026 --dry-run`(需显式 `--apply` 落盘),按废弃规则自动执行确定性 AST 迁移,< 2 s)+ §2.5 诊断信封 `fixable: true` 语义。

## 1. 现状

core-engine L146 命令族 `dev/inspect/audit/bench/fix/docs` 中 `fix` 是最后一个未落地的命令;无占位实现。

## 2. 设计(M1 范围裁决)

M1 **不做**通用 AST 改写器:框架当前没有任何真实废弃 API,为演示而造一条假废弃属于自造口径(M1 已两次踩过)。M1 交付的是**确定性规则驱动迁移引擎 + CLI 面**:

- 规则模型:`FixRule { id, min_edition, pattern, replacement }`,`pattern` 为多行 literal(非正则,保证字节级确定性);`--edition <N>` 选档,`rule.min_edition > edition` 的规则整条跳过。
- 规则来源:内置注册表 M1 为空(诚实:没有真实废弃就没有内置规则);`--rules <file>` 接受 JSON 数组注入,供测试与 CI 使用;真实废弃出现时由诊断信封 `fixable` 通路生成规则(M2+)。
- 执行:`crates/**/*.rs` 逐文件 `apply_rules(content, rules) -> (content', hits)`,hit 记录 `{rule_id, line}`(行号按替换前文本计)。
- 输出:逐命中 `would replace N occurrence(s) in <path> (rule <id>)`;dry-run 不写盘;`--apply` 才原子写(`write` 全量覆盖,M1 文件均为普通 UTF-8)。结尾汇总 `N replacement(s) across M file(s)` 或 `no fixes for edition <e>`。
- 退出码:0(含"无规则/无命中",提示性命令);usage 错误 1,与 §2.4 表一致——fix 无专属退出码档。
- 前端 .ts/.tsx 扫描留 M2(先服务 Rust workspace 自身迁移)。

## 3. 测试

1. dry_run_leaves_file_untouched(注入规则 + temp dir,内容字节不变,stdout 含 would replace)。
2. apply_rewrites_and_is_idempotent(--apply 后文件含 replacement,二次运行 0 命中)。
3. rule_below_edition_is_skipped(min_edition 2027 + --edition 2026 → no fixes)。
4. no_rules_reports_cleanly(空注册表 + 无 --rules → exit 0 no fixes)。

## 4. 非目标

AST 级规则构造、proc-macro 驱动、TS 前端扫描、诊断信封 → 规则自动生成(M2+,等真实废弃出现)。
