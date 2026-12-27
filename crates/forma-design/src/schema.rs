//! Schema-first form descriptors and deterministic JSON Schema exporter (`SPEC-V2-04` §3.1.1).
//!
//! Lives in `forma-design` (L2, `no_std + alloc`, zero external dependencies).
//! A single [`FormSchema`] drives `AutoForm` rendering, sync/async validation,
//! AX error links, and canonical Draft 2020-12 JSON Schema export via [`export_json_schema`].

use alloc::{
    boxed::Box,
    collections::{BTreeMap, BTreeSet},
    format,
    string::String,
    sync::Arc,
    vec::Vec,
};
use core::fmt;
use forma_kernel::ActionIntent;

/// Form value subset isomorphic to `forma_kernel::PayloadValue` (`SPEC-V2-04` §3.1.1).
#[derive(Clone, Debug, PartialEq)]
pub enum FormValue {
    /// Absent / null value.
    Null,
    /// Boolean toggle value.
    Bool(bool),
    /// Signed 64-bit integer value.
    Int(i64),
    /// IEEE-754 floating-point value.
    Float(f64),
    /// UTF-8 string value.
    Text(String),
    /// Ordered list of nested values.
    List(Vec<FormValue>),
    /// Sorted map of field name to value.
    Object(BTreeMap<String, FormValue>),
}

/// Visual presentation style for a boolean field (`SPEC-V2-04` §3.1.1).
#[derive(Copy, Clone, Debug, Eq, PartialEq, Hash)]
pub enum BoolWidgetStyle {
    /// Classic checkbox toggle.
    Checkbox,
    /// Sliding on/off switch.
    Switch,
}

/// Single selectable option for [`FieldKind::Select`] (`SPEC-V2-04` §3.1.1).
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct SelectOption {
    /// Stable wire value emitted on selection.
    pub value: String,
    /// User-visible label.
    pub label: String,
    /// When `true`, the option is shown but cannot be selected.
    pub disabled: bool,
}

/// Safe linear, zero-regex text format classes (`SPEC-V2-04` §3.1.1).
#[derive(Copy, Clone, Debug, Eq, PartialEq, Hash)]
pub enum TextFormat {
    /// Basic email address (`local@domain.tld`).
    Email,
    /// HTTP or HTTPS URL with non-empty host.
    Url,
    /// Lowercase ASCII alphanumeric hyphenated slug (`[a-z0-9-]`).
    Slug,
    /// Non-empty ASCII digit string (`[0-9]+`).
    DigitsOnly,
    /// Gregorian calendar date (`YYYY-MM-DD`).
    IsoDate,
}

/// Linear, zero-regex validator for [`TextFormat`] (`SPEC-V2-04` §3.1.1).
#[must_use]
pub fn validate_text_format(format: TextFormat, value: &str) -> bool {
    match format {
        TextFormat::Email => validate_email(value),
        TextFormat::Url => validate_url(value),
        TextFormat::Slug => validate_slug(value),
        TextFormat::DigitsOnly => !value.is_empty() && value.bytes().all(|b| b.is_ascii_digit()),
        TextFormat::IsoDate => validate_iso_date(value),
    }
}

fn validate_email(value: &str) -> bool {
    let Some((local, domain)) = value.split_once('@') else {
        return false;
    };
    if local.is_empty() || domain.is_empty() || domain.contains('@') {
        return false;
    }
    if local.bytes().any(|b| b.is_ascii_whitespace())
        || domain.bytes().any(|b| b.is_ascii_whitespace())
    {
        return false;
    }
    if domain.starts_with('.') || domain.ends_with('.') || domain.contains("..") {
        return false;
    }
    domain.contains('.')
}

fn validate_url(value: &str) -> bool {
    let rest = if let Some(r) = value.strip_prefix("https://") {
        r
    } else if let Some(r) = value.strip_prefix("http://") {
        r
    } else {
        return false;
    };
    if rest.is_empty() || rest.bytes().any(|b| b.is_ascii_whitespace()) {
        return false;
    }
    let host_end = rest.find(['/', '?', '#']).unwrap_or(rest.len());
    let host = &rest[..host_end];
    !host.is_empty() && !host.starts_with('.') && !host.ends_with('.')
}

fn validate_slug(value: &str) -> bool {
    if value.is_empty() || value.starts_with('-') || value.ends_with('-') {
        return false;
    }
    let mut prev_dash = false;
    for b in value.bytes() {
        let is_dash = b == b'-';
        if is_dash && prev_dash {
            return false;
        }
        if !(b.is_ascii_lowercase() || b.is_ascii_digit() || is_dash) {
            return false;
        }
        prev_dash = is_dash;
    }
    true
}

fn parse_ascii_digits(bytes: &[u8]) -> Option<u32> {
    let mut acc: u32 = 0;
    for &b in bytes {
        if !b.is_ascii_digit() {
            return None;
        }
        acc = acc.checked_mul(10)?.checked_add(u32::from(b - b'0'))?;
    }
    Some(acc)
}

fn is_leap_year(year: u32) -> bool {
    (year.is_multiple_of(4) && !year.is_multiple_of(100)) || year.is_multiple_of(400)
}

fn validate_iso_date(value: &str) -> bool {
    let bytes = value.as_bytes();
    if bytes.len() != 10 || bytes[4] != b'-' || bytes[7] != b'-' {
        return false;
    }
    let (Some(year), Some(month), Some(day)) = (
        parse_ascii_digits(&bytes[0..4]),
        parse_ascii_digits(&bytes[5..7]),
        parse_ascii_digits(&bytes[8..10]),
    ) else {
        return false;
    };
    let max_day = match month {
        1 | 3 | 5 | 7 | 8 | 10 | 12 => 31,
        4 | 6 | 9 | 11 => 30,
        2 if is_leap_year(year) => 29,
        2 => 28,
        _ => return false,
    };
    day >= 1 && day <= max_day
}

/// Custom pure validation predicate type (`(field_value, root_value) -> is_valid`).
pub type SyncCheckFn = Arc<dyn Fn(&FormValue, &FormValue) -> bool + Send + Sync>;

/// Declarative synchronous validation rules (`SPEC-V2-04` §3.1.1).
///
/// Implements [`PartialEq`] manually comparing `code` for [`SyncRule::Custom`],
/// and [`fmt::Debug`] printing `"<closure>"` for the predicate.
#[derive(Clone)]
pub enum SyncRule {
    /// Field must be present and non-empty.
    Required,
    /// Minimum length (chars for text, items for list/object).
    MinLen(usize),
    /// Maximum length (chars for text, items for list/object).
    MaxLen(usize),
    /// Inclusive lower numeric bound.
    Min(f64),
    /// Inclusive upper numeric bound.
    Max(f64),
    /// Built-in linear text format check.
    Format(TextFormat),
    /// Allowed discrete string values.
    OneOf(Vec<String>),
    /// Cross-field equality rule referencing another field path in the same form.
    MatchesField {
        /// Sibling field path to match against.
        other: String,
        /// Validation error message when values differ.
        message: String,
    },
    /// Custom pure predicate (skipped during JSON Schema export).
    Custom {
        /// Stable diagnostic identifier used for equality and debug output.
        code: &'static str,
        /// Validation error message when predicate returns `false`.
        message: String,
        /// Pure validation predicate `(field_value, root_value) -> bool`.
        check: SyncCheckFn,
    },
}

impl PartialEq for SyncRule {
    fn eq(&self, other: &Self) -> bool {
        match (self, other) {
            (Self::Required, Self::Required) => true,
            (Self::MinLen(a), Self::MinLen(b)) => a == b,
            (Self::MaxLen(a), Self::MaxLen(b)) => a == b,
            (Self::Min(a), Self::Min(b)) => a == b,
            (Self::Max(a), Self::Max(b)) => a == b,
            (Self::Format(a), Self::Format(b)) => a == b,
            (Self::OneOf(a), Self::OneOf(b)) => a == b,
            (
                Self::MatchesField {
                    other: oa,
                    message: ma,
                },
                Self::MatchesField {
                    other: ob,
                    message: mb,
                },
            ) => oa == ob && ma == mb,
            (Self::Custom { code: ca, .. }, Self::Custom { code: cb, .. }) => ca == cb,
            _ => false,
        }
    }
}

impl fmt::Debug for SyncRule {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Required => f.write_str("Required"),
            Self::MinLen(n) => f.debug_tuple("MinLen").field(n).finish(),
            Self::MaxLen(n) => f.debug_tuple("MaxLen").field(n).finish(),
            Self::Min(n) => f.debug_tuple("Min").field(n).finish(),
            Self::Max(n) => f.debug_tuple("Max").field(n).finish(),
            Self::Format(fmt_kind) => f.debug_tuple("Format").field(fmt_kind).finish(),
            Self::OneOf(values) => f.debug_tuple("OneOf").field(values).finish(),
            Self::MatchesField { other, message } => f
                .debug_struct("MatchesField")
                .field("other", other)
                .field("message", message)
                .finish(),
            Self::Custom { code, message, .. } => f
                .debug_struct("Custom")
                .field("code", code)
                .field("message", message)
                .field("check", &"<closure>")
                .finish(),
        }
    }
}

/// Canonical field kind driving both `AutoForm` widget selection and JSON Schema export
/// (`SPEC-V2-04` §3.1.1 — all 13 variants).
#[derive(Clone, Debug, PartialEq)]
pub enum FieldKind {
    /// Single-line or multi-line text input.
    Text {
        /// Whether multiple lines are accepted.
        multiline: bool,
        /// Whether the value should be masked (`writeOnly` in JSON Schema).
        secret: bool,
        /// Optional placeholder hint.
        placeholder: Option<String>,
    },
    /// Email address input (`format: "email"`).
    Email,
    /// Numeric input with optional bounds and formatting hints.
    Number {
        /// Optional inclusive minimum.
        min: Option<f64>,
        /// Optional inclusive maximum.
        max: Option<f64>,
        /// Increment step.
        step: f64,
        /// Decimal precision digits.
        precision: u32,
        /// Optional leading unit prefix.
        prefix: Option<String>,
        /// Optional trailing unit suffix.
        suffix: Option<String>,
    },
    /// Dual-handle numeric range input.
    Range {
        /// Inclusive lower bound.
        min: f64,
        /// Inclusive upper bound.
        max: f64,
        /// Step increment.
        step: f64,
        /// Minimum gap between low and high handles.
        min_gap: f64,
    },
    /// Boolean toggle input.
    Bool {
        /// Presentation style (`Checkbox` or `Switch`).
        style: BoolWidgetStyle,
    },
    /// Single-choice select or searchable combobox.
    Select {
        /// Available options.
        options: Vec<SelectOption>,
        /// Whether filtering/search is enabled.
        searchable: bool,
    },
    /// Start/end ISO date range picker.
    DateRange,
    /// Fixed-length one-time passcode input.
    Otp {
        /// Number of numeric digits.
        digits: u8,
    },
    /// Discrete star/point rating control.
    Rating {
        /// Maximum rating value.
        max: u8,
    },
    /// Free-form string tag list input.
    Tags {
        /// Optional placeholder hint.
        placeholder: Option<String>,
    },
    /// File upload dropzone / selector.
    Files {
        /// Accepted MIME types or extensions.
        accept: Vec<String>,
        /// Optional maximum file size in bytes.
        max_bytes: Option<u64>,
        /// Whether multiple files are accepted.
        multiple: bool,
    },
    /// Nested object schema rendered as a grouped section.
    Nested(FormSchema),
    /// Repeatable array of a child field schema.
    Array {
        /// Schema describing each element.
        item: Box<FieldSchema>,
        /// Optional minimum number of items.
        min_items: Option<usize>,
        /// Optional maximum number of items.
        max_items: Option<usize>,
    },
}

/// Single field descriptor inside a [`FormSchema`] (`SPEC-V2-04` §3.1.1).
#[derive(Clone, Debug, PartialEq)]
pub struct FieldSchema {
    /// Dot/bracket field path (e.g. `"email"`, `"address.zip"`, `"members[].role"`).
    pub path: String,
    /// Mandatory non-empty accessible label (`EI-08`).
    pub label: String,
    /// Optional helper / description text.
    pub helper: Option<String>,
    /// Field widget kind and JSON Schema type mapping.
    pub kind: FieldKind,
    /// Default value populated on creation and `reset()`.
    pub default_value: FormValue,
    /// Synchronous validation rules.
    pub rules: Vec<SyncRule>,
    /// Optional async validator identifier resolved by `FormController`.
    pub async_check_id: Option<String>,
}

impl FieldSchema {
    /// Convenience constructor for a plain single-line text field.
    #[must_use]
    pub fn text(path: impl Into<String>, label: impl Into<String>) -> Self {
        Self {
            path: path.into(),
            label: label.into(),
            helper: None,
            kind: FieldKind::Text {
                multiline: false,
                secret: false,
                placeholder: None,
            },
            default_value: FormValue::Text(String::new()),
            rules: Vec::new(),
            async_check_id: None,
        }
    }
}

/// Pure cross-field validation predicate against the root object map.
pub type CrossFieldCheckFn = Arc<dyn Fn(&BTreeMap<String, FormValue>) -> bool + Send + Sync>;

/// Cross-field invariant evaluated against the full root [`FormValue::Object`]
/// (`SPEC-V2-04` §3.1.1).
///
/// Implements [`PartialEq`] comparing `code` and [`fmt::Debug`] printing `"<closure>"`.
#[derive(Clone)]
pub struct CrossFieldRule {
    /// Stable diagnostic identifier used for equality and debug output.
    pub code: &'static str,
    /// Field path where validation errors attach for AX and inline display.
    pub target_path: String,
    /// Validation error message when predicate returns `false`.
    pub message: String,
    /// Pure predicate over the full form value map.
    pub check: CrossFieldCheckFn,
}

impl PartialEq for CrossFieldRule {
    fn eq(&self, other: &Self) -> bool {
        self.code == other.code
    }
}

impl fmt::Debug for CrossFieldRule {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("CrossFieldRule")
            .field("code", &self.code)
            .field("target_path", &self.target_path)
            .field("message", &self.message)
            .field("check", &"<closure>")
            .finish()
    }
}

/// Top-level form schema driving UI, validation, AX, and MCP JSON Schema export
/// (`SPEC-V2-04` §3.1.1).
#[derive(Clone, Debug, PartialEq)]
pub struct FormSchema {
    /// Stable form identifier.
    pub id: String,
    /// Optional human-readable form title.
    pub title: Option<String>,
    /// Ordered list of field descriptors.
    pub fields: Vec<FieldSchema>,
    /// Cross-field invariants (skipped during JSON Schema export).
    pub cross_rules: Vec<CrossFieldRule>,
    /// Submit intent (`ActionIntent::Destructive` enforces EI-07 confirmation).
    pub submit_intent: ActionIntent,
    /// Label for the submit action.
    pub submit_label: String,
    /// Optional exact confirmation phrase required for EI-07 destructive submit.
    pub require_confirm_phrase: Option<String>,
}

/// Exports a [`FormSchema`] to a deterministic Draft 2020-12 JSON Schema subset.
///
/// Object keys are emitted in canonical sorted `BTreeMap` order.
/// [`SyncRule::Custom`] and [`CrossFieldRule`] closures are skipped because they
/// cannot be serialized portably.
#[must_use]
pub fn export_json_schema(schema: &FormSchema) -> String {
    let mut root = BTreeMap::new();
    root.insert(
        "$schema",
        json_string("https://json-schema.org/draft/2020-12/schema"),
    );
    if let Some(title) = &schema.title {
        root.insert("title", json_string(title));
    }
    insert_object_fields(schema, &mut root);
    encode_object_static(&root)
}

fn insert_object_fields(schema: &FormSchema, obj: &mut BTreeMap<&'static str, String>) {
    obj.insert("type", json_string("object"));

    let mut properties = BTreeMap::new();
    let mut required = BTreeSet::new();

    for field in &schema.fields {
        properties.insert(field.path.as_str(), field_to_json_schema(field));
        if field.rules.iter().any(|r| matches!(r, SyncRule::Required)) {
            required.insert(field.path.as_str());
        }
    }

    obj.insert("properties", encode_object_str(&properties));
    if !required.is_empty() {
        let items: Vec<String> = required.into_iter().map(json_string).collect();
        obj.insert("required", encode_array(&items));
    }
}

fn field_to_json_schema(field: &FieldSchema) -> String {
    let mut obj = BTreeMap::new();
    let is_array_kind = matches!(
        field.kind,
        FieldKind::Array { .. } | FieldKind::Tags { .. } | FieldKind::Files { multiple: true, .. }
    );

    if let Some(helper) = &field.helper {
        obj.insert("description", json_string(helper));
    }

    match &field.kind {
        FieldKind::Text {
            multiline,
            secret,
            placeholder: _,
        } => {
            obj.insert("type", json_string("string"));
            if *multiline {
                obj.insert("x-forma-multiline", String::from("true"));
            }
            if *secret {
                obj.insert("writeOnly", String::from("true"));
            }
        }
        FieldKind::Email => {
            obj.insert("type", json_string("string"));
            obj.insert("format", json_string("email"));
        }
        FieldKind::Number {
            min,
            max,
            step: _,
            precision: _,
            prefix: _,
            suffix: _,
        } => {
            obj.insert("type", json_string("number"));
            if let Some(min_val) = min {
                obj.insert("minimum", format_json_number(*min_val));
            }
            if let Some(max_val) = max {
                obj.insert("maximum", format_json_number(*max_val));
            }
        }
        FieldKind::Range { min, max, .. } => {
            obj.insert("type", json_string("object"));
            let mut bound = BTreeMap::new();
            bound.insert("type", json_string("number"));
            bound.insert("minimum", format_json_number(*min));
            bound.insert("maximum", format_json_number(*max));
            let bound_json = encode_object_static(&bound);

            let mut props = BTreeMap::new();
            props.insert("high", bound_json.clone());
            props.insert("low", bound_json);
            obj.insert("properties", encode_object_str(&props));
            obj.insert(
                "required",
                encode_array(&[json_string("high"), json_string("low")]),
            );
        }
        FieldKind::Bool { .. } => {
            obj.insert("type", json_string("boolean"));
        }
        FieldKind::Select { options, .. } => {
            obj.insert("type", json_string("string"));
            let values: Vec<String> = options
                .iter()
                .filter(|opt| !opt.disabled)
                .map(|opt| json_string(&opt.value))
                .collect();
            if !values.is_empty() {
                obj.insert("enum", encode_array(&values));
            }
        }
        FieldKind::DateRange => {
            obj.insert("type", json_string("object"));
            let mut date_prop = BTreeMap::new();
            date_prop.insert("type", json_string("string"));
            date_prop.insert("format", json_string("date"));
            let date_json = encode_object_static(&date_prop);

            let mut props = BTreeMap::new();
            props.insert("end", date_json.clone());
            props.insert("start", date_json);
            obj.insert("properties", encode_object_str(&props));
            obj.insert(
                "required",
                encode_array(&[json_string("end"), json_string("start")]),
            );
        }
        FieldKind::Otp { digits } => {
            let digits_str = format!("{digits}");
            obj.insert("type", json_string("string"));
            obj.insert("minLength", digits_str.clone());
            obj.insert("maxLength", digits_str);
            obj.insert("pattern", json_string("^[0-9]+$"));
        }
        FieldKind::Rating { max } => {
            obj.insert("type", json_string("integer"));
            obj.insert("minimum", String::from("0"));
            obj.insert("maximum", format!("{max}"));
        }
        FieldKind::Tags { .. } => {
            obj.insert("type", json_string("array"));
            obj.insert("items", String::from("{\"type\":\"string\"}"));
        }
        FieldKind::Files {
            accept,
            max_bytes,
            multiple,
        } => {
            if *multiple {
                obj.insert("type", json_string("array"));
                obj.insert(
                    "items",
                    String::from("{\"format\":\"binary\",\"type\":\"string\"}"),
                );
            } else {
                obj.insert("type", json_string("string"));
                obj.insert("format", json_string("binary"));
            }
            if !accept.is_empty() {
                let items: Vec<String> = accept.iter().map(|s| json_string(s)).collect();
                obj.insert("x-forma-accept", encode_array(&items));
            }
            if let Some(limit) = max_bytes {
                obj.insert("x-forma-max-bytes", format!("{limit}"));
            }
        }
        FieldKind::Nested(sub_schema) => {
            if let Some(title) = &sub_schema.title {
                obj.insert("title", json_string(title));
            }
            insert_object_fields(sub_schema, &mut obj);
            return encode_object_static(&obj);
        }
        FieldKind::Array {
            item,
            min_items,
            max_items,
        } => {
            obj.insert("type", json_string("array"));
            obj.insert("items", field_to_json_schema(item));
            if let Some(min_n) = min_items {
                obj.insert("minItems", format!("{min_n}"));
            }
            if let Some(max_n) = max_items {
                obj.insert("maxItems", format!("{max_n}"));
            }
        }
    }

    for rule in &field.rules {
        match rule {
            SyncRule::Required | SyncRule::Custom { .. } => {}
            SyncRule::MinLen(n) => {
                let key = if is_array_kind {
                    "minItems"
                } else {
                    "minLength"
                };
                obj.insert(key, format!("{n}"));
            }
            SyncRule::MaxLen(n) => {
                let key = if is_array_kind {
                    "maxItems"
                } else {
                    "maxLength"
                };
                obj.insert(key, format!("{n}"));
            }
            SyncRule::Min(n) => {
                obj.insert("minimum", format_json_number(*n));
            }
            SyncRule::Max(n) => {
                obj.insert("maximum", format_json_number(*n));
            }
            SyncRule::Format(fmt_kind) => match fmt_kind {
                TextFormat::Email => {
                    obj.insert("format", json_string("email"));
                }
                TextFormat::Url => {
                    obj.insert("format", json_string("uri"));
                }
                TextFormat::IsoDate => {
                    obj.insert("format", json_string("date"));
                }
                TextFormat::Slug => {
                    obj.insert("pattern", json_string("^[a-z0-9]+(?:-[a-z0-9]+)*$"));
                }
                TextFormat::DigitsOnly => {
                    obj.insert("pattern", json_string("^[0-9]+$"));
                }
            },
            SyncRule::OneOf(values) => {
                let items: Vec<String> = values.iter().map(|s| json_string(s)).collect();
                obj.insert("enum", encode_array(&items));
            }
            SyncRule::MatchesField { other, message } => {
                let mut rule_obj = BTreeMap::new();
                rule_obj.insert("kind", json_string("matches_field"));
                rule_obj.insert("message", json_string(message));
                rule_obj.insert("other", json_string(other));
                obj.insert("x-forma-rule", encode_object_static(&rule_obj));
            }
        }
    }

    encode_object_static(&obj)
}

fn format_json_number(n: f64) -> String {
    if !n.is_finite() {
        return String::from("null");
    }
    // Avoid `f64::fract` (std-only) so `no_std` builds stay self-contained.
    if (-9_223_372_036_854_775_808.0..9_223_372_036_854_775_808.0).contains(&n) {
        let truncated = n as i64;
        if (truncated as f64) == n {
            return format!("{truncated}");
        }
    }
    format!("{n}")
}

fn json_string(s: &str) -> String {
    let mut out = String::with_capacity(s.len() + 2);
    out.push('"');
    for ch in s.chars() {
        match ch {
            '"' => out.push_str("\\\""),
            '\\' => out.push_str("\\\\"),
            '\u{08}' => out.push_str("\\b"),
            '\u{0C}' => out.push_str("\\f"),
            '\n' => out.push_str("\\n"),
            '\r' => out.push_str("\\r"),
            '\t' => out.push_str("\\t"),
            c if (c as u32) < 0x20 => {
                out.push_str(&format!("\\u{:04x}", c as u32));
            }
            c => out.push(c),
        }
    }
    out.push('"');
    out
}

fn encode_array(items: &[String]) -> String {
    let mut out = String::from("[");
    for (idx, item) in items.iter().enumerate() {
        if idx > 0 {
            out.push(',');
        }
        out.push_str(item);
    }
    out.push(']');
    out
}

fn encode_object_static(map: &BTreeMap<&'static str, String>) -> String {
    let mut out = String::from("{");
    for (idx, (k, v)) in map.iter().enumerate() {
        if idx > 0 {
            out.push(',');
        }
        out.push_str(&json_string(k));
        out.push(':');
        out.push_str(v);
    }
    out.push('}');
    out
}

fn encode_object_str(map: &BTreeMap<&str, String>) -> String {
    let mut out = String::from("{");
    for (idx, (k, v)) in map.iter().enumerate() {
        if idx > 0 {
            out.push(',');
        }
        out.push_str(&json_string(k));
        out.push(':');
        out.push_str(v);
    }
    out.push('}');
    out
}

#[cfg(test)]
#[allow(clippy::unwrap_used, clippy::expect_used)]
mod tests {
    use super::*;
    use alloc::{boxed::Box, string::String, sync::Arc};

    #[test]
    fn export_json_schema_is_deterministic_sorted_and_skips_custom_and_cross_rules() {
        let schema = FormSchema {
            id: "user".into(),
            title: Some("User".into()),
            fields: alloc::vec![
                FieldSchema {
                    path: "email".into(),
                    label: "Email".into(),
                    helper: None,
                    kind: FieldKind::Email,
                    default_value: FormValue::Text(String::new()),
                    rules: alloc::vec![
                        SyncRule::Required,
                        SyncRule::Format(TextFormat::Email),
                        SyncRule::Custom {
                            code: "no_disposable",
                            message: "blocked".into(),
                            check: Arc::new(|_, _| true),
                        },
                    ],
                    async_check_id: None,
                },
                FieldSchema {
                    path: "age".into(),
                    label: "Age".into(),
                    helper: None,
                    kind: FieldKind::Number {
                        min: Some(0.0),
                        max: Some(120.0),
                        step: 1.0,
                        precision: 0,
                        prefix: None,
                        suffix: None,
                    },
                    default_value: FormValue::Int(18),
                    rules: alloc::vec![SyncRule::Min(0.0), SyncRule::Max(120.0)],
                    async_check_id: None,
                },
                FieldSchema {
                    path: "tags".into(),
                    label: "Tags".into(),
                    helper: None,
                    kind: FieldKind::Array {
                        item: Box::new(FieldSchema::text("tag", "Tag")),
                        min_items: Some(1),
                        max_items: Some(5),
                    },
                    default_value: FormValue::List(alloc::vec![]),
                    rules: alloc::vec![],
                    async_check_id: None,
                },
            ],
            cross_rules: alloc::vec![CrossFieldRule {
                code: "dummy_cross",
                target_path: "email".into(),
                message: "msg".into(),
                check: Arc::new(|_| true),
            }],
            submit_intent: forma_kernel::ActionIntent::Primary,
            submit_label: "Save".into(),
            require_confirm_phrase: None,
        };
        let a = export_json_schema(&schema);
        let b = export_json_schema(&schema);
        assert_eq!(a, b);
        assert!(a.contains("\"type\":\"object\""));
        assert!(a.contains("\"format\":\"email\""));
        assert!(a.contains("\"minimum\":0"));
        assert!(a.contains("\"maximum\":120"));
        assert!(a.contains("\"items\":{\"type\":\"string\"}"));
        assert!(a.contains("\"minItems\":1"));
        assert!(a.contains("\"required\":[\"email\"]"));
        assert!(!a.contains("no_disposable"));
        assert!(!a.contains("dummy_cross"));
        // Keys must appear sorted alphabetically: "age" before "email" before "tags".
        assert!(a.find("\"age\"").unwrap() < a.find("\"email\"").unwrap());
        assert!(a.find("\"email\"").unwrap() < a.find("\"tags\"").unwrap());
    }

    #[test]
    fn text_format_linear_validators_match_expected_inputs() {
        assert!(validate_text_format(TextFormat::Email, "a@b.co"));
        assert!(!validate_text_format(TextFormat::Email, "bad"));
        assert!(!validate_text_format(TextFormat::Email, "a@b..co"));
        assert!(!validate_text_format(TextFormat::Email, "a b@c.d"));
        assert!(validate_text_format(TextFormat::Url, "https://example.com"));
        assert!(validate_text_format(
            TextFormat::Url,
            "http://localhost:8080/x"
        ));
        assert!(!validate_text_format(TextFormat::Url, "ftp://example.com"));
        assert!(!validate_text_format(TextFormat::Url, "https://"));
        assert!(validate_text_format(TextFormat::Slug, "acme-prod-1"));
        assert!(!validate_text_format(TextFormat::Slug, "Acme_Prod"));
        assert!(!validate_text_format(TextFormat::Slug, "-leading"));
        assert!(!validate_text_format(TextFormat::Slug, "double--dash"));
        assert!(validate_text_format(TextFormat::DigitsOnly, "123456"));
        assert!(!validate_text_format(TextFormat::DigitsOnly, "12a"));
        assert!(!validate_text_format(TextFormat::DigitsOnly, ""));
        assert!(validate_text_format(TextFormat::IsoDate, "2026-12-27"));
        assert!(validate_text_format(TextFormat::IsoDate, "2024-02-29"));
        assert!(!validate_text_format(TextFormat::IsoDate, "2026-02-29"));
        assert!(!validate_text_format(TextFormat::IsoDate, "2026-13-40"));
    }

    #[test]
    fn all_13_field_kinds_export_and_escape_strings() {
        let nested = FormSchema {
            id: "addr".into(),
            title: Some("Address \"Line\"".into()),
            fields: alloc::vec![FieldSchema {
                path: "zip".into(),
                label: "Zip".into(),
                helper: Some("5 digits\nonly".into()),
                kind: FieldKind::Otp { digits: 5 },
                default_value: FormValue::Text(String::new()),
                rules: alloc::vec![SyncRule::Required, SyncRule::Format(TextFormat::DigitsOnly)],
                async_check_id: None,
            }],
            cross_rules: alloc::vec![],
            submit_intent: ActionIntent::Primary,
            submit_label: "OK".into(),
            require_confirm_phrase: None,
        };
        let schema = FormSchema {
            id: "all".into(),
            title: None,
            fields: alloc::vec![
                FieldSchema::text("bio", "Bio"),
                FieldSchema {
                    path: "email".into(),
                    label: "Email".into(),
                    helper: None,
                    kind: FieldKind::Email,
                    default_value: FormValue::Text(String::new()),
                    rules: alloc::vec![],
                    async_check_id: None,
                },
                FieldSchema {
                    path: "score".into(),
                    label: "Score".into(),
                    helper: None,
                    kind: FieldKind::Number {
                        min: Some(-0.0),
                        max: Some(9.5),
                        step: 0.5,
                        precision: 1,
                        prefix: None,
                        suffix: None,
                    },
                    default_value: FormValue::Float(0.0),
                    rules: alloc::vec![],
                    async_check_id: None,
                },
                FieldSchema {
                    path: "budget".into(),
                    label: "Budget".into(),
                    helper: None,
                    kind: FieldKind::Range {
                        min: 10.0,
                        max: 100.0,
                        step: 5.0,
                        min_gap: 10.0,
                    },
                    default_value: FormValue::Null,
                    rules: alloc::vec![],
                    async_check_id: None,
                },
                FieldSchema {
                    path: "agree".into(),
                    label: "Agree".into(),
                    helper: None,
                    kind: FieldKind::Bool {
                        style: BoolWidgetStyle::Switch,
                    },
                    default_value: FormValue::Bool(false),
                    rules: alloc::vec![],
                    async_check_id: None,
                },
                FieldSchema {
                    path: "plan".into(),
                    label: "Plan".into(),
                    helper: None,
                    kind: FieldKind::Select {
                        options: alloc::vec![
                            SelectOption {
                                value: "free".into(),
                                label: "Free".into(),
                                disabled: false,
                            },
                            SelectOption {
                                value: "legacy".into(),
                                label: "Legacy".into(),
                                disabled: true,
                            },
                        ],
                        searchable: true,
                    },
                    default_value: FormValue::Text("free".into()),
                    rules: alloc::vec![SyncRule::MatchesField {
                        other: "confirm_plan".into(),
                        message: "must match".into(),
                    }],
                    async_check_id: None,
                },
                FieldSchema {
                    path: "dates".into(),
                    label: "Dates".into(),
                    helper: None,
                    kind: FieldKind::DateRange,
                    default_value: FormValue::Null,
                    rules: alloc::vec![],
                    async_check_id: None,
                },
                FieldSchema {
                    path: "code".into(),
                    label: "Code".into(),
                    helper: None,
                    kind: FieldKind::Otp { digits: 6 },
                    default_value: FormValue::Text(String::new()),
                    rules: alloc::vec![],
                    async_check_id: None,
                },
                FieldSchema {
                    path: "stars".into(),
                    label: "Stars".into(),
                    helper: None,
                    kind: FieldKind::Rating { max: 5 },
                    default_value: FormValue::Int(0),
                    rules: alloc::vec![],
                    async_check_id: None,
                },
                FieldSchema {
                    path: "labels".into(),
                    label: "Labels".into(),
                    helper: None,
                    kind: FieldKind::Tags {
                        placeholder: Some("add".into()),
                    },
                    default_value: FormValue::List(alloc::vec![]),
                    rules: alloc::vec![SyncRule::MinLen(1)],
                    async_check_id: None,
                },
                FieldSchema {
                    path: "avatar".into(),
                    label: "Avatar".into(),
                    helper: None,
                    kind: FieldKind::Files {
                        accept: alloc::vec!["image/png".into()],
                        max_bytes: Some(1024),
                        multiple: false,
                    },
                    default_value: FormValue::Null,
                    rules: alloc::vec![],
                    async_check_id: None,
                },
                FieldSchema {
                    path: "address".into(),
                    label: "Address".into(),
                    helper: None,
                    kind: FieldKind::Nested(nested),
                    default_value: FormValue::Object(BTreeMap::new()),
                    rules: alloc::vec![],
                    async_check_id: None,
                },
                FieldSchema {
                    path: "items".into(),
                    label: "Items".into(),
                    helper: None,
                    kind: FieldKind::Array {
                        item: Box::new(FieldSchema::text("item", "Item")),
                        min_items: Some(0),
                        max_items: Some(10),
                    },
                    default_value: FormValue::List(alloc::vec![]),
                    rules: alloc::vec![],
                    async_check_id: None,
                },
            ],
            cross_rules: alloc::vec![],
            submit_intent: ActionIntent::Destructive,
            submit_label: "Delete".into(),
            require_confirm_phrase: Some("CONFIRM".into()),
        };

        let json = export_json_schema(&schema);
        assert!(json.contains("\"title\":\"Address \\\"Line\\\"\""));
        assert!(json.contains("\"description\":\"5 digits\\nonly\""));
        assert!(json.contains("\"minimum\":0"));
        assert!(json.contains("\"maximum\":9.5"));
        assert!(json.contains("\"enum\":[\"free\"]"));
        assert!(!json.contains("legacy"));
        assert!(json.contains("\"x-forma-rule\":{\"kind\":\"matches_field\",\"message\":\"must match\",\"other\":\"confirm_plan\"}"));
        assert!(json.contains("\"format\":\"date\""));
        assert!(json.contains("\"format\":\"binary\""));
        assert!(json.contains("\"x-forma-max-bytes\":1024"));
        assert!(json.contains("\"maxItems\":10"));
        assert!(json.contains("\"minItems\":1"));
    }

    #[test]
    fn custom_and_cross_field_rules_compare_by_code_and_debug_without_leaking_closures() {
        let r1 = SyncRule::Custom {
            code: "c1",
            message: "msg a".into(),
            check: Arc::new(|_, _| true),
        };
        let r2 = SyncRule::Custom {
            code: "c1",
            message: "msg b".into(),
            check: Arc::new(|_, _| false),
        };
        let r3 = SyncRule::Custom {
            code: "c2",
            message: "msg a".into(),
            check: Arc::new(|_, _| true),
        };
        assert_eq!(r1, r2);
        assert_ne!(r1, r3);
        assert!(format!("{r1:?}").contains("<closure>"));

        let x1 = CrossFieldRule {
            code: "x1",
            target_path: "a".into(),
            message: "m".into(),
            check: Arc::new(|_| true),
        };
        let x2 = CrossFieldRule {
            code: "x1",
            target_path: "b".into(),
            message: "n".into(),
            check: Arc::new(|_| false),
        };
        assert_eq!(x1, x2);
        assert!(format!("{x1:?}").contains("<closure>"));
    }

    #[test]
    fn nested_field_helper_emits_description_and_preserves_title() {
        let sub = FormSchema {
            id: "addr".into(),
            title: Some("Address".into()),
            fields: alloc::vec![FieldSchema::text("city", "City")],
            cross_rules: alloc::vec![],
            submit_intent: ActionIntent::Primary,
            submit_label: "OK".into(),
            require_confirm_phrase: None,
        };
        let root = FormSchema {
            id: "order".into(),
            title: Some("Order".into()),
            fields: alloc::vec![FieldSchema {
                path: "shipping".into(),
                label: "Shipping".into(),
                helper: Some("Shipping address".into()),
                kind: FieldKind::Nested(sub),
                default_value: FormValue::Object(BTreeMap::new()),
                rules: alloc::vec![],
                async_check_id: None,
            }],
            cross_rules: alloc::vec![],
            submit_intent: ActionIntent::Primary,
            submit_label: "Submit".into(),
            require_confirm_phrase: None,
        };

        let json = export_json_schema(&root);
        assert!(json.contains("\"description\":\"Shipping address\""));
        assert!(json.contains("\"title\":\"Address\""));
        assert!(json.contains("\"city\":{\"type\":\"string\"}"));
    }
}
