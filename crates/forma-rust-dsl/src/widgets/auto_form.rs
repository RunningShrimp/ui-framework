//! Schema 驱动的 13 变体自动表单控件([`AutoForm`], `SPEC-V2-04` §3.1.3)。
//!
//! 穷尽匹配 [`FieldKind`] 全部 13 个变体(零通配符分支),复用 [`FormField`] 与
//! Tier-2 输入控件,以 `field:{path}` 为确定性键前缀绑定 `AxRelation::ErrorMessage`
//! 与 `AxRelation::DescribedBy`,并挂载携带 `schema.submit_intent` 的提交按钮。

use std::collections::BTreeMap;
use std::rc::Rc;

use forma_design::{
    BoolWidgetStyle, ComboboxState, DateRangeState, FieldKind, FieldSchema, FieldValidation,
    FormValue, NumberInputState, RangeSliderState, TriggerIntent,
};
use forma_kernel::{ActionIntent, ColorRole, Role};

use crate::form::{FieldBinding, FormController};
use crate::primitives::Toggle;
use crate::view::{Button, Checkbox, Element, Input, Text, View};
use crate::widgets::{
    Combobox, DatePicker, FileUploadDropzone, FilterBar, FormField, NumberInput, OtpInput,
    RangeSlider, Rating, Select,
};

type FieldOverrideFn = Rc<dyn Fn(&FieldBinding) -> View + 'static>;

/// 声明式 Schema 自动表单控件(`SPEC-V2-04` §3.1.3)。
#[derive(Clone)]
pub struct AutoForm {
    controller: FormController,
    overrides: BTreeMap<String, FieldOverrideFn>,
    gap: f32,
}

impl std::fmt::Debug for AutoForm {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("AutoForm")
            .field("schema_id", &self.controller.schema().id)
            .field("override_count", &self.overrides.len())
            .field("gap", &self.gap)
            .finish()
    }
}

impl AutoForm {
    /// 基于 [`FormController`] 创建自动表单控件。
    #[must_use]
    pub fn new(controller: FormController) -> Self {
        Self {
            controller,
            overrides: BTreeMap::new(),
            gap: 12.0,
        }
    }

    /// 为指定字段路径注册自定义渲染覆写(以 `Rc` 存储,匹配 `!Send + !Sync` 控制器)。
    #[must_use]
    pub fn override_field(
        mut self,
        path: impl Into<String>,
        render: impl Fn(&FieldBinding) -> View + 'static,
    ) -> Self {
        self.overrides.insert(path.into(), Rc::new(render));
        self
    }

    /// 设置字段间纵排间距(dp)。
    #[must_use]
    pub fn gap(mut self, gap: f32) -> Self {
        self.gap = gap.max(0.0);
        self
    }

    /// 展开为包含标题、全部字段、可选破坏性确认框与提交按钮的表单容器。
    #[must_use]
    pub fn to_element(&self) -> Element {
        let schema = self.controller.schema();
        let meta = self.controller.meta();
        let form_name = schema.title.clone().unwrap_or_else(|| schema.id.clone());
        let mut root = Element::new(Role::Generic, form_name)
            .direction(forma_rust_dsl_dir_col())
            .with_gap(self.gap);

        if let Some(title) = &schema.title {
            root = root.push(Text::title(title.clone()).color_role(ColorRole::Text));
        }

        for field in &schema.fields {
            root = root.push(self.render_field(field, ""));
        }

        if schema.submit_intent == ActionIntent::Destructive
            && let Some(phrase) = &schema.require_confirm_phrase
        {
            let current = self.controller.confirm_phrase().unwrap_or_default();
            let confirm_input = Input::new(format!("Type {phrase} to confirm"), current)
                .placeholder(phrase.clone());
            let confirm_field =
                FormField::new(format!("Confirmation (type \"{phrase}\")"), confirm_input)
                    .field_key(format!("field:{}:confirm", schema.id))
                    .required(true)
                    .helper(format!("Type {phrase} to enable this destructive action"));
            root = root.push(confirm_field);
        }

        let mut submit_btn = Button::new(schema.submit_label.clone())
            .action(format!("form:{}:submit", schema.id))
            .disabled(!meta.submit_allowed && schema.submit_intent != ActionIntent::Destructive);
        submit_btn = match schema.submit_intent {
            ActionIntent::Primary => submit_btn.variant(TriggerIntent::Primary),
            ActionIntent::Secondary => submit_btn.variant(TriggerIntent::Secondary),
            ActionIntent::Destructive => submit_btn.destructive(),
        };
        root.push(submit_btn)
    }

    fn render_field(&self, schema: &FieldSchema, prefix: &str) -> View {
        let full_path = join_path(prefix, &schema.path);

        if let Some(render_override) = self.overrides.get(&full_path)
            && let Some(binding) = self.controller.field(&full_path)
        {
            return render_override(&binding);
        }

        // Nested groups recurse without wrapping in a single FormField.
        if let FieldKind::Nested(sub_schema) = &schema.kind {
            let group_name = sub_schema
                .title
                .clone()
                .unwrap_or_else(|| schema.label.clone());
            let mut section = Element::new(Role::Generic, group_name.clone())
                .direction(forma_rust_dsl_dir_col())
                .with_gap(self.gap)
                .padding(10.0)
                .radii([8.0; 4])
                .border_role(1.0, ColorRole::Border)
                .fill_role(ColorRole::Surface)
                .push(Text::new(group_name).color_role(ColorRole::Text));
            for child in &sub_schema.fields {
                section = section.push(self.render_field(child, &full_path));
            }
            return View::Element(section);
        }

        let binding = self.controller.field(&full_path);
        let value = binding
            .as_ref()
            .map(|b| b.value.clone())
            .unwrap_or_else(|| schema.default_value.clone());
        let required = binding.as_ref().is_some_and(|b| b.required);
        let busy = binding
            .as_ref()
            .is_some_and(|b| matches!(b.validation, FieldValidation::Pending));
        let error = binding.as_ref().and_then(FieldBinding::error_text);

        let control = self.render_kind_control(schema, &full_path, &value);
        let mut field = FormField::new(schema.label.clone(), control)
            .field_key(format!("field:{full_path}"))
            .required(required)
            .busy(busy)
            .error(error);
        if let Some(helper) = &schema.helper {
            field = field.helper(helper.clone());
        }
        View::Element(field.to_element())
    }

    fn render_kind_control(
        &self,
        schema: &FieldSchema,
        full_path: &str,
        value: &FormValue,
    ) -> View {
        match &schema.kind {
            FieldKind::Text {
                multiline,
                secret,
                placeholder,
            } => {
                let raw = form_value_to_string(value);
                let display = if *secret {
                    "•".repeat(raw.chars().count())
                } else {
                    raw
                };
                let mut inp = Input::new(schema.label.clone(), display);
                if let Some(ph) = placeholder {
                    inp = inp.placeholder(ph.clone());
                }
                if *multiline {
                    View::Element(inp.to_element().height(72.0))
                } else {
                    inp.into()
                }
            }
            FieldKind::Email => {
                let raw = form_value_to_string(value);
                Input::new(schema.label.clone(), raw)
                    .placeholder("name@example.com")
                    .into()
            }
            FieldKind::Number {
                min,
                max,
                step,
                precision,
                prefix,
                suffix,
            } => {
                let current = form_value_to_f64(value).unwrap_or(0.0);
                let lo = min.unwrap_or(-1_000_000.0);
                let hi = max.unwrap_or(1_000_000.0);
                let step_val = if *step > 0.0 { *step } else { 1.0 };
                let state = NumberInputState::new(current, lo, hi, step_val, *precision);
                let mut widget = NumberInput::from_state(schema.label.clone(), &state, *precision)
                    .action_prefix(format!("form:{full_path}:num"));
                if let Some(p) = prefix {
                    widget = widget.prefix(p.clone());
                }
                if let Some(s) = suffix {
                    widget = widget.suffix(s.clone());
                }
                widget.into()
            }
            FieldKind::Range {
                min,
                max,
                step,
                min_gap,
            } => {
                let step_val = if *step > 0.0 { *step } else { 1.0 };
                let mut state = RangeSliderState::new(*min, *max, step_val, *min_gap);
                if let FormValue::Object(map) = value {
                    if let Some(low) = map.get("low").and_then(form_value_to_f64) {
                        state.set_low(low);
                    }
                    if let Some(high) = map.get("high").and_then(form_value_to_f64) {
                        state.set_high(high);
                    }
                }
                RangeSlider::from_state(schema.label.clone(), &state)
                    .action_prefix(format!("form:{full_path}:range"))
                    .into()
            }
            FieldKind::Bool { style } => {
                let checked = matches!(value, FormValue::Bool(true));
                match style {
                    BoolWidgetStyle::Checkbox => {
                        Checkbox::new(schema.label.clone()).checked(checked).into()
                    }
                    BoolWidgetStyle::Switch => {
                        Toggle::new(schema.label.clone()).checked(checked).into()
                    }
                }
            }
            FieldKind::Select {
                options,
                searchable,
            } => {
                let labels: Vec<String> = options.iter().map(|opt| opt.label.clone()).collect();
                let current_val = form_value_to_string(value);
                if *searchable {
                    let mut state = ComboboxState::new(labels.clone());
                    if let Some(selected_opt) = options.iter().find(|o| o.value == current_val) {
                        state.set_query(&selected_opt.label);
                    }
                    Combobox::from_state(schema.label.clone(), labels, &state)
                        .action_prefix(format!("form:{full_path}:select"))
                        .into()
                } else {
                    let selected_idx = options
                        .iter()
                        .position(|o| o.value == current_val)
                        .unwrap_or(0);
                    Select::new(schema.label.clone(), labels, selected_idx).into()
                }
            }
            FieldKind::DateRange => {
                let (mut year, mut month) = (2026u32, 12u32);
                let mut state = DateRangeState::new();
                if let FormValue::Object(map) = value {
                    if let Some(FormValue::Text(start)) = map.get("start")
                        && let Some((y, m, key)) = parse_iso_date_key(start)
                    {
                        year = y;
                        month = m;
                        state.pick(key);
                    }
                    if let Some(FormValue::Text(end)) = map.get("end")
                        && let Some((_y, _m, key)) = parse_iso_date_key(end)
                    {
                        state.pick(key);
                    }
                }
                DatePicker::new(schema.label.clone(), year, month, &state)
                    .action_prefix(format!("form:{full_path}:date"))
                    .into()
            }
            FieldKind::Otp { digits } => {
                let raw = form_value_to_string(value);
                OtpInput::new(schema.label.clone(), raw, usize::from(*digits)).into()
            }
            FieldKind::Rating { max } => {
                let current = form_value_to_f64(value)
                    .map(|n| n.max(0.0) as usize)
                    .unwrap_or(0);
                Rating::new(schema.label.clone(), current, usize::from(*max))
                    .action_prefix(format!("form:{full_path}:rating"))
                    .into()
            }
            FieldKind::Tags { placeholder } => {
                let tags = form_value_to_string_list(value);
                let mut widget = FilterBar::new(schema.label.clone(), tags)
                    .remove_action_prefix(format!("form:{full_path}:tag_remove"))
                    .add_action(format!("form:{full_path}:tag_add"));
                if let Some(ph) = placeholder {
                    widget = widget.placeholder(ph.clone());
                }
                widget.into()
            }
            FieldKind::Files {
                accept,
                max_bytes,
                multiple,
            } => {
                let files = form_value_to_string_list(value);
                let hint = format_files_hint(accept, *max_bytes, *multiple);
                FileUploadDropzone::new(schema.label.clone(), hint)
                    .files(files)
                    .upload_action(format!("form:{full_path}:upload"))
                    .into()
            }
            FieldKind::Nested(_) => {
                // Handled directly in `render_field` so nested fields expand as a section.
                View::Element(Element::new(Role::Generic, schema.label.clone()))
            }
            FieldKind::Array {
                item,
                min_items,
                max_items,
            } => {
                let items = match value {
                    FormValue::List(list) => list.clone(),
                    _ => Vec::new(),
                };
                let can_remove = min_items.is_none_or(|min| items.len() > min);
                let can_add = max_items.is_none_or(|max| items.len() < max);
                let mut col = Element::new(Role::List, schema.label.clone())
                    .direction(forma_rust_dsl_dir_col())
                    .with_gap(6.0);
                for (idx, entry) in items.iter().enumerate() {
                    let item_path = format!("{full_path}[{idx}]");
                    let item_view = self.render_kind_control(item, &item_path, entry);
                    let mut row = Element::row(6.0)
                        .key(format!("field:{item_path}"))
                        .push(item_view);
                    if can_remove {
                        row = row.push(
                            Button::new(format!("Remove {} {}", schema.label, idx + 1))
                                .variant(TriggerIntent::Secondary)
                                .action(format!("form:{full_path}:remove:{idx}")),
                        );
                    }
                    col = col.push(row);
                }
                if can_add {
                    col = col.push(
                        Button::new(format!("Add {}", schema.label))
                            .variant(TriggerIntent::Secondary)
                            .action(format!("form:{full_path}:add")),
                    );
                }
                View::Element(col)
            }
        }
    }
}

impl From<AutoForm> for View {
    fn from(form: AutoForm) -> Self {
        Self::Element(form.to_element())
    }
}

const fn forma_rust_dsl_dir_col() -> crate::view::Direction {
    crate::view::Direction::Column
}

fn join_path(prefix: &str, path: &str) -> String {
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

fn form_value_to_string(value: &FormValue) -> String {
    match value {
        FormValue::Text(s) => s.clone(),
        FormValue::Int(i) => i.to_string(),
        FormValue::Float(f) => f.to_string(),
        FormValue::Bool(b) => b.to_string(),
        FormValue::Null | FormValue::List(_) | FormValue::Object(_) => String::new(),
    }
}

fn form_value_to_f64(value: &FormValue) -> Option<f64> {
    match value {
        FormValue::Int(i) => Some(*i as f64),
        FormValue::Float(f) => Some(*f),
        FormValue::Text(s) => s.parse::<f64>().ok(),
        _ => None,
    }
}

fn form_value_to_string_list(value: &FormValue) -> Vec<String> {
    match value {
        FormValue::List(items) => items.iter().map(form_value_to_string).collect(),
        FormValue::Text(s) if !s.is_empty() => vec![s.clone()],
        _ => Vec::new(),
    }
}

fn parse_iso_date_key(s: &str) -> Option<(u32, u32, u32)> {
    let bytes = s.as_bytes();
    if bytes.len() != 10 || bytes[4] != b'-' || bytes[7] != b'-' {
        return None;
    }
    let y = s[0..4].parse::<u32>().ok()?;
    let m = s[5..7].parse::<u32>().ok()?;
    let d = s[8..10].parse::<u32>().ok()?;
    if !(1..=12).contains(&m) || !(1..=31).contains(&d) {
        return None;
    }
    Some((y, m, y * 10_000 + m * 100 + d))
}

fn format_files_hint(accept: &[String], max_bytes: Option<u64>, multiple: bool) -> String {
    let mut parts = Vec::new();
    if multiple {
        parts.push(String::from("Multiple files allowed"));
    }
    if !accept.is_empty() {
        parts.push(format!("Accept: {}", accept.join(", ")));
    }
    if let Some(limit) = max_bytes {
        parts.push(format!("Max {limit} bytes"));
    }
    if parts.is_empty() {
        String::from("Drop files here or browse")
    } else {
        parts.join(" · ")
    }
}
