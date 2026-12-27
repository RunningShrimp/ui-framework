//! 统一无头表单状态机([`FormState`], `no_std + alloc`, 零外部依赖)。
//!
//! 唯一真相源为 [`FormSchema`]: 驱动同步规则([`SyncRule`])、跨字段规则
//! ([`CrossFieldRule`])、数组边界、异步状态槽与 EI-07 破坏性提交护卫。

use alloc::collections::BTreeMap;
use alloc::format;
use alloc::string::{String, ToString};
use alloc::vec::Vec;

use forma_kernel::{ActionIntent, FormaError, InputSource};

use crate::schema::{
    FieldKind, FieldSchema, FormSchema, FormValue, SyncRule, TextFormat, export_json_schema,
    validate_text_format,
};

/// 单个表单字段的校验状态(`SPEC-V2-04` §3.1.2)。
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum FieldValidation {
    /// 已通过全部适用校验。
    Valid,
    /// 异步校验在途(`AxStates::BUSY`)。
    Pending,
    /// 未通过校验(稳定错误码 + 人类可读消息)。
    Invalid {
        /// 稳定机器可读错误码(如 `"required"`, `"format"`, `"matches_field"`, `"async"`).
        code: String,
        /// 用户可见错误提示消息。
        message: String,
    },
}

/// 单个表单字段的实时状态(`SPEC-V2-04` §3.1.2)。
#[derive(Clone, Debug, PartialEq)]
pub struct FieldState {
    /// 字段规范路径(如 `"email"`, `"address.city"`, `"members"`).
    pub path: String,
    /// 当前值。
    pub value: FormValue,
    /// 初始值(用于 `dirty` 判定与 `reset`).
    pub initial: FormValue,
    /// 是否偏离初始值。
    pub dirty: bool,
    /// 是否已被访问/触达。
    pub touched: bool,
    /// 当前校验结果。
    pub validation: FieldValidation,
}

/// 跨端无头表单状态机(`SPEC-V2-04` §3.1.2, `no_std + alloc`, 零外部依赖)。
#[derive(Clone, Debug)]
pub struct FormState {
    schema: FormSchema,
    field_schemas: BTreeMap<String, FieldSchema>,
    fields: BTreeMap<String, FieldState>,
    async_states: BTreeMap<String, FieldValidation>,
    confirmed_destructive: bool,
    submit_count: u32,
}

impl FormState {
    /// 基于 [`FormSchema`] 初始化表单状态机并执行首轮同步校验。
    #[must_use]
    pub fn new(schema: FormSchema) -> Self {
        let mut field_schemas = BTreeMap::new();
        let mut fields = BTreeMap::new();
        collect_schema_fields(&schema.fields, "", &mut field_schemas, &mut fields);
        let mut state = Self {
            schema,
            field_schemas,
            fields,
            async_states: BTreeMap::new(),
            confirmed_destructive: false,
            submit_count: 0,
        };
        state.recompute_all_validations();
        state
    }

    /// 返回关联的 [`FormSchema`]。
    #[must_use]
    pub const fn schema(&self) -> &FormSchema {
        &self.schema
    }

    /// 查询指定路径的字段状态。
    #[must_use]
    pub fn field(&self, path: &str) -> Option<&FieldState> {
        self.fields.get(path)
    }

    /// 查询指定路径的展开字段定义。
    #[must_use]
    pub fn field_schema(&self, path: &str) -> Option<&FieldSchema> {
        self.field_schemas.get(path)
    }

    /// 返回所有已注册字段的当前值快照。
    #[must_use]
    pub fn values(&self) -> BTreeMap<String, FormValue> {
        self.fields
            .iter()
            .map(|(k, f)| (k.clone(), f.value.clone()))
            .collect()
    }

    /// 按规范字段路径顺序返回所有已注册路径。
    #[must_use]
    pub fn field_paths(&self) -> Vec<String> {
        self.fields.keys().cloned().collect()
    }

    /// 更新字段值、维护 `dirty` 标记并重算同步/跨字段规则;路径不存在返回 `false`。
    ///
    /// 会清除该字段自身的旧异步状态,但不影响其它字段正在进行的异步校验。
    pub fn set_value(&mut self, path: &str, value: FormValue) -> bool {
        let Some(field) = self.fields.get_mut(path) else {
            return false;
        };
        field.dirty = value != field.initial;
        field.value = value;
        self.async_states.remove(path);
        self.recompute_all_validations();
        true
    }

    /// 标记字段已被触达(`touched = true`);路径不存在返回 `false`。
    pub fn mark_touched(&mut self, path: &str) -> bool {
        let Some(field) = self.fields.get_mut(path) else {
            return false;
        };
        field.touched = true;
        true
    }

    /// 将指定字段的异步状态置为 [`FieldValidation::Pending`];路径不存在返回 `false`。
    pub fn set_pending(&mut self, path: &str) -> bool {
        if !self.fields.contains_key(path) {
            return false;
        }
        self.async_states
            .insert(path.to_string(), FieldValidation::Pending);
        self.recompute_all_validations();
        true
    }

    /// 提交指定字段最新代际的异步校验结果;路径不存在返回 `false`。
    pub fn apply_async_result(&mut self, path: &str, error: Option<String>) -> bool {
        if !self.fields.contains_key(path) {
            return false;
        }
        match error {
            Some(message) if !message.is_empty() => {
                self.async_states.insert(
                    path.to_string(),
                    FieldValidation::Invalid {
                        code: String::from("async"),
                        message,
                    },
                );
            }
            _ => {
                self.async_states.remove(path);
            }
        }
        self.recompute_all_validations();
        true
    }

    /// 向 [`FieldKind::Array`] 字段追加元素并校验 `max_items` 边界。
    ///
    /// # Errors
    /// 字段不存在、非数组类型或超出 `max_items` 上限时返回 [`FormaError::InvalidOperation`]。
    pub fn push_array_item(
        &mut self,
        path: &str,
        value: Option<FormValue>,
    ) -> Result<usize, FormaError> {
        let (default_item, max_items) = match self.field_schemas.get(path).map(|s| &s.kind) {
            Some(FieldKind::Array {
                item, max_items, ..
            }) => (item.default_value.clone(), *max_items),
            Some(_) => {
                return Err(FormaError::InvalidOperation {
                    reason: format!("field '{path}' is not an array"),
                });
            }
            None => {
                return Err(FormaError::InvalidOperation {
                    reason: format!("unknown field '{path}'"),
                });
            }
        };
        let Some(field) = self.fields.get_mut(path) else {
            return Err(FormaError::InvalidOperation {
                reason: format!("unknown field '{path}'"),
            });
        };
        let FormValue::List(items) = &mut field.value else {
            return Err(FormaError::InvalidOperation {
                reason: format!("field '{path}' value is not a list"),
            });
        };
        if let Some(max) = max_items
            && items.len() >= max
        {
            return Err(FormaError::InvalidOperation {
                reason: format!("field '{path}' exceeds max_items ({max})"),
            });
        }
        items.push(value.unwrap_or(default_item));
        let new_len = items.len();
        field.dirty = field.value != field.initial;
        self.async_states.remove(path);
        self.recompute_all_validations();
        Ok(new_len)
    }

    /// 从 [`FieldKind::Array`] 字段移除指定下标元素并校验 `min_items` 边界。
    ///
    /// # Errors
    /// 字段不存在、非数组类型、下标越界或低于 `min_items` 下限时返回 [`FormaError::InvalidOperation`]。
    pub fn remove_array_item(&mut self, path: &str, index: usize) -> Result<FormValue, FormaError> {
        let min_items = match self.field_schemas.get(path).map(|s| &s.kind) {
            Some(FieldKind::Array { min_items, .. }) => *min_items,
            Some(_) => {
                return Err(FormaError::InvalidOperation {
                    reason: format!("field '{path}' is not an array"),
                });
            }
            None => {
                return Err(FormaError::InvalidOperation {
                    reason: format!("unknown field '{path}'"),
                });
            }
        };
        let Some(field) = self.fields.get_mut(path) else {
            return Err(FormaError::InvalidOperation {
                reason: format!("unknown field '{path}'"),
            });
        };
        let FormValue::List(items) = &mut field.value else {
            return Err(FormaError::InvalidOperation {
                reason: format!("field '{path}' value is not a list"),
            });
        };
        if index >= items.len() {
            return Err(FormaError::InvalidOperation {
                reason: format!(
                    "index {index} out of bounds for array field '{path}' (len={})",
                    items.len()
                ),
            });
        }
        if let Some(min) = min_items
            && items.len() <= min
        {
            return Err(FormaError::InvalidOperation {
                reason: format!("field '{path}' cannot go below min_items ({min})"),
            });
        }
        let removed = items.remove(index);
        field.dirty = field.value != field.initial;
        self.async_states.remove(path);
        self.recompute_all_validations();
        Ok(removed)
    }

    /// 设置破坏性提交人工确认状态(EI-07: 非人类来源置 `true` 一律拦截)。
    ///
    /// # Errors
    /// 当 `confirmed == true` 且 `source != InputSource::Human` 时返回
    /// [`FormaError::HitlApprovalRequired`]。
    pub fn set_destructive_confirmed(
        &mut self,
        confirmed: bool,
        source: InputSource,
    ) -> Result<(), FormaError> {
        if confirmed && source != InputSource::Human {
            return Err(FormaError::HitlApprovalRequired {
                tool: self.schema.id.clone(),
            });
        }
        self.confirmed_destructive = confirmed;
        Ok(())
    }

    /// 执行 EI-07 护卫 + 全量校验并提交。
    ///
    /// # Errors
    /// - 破坏性表单且 `source != InputSource::Human` 或未确认 → [`FormaError::HitlApprovalRequired`]
    /// - 确认短语不匹配 / 异步校验在途 / 任一字段校验失败 → [`FormaError::InvalidOperation`]
    pub fn try_submit(
        &mut self,
        source: InputSource,
        confirm_phrase: Option<&str>,
    ) -> Result<BTreeMap<String, FormValue>, FormaError> {
        if self.schema.submit_intent == ActionIntent::Destructive {
            if source != InputSource::Human {
                return Err(FormaError::HitlApprovalRequired {
                    tool: self.schema.id.clone(),
                });
            }
            if let Some(expected) = self.schema.require_confirm_phrase.as_deref() {
                if confirm_phrase != Some(expected) {
                    return Err(FormaError::InvalidOperation {
                        reason: format!("confirmation phrase mismatch: expected '{expected}'"),
                    });
                }
            } else if !self.confirmed_destructive {
                return Err(FormaError::HitlApprovalRequired {
                    tool: self.schema.id.clone(),
                });
            }
        }

        for field in self.fields.values_mut() {
            field.touched = true;
        }
        self.recompute_all_validations();

        if self.is_validating() {
            return Err(FormaError::InvalidOperation {
                reason: String::from("form validation is still pending"),
            });
        }
        if let Some((path, message)) =
            self.fields
                .iter()
                .find_map(|(path, field)| match &field.validation {
                    FieldValidation::Invalid { message, .. } => {
                        Some((path.as_str(), message.as_str()))
                    }
                    _ => None,
                })
        {
            return Err(FormaError::InvalidOperation {
                reason: format!("field '{path}' invalid: {message}"),
            });
        }

        self.submit_count = self.submit_count.saturating_add(1);
        Ok(self.values())
    }

    /// 将全部字段恢复至初始值并清空 `dirty`/`touched`/异步状态/破坏性确认。
    pub fn reset(&mut self) {
        for field in self.fields.values_mut() {
            field.value = field.initial.clone();
            field.dirty = false;
            field.touched = false;
        }
        self.async_states.clear();
        self.confirmed_destructive = false;
        self.recompute_all_validations();
    }

    /// 是否有任意字段偏离初始值。
    #[must_use]
    pub fn is_dirty(&self) -> bool {
        self.fields.values().any(|f| f.dirty)
    }

    /// 是否有任意字段已被触达。
    #[must_use]
    pub fn is_touched(&self) -> bool {
        self.fields.values().any(|f| f.touched)
    }

    /// 是否全部字段均为 [`FieldValidation::Valid`]。
    #[must_use]
    pub fn is_valid(&self) -> bool {
        self.fields
            .values()
            .all(|f| matches!(f.validation, FieldValidation::Valid))
    }

    /// 是否有任意字段处于异步校验在途状态。
    #[must_use]
    pub fn is_validating(&self) -> bool {
        self.fields
            .values()
            .any(|f| matches!(f.validation, FieldValidation::Pending))
    }

    /// 是否已由人类显式确认破坏性操作。
    #[must_use]
    pub const fn confirmed_destructive(&self) -> bool {
        self.confirmed_destructive
    }

    /// 累计成功提交次数。
    #[must_use]
    pub const fn submit_count(&self) -> u32 {
        self.submit_count
    }

    /// 导出规范 Draft 2020-12 JSON Schema。
    #[must_use]
    pub fn json_schema(&self) -> String {
        export_json_schema(&self.schema)
    }

    fn recompute_all_validations(&mut self) {
        let value_map = self.values();
        let root_obj = FormValue::Object(value_map.clone());

        let mut next_validations = BTreeMap::new();
        for (path, field) in &self.fields {
            let sync_err = self.field_schemas.get(path).and_then(|schema| {
                validate_field_sync(schema, &field.value, &value_map, &root_obj)
            });
            let validation = sync_err.unwrap_or(FieldValidation::Valid);
            next_validations.insert(path.clone(), validation);
        }

        // Cross-field rules attach to target_path only when no field-level sync error is present.
        for rule in &self.schema.cross_rules {
            if !(rule.check)(&value_map)
                && let Some(slot) = next_validations.get_mut(&rule.target_path)
                && matches!(slot, FieldValidation::Valid)
            {
                *slot = FieldValidation::Invalid {
                    code: rule.code.to_string(),
                    message: rule.message.clone(),
                };
            }
        }

        for (path, field) in &mut self.fields {
            let base = next_validations
                .remove(path)
                .unwrap_or(FieldValidation::Valid);
            field.validation = if matches!(base, FieldValidation::Valid) {
                self.async_states
                    .get(path)
                    .cloned()
                    .unwrap_or(FieldValidation::Valid)
            } else {
                base
            };
        }
    }
}

fn collect_schema_fields(
    schemas: &[FieldSchema],
    prefix: &str,
    field_schemas: &mut BTreeMap<String, FieldSchema>,
    fields: &mut BTreeMap<String, FieldState>,
) {
    for schema in schemas {
        let full_path = join_field_path(prefix, &schema.path);
        if let FieldKind::Nested(sub) = &schema.kind {
            collect_schema_fields(&sub.fields, &full_path, field_schemas, fields);
            continue;
        }
        let mut expanded = schema.clone();
        expanded.path = full_path.clone();
        let initial = schema.default_value.clone();
        fields.insert(
            full_path.clone(),
            FieldState {
                path: full_path.clone(),
                value: initial.clone(),
                initial,
                dirty: false,
                touched: false,
                validation: FieldValidation::Valid,
            },
        );
        field_schemas.insert(full_path, expanded);
    }
}

fn join_field_path(prefix: &str, path: &str) -> String {
    if prefix.is_empty()
        || path
            .strip_prefix(prefix)
            .is_some_and(|rest| rest.starts_with('.'))
    {
        path.to_string()
    } else {
        format!("{prefix}.{path}")
    }
}

fn validate_field_sync(
    schema: &FieldSchema,
    value: &FormValue,
    value_map: &BTreeMap<String, FormValue>,
    root_obj: &FormValue,
) -> Option<FieldValidation> {
    if let FieldKind::Array {
        min_items,
        max_items,
        ..
    } = &schema.kind
        && let FormValue::List(items) = value
    {
        if let Some(min) = min_items
            && items.len() < *min
        {
            return Some(FieldValidation::Invalid {
                code: String::from("min_items"),
                message: format!("At least {min} item(s) required"),
            });
        }
        if let Some(max) = max_items
            && items.len() > *max
        {
            return Some(FieldValidation::Invalid {
                code: String::from("max_items"),
                message: format!("At most {max} item(s) allowed"),
            });
        }
    }

    for rule in &schema.rules {
        if let Some(err) = check_sync_rule(rule, value, value_map, root_obj) {
            return Some(err);
        }
    }

    // Email kind enforces basic format on non-empty input even if no explicit Format rule was listed.
    if matches!(schema.kind, FieldKind::Email)
        && let FormValue::Text(s) = value
        && !s.is_empty()
        && !validate_text_format(TextFormat::Email, s)
    {
        return Some(FieldValidation::Invalid {
            code: String::from("format"),
            message: String::from("Invalid email format"),
        });
    }

    None
}

fn check_sync_rule(
    rule: &SyncRule,
    value: &FormValue,
    value_map: &BTreeMap<String, FormValue>,
    root_obj: &FormValue,
) -> Option<FieldValidation> {
    match rule {
        SyncRule::Required => is_value_empty(value).then(|| FieldValidation::Invalid {
            code: String::from("required"),
            message: String::from("This field is required"),
        }),
        SyncRule::MinLen(min) => {
            value_len(value)
                .is_some_and(|len| len < *min)
                .then(|| FieldValidation::Invalid {
                    code: String::from("min_len"),
                    message: format!("Must be at least {min}"),
                })
        }
        SyncRule::MaxLen(max) => {
            value_len(value)
                .is_some_and(|len| len > *max)
                .then(|| FieldValidation::Invalid {
                    code: String::from("max_len"),
                    message: format!("Must be at most {max}"),
                })
        }
        SyncRule::Min(min) => value_as_f64(value)
            .is_some_and(|n| !n.is_finite() || n < *min)
            .then(|| FieldValidation::Invalid {
                code: String::from("min"),
                message: format!("Must be at least {min}"),
            }),
        SyncRule::Max(max) => value_as_f64(value)
            .is_some_and(|n| !n.is_finite() || n > *max)
            .then(|| FieldValidation::Invalid {
                code: String::from("max"),
                message: format!("Must be at most {max}"),
            }),
        SyncRule::Format(fmt_kind) => match value {
            FormValue::Text(s) if !s.is_empty() && !validate_text_format(*fmt_kind, s) => {
                Some(FieldValidation::Invalid {
                    code: String::from("format"),
                    message: format!("Invalid {fmt_kind:?} format"),
                })
            }
            _ => None,
        },
        SyncRule::OneOf(allowed) => match value {
            FormValue::Text(s) if !allowed.iter().any(|item| item == s) => {
                Some(FieldValidation::Invalid {
                    code: String::from("one_of"),
                    message: String::from("Value must be one of the allowed options"),
                })
            }
            _ => None,
        },
        SyncRule::MatchesField { other, message } => {
            let matches = value_map
                .get(other)
                .is_some_and(|other_val| other_val == value);
            (!matches).then(|| FieldValidation::Invalid {
                code: String::from("matches_field"),
                message: message.clone(),
            })
        }
        SyncRule::Custom {
            code,
            message,
            check,
        } => (!check(value, root_obj)).then(|| FieldValidation::Invalid {
            code: (*code).to_string(),
            message: message.clone(),
        }),
    }
}

fn is_value_empty(value: &FormValue) -> bool {
    match value {
        FormValue::Null => true,
        FormValue::Bool(b) => !*b,
        FormValue::Text(s) => s.trim().is_empty(),
        FormValue::List(items) => items.is_empty(),
        FormValue::Object(map) => map.is_empty(),
        FormValue::Int(_) | FormValue::Float(_) => false,
    }
}

fn value_len(value: &FormValue) -> Option<usize> {
    match value {
        FormValue::Text(s) => Some(s.chars().count()),
        FormValue::List(items) => Some(items.len()),
        FormValue::Object(map) => Some(map.len()),
        _ => None,
    }
}

fn value_as_f64(value: &FormValue) -> Option<f64> {
    match value {
        FormValue::Int(i) => Some(*i as f64),
        FormValue::Float(f) => Some(*f),
        _ => None,
    }
}

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used, clippy::expect_used)]

    use alloc::boxed::Box;
    use alloc::sync::Arc;
    use alloc::vec;

    use super::*;
    use crate::schema::{CrossFieldRule, FormSchema};

    #[test]
    fn form_state_validates_sync_cross_rules_array_bounds_and_destructive_ei07() {
        let schema = FormSchema {
            id: "delete_workspace".into(),
            title: Some("Delete Workspace".into()),
            fields: vec![
                FieldSchema {
                    path: "email".into(),
                    label: "Email".into(),
                    helper: Some("Admin email".into()),
                    kind: FieldKind::Email,
                    default_value: FormValue::Text(String::new()),
                    rules: vec![SyncRule::Required, SyncRule::Format(TextFormat::Email)],
                    async_check_id: None,
                },
                FieldSchema {
                    path: "password".into(),
                    label: "Password".into(),
                    helper: None,
                    kind: FieldKind::Text {
                        multiline: false,
                        secret: true,
                        placeholder: None,
                    },
                    default_value: FormValue::Text(String::new()),
                    rules: vec![SyncRule::Required, SyncRule::MinLen(6)],
                    async_check_id: None,
                },
                FieldSchema {
                    path: "confirm_password".into(),
                    label: "Confirm Password".into(),
                    helper: None,
                    kind: FieldKind::Text {
                        multiline: false,
                        secret: true,
                        placeholder: None,
                    },
                    default_value: FormValue::Text(String::new()),
                    rules: vec![SyncRule::MatchesField {
                        other: "password".into(),
                        message: "Passwords must match".into(),
                    }],
                    async_check_id: None,
                },
                FieldSchema {
                    path: "members".into(),
                    label: "Members".into(),
                    helper: None,
                    kind: FieldKind::Array {
                        item: Box::new(FieldSchema::text("member", "Member")),
                        min_items: Some(1),
                        max_items: Some(2),
                    },
                    default_value: FormValue::List(vec![]),
                    rules: vec![],
                    async_check_id: None,
                },
            ],
            cross_rules: vec![CrossFieldRule {
                code: "no_example_domain",
                target_path: "email".into(),
                message: "Blocked domain".into(),
                check: Arc::new(|values| match values.get("email") {
                    Some(FormValue::Text(s)) => !s.ends_with("@blocked.test"),
                    _ => true,
                }),
            }],
            submit_intent: ActionIntent::Destructive,
            submit_label: "Delete".into(),
            require_confirm_phrase: Some("DELETE".into()),
        };

        let mut form = FormState::new(schema);
        assert!(!form.is_dirty());
        assert!(!form.is_touched());
        assert!(!form.is_valid());
        assert!(!form.is_validating());
        assert!(!form.confirmed_destructive());
        assert_eq!(form.submit_count(), 0);
        assert!(form.json_schema().contains("\"properties\""));

        // Invalid email triggers Format(Email).
        assert!(form.set_value("email", FormValue::Text("not-an-email".into())));
        assert!(form.mark_touched("email"));
        assert!(form.field("email").unwrap().dirty);
        assert!(form.field("email").unwrap().touched);
        assert!(matches!(
            form.field("email").unwrap().validation,
            FieldValidation::Invalid { .. }
        ));

        // Blocked domain triggers CrossFieldRule.
        form.set_value("email", FormValue::Text("ops@blocked.test".into()));
        assert!(matches!(
            form.field("email").unwrap().validation,
            FieldValidation::Invalid { ref code, .. } if code == "no_example_domain"
        ));
        form.set_value("email", FormValue::Text("ops@forma.ui".into()));
        assert_eq!(
            form.field("email").unwrap().validation,
            FieldValidation::Valid
        );

        // MatchesField rule.
        form.set_value("password", FormValue::Text("secret123".into()));
        form.set_value("confirm_password", FormValue::Text("different".into()));
        assert!(matches!(
            form.field("confirm_password").unwrap().validation,
            FieldValidation::Invalid { ref code, .. } if code == "matches_field"
        ));
        form.set_value("confirm_password", FormValue::Text("secret123".into()));
        assert_eq!(
            form.field("confirm_password").unwrap().validation,
            FieldValidation::Valid
        );

        // Array min/max bounds.
        assert!(form.remove_array_item("members", 0).is_err());
        assert_eq!(
            form.push_array_item("members", Some(FormValue::Text("alice".into())))
                .unwrap(),
            1
        );
        assert!(form.remove_array_item("members", 0).is_err(), "min_items=1");
        assert_eq!(
            form.push_array_item("members", Some(FormValue::Text("bob".into())))
                .unwrap(),
            2
        );
        assert!(
            form.push_array_item("members", None).is_err(),
            "max_items=2"
        );
        assert!(form.is_valid());

        // EI-07: Agent cannot confirm or submit destructive form even with exact phrase.
        assert!(matches!(
            form.set_destructive_confirmed(true, InputSource::Agent),
            Err(FormaError::HitlApprovalRequired { .. })
        ));
        assert!(matches!(
            form.try_submit(InputSource::Agent, Some("DELETE")),
            Err(FormaError::HitlApprovalRequired { .. })
        ));
        // Wrong phrase rejected even for human.
        assert!(form.try_submit(InputSource::Human, Some("delete")).is_err());
        assert_eq!(form.submit_count(), 0);
        // Exact human phrase succeeds.
        let values = form.try_submit(InputSource::Human, Some("DELETE")).unwrap();
        assert_eq!(
            values.get("email"),
            Some(&FormValue::Text("ops@forma.ui".into()))
        );
        assert_eq!(form.submit_count(), 1);

        // Reset restores initial values and clears dirty/touched/confirmation.
        form.reset();
        assert!(!form.is_dirty());
        assert!(!form.is_touched());
        assert!(!form.confirmed_destructive());
        assert_eq!(
            form.field("email").unwrap().value,
            FormValue::Text(String::new())
        );
    }
}
