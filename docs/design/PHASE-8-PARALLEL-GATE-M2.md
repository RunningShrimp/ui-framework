# PHASE-8 · Parallelize Last 并发门禁判定面 M2（ai-native §6.4）

## 1. 范围与裁决

M1（PHASE-7-CLI-METRICS-M1.md）把 `--check-parallel-gate` 定位为"只输出证据与差距、永不解锁"。
M2 在**显式输入**前提下把判定做真：编排器（或 CI 产物）把 14/30 天滚动窗口的六 AX 指标
与 L1 前置作为参数传入，`forma metrics report --check-parallel-gate` 负责**纯函数判定**
L0→L3。仓库内无 CI/tracker 数据源时仍走 M1 路径（恒 L0），不造假数字——这是 M1 裁决的延续。

## 2. 新增 CLI 面

```
forma metrics report --check-parallel-gate \
  --gate-input <file.json>        # GateInputs JSON（见 §3）；缺省=无源，恒 L0
  [--json|--format md]
```

新增旗标：`--gate-input <path>`（挂 `MetricsConfig.gate_input: Option<PathBuf>`，
解析臂 `--gate-input` 取下一 arg）。文件缺失/JSON 非法 → exit 1。

## 3. GateInputs（JSON 契约，全字段可选 = unknown）

```json
{ "check_fast_ms": 1800, "audit_clean": true, "checkpoint_drill_pass": true,
  "trr": 0.9, "pass1": 0.8, "churn_14d": 0.10, "der": 0.01, "p0_escapes": 0,
  "p1_escapes": 0, "hce_pp": 20, "vt_median_min": 8.0,
  "window_days": 14, "l3_window_days": 30 }
```

## 4. 判定规则（逐级"全有才升"，任何缺项即停在当前级并记 unknown/failed）

- **L0（默认）**：初始态。
- **L1**：`check_fast_ms < 2000` ∧ `audit_clean` ∧ `checkpoint_drill_pass`。
- **L2**：L1 ∧ `trr ≥ 0.85` ∧ `pass1 ≥ 0.75` ∧ `churn_14d < 0.12` ∧ `der < 0.02` ∧
  `p0_escapes == 0` ∧ `hce_pp ≥ 15` ∧ `vt_median_min < 10`。
- **L3**：L2 ∧ `l3_window_days ≥ 30` ∧ `trr ≥ 0.90` ∧ `pass1 ≥ 0.80` ∧ `der < 0.015` ∧
  `p0_escapes == 0 ∧ p1_escapes == 0`。
- **P0 逃逸降级**：`p0_escapes > 0` 时等级强制回落 L1（§6.4"触发任一 P0 逃逸自动降级回 L1"）。

## 5. 输出

- `GateReport` 扩展：`level`（L0–L3）、`passed: Vec<&'static str>`、`failed: Vec<&'static str>`、
  `unknown: Vec<&'static str>`；json/md 渲染三列表。
- 退出码：恒 0（判定是证据，不是门禁失败；编排器自行裁决）。

## 6. 测试（`#[cfg(test)] mod tests`，行为化命名）

1. `gate_holds_at_l0_without_inputs`（既有行为保持）。
2. `gate_unlocks_l1_when_prerequisites_pass`。
3. `gate_unlocks_l2_when_all_six_ax_thresholds_met`。
4. `gate_unlocks_l3_only_after_30d_window`。
5. `p0_escape_downgrades_to_l1`。
6. `missing_metric_stays_at_lower_level_and_reports_unknown`。
7. `gate_input_json_roundtrip_via_cli`（冒烟：临时文件 + main 分派 exit 0 + level 字段）。
