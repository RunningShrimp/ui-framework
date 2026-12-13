# ADR-012: 测试水位反作弊门 + 基线文件入库

状态:已采纳(2026-12-13) · 关联:ai-native §3.4、AGENTS.md §1/§3、ADR-H03

## 背景

`forma check` 只对拍架构违例基线,测试面零机械判据:删 `#[test]`、删断言、给测试加 `#[ignore]` 都能让门禁变绿,而"不让门禁变绿"此前只存在于自然语言约定。同时 `.gitignore` 忽略整个 `.forma/`,基线文件既不入库也不构成可审阅的受管制品,棘轮无法跨机与 CI 生效。

## 决策

**测试水位只增不减 + 基线入库**:`.forma/test-baseline.json` 记录各 crate 的 `#[test]` / 断言宏 / `#[ignore]` 计数**下限**;`forma check` 对变更闭包内 crate 比对当前计数与水位,低于水位或 `#[ignore]` 增加即阻断;水位相对 `HEAD` 下调同样阻断,两者均打标 `governance-change` 并返回退出码 6。`.gitignore` 改为只忽略 `.forma/` 运行时状态,放行三份基线文件入库。

## 放弃方案

- 用 `syn` 做 AST 精确计数:需引入全量解析,M1 不值当;先用词法计数,误差方向与升级路径写进详设 §6。
- 把测试水位塞进 `.forma/check-baseline.json`:现有格式是 `Vec<String>` 违例键,改格式要迁移存量基线并破坏既有测试。
- 只做"删测试检测"不做水位下调检测:Agent 自行改低水位即可绕过,门禁形同虚设。

## 实现落点

- `crates/forma-cli/src/test_guard.rs`:计数、基线读写、判定与渲染。
- `crates/forma-cli/src/check.rs`:挂载判定,`CheckReport` 增 `tests` 分量,退出码 6 优先于 2。
- `.gitignore`:`.forma/*` + 放行 `check-baseline.json` / `ratchet-baseline.json` / `test-baseline.json`。
- 规范 ai-native §3.4 第 4 条补测试面条款;详设 `docs/design/PHASE-8-CHECK-TEST-GUARD-M1.md`。
- `AGENTS.md`:§3 增反作弊门一行,ADR 编号范围同步到 012(2026-12-13 经用户授权替换生效;替换前 blob `6258f6b9`)。

## 后果

测试删除与断言弱化从此需要人工审签(退出码 6),内环不再能靠"改卷子"变绿;基线入库后水位变更出现在 diff 里可审阅。代价:合法重构(合并重复测试、删除过时测试)也会被阻断,必须走人工审签下调水位;词法计数对注释/字符串里的 token 会误计,方向已知(详设 §6)。
