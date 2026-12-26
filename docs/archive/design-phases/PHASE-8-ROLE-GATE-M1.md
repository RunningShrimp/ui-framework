# PHASE-8 · Doer/Reviewer 职责分离与熔断联动 M1

规范出处:`docs/architecture/ai-native-harness-and-governance.md` §5.3(双角色分离:
Doer 执行、Reviewer 独立裁决;Reviewer 二次否决升级)。
审计缺口源:`docs/design/PHASE-8-AI-NATIVE-COVERAGE-AUDIT.md` §5 表「Doer/Reviewer
分离判定 | 部分 | review 判定有;与熔断的职责门禁联动未做」。前置:R287/R288
AutoAnchor M1/M2(66ea3ae/1917adc)。

## 1. 缺口
`Session::record_review` 已有「批准→Done;首次打回→Correct;二次打回→Escalate」,
但两点未闭环:
1. **职责门禁**:没有任何机制阻止同一身份自审——「Reviewer ≠ Doer」只存在于规范
   文字,状态机不校验。
2. **熔断联动**:Review 打回不走 `note_failure`,四维熔断的 repeat_fingerprint
   维度看不到 Review 循环,doom-loop 只能靠「二次否决」兜底。

## 2. 设计(session.rs)
- `EscalationReason::SelfReviewBlocked`(as_str=`"SELF_REVIEW_BLOCKED"`):自审拦截
  与四维同列,升级简报/遥测同通道。
- `Session::set_roles(&mut self, doer: &str, reviewer: &str) -> Result<(), FormaError>`:
  两侧 trim 后非空且不相等才登记;相等 → `FormaError::InvalidOperation`(自审拦截,
  不升级——这是配置错误,直接拒绝,不给错误会话开跑机会)。
- `record_review` 打回分支新增一行联动:`self.note_failure(REVIEW_FINGERPRINT)`
  (`pub const REVIEW_FINGERPRINT: &str = "review-request-changes"`)——首次打回即
  计入指纹连击,二次打回仍走 `ReviewerRejected` 升级(先于 repeat 维度触发,语义
  不变;repeat 维度作为更长 Review 循环的熔断兜底)。

## 3. 不做(M1 边界)
- CLI 工具面不加命令;角色登记是运行时 API(与 anchor 同层)。
- breaker.rs 不改:repeat 维度既有阈值即兜底,不新增维度。

## 4. 验证
- 单测(session.rs):set_roles 拒自审/收异角色;首次打回后 fingerprint_streak==1
  且 state==Correct(REVIEW_FINGERPRINT 留痕);SelfReviewBlocked as_str 稳定;
  二次打回仍 ReviewerRejected(回归)。
- 门禁:cargo test -p forma-harness → fmt/clippy -D → gate.sh → cross-check;
  提交后 sleep 20 复验。
