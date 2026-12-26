# PHASE-8 · forma arch-lint 棘轮基线 M1

规范锚点:ai-native §3.4(棘轮基线引擎)、§2.4 L271(退出码 2);上游
`docs/design/PHASE-7-CLI-ARCH-LINT-M1.md`(arch-lint M1 无状态版)。

## 1. 范围

M1 实装 §3.4 的最小确定性子集——**水位线棘轮**(机制 2「只减不增」):

| §3.4 机制 | M1 | 理由 |
| --- | --- | --- |
| 水位线 `rule_watermarks` | ✅ | 棘轮核心;违例按规则计数对拍 |
| 单调收紧 `can_tighten` | ✅ | 计数 < 水位时报告收紧建议 |
| 语义指纹豁免(`exemptions`) | ⏸ M2 | 现 arch-lint 违例为零存量债,豁免通道无真实需求 |
| TTL 衰减 / non_exemptible | ⏸ M2 | 依赖豁免通道 |
| 防篡改 governance-change exit 6 | ⏸ M2（测试面已由 PHASE-8-CHECK-TEST-GUARD-M1 落地） | 依赖基线人工审签流程 |
| `--mode diff` 增量闭包 | ⏸ M2 | 现 crate 集小,全量 < 1.5s |

## 2. 基线文件 `.forma/ratchet-baseline.json`(M1 子集)

```json
{
  "schema_version": "1.0",
  "rule_watermarks": {
    "FORMA_ARCH_KERNEL_CYCLE": 0,
    "FORMA_ARCH_SIBLING_DEP": 2
  }
}
```

- 键 = `Violation.rule` 字符串(与 arch_gate 规则集同源,零新规则名)。
- schema 其它字段(§3.4 完整形制)由 M2 补齐;M1 解析器对未知字段
  宽容(serde 默认忽略),保证前向兼容。

## 3. CLI 面

`forma arch-lint [--baseline <path>]`

- 无 `--baseline`:行为与 M1 全量版完全一致(零回归)。
- 有 `--baseline`:扫描后对拍水位线:

```
let cur(r) = violations.count(rule == r)
for (rule, watermark) in baseline:
    if cur(rule) > watermark  → 新增违例,记 blocked
    if cur(rule) < watermark  → can_tighten(建议收紧), 不阻断
缺失规则的 cur=0  → 同 can_tighten
```

判定:
- 任一 blocked → `--baseline: N rules above watermark` + 违例明细,
  exit 2(复用 `EXIT_ARCH_OR_LINT`,§2.4);
- 全部达标但有收紧空间 → `can_tighten: <rule> <cur> < watermark`,
  exit 0(收紧是建议,`--ratchet-tighten --apply` 留 M2);
- 全部达标无空间 → `baseline: clean (N rules at watermark)`,exit 0。

基线文件不存在/JSON 非法 → `CliError::usage`(与其它命令一致)。

## 4. 模块形状(`crates/forma-cli/src/ratchet.rs`)

```rust
pub struct RatchetBaseline { pub rule_watermarks: BTreeMap<String, usize> }
pub fn load_baseline(path: &Path) -> Result<RatchetBaseline, CliError>
pub struct RatchetVerdict { pub blocked: Vec<(String, usize, usize)>,  // (rule, cur, watermark)
                            pub tighten: Vec<(String, usize, usize)> }
pub fn check(output: &ArchLintOutput, baseline: &RatchetBaseline) -> RatchetVerdict
pub fn render(verdict: &RatchetVerdict, total: usize) -> String
pub fn exit_code(verdict: &RatchetVerdict) -> i32
```

serde:M1 手写极简 JSON 解析?否——登记依赖 `serde`(derive)+
`serde_json`(编解码)宿主 forma-cli,理由:ai-native §3.4 基线文件
编解码(与 bench.rs 基线、§2.4/§2.5 先例一致,纯 Rust 无 FFI,L6 层)。
AGENTS.md 外部依赖登记表同步补两行。

## 5. 测试

1. `baseline_blocks_new_violation`:人工构造违例 > 水位 → blocked 非
   空且 exit 2。
2. `baseline_reports_can_tighten`:违例 < 水位 → tighten 非空且 exit 0。
3. `baseline_missing_rule_counts_as_zero`:基线缺当前违例规则 → blocked。
4. `no_baseline_keeps_plain_behavior`:无 --baseline 不进对拍路径。
5. 集成:临时目录写基线文件 → load → 对拍真扫描输出。

## 6. 非目标

- 不改 forma-harness::arch_gate 规则集与扫描算法。
- 不做 diff 模式、豁免、TTL、exit 6(M2)。
- 不动 `forma check`/MCP 面的 arch 门禁行为。
