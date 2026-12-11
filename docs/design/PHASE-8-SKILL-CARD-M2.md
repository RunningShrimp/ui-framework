# PHASE-8 · SKILL-CARD M2(§7.2 前端技能卡 ×2)

- 日期:2026-12-12 · 状态:已实现 · 依赖:PHASE-8-SKILLS-INDEX-M1(docs.rs scan_skill_files)、PHASE-8-SKILL-CARD-M1(kernel 卡模板)
- 规范出处:ai-native §7.1/§7.2(SKILL.md 索引与 ≤2000 字符预算门)

## 目标
把 §7.2 技能卡从 kernel 单卡扩展到双前端:`forma-runtime-ts` 与 `forma-rust-dsl` 各一张,
使 `--skills-index` 对 AI 代理暴露前两端的关键契约。纯 docs 轮,零代码改动。

## 卡片模板(与 M1 kernel 卡同构,三段 ≤2000 字符)
`# <crate id>` / `## When to use`(一行场景)/ `## Contract`(红线与语义要点,含规范出处)
/ `## Commands`(可执行命令)。

## 范围
- `crates/forma-runtime-ts/SKILL.md`:QuickJS 宿主桥语义(f64 句柄、render P0–P7 闭环、
  request_approval/confirm_approval 有界升级、依赖登记红线)。
- `crates/forma-rust-dsl/SKILL.md`:Scope 同构语义、视图树(Role+AccessibleName、.key 差量)、
  mount/update/bind 挂载流程、Flat Rust 红线。
- 内容真源:各 crate `lib.rs` 模块文档 + `bridge.rs`/`mount.rs`/`view.rs` 公共 API;
  不发明 API,所有函数名来自 grep 实测。

## 验收
1. 两卡均 ≤2000 字符,`--skills-index --check` exit 0;
2. 生成的 index.json 含三条 skill(kernel/runtime-ts/rust-dsl),summary 取 `## ` 首节;
3. 门禁:fmt/clippy/test 不受影响(纯 docs);arch-lint clean。

## 非目标
- features/ 目录卡、其余 crate 卡(后续 M3+)。
