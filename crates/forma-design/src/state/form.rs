//! 无头表单状态机([`FormState`], `no_std + alloc`, 零外部依赖)。

use alloc::collections::BTreeMap;
use alloc::format;
use alloc::string::String;
use alloc::vec::Vec;

/// 内置声明式字段校验规则。
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum FieldRule {
    /// 非空(忽略首尾空白)。
    Required,
    /// 最小字符数。
    MinLen(usize),
    /// 最大字符数。
    MaxLen(usize),
    /// 必须包含指定子串(如邮箱 `@`)。
    Contains(String),
}

impl FieldRule {
    fn check(&self, value: &str) -> Option<String> {
        match self {
            Self::Required => value
                .trim()
                .is_empty()
                .then(|| String::from("此字段为必填项")),
            Self::MinLen(min) => {
                (value.chars().count() < *min).then(|| format!("长度不能少于 {min} 个字符"))
            }
            Self::MaxLen(max) => {
                (value.chars().count() > *max).then(|| format!("长度不能超过 {max} 个字符"))
            }
            Self::Contains(needle) => {
                (!value.contains(needle.as_str())).then(|| format!("必须包含 `{needle}`"))
            }
        }
    }
}

/// 单个表单字段的实时状态。
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct FieldState {
    /// 当前值。
    pub value: String,
    /// 初始值(用于 `dirty` 与 `reset`)。
    pub initial: String,
    /// 是否偏离初始值。
    pub dirty: bool,
    /// 是否已被访问/失焦。
    pub touched: bool,
    /// 最近一次校验错误信息。
    pub error: Option<String>,
}

/// 跨端无头表单状态机(字段注册、脏/触达追踪、规则校验与提交守卫)。
#[derive(Clone, Debug, Default)]
pub struct FormState {
    fields: BTreeMap<String, FieldState>,
    rules: BTreeMap<String, Vec<FieldRule>>,
    submit_count: u32,
}

impl FormState {
    /// 创建空表单。
    #[must_use]
    pub fn new() -> Self {
        Self::default()
    }

    /// 注册或重置一个字段及其校验规则。
    pub fn register_field(
        &mut self,
        name: impl Into<String>,
        initial: impl Into<String>,
        rules: Vec<FieldRule>,
    ) {
        let name = name.into();
        let initial = initial.into();
        self.fields.insert(
            name.clone(),
            FieldState {
                value: initial.clone(),
                initial,
                dirty: false,
                touched: false,
                error: None,
            },
        );
        self.rules.insert(name, rules);
    }

    /// 更新字段值并自动维护 `dirty` 标记;字段不存在返回 `false`。
    pub fn set_value(&mut self, name: &str, value: impl Into<String>) -> bool {
        let Some(field) = self.fields.get_mut(name) else {
            return false;
        };
        let next = value.into();
        field.dirty = next != field.initial;
        field.value = next;
        true
    }

    /// 标记字段失焦(`touched = true`)并立即执行校验;字段不存在返回 `false`。
    pub fn blur(&mut self, name: &str) -> bool {
        if let Some(field) = self.fields.get_mut(name) {
            field.touched = true;
            let _ = self.validate_field(name);
            true
        } else {
            false
        }
    }

    /// 校验单个字段并返回首个错误信息(若有)。
    pub fn validate_field(&mut self, name: &str) -> Option<&str> {
        let rules = self.rules.get(name)?;
        let field = self.fields.get_mut(name)?;
        let first_err = rules.iter().find_map(|rule| rule.check(&field.value));
        field.error = first_err;
        field.error.as_deref()
    }

    /// 校验全部字段,全部通过返回 `true`。
    pub fn validate_all(&mut self) -> bool {
        let names: Vec<String> = self.fields.keys().cloned().collect();
        let mut all_ok = true;
        for name in names {
            if let Some(field) = self.fields.get_mut(&name) {
                field.touched = true;
            }
            if self.validate_field(&name).is_some() {
                all_ok = false;
            }
        }
        all_ok
    }

    /// 不修改状态地判断当前所有字段是否满足校验规则。
    #[must_use]
    pub fn can_submit(&self) -> bool {
        for (name, field) in &self.fields {
            if let Some(rules) = self.rules.get(name)
                && rules.iter().any(|rule| rule.check(&field.value).is_some())
            {
                return false;
            }
        }
        true
    }

    /// 执行全量校验并提交:成功返回字段值快照并递增 `submit_count`,失败返回错误映射。
    ///
    /// # Errors
    /// 任一字段未通过规则校验时返回 `Err(errors)`。
    pub fn try_submit(&mut self) -> Result<BTreeMap<String, String>, BTreeMap<String, String>> {
        if !self.validate_all() {
            let errors = self
                .fields
                .iter()
                .filter_map(|(k, f)| f.error.as_ref().map(|e| (k.clone(), e.clone())))
                .collect();
            return Err(errors);
        }
        self.submit_count = self.submit_count.saturating_add(1);
        Ok(self
            .fields
            .iter()
            .map(|(k, f)| (k.clone(), f.value.clone()))
            .collect())
    }

    /// 将全部字段恢复至初始值并清空错误、`dirty` 与 `touched`。
    pub fn reset(&mut self) {
        for field in self.fields.values_mut() {
            field.value = field.initial.clone();
            field.dirty = false;
            field.touched = false;
            field.error = None;
        }
    }

    /// 查询指定字段状态。
    #[must_use]
    pub fn field(&self, name: &str) -> Option<&FieldState> {
        self.fields.get(name)
    }

    /// 是否有任意字段偏离初始值。
    #[must_use]
    pub fn is_dirty(&self) -> bool {
        self.fields.values().any(|f| f.dirty)
    }

    /// 累计成功提交次数。
    #[must_use]
    pub const fn submit_count(&self) -> u32 {
        self.submit_count
    }
}

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used, clippy::expect_used)]

    use alloc::vec;

    use super::*;

    #[test]
    fn form_state_tracks_dirty_touched_rules_submit_and_reset() {
        let mut form = FormState::new();
        form.register_field(
            "email",
            "",
            vec![
                FieldRule::Required,
                FieldRule::Contains("@".to_string()),
                FieldRule::MaxLen(32),
            ],
        );
        form.register_field("name", "", vec![FieldRule::Required, FieldRule::MinLen(2)]);

        assert!(!form.is_dirty());
        assert!(!form.can_submit());
        let errs = form.try_submit().unwrap_err();
        assert_eq!(errs.len(), 2);
        assert_eq!(form.submit_count(), 0);

        assert!(form.set_value("email", "bad"));
        assert!(form.blur("email"));
        assert!(form.field("email").unwrap().touched);
        assert!(form.field("email").unwrap().dirty);
        assert!(form.field("email").unwrap().error.is_some());

        form.set_value("email", "dev@forma.ui");
        form.set_value("name", "Forma");
        assert!(form.can_submit());
        let submitted = form.try_submit().unwrap();
        assert_eq!(
            submitted.get("email").map(String::as_str),
            Some("dev@forma.ui")
        );
        assert_eq!(form.submit_count(), 1);

        form.reset();
        assert!(!form.is_dirty());
        assert_eq!(form.field("email").unwrap().value, "");
        assert!(!form.field("email").unwrap().touched);
        assert_eq!(form.field("email").unwrap().error, None);
    }
}
