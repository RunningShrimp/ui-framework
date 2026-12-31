//! 响应式表单控制器([`FormController`], `SPEC-V2-04` §3.1.2)。
//!
//! 包装 `no_std` 核心 [`FormState`],绑定 [`ViewContext`] 响应式信号与写守卫,
//! 并为每个字段维护独立的 [`ComputeBridge`] 以确保编辑字段 B 永不取消字段 A
//! 的在途异步校验,同时用单调 `epoch` 丢弃过期响应。

use std::cell::RefCell;
use std::collections::BTreeMap;
use std::rc::Rc;
use std::sync::Arc;
use std::time::Instant;

use forma_design::{FieldValidation, FormSchema, FormState, FormValue, SyncRule};
use forma_kernel::{ActionIntent, AxStates, FormaError, InputSource};
use forma_runtime::{
    CancellationToken, CommitReport, ComputeBridge, ComputeEvent, ComputePool, PayloadValue,
    TaskPriority,
};

use crate::context::{Binding, SignalHandle, ViewContext};

/// 异步字段校验器函数签名(在 [`ComputePool`] 工作线程执行)。
pub type AsyncFieldValidator = Arc<
    dyn Fn(&FormValue, &BTreeMap<String, FormValue>, &CancellationToken) -> Option<String>
        + Send
        + Sync,
>;

/// 表单级只读元数据快照(`SPEC-V2-04` §3.1.2)。
#[derive(Copy, Clone, Debug, Eq, PartialEq)]
pub struct FormMeta {
    /// 是否有任意字段偏离初始值。
    pub dirty: bool,
    /// 是否有任意字段已被触达。
    pub touched: bool,
    /// 与 `!dirty` 等价,便于视图条件表达。
    pub pristine: bool,
    /// 是否全部字段均为 [`FieldValidation::Valid`]。
    pub valid: bool,
    /// 是否有任意字段处于异步校验在途状态。
    pub validating: bool,
    /// 是否正在提交。
    pub submitting: bool,
    /// 当前是否满足提交前提(含 EI-07 破坏性确认)。
    pub submit_allowed: bool,
    /// 人类是否已显式确认破坏性操作。
    pub confirmed_destructive: bool,
}

/// 单个字段的响应式绑定与校验视图快照(`SPEC-V2-04` §3.1.2)。
#[derive(Clone)]
pub struct FieldBinding {
    /// 字段规范路径。
    pub path: String,
    /// 字段标签(非空无障碍名)。
    pub label: String,
    /// 可选帮助说明文本。
    pub helper: Option<String>,
    /// 是否包含 [`SyncRule::Required`]。
    pub required: bool,
    /// 当前字段值快照。
    pub value: FormValue,
    /// 是否偏离初始值。
    pub dirty: bool,
    /// 是否已被触达。
    pub touched: bool,
    /// 当前校验结果。
    pub validation: FieldValidation,
    /// 绑定的底层响应式 [`Binding<FormValue>`]。
    pub binding: Binding<FormValue>,
}

impl FieldBinding {
    /// 若字段处于 [`FieldValidation::Invalid`],返回错误提示文案。
    #[must_use]
    pub fn error_text(&self) -> Option<String> {
        match &self.validation {
            FieldValidation::Invalid { message, .. } => Some(message.clone()),
            FieldValidation::Valid | FieldValidation::Pending => None,
        }
    }

    /// 映射字段语义与校验状态至 [`AxStates`] 位图(`REQUIRED` / `INVALID` / `BUSY`)。
    #[must_use]
    pub fn ax_states(&self) -> AxStates {
        let mut states = AxStates::default();
        if self.required {
            states = states.union(AxStates::REQUIRED);
        }
        match self.validation {
            FieldValidation::Valid => {}
            FieldValidation::Pending => {
                states = states.union(AxStates::BUSY);
            }
            FieldValidation::Invalid { .. } => {
                states = states.union(AxStates::INVALID);
            }
        }
        states
    }
}

struct FormControllerInner {
    cx: ViewContext,
    state: FormState,
    signals: BTreeMap<String, SignalHandle<FormValue>>,
    revision: SignalHandle<u64>,
    revision_seq: u64,
    async_validators: BTreeMap<String, AsyncFieldValidator>,
    // Per-field bridges prevent mutating field B from cancelling field A's in-flight check.
    bridges: BTreeMap<String, ComputeBridge<Option<String>>>,
    submitting: bool,
    confirm_phrase: Option<String>,
}

impl FormControllerInner {
    fn bump_revision(&mut self) -> Result<(), FormaError> {
        let next = self.revision_seq.wrapping_add(1);
        self.revision.try_set(next)?;
        self.revision_seq = next;
        Ok(())
    }

    fn sync_signal(&self, path: &str) -> Result<(), FormaError> {
        if let (Some(sig), Some(field)) = (self.signals.get(path), self.state.field(path)) {
            sig.try_set(field.value.clone())?;
        }
        Ok(())
    }
}

/// 绑定 [`ViewContext`] 与每字段异步校验桥的表单控制器(`Clone`, `!Send + !Sync`)。
#[derive(Clone)]
pub struct FormController {
    inner: Rc<RefCell<FormControllerInner>>,
}

impl FormController {
    /// 创建绑定给定 [`ViewContext`] 与 [`FormSchema`] 的控制器。
    ///
    /// # Errors
    /// 若底层响应式图已销毁或分配信号失败则返回 [`FormaError`]。
    pub fn new(cx: &ViewContext, schema: FormSchema) -> Result<Self, FormaError> {
        let state = FormState::new(schema);
        let mut signals = BTreeMap::new();
        for path in state.field_paths() {
            if let Some(field) = state.field(&path) {
                let sig = cx.signal(field.value.clone())?;
                signals.insert(path, sig);
            }
        }
        let revision = cx.signal(0u64)?;
        Ok(Self {
            inner: Rc::new(RefCell::new(FormControllerInner {
                cx: cx.clone(),
                state,
                signals,
                revision,
                revision_seq: 0,
                async_validators: BTreeMap::new(),
                bridges: BTreeMap::new(),
                submitting: false,
                confirm_phrase: None,
            })),
        })
    }

    /// 返回关联的 [`FormSchema`] 克隆(零借用生命周期)。
    #[must_use]
    pub fn schema(&self) -> FormSchema {
        self.inner.borrow().state.schema().clone()
    }

    /// 返回当前已记录的确认短语。
    #[must_use]
    pub fn confirm_phrase(&self) -> Option<String> {
        self.inner.borrow().confirm_phrase.clone()
    }

    /// 注册命名异步字段校验器(对应 `FieldSchema::async_check_id`)。
    pub fn register_async_validator(&self, id: impl Into<String>, validator: AsyncFieldValidator) {
        self.inner
            .borrow_mut()
            .async_validators
            .insert(id.into(), validator);
    }

    /// 获取指定字段的响应式绑定与校验快照(同时订阅控制器修订信号)。
    #[must_use]
    pub fn field(&self, path: &str) -> Option<FieldBinding> {
        let inner = self.inner.borrow();
        let _ = inner.revision.get();
        let field = inner.state.field(path)?;
        let schema = inner.state.field_schema(path)?;
        let binding = inner.signals.get(path)?.clone();
        let _ = binding.get();
        Some(FieldBinding {
            path: field.path.clone(),
            label: schema.label.clone(),
            helper: schema.helper.clone(),
            required: schema.rules.iter().any(|r| matches!(r, SyncRule::Required)),
            value: field.value.clone(),
            dirty: field.dirty,
            touched: field.touched,
            validation: field.validation.clone(),
            binding,
        })
    }

    /// 获取表单级元数据快照(同时订阅控制器修订信号)。
    #[must_use]
    pub fn meta(&self) -> FormMeta {
        let inner = self.inner.borrow();
        let _ = inner.revision.get();
        let dirty = inner.state.is_dirty();
        let touched = inner.state.is_touched();
        let valid = inner.state.is_valid();
        let validating = inner.state.is_validating();
        let confirmed_destructive = inner.state.confirmed_destructive();
        let destructive_ok = match inner.state.schema().submit_intent {
            ActionIntent::Destructive => {
                if let Some(expected) = inner.state.schema().require_confirm_phrase.as_deref() {
                    inner.confirm_phrase.as_deref() == Some(expected)
                } else {
                    confirmed_destructive
                }
            }
            ActionIntent::Primary | ActionIntent::Secondary => true,
        };
        let submit_allowed = valid && !validating && !inner.submitting && destructive_ok;
        FormMeta {
            dirty,
            touched,
            pristine: !dirty,
            valid,
            validating,
            submitting: inner.submitting,
            submit_allowed,
            confirmed_destructive,
        }
    }

    /// 更新字段值并按需调度该字段独立的异步校验桥。
    ///
    /// 先执行 `cx.check_signal_write()` 拒绝 P3–P7 帧相位写入;仅推进当前字段的
    /// [`ComputeBridge`] 代际并取消该字段的旧任务,不会影响其它字段的在途异步校验。
    ///
    /// # Errors
    /// - 在禁止写入 Signal 的帧相位调用 → [`FormaError::GuardViolation`]
    /// - 未知字段或线程池队列已满 → [`FormaError::InvalidOperation`]
    pub fn set_value(
        &self,
        path: &str,
        value: FormValue,
        pool: Option<&ComputePool>,
    ) -> Result<(), FormaError> {
        let mut inner = self.inner.borrow_mut();
        inner.cx.check_signal_write()?;

        if inner.state.field(path).is_none() {
            return Err(FormaError::InvalidOperation {
                reason: format!("unknown field '{path}'"),
            });
        }

        // Capture async validator and submit BEFORE mutating state/signals so a full ComputePool
        // leaves state, signal, and any prior-epoch async status untouched.
        let async_spec = inner
            .state
            .field_schema(path)
            .and_then(|s| s.async_check_id.as_ref())
            .and_then(|id| inner.async_validators.get(id).cloned());

        let has_async_job = if let (Some(validator), Some(compute_pool)) = (async_spec, pool) {
            let mut values_snapshot = inner.state.values();
            values_snapshot.insert(path.to_owned(), value.clone());
            let val_for_job = value.clone();
            let bridge = inner
                .bridges
                .entry(path.to_owned())
                .or_insert_with(|| ComputeBridge::new(None));
            let _ = bridge.try_advance_and_submit_on(
                compute_pool,
                TaskPriority::Interactive,
                move |token, _progress| validator(&val_for_job, &values_snapshot, token),
            )?;
            true
        } else {
            if let Some(bridge) = inner.bridges.get_mut(path) {
                // Cancel any obsolete check for this field if updated without a pool.
                let _ = bridge.advance_epoch();
            }
            false
        };

        inner.state.set_value(path, value);
        if has_async_job {
            let _ = inner.state.set_pending(path);
        }
        inner.sync_signal(path)?;
        inner.bump_revision()?;
        Ok(())
    }

    /// 标记字段已被触达。
    ///
    /// # Errors
    /// 在禁止写入 Signal 的帧相位调用时返回 [`FormaError::GuardViolation`]。
    pub fn mark_touched(&self, path: &str) -> Result<bool, FormaError> {
        let mut inner = self.inner.borrow_mut();
        inner.cx.check_signal_write()?;
        let ok = inner.state.mark_touched(path);
        if ok {
            inner.bump_revision()?;
        }
        Ok(ok)
    }

    /// 向数组字段追加元素并同步对应信号。
    ///
    /// # Errors
    /// 写守卫拒绝或超出 `max_items` 时返回 [`FormaError`]。
    pub fn push_array_item(
        &self,
        path: &str,
        value: Option<FormValue>,
    ) -> Result<usize, FormaError> {
        let mut inner = self.inner.borrow_mut();
        inner.cx.check_signal_write()?;
        let len = inner.state.push_array_item(path, value)?;
        inner.sync_signal(path)?;
        inner.bump_revision()?;
        Ok(len)
    }

    /// 从数组字段移除指定下标元素并同步对应信号。
    ///
    /// # Errors
    /// 写守卫拒绝、越界或低于 `min_items` 时返回 [`FormaError`]。
    pub fn remove_array_item(&self, path: &str, index: usize) -> Result<FormValue, FormaError> {
        let mut inner = self.inner.borrow_mut();
        inner.cx.check_signal_write()?;
        let removed = inner.state.remove_array_item(path, index)?;
        inner.sync_signal(path)?;
        inner.bump_revision()?;
        Ok(removed)
    }

    /// 返回所有字段异步桥当前待排空事件总数(便于确定性测试与遥测)。
    #[must_use]
    pub fn pending_async_events(&self) -> usize {
        self.inner
            .borrow()
            .bridges
            .values()
            .map(ComputeBridge::pending_events)
            .sum()
    }

    /// 在 UI 线程按预算排空所有字段异步校验桥,丢弃过期代际响应并提交最新结果。
    pub fn poll_async(&self, budget_ns: u64) -> CommitReport {
        let start = Instant::now();
        let mut total = CommitReport::default();
        let mut inner = self.inner.borrow_mut();
        if inner.cx.check_signal_write().is_err() {
            return total;
        }
        let paths: Vec<String> = inner.bridges.keys().cloned().collect();
        let mut any_committed = false;

        for path in paths {
            let elapsed = start.elapsed().as_nanos().min(u128::from(u64::MAX)) as u64;
            let remaining = if budget_ns == 0 {
                0
            } else {
                budget_ns.saturating_sub(elapsed).max(1)
            };
            let mut updates: Vec<Option<String>> = Vec::new();
            let sub_report = match inner.bridges.get_mut(&path) {
                Some(bridge) => bridge.drain_budgeted(remaining, |ev| match ev {
                    ComputeEvent::Completed { value, .. } => {
                        updates.push(value);
                    }
                    ComputeEvent::Cancelled { .. } => {
                        // Fail closed: cancelling a current-epoch check must not mark the field valid.
                        updates.push(Some("async validation cancelled".to_string()));
                    }
                    ComputeEvent::Failed { error, .. } => {
                        // Fail closed: a panicked current-epoch validator must not leave the field Pending or valid.
                        updates.push(Some(format!("async validation failed: {error}")));
                    }
                    ComputeEvent::Progress { .. } => {}
                }),
                None => continue,
            };
            total.committed += sub_report.committed;
            total.dropped_stale += sub_report.dropped_stale;
            total.deferred += sub_report.deferred;

            if !updates.is_empty() {
                // Apply the latest fresh outcome for this field.
                if let Some(last) = updates.pop() {
                    let _ = inner.state.apply_async_result(&path, last);
                    any_committed = true;
                }
            }
        }

        if any_committed {
            let _ = inner.bump_revision();
        }
        total.elapsed_ns = start.elapsed().as_nanos().min(u128::from(u64::MAX)) as u64;
        total
    }

    /// 记录或清除破坏性操作确认短语(与 `try_submit` 协同;P3–P7 帧相位下忽略)。
    pub fn set_confirm_phrase(&self, phrase: Option<String>) {
        let mut inner = self.inner.borrow_mut();
        if inner.cx.check_signal_write().is_err() {
            return;
        }
        inner.confirm_phrase = phrase;
        let _ = inner.bump_revision();
    }

    /// 执行 EI-07 护卫 + 全量校验并提交。
    ///
    /// 若 `confirm_phrase` 为 `None`,回退读取 [`Self::set_confirm_phrase`] 存储值。
    ///
    /// # Errors
    /// 写守卫拒绝或同 [`FormState::try_submit`]。
    pub fn try_submit(
        &self,
        source: InputSource,
        confirm_phrase: Option<&str>,
    ) -> Result<BTreeMap<String, FormValue>, FormaError> {
        let mut inner = self.inner.borrow_mut();
        inner.cx.check_signal_write()?;
        let stored = inner.confirm_phrase.clone();
        let effective = confirm_phrase.or(stored.as_deref());
        let res = inner.state.try_submit(source, effective);
        inner.bump_revision()?;
        res
    }

    /// 设置破坏性提交人工确认状态(EI-07: 非人类来源置 `true` 一律拒绝)。
    ///
    /// # Errors
    /// 写守卫拒绝或同 [`FormState::set_destructive_confirmed`]。
    pub fn set_destructive_confirmed(
        &self,
        confirmed: bool,
        source: InputSource,
    ) -> Result<(), FormaError> {
        let mut inner = self.inner.borrow_mut();
        inner.cx.check_signal_write()?;
        inner.state.set_destructive_confirmed(confirmed, source)?;
        inner.bump_revision()?;
        Ok(())
    }

    /// 取消全部在途异步校验并重置表单状态、确认短语及底层信号(P3–P7 帧相位下忽略)。
    pub fn reset(&self) {
        let mut inner = self.inner.borrow_mut();
        if inner.cx.check_signal_write().is_err() {
            return;
        }
        for bridge in inner.bridges.values_mut() {
            let _ = bridge.advance_epoch();
        }
        inner.state.reset();
        inner.confirm_phrase = None;
        inner.submitting = false;
        let paths = inner.state.field_paths();
        for path in paths {
            let _ = inner.sync_signal(&path);
        }
        let _ = inner.bump_revision();
    }

    /// 导出当前表单的规范 Draft 2020-12 JSON Schema。
    #[must_use]
    pub fn json_schema(&self) -> String {
        self.inner.borrow().state.json_schema()
    }

    /// 按当前 schema 无副作用校验外部 [`PayloadValue`] 映射(如 MCP 工具调用载荷)。
    ///
    /// 递归展开 [`FieldKind::Nested`] 嵌套对象至规范点分路径,并拒绝未知字段或类型不匹配的嵌套对象。
    ///
    /// # Errors
    /// 出现未知字段、嵌套对象类型不匹配或任意字段校验失败时返回 [`FormaError::InvalidOperation`]。
    pub fn validate_payload(
        &self,
        payload: &BTreeMap<String, PayloadValue>,
    ) -> Result<BTreeMap<String, FormValue>, FormaError> {
        let schema = self.schema();
        let mut flattened = BTreeMap::new();
        flatten_payload_object(&schema.fields, "", payload, &mut flattened)?;
        let mut probe = FormState::new(schema);
        for (path, val) in flattened {
            let _ = probe.set_value(&path, val);
        }
        if !probe.is_valid() {
            let first = probe
                .field_paths()
                .into_iter()
                .find_map(|p| match probe.field(&p)?.validation.clone() {
                    FieldValidation::Invalid { message, .. } => Some((p, message)),
                    _ => None,
                })
                .unwrap_or_else(|| (String::from("form"), String::from("invalid payload")));
            return Err(FormaError::InvalidOperation {
                reason: format!("payload field '{}' invalid: {}", first.0, first.1),
            });
        }
        Ok(probe.values())
    }
}

fn flatten_payload_object(
    schema_fields: &[forma_design::FieldSchema],
    prefix: &str,
    map: &BTreeMap<String, PayloadValue>,
    out: &mut BTreeMap<String, FormValue>,
) -> Result<(), FormaError> {
    let by_path: BTreeMap<&str, &forma_design::FieldSchema> =
        schema_fields.iter().map(|f| (f.path.as_str(), f)).collect();
    for (key, value) in map {
        let full_path = join_payload_path(prefix, key);
        let Some(field_schema) = by_path.get(key.as_str()) else {
            return Err(FormaError::InvalidOperation {
                reason: format!("unknown payload field '{full_path}'"),
            });
        };
        if let forma_design::FieldKind::Nested(sub_schema) = &field_schema.kind {
            let PayloadValue::Map(nested_map) = value else {
                return Err(FormaError::InvalidOperation {
                    reason: format!("payload field '{full_path}' expects an object"),
                });
            };
            flatten_payload_object(&sub_schema.fields, &full_path, nested_map, out)?;
        } else {
            out.insert(full_path, payload_to_form_value(value));
        }
    }
    Ok(())
}

fn join_payload_path(prefix: &str, path: &str) -> String {
    if prefix.is_empty()
        || path
            .strip_prefix(prefix)
            .is_some_and(|rest| rest.starts_with('.'))
    {
        path.to_owned()
    } else {
        format!("{prefix}.{path}")
    }
}

fn payload_to_form_value(value: &PayloadValue) -> FormValue {
    match value {
        PayloadValue::Null => FormValue::Null,
        PayloadValue::Bool(b) => FormValue::Bool(*b),
        PayloadValue::Num(n) => {
            if n.is_finite()
                && (-9_223_372_036_854_775_808.0..9_223_372_036_854_775_808.0).contains(n)
                && (*n as i64 as f64) == *n
            {
                FormValue::Int(*n as i64)
            } else {
                FormValue::Float(*n)
            }
        }
        PayloadValue::Str(s) => FormValue::Text(s.clone()),
        PayloadValue::List(items) => {
            FormValue::List(items.iter().map(payload_to_form_value).collect())
        }
        PayloadValue::Map(map) => FormValue::Object(
            map.iter()
                .map(|(k, v)| (k.clone(), payload_to_form_value(v)))
                .collect(),
        ),
    }
}

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used, clippy::expect_used)]

    use std::sync::{Barrier, mpsc};

    use forma_design::{FieldKind, FieldSchema, FormSchema, SyncRule, TextFormat};
    use forma_kernel::{FramePhase, ReactiveGraph};

    use super::*;

    fn wait_for_events(ctrl: &FormController, expected: usize) {
        while ctrl.pending_async_events() < expected {
            std::thread::yield_now();
        }
    }

    #[test]
    fn form_controller_async_validator_drops_stale_epoch_and_toggles_busy() {
        let schema = FormSchema {
            id: "signup".into(),
            title: None,
            fields: vec![FieldSchema {
                path: "username".into(),
                label: "Username".into(),
                helper: None,
                kind: FieldKind::Text {
                    multiline: false,
                    secret: false,
                    placeholder: None,
                },
                default_value: FormValue::Text(String::new()),
                rules: vec![SyncRule::Required],
                async_check_id: Some("check_username".into()),
            }],
            cross_rules: vec![],
            submit_intent: ActionIntent::Primary,
            submit_label: "Sign up".into(),
            require_confirm_phrase: None,
        };

        let graph = ReactiveGraph::new();
        let cx = ViewContext::new(graph);
        let ctrl = FormController::new(&cx, schema).unwrap();
        let pool = ComputePool::new(2, 16).unwrap();

        let w1_entered = Arc::new(Barrier::new(2));
        let w1_release = Arc::new(Barrier::new(2));
        let w2_entered = Arc::new(Barrier::new(2));
        let w2_release = Arc::new(Barrier::new(2));
        let (done_tx, done_rx) = mpsc::channel::<&'static str>();

        let (e1, r1, e2, r2) = (
            Arc::clone(&w1_entered),
            Arc::clone(&w1_release),
            Arc::clone(&w2_entered),
            Arc::clone(&w2_release),
        );
        ctrl.register_async_validator(
            "check_username",
            Arc::new(move |val, _all, _tok| match val {
                FormValue::Text(s) if s == "a" => {
                    e1.wait();
                    r1.wait();
                    let _ = done_tx.send("a");
                    Some("taken-a".into())
                }
                FormValue::Text(s) if s == "b" => {
                    e2.wait();
                    r2.wait();
                    let _ = done_tx.send("b");
                    Some("taken-b".into())
                }
                _ => None,
            }),
        );

        // Submit epoch 1 ("a") and wait until worker 1 is inside validator.
        ctrl.set_value("username", FormValue::Text("a".into()), Some(&pool))
            .unwrap();
        assert!(
            ctrl.field("username")
                .unwrap()
                .ax_states()
                .intersects(AxStates::BUSY)
        );
        w1_entered.wait();

        // Submit epoch 2 ("b") and wait until worker 2 is inside validator.
        ctrl.set_value("username", FormValue::Text("b".into()), Some(&pool))
            .unwrap();
        w2_entered.wait();

        // Release worker 1 FIRST so stale epoch 1 arrives before epoch 2.
        w1_release.wait();
        assert_eq!(done_rx.recv().unwrap(), "a");
        wait_for_events(&ctrl, 1);

        let r_stale = ctrl.poll_async(10_000_000);
        assert_eq!(r_stale.dropped_stale, 1);
        assert_eq!(r_stale.committed, 0);
        assert!(
            ctrl.field("username")
                .unwrap()
                .ax_states()
                .intersects(AxStates::BUSY),
            "BUSY must remain set while epoch 2 is still in flight"
        );

        // Now release worker 2; epoch 2 commits and BUSY clears.
        w2_release.wait();
        assert_eq!(done_rx.recv().unwrap(), "b");
        wait_for_events(&ctrl, 1);

        let r_fresh = ctrl.poll_async(10_000_000);
        assert_eq!(r_fresh.committed, 1);
        let fb = ctrl.field("username").unwrap();
        assert!(!fb.ax_states().intersects(AxStates::BUSY));
        assert!(fb.ax_states().intersects(AxStates::INVALID));
        assert_eq!(fb.error_text().as_deref(), Some("taken-b"));
    }

    #[test]
    fn form_controller_editing_field_b_does_not_cancel_field_a_async_check() {
        let schema = FormSchema {
            id: "dual_async".into(),
            title: None,
            fields: vec![
                FieldSchema {
                    path: "a".into(),
                    label: "Field A".into(),
                    helper: None,
                    kind: FieldKind::Text {
                        multiline: false,
                        secret: false,
                        placeholder: None,
                    },
                    default_value: FormValue::Text(String::new()),
                    rules: vec![],
                    async_check_id: Some("check_a".into()),
                },
                FieldSchema {
                    path: "b".into(),
                    label: "Field B".into(),
                    helper: None,
                    kind: FieldKind::Text {
                        multiline: false,
                        secret: false,
                        placeholder: None,
                    },
                    default_value: FormValue::Text(String::new()),
                    rules: vec![],
                    async_check_id: Some("check_b".into()),
                },
            ],
            cross_rules: vec![],
            submit_intent: ActionIntent::Primary,
            submit_label: "Save".into(),
            require_confirm_phrase: None,
        };

        let graph = ReactiveGraph::new();
        let cx = ViewContext::new(graph);
        let ctrl = FormController::new(&cx, schema).unwrap();
        let pool = ComputePool::new(2, 16).unwrap();

        let a_entered = Arc::new(Barrier::new(2));
        let a_release = Arc::new(Barrier::new(2));
        let (done_tx, done_rx) = mpsc::channel::<&'static str>();

        let (ae, ar, tx_a) = (
            Arc::clone(&a_entered),
            Arc::clone(&a_release),
            done_tx.clone(),
        );
        ctrl.register_async_validator(
            "check_a",
            Arc::new(move |_val, _all, tok| {
                ae.wait();
                ar.wait();
                assert!(
                    !tok.is_cancelled(),
                    "editing field B must not cancel field A"
                );
                let _ = tx_a.send("a");
                Some("err-a".into())
            }),
        );
        ctrl.register_async_validator(
            "check_b",
            Arc::new(move |_val, _all, _tok| {
                let _ = done_tx.send("b");
                None
            }),
        );

        ctrl.set_value("a", FormValue::Text("alpha".into()), Some(&pool))
            .unwrap();
        a_entered.wait();

        // Mutate field B while field A's async check is blocked in flight.
        ctrl.set_value("b", FormValue::Text("beta".into()), Some(&pool))
            .unwrap();
        assert_eq!(done_rx.recv().unwrap(), "b");

        a_release.wait();
        assert_eq!(done_rx.recv().unwrap(), "a");
        wait_for_events(&ctrl, 2);

        let report = ctrl.poll_async(10_000_000);
        assert_eq!(report.dropped_stale, 0);
        assert_eq!(report.committed, 2);
        assert_eq!(
            ctrl.field("a").unwrap().error_text().as_deref(),
            Some("err-a")
        );
        assert_eq!(ctrl.field("b").unwrap().error_text(), None);
        assert!(!ctrl.meta().validating);
    }

    #[test]
    fn form_controller_custom_layout_shares_validation_state() {
        let schema = FormSchema {
            id: "newsletter".into(),
            title: None,
            fields: vec![FieldSchema {
                path: "email".into(),
                label: "Email".into(),
                helper: Some("Work email".into()),
                kind: FieldKind::Email,
                default_value: FormValue::Text(String::new()),
                rules: vec![SyncRule::Required, SyncRule::Format(TextFormat::Email)],
                async_check_id: None,
            }],
            cross_rules: vec![],
            submit_intent: ActionIntent::Primary,
            submit_label: "Join".into(),
            require_confirm_phrase: None,
        };

        let graph = ReactiveGraph::new();
        let cx = ViewContext::new(graph.clone());
        let ctrl = FormController::new(&cx, schema).unwrap();
        assert!(!ctrl.meta().dirty);
        assert!(!ctrl.meta().valid);
        assert!(!ctrl.meta().submit_allowed);

        // P3–P7 write guard is enforced.
        graph.set_write_guard(Some(FramePhase::LayoutTextCoPass));
        assert_eq!(
            ctrl.set_value("email", FormValue::Text("ok@example.com".into()), None),
            Err(FormaError::GuardViolation(FramePhase::LayoutTextCoPass))
        );
        graph.set_write_guard(None);

        ctrl.set_value("email", FormValue::Text("ok@example.com".into()), None)
            .unwrap();
        let meta = ctrl.meta();
        assert!(meta.dirty);
        assert!(meta.valid);
        assert!(meta.submit_allowed);
        let fb = ctrl.field("email").unwrap();
        assert!(fb.error_text().is_none());
        assert_eq!(
            fb.binding.get().unwrap(),
            FormValue::Text("ok@example.com".into())
        );

        // validate_payload works without mutating controller state.
        let mut bad_payload = BTreeMap::new();
        bad_payload.insert("email".into(), PayloadValue::Str("nope".into()));
        assert!(ctrl.validate_payload(&bad_payload).is_err());
        assert!(ctrl.meta().valid);
    }

    #[test]
    fn form_controller_full_compute_pool_leaves_state_signal_and_pending_unchanged() {
        let schema = FormSchema {
            id: "signup_full_pool".into(),
            title: None,
            fields: vec![FieldSchema {
                path: "username".into(),
                label: "Username".into(),
                helper: None,
                kind: FieldKind::Text {
                    multiline: false,
                    secret: false,
                    placeholder: None,
                },
                default_value: FormValue::Text("initial".into()),
                rules: vec![SyncRule::Required],
                async_check_id: Some("check_username".into()),
            }],
            cross_rules: vec![],
            submit_intent: ActionIntent::Primary,
            submit_label: "Save".into(),
            require_confirm_phrase: None,
        };

        let graph = ReactiveGraph::new();
        let cx = ViewContext::new(graph);
        let ctrl = FormController::new(&cx, schema).unwrap();
        let pool = ComputePool::new(1, 1).unwrap();

        let blocker_entered = Arc::new(Barrier::new(2));
        let blocker_release = Arc::new(Barrier::new(2));
        let (be, br) = (Arc::clone(&blocker_entered), Arc::clone(&blocker_release));
        let (done_tx, done_rx) = mpsc::channel::<&'static str>();

        ctrl.register_async_validator(
            "check_username",
            Arc::new(move |val, _all, _tok| match val {
                FormValue::Text(s) if s == "first" => {
                    be.wait();
                    br.wait();
                    let _ = done_tx.send("first");
                    Some("first-err".into())
                }
                _ => {
                    let _ = done_tx.send("other");
                    None
                }
            }),
        );

        // Occupy the single worker thread with epoch 1 ("first").
        ctrl.set_value("username", FormValue::Text("first".into()), Some(&pool))
            .unwrap();
        blocker_entered.wait();
        // Fill the capacity-1 queue with a dummy job so the next submission hits backpressure.
        pool.try_submit(TaskPriority::Background, 0, |_| {})
            .unwrap();

        // Attempting to set "second" must fail cleanly without mutating state/signal/BUSY.
        let err = ctrl.set_value("username", FormValue::Text("second".into()), Some(&pool));
        assert!(matches!(err, Err(FormaError::InvalidOperation { .. })));

        let fb = ctrl.field("username").unwrap();
        assert_eq!(fb.value, FormValue::Text("first".into()));
        assert_eq!(fb.binding.get().unwrap(), FormValue::Text("first".into()));
        assert_eq!(fb.validation, FieldValidation::Pending);
        assert!(fb.ax_states().intersects(AxStates::BUSY));

        // Release epoch 1 and verify its result commits cleanly against "first".
        blocker_release.wait();
        assert_eq!(done_rx.recv().unwrap(), "first");
        wait_for_events(&ctrl, 1);
        let report = ctrl.poll_async(10_000_000);
        assert_eq!(report.committed, 1);
        assert_eq!(report.dropped_stale, 0);
        assert_eq!(
            ctrl.field("username").unwrap().error_text().as_deref(),
            Some("first-err")
        );
    }

    #[test]
    fn form_controller_validate_payload_flattens_nested_and_rejects_unknown_keys() {
        let address_schema = FormSchema {
            id: "address".into(),
            title: Some("Address".into()),
            fields: vec![FieldSchema {
                path: "city".into(),
                label: "City".into(),
                helper: None,
                kind: FieldKind::Text {
                    multiline: false,
                    secret: false,
                    placeholder: None,
                },
                default_value: FormValue::Text(String::new()),
                rules: vec![SyncRule::Required],
                async_check_id: None,
            }],
            cross_rules: vec![],
            submit_intent: ActionIntent::Primary,
            submit_label: "Save".into(),
            require_confirm_phrase: None,
        };
        let schema = FormSchema {
            id: "profile".into(),
            title: None,
            fields: vec![FieldSchema {
                path: "address".into(),
                label: "Address".into(),
                helper: None,
                kind: FieldKind::Nested(address_schema),
                default_value: FormValue::Object(BTreeMap::new()),
                rules: vec![],
                async_check_id: None,
            }],
            cross_rules: vec![],
            submit_intent: ActionIntent::Primary,
            submit_label: "Save".into(),
            require_confirm_phrase: None,
        };

        let graph = ReactiveGraph::new();
        let cx = ViewContext::new(graph.clone());
        let ctrl = FormController::new(&cx, schema).unwrap();

        // Nested empty city triggers required error on flattened "address.city".
        let mut nested_bad = BTreeMap::new();
        nested_bad.insert("city".into(), PayloadValue::Str(String::new()));
        let mut payload_bad = BTreeMap::new();
        payload_bad.insert("address".into(), PayloadValue::Map(nested_bad));
        let err = ctrl.validate_payload(&payload_bad).unwrap_err();
        assert!(
            matches!(err, FormaError::InvalidOperation { ref reason } if reason.contains("address.city")),
            "expected error on address.city, got {err:?}"
        );

        // Non-map value for nested field is rejected.
        let mut payload_wrong_type = BTreeMap::new();
        payload_wrong_type.insert("address".into(), PayloadValue::Str("123 Main".into()));
        assert!(ctrl.validate_payload(&payload_wrong_type).is_err());

        // Unknown top-level key is rejected.
        let mut payload_unknown = BTreeMap::new();
        payload_unknown.insert("extra".into(), PayloadValue::Str("nope".into()));
        let err = ctrl.validate_payload(&payload_unknown).unwrap_err();
        assert!(
            matches!(err, FormaError::InvalidOperation { ref reason } if reason.contains("extra")),
            "expected unknown field error on extra, got {err:?}"
        );

        // Valid nested object succeeds and returns flattened dot-path value.
        let mut nested_ok = BTreeMap::new();
        nested_ok.insert("city".into(), PayloadValue::Str("Tokyo".into()));
        let mut payload_ok = BTreeMap::new();
        payload_ok.insert("address".into(), PayloadValue::Map(nested_ok));
        let values = ctrl.validate_payload(&payload_ok).unwrap();
        assert_eq!(
            values.get("address.city"),
            Some(&FormValue::Text("Tokyo".into()))
        );

        // P3–P7 write guard blocks try_submit, set_destructive_confirmed, set_confirm_phrase, reset, poll_async.
        graph.set_write_guard(Some(FramePhase::LayoutTextCoPass));
        assert_eq!(
            ctrl.try_submit(InputSource::Human, None),
            Err(FormaError::GuardViolation(FramePhase::LayoutTextCoPass))
        );
        assert_eq!(
            ctrl.set_destructive_confirmed(true, InputSource::Human),
            Err(FormaError::GuardViolation(FramePhase::LayoutTextCoPass))
        );
        ctrl.set_confirm_phrase(Some("YES".into()));
        assert_eq!(ctrl.confirm_phrase(), None);
        assert_eq!(ctrl.poll_async(10_000_000), CommitReport::default());
        graph.set_write_guard(None);
    }

    #[test]
    fn form_controller_current_epoch_cancellation_fails_closed() {
        let schema = FormSchema {
            id: "signup_cancel".into(),
            title: None,
            fields: vec![FieldSchema {
                path: "username".into(),
                label: "Username".into(),
                helper: None,
                kind: FieldKind::Text {
                    multiline: false,
                    secret: false,
                    placeholder: None,
                },
                default_value: FormValue::Text(String::new()),
                rules: vec![SyncRule::Required],
                async_check_id: Some("check_username".into()),
            }],
            cross_rules: vec![],
            submit_intent: ActionIntent::Primary,
            submit_label: "Save".into(),
            require_confirm_phrase: None,
        };

        let graph = ReactiveGraph::new();
        let cx = ViewContext::new(graph);
        let ctrl = FormController::new(&cx, schema).unwrap();
        let pool = ComputePool::new(1, 4).unwrap();

        // Self-cancelling within the active epoch emits a current-epoch ComputeEvent::Cancelled.
        ctrl.register_async_validator(
            "check_username",
            Arc::new(|_val, _all, tok| {
                tok.cancel();
                None
            }),
        );

        ctrl.set_value("username", FormValue::Text("alice".into()), Some(&pool))
            .unwrap();
        assert_eq!(
            ctrl.field("username").unwrap().validation,
            FieldValidation::Pending
        );
        wait_for_events(&ctrl, 1);

        let report = ctrl.poll_async(10_000_000);
        assert_eq!(report.dropped_stale, 0);
        assert_eq!(report.committed, 1);
        let fb = ctrl.field("username").unwrap();
        assert!(
            matches!(
                fb.validation,
                FieldValidation::Invalid { ref message, .. }
                    if message == "async validation cancelled"
            ),
            "expected cancelled current-epoch check to fail closed as Invalid, got {:?}",
            fb.validation
        );
        assert!(!ctrl.meta().valid);
        assert!(!ctrl.meta().submit_allowed);
    }

    #[test]
    fn async_validator_panic_fails_closed_as_invalid() {
        let schema = FormSchema {
            id: "signup_panic".into(),
            title: None,
            fields: vec![FieldSchema {
                path: "username".into(),
                label: "Username".into(),
                helper: None,
                kind: FieldKind::Text {
                    multiline: false,
                    secret: false,
                    placeholder: None,
                },
                default_value: FormValue::Text(String::new()),
                rules: vec![SyncRule::Required],
                async_check_id: Some("check_username".into()),
            }],
            cross_rules: vec![],
            submit_intent: ActionIntent::Primary,
            submit_label: "Save".into(),
            require_confirm_phrase: None,
        };

        let graph = ReactiveGraph::new();
        let cx = ViewContext::new(graph);
        let ctrl = FormController::new(&cx, schema).unwrap();
        let pool = ComputePool::new(1, 4).unwrap();

        ctrl.register_async_validator(
            "check_username",
            Arc::new(|_val, _all, _tok| {
                panic!("validator-boom");
            }),
        );

        ctrl.set_value("username", FormValue::Text("alice".into()), Some(&pool))
            .unwrap();
        assert_eq!(
            ctrl.field("username").unwrap().validation,
            FieldValidation::Pending
        );
        // Joining the pool ensures the worker finished without spinning if a bug drops the event.
        drop(pool);
        assert_eq!(ctrl.pending_async_events(), 1);

        let report = ctrl.poll_async(10_000_000);
        assert_eq!(report.dropped_stale, 0);
        assert_eq!(report.committed, 1);
        let fb = ctrl.field("username").unwrap();
        assert!(
            matches!(
                fb.validation,
                FieldValidation::Invalid { ref message, .. }
                    if message.contains("async validation failed:")
                        && message.contains("validator-boom")
            ),
            "expected panicked validator to fail closed as Invalid, got {:?}",
            fb.validation
        );
        assert!(!ctrl.meta().valid);
        assert!(!ctrl.meta().submit_allowed);
    }
}
