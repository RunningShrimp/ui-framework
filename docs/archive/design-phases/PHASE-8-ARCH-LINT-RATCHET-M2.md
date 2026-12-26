# PHASE-8-ARCH-LINT-RATCHET-M2:基线治理面(non_exemptible / TTL / --ratchet-tighten)

规范锚点:ai-native §3.4(棘轮基线引擎机制 3「豁免 TTL 衰减与不可豁免红线」+ 机制 2 的
自动收紧半边)。

## 1. 范围

| 能力 | 本里程碑 | defer |
| --- | --- | --- |
| `policy.non_exemptible_rules` 校验:豁免条目命中不可豁免红线 → 结构性错误 | ✅ | — |
| `exemptions[].expires_at` TTL:逾期豁免条目升级为阻断裁决 | ✅ | — |
| `forma arch-lint --baseline <p> --ratchet-tighten --apply`:水位线下调写回 | ✅ | — |
| 豁免语义指纹 `(rule, slice, symbol, ast_hash)` 与违例对拍 | — | M3(需 arch_gate 产出指纹面) |
| 基线水位上升/新增豁免 → exit 6 ESCALATION_REQUIRED | — | M3(需 CI diff 语境) |
| `--mode diff` 增量闭包 | — | M3 |

M1 基础(`rule_watermarks` 对拍、can_tighten 报告、exit 2)不变;serde 忽略未知字段
保持前向兼容。

## 2. 设计

### 2.1 基线 schema 扩展(§3.4 完整形制子集)

```jsonc
{
  "schema_version": "1.0",
  "policy": {
    "non_exemptible_rules": ["FORMA_ARCH_KERNEL_CYCLE"],   // 可缺省 = 空
    "max_exemption_ttl_days": 90                            // 解析备查,M2 不强制
  },
  "rule_watermarks": { "FORMA_ARCH_SIBLING_DEP": 5 },
  "exemptions": [ { "fingerprint": "sha256:…", "rule_id": "…",
                    "expires_at": "2027-02-13" } ]          // 其余字段忽略
}
```

`RatchetBaseline` 增补:

- `policy: RatchetPolicy { non_exemptible_rules: Vec<String>, max_exemption_ttl_days: Option<u64> }`
  (均 `#[serde(default)]`)。
- `exemptions: Vec<RatchetExemption { fingerprint: String, rule_id: String, expires_at: String }>`
  (`#[serde(default)]`;owner/slice/symbol_path/reason 等未知字段由 serde 忽略)。
- `Serialize`(derive):`--ratchet-tighten --apply` 写回需要;schema_version/genera-ted_at
  等仅 Deserialize 侧字段不进 Serialize,写回只保留治理所需面,可接受。

### 2.2 结构校验(读入即验,`validate_baseline`)

1. 豁免条目 `rule_id ∈ policy.non_exemptible_rules` → usage 错误
   (`exemption for non-exemptible rule: X`);五类红线不允许写基线豁免(§3.4 机制 3)。
2. `expires_at` 非 `YYYY-MM-DD` 格式 → usage 错误(避免无声永不逾期)。
3. 无 chrono 依赖:`today_iso()` 由 `SystemTime::now()` 的 epoch 天数经 civil-from-days
   算法(Hinnant)推导,纯 std;`expires_at < today` 仅在裁决期处理,不在读入期判
   (读入期不触时钟,保持 load 纯净可测)。

### 2.3 TTL 阻断(`check` 扩展)

对每条逾期豁免(`expires_at < today`),向裁决追加
`blocked.push((rule_id, 0, 0))`——语义「该豁免已死,其历史债重新受审」;渲染行
`- expired exemption: rule (until YYYY-MM-DD)`;计数并入 `blocked.len()` 判 exit 2。
`RatchetVerdict` 增 `expired_exemptions: Vec<(String, String)>`(rule_id, expires_at)。

### 2.4 `--ratchet-tighten --apply` 自动收紧

- 旗标挂在 `arch-lint`:先跑常规 `--baseline` 对拍;`tighten` 非空且 `--apply`
  时,对每条 `(rule, cur, watermark)` 将 `rule_watermarks[rule]` 下调为 `cur`,
  序列化写回原路径(§3.4 机制 2「把改进永久锁定在基线中」)。
- 无 `--apply` 仅报告现状(M1 行为),绝不落盘。
- `blocked` 或逾期豁免非空时不写回(先治违例再谈收紧)。
- 写回经 `serde_json::to_string_pretty` + 原子替换(写临时文件后 rename),与
  harness-state 同款纪律。

## 3. 退出码

沿用 M1:超水位/逾期豁免 → 2;收紧建议(未 apply)→ 0;结构校验失败 → usage(exit 2
的 CLI 通用 usage 通道)。exit 6 defer M3。
