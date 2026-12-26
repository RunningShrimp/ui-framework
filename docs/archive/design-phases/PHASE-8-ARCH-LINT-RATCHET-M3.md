# PHASE-8-ARCH-LINT-RATCHET-M3:豁免语义指纹对拍

规范锚点:ai-native §3.4(机制 3:豁免条目带语义指纹,指纹不匹配的违例不豁免)+
§2.5(诊断条目 fingerprint 字段);详设承接
`PHASE-8-ARCH-LINT-RATCHET-M2.md`(M2 已落 policy/exemptions schema 与 TTL 阻断,
当时 defer 的正是本里程碑)。

## 1. 问题

M2 的 `exemptions[]` 只有 `fingerprint/rule_id/expires_at` 三个字段,但 `check`
从未用 fingerprint 对拍违例——豁免条目是"装饰",违例计数不做任何扣除。M3 补上
对拍语义:带有效豁免指纹的违例不计入水位线,豁免才真正生效。

## 2. 设计

### 2.1 指纹产生(forma-harness arch_gate)

- `Violation` 增 `pub fingerprint: String`。
- 指纹 = `fnv1a64:{:016x}`,输入 `rule \0 crate_name \0 dep`(与 bench.rs 的
  `fnv1a64:` 前缀惯例一致;Violation 无 symbol/ast_hash 可用,以
  (rule,crate,dep) 三元组为语义身份——同规则同依赖即同违例,新增/移除依赖
  自动换指纹,天然满足"代码变了豁免失效")。
- fnv1a64 在 arch_gate.rs 内手写(纯 std 十行,无新依赖;forma-harness 与
  forma-cli 不互通,不能复用 bench.rs 的私有实现)。

### 2.2 指纹对拍(ratchet.rs check)

1. 收集**未逾期**豁免的 fingerprint 集合(逾期的照旧进 expired_exemptions 阻断)。
2. `counts_by_rule` 之前,把 fingerprint 命中集合的违例从计数中扣除,渲染行
   `- exempted: {rule} {fingerprint}`。
3. 命中豁免的违例也不进 blocked(水位线语义自然成立:计数已扣)。
4. 指纹不匹配(基线里有豁免但当前无对应违例)→ 无操作:豁免是预授权,
   不要求违例存在。

### 2.3 兼容

- 基线 JSON schema 不变(M2 已有 exemptions 字段);老基线 exemptions 为空,
  行为零变化。
- `--ratchet-tighten --apply` 写回路径不动(exempted 计入收紧水位判断的 current)。

## 3. 测试

- 指纹确定性:同 (rule,crate,dep) 两次生成相同;dep 变则不同。
- 对拍:违例 + 匹配豁免(未逾期)→ 计数扣除、无 blocked;豁免逾期 → 照旧阻断;
  指纹不符 → 违例照常计数。
