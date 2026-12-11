# PHASE-8 · Parallelize Last 门禁等级棘轮 M1（ai-native §6.4）

## 1. 范围与裁决

M2（PHASE-8-PARALLEL-GATE-M2.md）已把 `--check-parallel-gate` 做成纯函数判定
（`judge_parallel_gate`），但等级只在单次进程内存在，编排器没有可读的**持久等级**。
M1（本文）补最后一环：`forma metrics promote` 消费同一 `GateInputs` 契约，
把等级**棘轮式**落盘到 `.forma/metrics/parallel-gate-level.json`——升级必须逐级
（一次最多 +1），证据不足不下调，仅 P0 逃逸按 §6.4 强制降级回 L1。判定仍是纯函数，
promote 只做棘轮与落盘，不造假数字：等级文件缺失/损坏一律按 L0 起步。

## 2. 新增 CLI 面

```
forma metrics promote --gate-input <file.json> [--level-file <path>]
```

- `--gate-input`：必填（缺旗标 = usage 错误 exit 1）；JSON 契约同 M2 `GateInputs`。
- `--level-file`：缺省 `.forma/metrics/parallel-gate-level.json`。
- 退出码：`0` = 等级发生变化并已落盘；`2` = 判定后等级未变（不重写文件）；
  `1` = 文件读写错误。

## 3. 棘轮规则

1. `judged = judge_parallel_gate(inputs).level`（含 P0 降级语义）。
2. `current = load_gate_level(path).unwrap_or("L0")`（非法值/损坏文件 = L0）。
3. **P0 逃逸降级**：`inputs.p0_escapes > 0` 时 `new = max(current, "L1")`（L0 不升）。
4. **升级**：否则 `new` 为 `current` 向 `judged` 方向的**一步**（L0→L1→L2→L3）；
   `judged ≤ current` 时 `new = current`（不因证据波动下调）。
5. `new ≠ current` 才写盘：`{"level","judged","promoted_at"(RFC3339 UTC),
   "passed","failed","unknown"}`；`level` 字段只取 L0–L3 枚举。

## 4. 报告联动

`forma metrics report` JSON 增加 `"gate_level"` 字段：持久等级文件存在且合法时输出，
否则 `null`（无源不造假）。MD 报告追加一行 `Gate Level`。

## 5. 测试（行为化命名，一个测试一个行为）

1. `promote_steps_one_level_per_run`（L1 输入两次：第一次 L0→L1 exit 0，第二次 exit 2）。
2. `promote_holds_level_when_evidence_drops`（已 L1 后给 L0 输入 → 仍 L1 exit 2）。
3. `p0_escape_downgrades_persisted_level_to_l1`（已 L2 + p0=1 → 落盘 L1）。
4. `corrupt_level_file_starts_at_l0`。
5. `promote_requires_gate_input_flag`（usage exit 1）。
6. `report_json_emits_persisted_gate_level`。
