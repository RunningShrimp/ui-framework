# PHASE-8 · forma check 测试水位反作弊门 M1

规范锚点:ai-native §3.4 第 4 条(防"改卷子"守卫)、§2.4 退出码 6;决策
`docs/adr/ADR-012-TEST-GUARD-AND-BASELINE-IN-REPO.md`;上游
`docs/design/PHASE-7-CLI-CHECK-M1.md`(check M1 只对拍架构违例)。

## 1. 缺口与范围

`forma check` 只对拍架构违例基线,测试面零判据:删 `#[test]`、删断言、给测试加
`#[ignore]` 都能让门禁变绿。M1 补最小确定性子集:

| 能力 | M1 | 理由 |
| --- | --- | --- |
| 计数水位(`#[test]` / 断言宏 / `#[ignore]`) | ✅ | 覆盖"删测试 / 弱化断言 / 跳过测试"三类改卷子 |
| 只对变更闭包判定 | ✅ | 复用 `check` 既有 1 阶闭包,存量噪声不进内环 |
| 水位相对 HEAD 下调 → governance-change | ✅ | 否则 Agent 自行改低水位即可绕过 |
| 首拍种子(基线缺失时按当前计数写入) | ✅ | 与 `check-baseline.json` 首拍同策略 |
| 自动收紧(计数上升时上调水位) | ⏸ M2 | 需 `--test-tighten --apply` 与原子写;M1 只报不写 |
| AST 精确计数(`syn`) | ⏸ M2 | 词法计数够拦三类改卷子,误差方向见 §6 |

## 2. 基线文件 `.forma/test-baseline.json`

```json
{
  "schema_version": "1.0",
  "test_watermarks": {
    "forma-layout": { "tests": 42, "asserts": 87, "ignored": 0 }
  }
}
```

(示例值,非实测。)

- 键 = crate 名(与 `arch_gate::discover_crates` 同源);值为**下限水位**。
- 语义与 `ratchet-baseline.json` 相反:那里是违例上限(只减不增),这里是测试下限
  (**只增不减**);下调即治理变更。
- 解析对未知字段宽容(serde 默认忽略),保证前向兼容。

## 3. 计数口径

- 扫描 `<crate>/src/**.rs` 与 `<crate>/tests/**.rs`,跳过任意 `target` 组件。
- `tests` = `#[test]` 出现次数;`ignored` = `#[ignore]` 出现次数;
  `asserts` = `assert!(` / `assert_eq!(` / `assert_ne!(` 出现次数,且前一字符不是 `_`
  (排除 `debug_assert*`)。
- 判定只取变更闭包内的 crate;首拍种子扫全 workspace。

## 4. 判定与退出码

```text
for crate in 变更闭包:
    cur = count(crate); floor = watermarks[crate] (缺省 0)
    cur.tests   < floor.tests   → blocked(kind=tests)
    cur.asserts < floor.asserts → blocked(kind=asserts)
    cur.ignored > floor.ignored → blocked(kind=ignored)
head = git show HEAD:.forma/test-baseline.json
    head 缺失/不可解析 → tamper_unverified(记"未验证",不记通过)
    工作树水位低于 head 水位(tests/asserts 下调或 ignored 上调) → tampered
```

- `blocked` 或 `tampered` 非空 → 打标 `governance-change`,退出码 **6**
  (`EXIT_ESCALATION`),优先于架构违例的 2;提示 `forma escalate --reason governance-change`。
- 其余 → 退出码沿用 `check` 既有判定(新增违例 2,否则 0)。

## 5. 模块形状(`crates/forma-cli/src/test_guard.rs`)

```rust
pub const BASELINE_REL: &str = ".forma/test-baseline.json";
pub struct TestCounts { pub tests: usize, pub asserts: usize, pub ignored: usize }
pub struct TestBaseline { pub schema_version: String, pub test_watermarks: BTreeMap<String, TestCounts> }
pub struct TestDrop { pub crate_name: String, pub kind: &'static str, pub current: usize, pub floor: usize }
pub struct TestVerdict { pub seeded: bool, pub blocked: Vec<TestDrop>, pub tampered: Vec<TestDrop>, pub tamper_unverified: bool }
pub fn count_crate(dir: &Path) -> TestCounts
pub fn evaluate(workspace_root: &Path, scan: &BTreeSet<String>) -> Result<TestVerdict, CliError>
pub fn render(verdict: &TestVerdict) -> String
pub fn render_json(verdict: &TestVerdict) -> serde_json::Value
```

`check.rs`:`CheckReport` 增 `tests: TestVerdict`;`exit_code()` 先判 `tests` 再判
`new_violations`;`render` / `render_json` 追加 `test-guard:` 段与 `tests` 键。

## 6. 风险与已知上限

- 词法计数会把注释/字符串里的 `assert!(` / `#[test]` 计入,方向是**高估水位**:
  日后删掉这类文本会被误判为删测试。shortcut: 计数为词法近似,误判时人工审签下调
  水位;M2 换 `syn` AST 计数后误差消失。
- 合法重构(合并重复测试、删除过时测试)会被阻断,必须人工审签下调水位——这是
  有意的治理摩擦,不是缺陷。
- `tamper_unverified` 出现在基线未入库时(本仓当前状态),不得记为通过。
- 水位不自动收紧:测试净增后水位不升,新增测试可被删回水位。shortcut: 需人工删
  基线文件重跑种子或 M2 加 `--test-tighten`。

## 7. 测试

1. `deleting_a_test_is_blocked_against_floor`
2. `weakening_an_assertion_is_blocked`
3. `adding_ignore_is_blocked`
4. `adding_tests_is_not_blocked`
5. `lowering_floor_in_baseline_is_tampered`
6. `baseline_absent_from_head_leaves_tamper_check_unverified`
7. `count_excludes_debug_assert_variants`
8. `count_includes_ignore_attribute`

## 8. 非目标

- 不改 `arch_gate` 规则集与 `ratchet-baseline.json` 语义。
- 不做自动收紧、豁免、TTL。
- 不动 MCP 面。
