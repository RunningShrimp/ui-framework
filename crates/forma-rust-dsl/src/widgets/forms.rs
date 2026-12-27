//! 复杂表单与区间输入控件(ADR-021 Wave 8B / `SPEC-V2-03`):
//! `FormField`、`NumberInput`、`OtpInput`、`Combobox`(另重导出 `DatePicker`、`RangeSlider`)。

use forma_design::primitives::SurfaceRole;
use forma_design::{ComboboxState, ControlKind, ControlVisualState, IconId, NumberInputState};
use forma_kernel::{AxRelation, AxStates, BoxShadowSpec, ColorRole, Role};

use crate::view::{Align, Direction, Element, Justify, Text, View};
use crate::widgets::Icon;
use crate::widgets::input::step_button;

pub use super::pickers::{DatePicker, RangeSlider};

fn field_key_slug(label: &str) -> String {
    let mut s = String::with_capacity(label.len());
    for ch in label.chars() {
        if ch.is_ascii_alphanumeric() {
            s.push(ch.to_ascii_lowercase());
        } else if !s.ends_with('-') && !s.is_empty() {
            s.push('-');
        }
    }
    let trimmed = s.trim_matches('-');
    if label.is_ascii() && !trimmed.is_empty() {
        return trimmed.to_owned();
    }
    // FNV-1a 64-bit deterministic hash avoids duplicate keys for distinct non-ASCII labels.
    let mut hash: u64 = 0xcbf2_9ce4_8422_2325;
    for &b in label.as_bytes() {
        hash ^= u64::from(b);
        hash = hash.wrapping_mul(0x0100_0000_01b3);
    }
    let prefix = if trimmed.is_empty() { "field" } else { trimmed };
    format!("{prefix}-{hash:016x}")
}

/// 表单字段包装器(统一标签、必填 `*`、说明/错误文本及键控 `AxRelation::DescribedBy`/`ErrorMessage`)。
#[derive(Clone, Debug)]
pub struct FormField {
    /// 字段标签(同时作为无障碍名)。
    pub label: String,
    /// 可选唯一关系键前缀(默认由 `label` 规范化生成)。
    pub field_key: Option<String>,
    /// 是否必填(设置 `AxStates::REQUIRED`)。
    pub required: bool,
    /// 是否处于异步校验在途状态(设置 `AxStates::BUSY`)。
    pub busy: bool,
    /// 可选帮助说明文本。
    pub helper: Option<String>,
    /// 可选错误消息(设置 `AxStates::INVALID`,使用 `ColorRole::Danger`)。
    pub error: Option<String>,
    /// 被包装的输入控件。
    pub child: Box<View>,
}

impl FormField {
    /// 新建表单字段包装器。
    #[must_use]
    pub fn new(label: impl Into<String>, child: impl Into<View>) -> Self {
        Self {
            label: label.into(),
            field_key: None,
            required: false,
            busy: false,
            helper: None,
            error: None,
            child: Box::new(child.into()),
        }
    }
    /// 设置唯一关系键前缀(用于 `AxRelation` 目标解析)。
    #[must_use]
    pub fn field_key(mut self, key: impl Into<String>) -> Self {
        self.field_key = Some(key.into());
        self
    }
    /// 设置必填标记(`AxStates::REQUIRED`)。
    #[must_use]
    pub fn required(mut self, required: bool) -> Self {
        self.required = required;
        self
    }
    /// 设置异步校验忙标记(`AxStates::BUSY`)。
    #[must_use]
    pub fn busy(mut self, busy: bool) -> Self {
        self.busy = busy;
        self
    }
    /// 设置帮助说明文本。
    #[must_use]
    pub fn helper(mut self, helper: impl Into<String>) -> Self {
        self.helper = Some(helper.into());
        self
    }
    /// 设置错误提示文本(非空时声明 `AxStates::INVALID`)。
    #[must_use]
    pub fn error(mut self, error: Option<impl Into<String>>) -> Self {
        self.error = error.map(Into::into).filter(|s| !s.is_empty());
        self
    }
    /// 展开为带标签、状态位、键控 `AxRelation` 与提示文本的纵排字段容器。
    #[must_use]
    pub fn to_element(&self) -> Element {
        let mut states = AxStates::default();
        if self.required {
            states = states.union(AxStates::REQUIRED);
        }
        if self.busy {
            states = states.union(AxStates::BUSY);
        }
        if self.error.is_some() {
            states = states.union(AxStates::INVALID);
        }
        let base_key = self
            .field_key
            .clone()
            .unwrap_or_else(|| field_key_slug(&self.label));
        let err_key = format!("{base_key}:error");
        let help_key = format!("{base_key}:helper");

        let mut child_view = (*self.child).clone();
        if self.error.is_some() || self.helper.is_some() || !states.is_empty() {
            let mut el = match child_view {
                View::Element(el) => el,
                View::Input(inp) => inp.to_element(),
                View::Button(b) => b.to_element(),
                View::Checkbox(c) => c.to_element(),
                View::Radio(r) => r.to_element(),
                other => {
                    child_view = other;
                    return self.build_field_root(states, child_view, &err_key, &help_key);
                }
            };
            if !states.is_empty() {
                let merged = el.states.union(states);
                el = el.states(merged);
            }
            if self.error.is_some() {
                el = el.ax_relation(AxRelation::ErrorMessage, &err_key);
            }
            if self.helper.is_some() {
                el = el.ax_relation(AxRelation::DescribedBy, &help_key);
            }
            child_view = View::Element(el);
        }
        self.build_field_root(states, child_view, &err_key, &help_key)
    }

    fn build_field_root(
        &self,
        states: AxStates,
        child_view: View,
        err_key: &str,
        help_key: &str,
    ) -> Element {
        let mut label_row = Element::row(4.0)
            .align(Align::Center)
            .push(Text::caption(self.label.clone()).color_role(ColorRole::Text));
        if self.required {
            label_row = label_row.push(Text::caption("*").color_role(ColorRole::Danger));
        }
        let mut field = Element::new(Role::Generic, self.label.clone())
            .direction(Direction::Column)
            .with_gap(4.0)
            .states(states)
            .push(label_row)
            .push(child_view);
        if let Some(ref help) = self.helper {
            field = field.push(
                Element::new(Role::Text, help.clone())
                    .key(help_key)
                    .push(Text::caption(help.clone()).color_role(ColorRole::TextMuted)),
            );
        }
        if let Some(ref err) = self.error {
            field = field.push(
                Element::new(Role::Text, err.clone())
                    .key(err_key)
                    .push(Text::caption(err.clone()).color_role(ColorRole::Danger)),
            );
        }
        field
    }
}

/// 数值步进输入控件(绑定 [`NumberInputState`],含 `-`/`+` 按钮与前后缀)。
#[derive(Clone, Debug)]
pub struct NumberInput {
    /// 无障碍名。
    pub name: String,
    /// 当前数值。
    pub value: f64,
    /// 小数精度位数。
    pub precision: u32,
    /// 可选前缀(如 `$`)。
    pub prefix: Option<String>,
    /// 可选后缀(如 `kg`/`%`)。
    pub suffix: Option<String>,
    /// 步进按钮行动前缀(`"{p}:dec"` / `"{p}:inc"`)。
    pub action_prefix: Option<String>,
    /// 是否禁用。
    pub disabled: bool,
}

impl NumberInput {
    /// 从 [`NumberInputState`] 构造数值输入框。
    #[must_use]
    pub fn from_state(name: impl Into<String>, state: &NumberInputState, precision: u32) -> Self {
        Self {
            name: name.into(),
            value: state.value(),
            precision,
            prefix: None,
            suffix: None,
            action_prefix: None,
            disabled: false,
        }
    }
    /// 设置前缀文本。
    #[must_use]
    pub fn prefix(mut self, prefix: impl Into<String>) -> Self {
        self.prefix = Some(prefix.into());
        self
    }
    /// 设置后缀文本。
    #[must_use]
    pub fn suffix(mut self, suffix: impl Into<String>) -> Self {
        self.suffix = Some(suffix.into());
        self
    }
    /// 设置 `-`/`+` 步进行动前缀。
    #[must_use]
    pub fn action_prefix(mut self, prefix: impl Into<String>) -> Self {
        self.action_prefix = Some(prefix.into());
        self
    }
    /// 设置禁用态。
    #[must_use]
    pub fn disabled(mut self, disabled: bool) -> Self {
        self.disabled = disabled;
        self
    }
    /// 展开为 `-` / 数值显示 / `+` 横排组合控件。
    #[must_use]
    pub fn to_element(&self) -> Element {
        let prec = self.precision as usize;
        let formatted = format!(
            "{}{:.prec$}{}",
            self.prefix.as_deref().unwrap_or(""),
            self.value,
            self.suffix.as_deref().unwrap_or("")
        );
        let st = if self.disabled {
            AxStates::DISABLED
        } else {
            AxStates::default()
        };
        let act = |suffix: &str| {
            (!self.disabled)
                .then_some(self.action_prefix.as_ref())
                .flatten()
                .map(|p| format!("{p}:{suffix}"))
        };
        let readout = Element::new(Role::TextInput, format!("{}: {formatted}", self.name))
            .direction(Direction::Row)
            .align(Align::Center)
            .justify(Justify::Center)
            .min_width(72.0)
            .height(30.0)
            .padding_xy(8.0, 2.0)
            .radii([6.0; 4])
            .border_role(1.0, ColorRole::Border)
            .fill_role(ColorRole::Background)
            .states(st)
            .push(Text::new(formatted).color_role(ColorRole::Text));
        Element::new(Role::Generic, self.name.clone())
            .direction(Direction::Row)
            .align(Align::Center)
            .with_gap(6.0)
            .push(step_button("−", format!("Decrease {}", self.name), 28.0, act("dec")).states(st))
            .push(readout)
            .push(step_button("+", format!("Increase {}", self.name), 28.0, act("inc")).states(st))
    }
}

/// 分格验证码 / PIN 输入展示(`OtpInput`: N 个独立数字格 + 激活高亮)。
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct OtpInput {
    /// 无障碍名。
    pub name: String,
    /// 当前输入字符。
    pub value: String,
    /// 总格数(默认 6)。
    pub digits: usize,
    /// 当前聚焦格下标。
    pub active_index: usize,
}

impl OtpInput {
    /// 新建分格验证码输入。
    #[must_use]
    pub fn new(name: impl Into<String>, value: impl Into<String>, digits: usize) -> Self {
        let value = value.into();
        let digits = digits.clamp(1, 12);
        let active_index = value.chars().count().min(digits.saturating_sub(1));
        Self {
            name: name.into(),
            value,
            digits,
            active_index,
        }
    }
    /// 设置当前聚焦格下标。
    #[must_use]
    pub fn active_index(mut self, idx: usize) -> Self {
        self.active_index = idx.min(self.digits.saturating_sub(1));
        self
    }
    /// 展开为 `Role::TextInput` 分格行。
    #[must_use]
    pub fn to_element(&self) -> Element {
        let chars: Vec<char> = self.value.chars().collect();
        let mut row = Element::new(Role::TextInput, self.name.clone())
            .direction(Direction::Row)
            .align(Align::Center)
            .with_gap(6.0);
        for i in 0..self.digits {
            let ch = chars.get(i).map_or(String::from("•"), char::to_string);
            let active = i == self.active_index;
            row = row.push(
                Element::new(Role::Generic, format!("{} digit {}", self.name, i + 1))
                    .key(format!("otp-{i}"))
                    .width(34.0)
                    .height(40.0)
                    .align(Align::Center)
                    .justify(Justify::Center)
                    .radii([8.0; 4])
                    .border_role(
                        if active { 2.0 } else { 1.0 },
                        if active {
                            ColorRole::FocusRing
                        } else {
                            ColorRole::Border
                        },
                    )
                    .fill_role(if active {
                        ColorRole::Surface
                    } else {
                        ColorRole::Background
                    })
                    .push(Text::new(ch).color_role(if i < chars.len() {
                        ColorRole::Text
                    } else {
                        ColorRole::TextMuted
                    })),
            );
        }
        row
    }
}

/// 可搜索下拉组合框(`Role::ComboBox` + `AxStates::HAS_POPUP`,绑定 [`ComboboxState`])。
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct Combobox {
    /// 无障碍名。
    pub name: String,
    /// 当前查询文本。
    pub query: String,
    /// 全部选项文本。
    pub options: Vec<String>,
    /// 过滤后的原始下标列表。
    pub filtered: Vec<usize>,
    /// 高亮在过滤列表中的位置。
    pub highlighted: usize,
    /// 下拉是否展开。
    pub open: bool,
    /// 选项点击行动前缀(`"{prefix}:{orig_idx}"`)。
    pub action_prefix: Option<String>,
    /// 展开/收起切换行动名。
    pub toggle_action: Option<String>,
}

impl Combobox {
    /// 从 [`ComboboxState`] 及完整选项列表构造组合框。
    #[must_use]
    pub fn from_state(
        name: impl Into<String>,
        options: impl IntoIterator<Item = impl Into<String>>,
        state: &ComboboxState,
    ) -> Self {
        Self {
            name: name.into(),
            query: state.query().to_owned(),
            options: options.into_iter().map(Into::into).collect(),
            filtered: state.filtered_indices(),
            highlighted: state.highlighted(),
            open: state.is_open(),
            action_prefix: None,
            toggle_action: None,
        }
    }
    /// 设置选项点击行动前缀。
    #[must_use]
    pub fn action_prefix(mut self, prefix: impl Into<String>) -> Self {
        self.action_prefix = Some(prefix.into());
        self
    }
    /// 设置展开切换按钮行动名。
    #[must_use]
    pub fn toggle_action(mut self, action: impl Into<String>) -> Self {
        self.toggle_action = Some(action.into());
        self
    }
    /// 展开为 `Role::ComboBox` 搜索框 + 过滤后下拉列表(`IconId::{ChevronUp, ChevronDown}`)。
    #[must_use]
    pub fn to_element(&self) -> Element {
        let mut states = AxStates::HAS_POPUP;
        if self.open {
            states = states.union(AxStates::EXPANDED);
        }
        let display = if self.query.is_empty() {
            String::from("Filter options…")
        } else {
            self.query.clone()
        };
        let mut trigger = Element::new(Role::Button, format!("{} {}", self.name, display))
            .direction(Direction::Row)
            .align(Align::Center)
            .justify(Justify::SpaceBetween)
            .padding_xy(10.0, 6.0)
            .min_width(180.0)
            .height(34.0)
            .radii([6.0; 4])
            .border_role(1.0, ColorRole::Border)
            .fill_role(ColorRole::Surface)
            .control_style(
                ControlKind::TextInput {
                    focused: self.open,
                    has_value: !self.query.is_empty(),
                },
                ControlVisualState::rest(),
            )
            .push(Text::caption(display).color_role(if self.query.is_empty() {
                ColorRole::TextMuted
            } else {
                ColorRole::Text
            }))
            .push(
                Icon::new(if self.open {
                    IconId::ChevronUp
                } else {
                    IconId::ChevronDown
                })
                .size(14.0)
                .color_role(ColorRole::TextMuted),
            );
        if let Some(ref toggle) = self.toggle_action {
            trigger = trigger.action(toggle.clone());
        }
        let mut root = Element::new(Role::ComboBox, self.name.clone())
            .direction(Direction::Column)
            .with_gap(4.0)
            .states(states)
            .push(trigger);
        if self.open {
            let mut popup = Element::new(Role::List, format!("{} matches", self.name))
                .direction(Direction::Column)
                .with_gap(2.0)
                .padding(4.0)
                .radii([8.0; 4])
                .border_role(1.0, ColorRole::Border)
                .shadow(BoxShadowSpec {
                    color: [0, 0, 0, 40],
                    blur: 12.0,
                    spread: 0.0,
                    offset: (0.0, 4.0),
                })
                .surface(SurfaceRole::Transient);
            if self.filtered.is_empty() {
                popup = popup.push(Text::caption("No matches").color_role(ColorRole::TextMuted));
            } else {
                for (pos, &orig_idx) in self.filtered.iter().enumerate() {
                    let label = self.options.get(orig_idx).cloned().unwrap_or_default();
                    let active = pos == self.highlighted;
                    let mut item = Element::new(Role::ListItem, label.clone())
                        .key(format!("cb-{orig_idx}"))
                        .padding_xy(8.0, 4.0)
                        .radii([4.0; 4])
                        .states(if active {
                            AxStates::SELECTED
                        } else {
                            AxStates::default()
                        })
                        .push(Text::caption(label).color_role(if active {
                            ColorRole::OnAccent
                        } else {
                            ColorRole::Text
                        }));
                    if active {
                        item = item.fill_role(ColorRole::Accent);
                    }
                    if let Some(ref prefix) = self.action_prefix {
                        item = item.action(format!("{prefix}:{orig_idx}"));
                    }
                    popup = popup.push(item);
                }
            }
            root = root.push(popup);
        }
        root
    }
}

impl_view_from!(FormField, NumberInput, OtpInput, Combobox);

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used, clippy::expect_used)]

    use super::*;
    use crate::mount::{mount, sync_semantics};
    use crate::view::Input;
    use forma_design::{DateRangeState, RangeSliderState};
    use forma_layout::Size;
    use forma_runtime::FrameEngine;

    #[test]
    fn form_field_sets_required_invalid_and_error_relation() {
        let field: View = FormField::new("Email", Input::new("Email", "bad"))
            .required(true)
            .error(Some("Invalid email format"))
            .into();
        let mut engine = FrameEngine::new(Size {
            width: 480.0,
            height: 200.0,
        });
        let mounted = mount(&mut engine, None, &field).unwrap();
        sync_semantics(&mut engine, &mounted.semantics).unwrap();
        let wrapper = mounted
            .semantics
            .iter()
            .find(|s| s.name == "Email" && s.role == Role::Generic)
            .unwrap();
        assert!(wrapper.states.intersects(AxStates::REQUIRED));
        assert!(wrapper.states.intersects(AxStates::INVALID));
        let input_node = mounted
            .semantics
            .iter()
            .find(|s| s.role == Role::TextInput)
            .unwrap()
            .node;
        assert!(
            engine
                .ax_relation(input_node, AxRelation::ErrorMessage)
                .is_some()
        );
    }

    #[test]
    fn form_field_non_ascii_labels_produce_distinct_relation_keys() {
        let view: View = Element::column(8.0)
            .push(FormField::new("用户名", Input::new("用户名", "")).helper("3-16 characters"))
            .push(FormField::new("密码", Input::new("密码", "x")).error(Some("Too short")))
            .into();
        let mut engine = FrameEngine::new(Size {
            width: 480.0,
            height: 240.0,
        });
        let mounted = mount(&mut engine, None, &view).unwrap();
        sync_semantics(&mut engine, &mounted.semantics).unwrap();
        let inputs: Vec<_> = mounted
            .semantics
            .iter()
            .filter(|s| s.role == Role::TextInput)
            .map(|s| s.node)
            .collect();
        assert_eq!(inputs.len(), 2);
        let desc = engine
            .ax_relation(inputs[0], AxRelation::DescribedBy)
            .expect("username helper relation");
        let err = engine
            .ax_relation(inputs[1], AxRelation::ErrorMessage)
            .expect("password error relation");
        assert_ne!(desc, err);
    }

    #[test]
    fn advanced_inputs_expose_combobox_grid_and_actions() {
        let num = NumberInputState::new(3.0, 1.0, 10.0, 1.0, 0);
        let mut cb = ComboboxState::new(vec!["US".into(), "DE".into(), "JP".into()]);
        cb.set_query("d");
        let mut dr = DateRangeState::new();
        dr.pick(20261205);
        dr.pick(20261210);
        let mut rs = RangeSliderState::new(0.0, 100.0, 10.0, 10.0);
        rs.set_low(20.0);
        rs.set_high(80.0);
        let view: View = Element::column(8.0)
            .push(NumberInput::from_state("Qty", &num, 0).action_prefix("qty"))
            .push(OtpInput::new("PIN", "42", 4))
            .push(Combobox::from_state("Country", ["US", "DE", "JP"], &cb).action_prefix("cb"))
            .push(DatePicker::new("Dates", 2026, 12, &dr).action_prefix("dp"))
            .push(RangeSlider::from_state("Price", &rs).action_prefix("rs"))
            .into();
        let mut engine = FrameEngine::new(Size {
            width: 600.0,
            height: 600.0,
        });
        let mounted = mount(&mut engine, None, &view).unwrap();
        sync_semantics(&mut engine, &mounted.semantics).unwrap();
        let cb_sem = mounted
            .semantics
            .iter()
            .find(|s| s.role == Role::ComboBox)
            .unwrap();
        assert!(cb_sem.states.intersects(AxStates::HAS_POPUP));
        assert!(cb_sem.states.intersects(AxStates::EXPANDED));
        let names: Vec<&str> = mounted.actions.iter().map(|a| a.name.as_str()).collect();
        for expected in ["qty:dec", "qty:inc", "cb:1", "dp:20261205", "rs:low_inc"] {
            assert!(names.contains(&expected), "missing {expected} in {names:?}");
        }
    }
}
