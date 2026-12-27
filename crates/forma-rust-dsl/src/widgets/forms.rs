//! 复杂表单与区间输入控件(ADR-021 Wave 8B):
//! `FormField`、`NumberInput`、`OtpInput`、`Combobox`(另重导出 `DatePicker`、`RangeSlider`)。

use forma_design::dlp::DefaultPack;
use forma_design::primitives::SurfaceRole;
use forma_design::{ComboboxState, ControlKind, ControlVisualState, NumberInputState};
use forma_kernel::{AxStates, BoxShadowSpec, ColorRole, Role, Stroke};

use crate::view::{Align, Direction, Element, Justify, Text, View};

pub use super::pickers::{DatePicker, RangeSlider};

/// 表单字段包装器(统一标签、必填 `*` 指示、说明文本、错误提示及 `REQUIRED`/`INVALID` 状态)。
#[derive(Clone, Debug)]
pub struct FormField {
    /// 字段标签(同时作为无障碍名)。
    pub label: String,
    /// 是否必填(设置 `AxStates::REQUIRED`)。
    pub required: bool,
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
            required: false,
            helper: None,
            error: None,
            child: Box::new(child.into()),
        }
    }

    /// 设置必填标记(`AxStates::REQUIRED`)。
    #[must_use]
    pub fn required(mut self, required: bool) -> Self {
        self.required = required;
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

    /// 展开为带标签、状态位与提示文本的纵排字段容器。
    #[must_use]
    pub fn to_element(&self) -> Element {
        let mut states = AxStates::default();
        if self.required {
            states = states.union(AxStates::REQUIRED);
        }
        if self.error.is_some() {
            states = states.union(AxStates::INVALID);
        }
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
            .push((*self.child).clone());
        if let Some(ref err) = self.error {
            field = field.push(Text::caption(err.clone()).color_role(ColorRole::Danger));
        } else if let Some(ref help) = self.helper {
            field = field.push(Text::caption(help.clone()).color_role(ColorRole::TextMuted));
        }
        field
    }
}

impl From<FormField> for View {
    fn from(value: FormField) -> Self {
        View::Element(value.to_element())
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
        let tokens = DefaultPack.tokens();
        let prec = self.precision as usize;
        let formatted = format!(
            "{}{:.prec$}{}",
            self.prefix.as_deref().unwrap_or(""),
            self.value,
            self.suffix.as_deref().unwrap_or(""),
        );
        let step_btn = |sym: &str, label: String, suffix: &str| {
            let mut btn = Element::new(Role::Button, label)
                .width(28.0)
                .height(30.0)
                .align(Align::Center)
                .justify(Justify::Center)
                .radii([6.0; 4])
                .border(Stroke {
                    width: 1.0,
                    color: tokens.colors.border,
                })
                .fill_role(ColorRole::Surface)
                .states(if self.disabled {
                    AxStates::DISABLED
                } else {
                    AxStates::default()
                })
                .push(Text::caption(sym).color_role(ColorRole::Text));
            if !self.disabled
                && let Some(ref prefix) = self.action_prefix
            {
                btn = btn.action(format!("{prefix}:{suffix}"));
            }
            btn
        };
        let readout = Element::new(Role::TextInput, format!("{}: {formatted}", self.name))
            .direction(Direction::Row)
            .align(Align::Center)
            .justify(Justify::Center)
            .min_width(72.0)
            .height(30.0)
            .padding_xy(8.0, 2.0)
            .radii([6.0; 4])
            .border(Stroke {
                width: 1.0,
                color: tokens.colors.border,
            })
            .fill_role(ColorRole::Background)
            .states(if self.disabled {
                AxStates::DISABLED
            } else {
                AxStates::default()
            })
            .push(Text::new(formatted).color_role(ColorRole::Text));
        Element::new(Role::Generic, self.name.clone())
            .direction(Direction::Row)
            .align(Align::Center)
            .with_gap(6.0)
            .push(step_btn("−", format!("Decrease {}", self.name), "dec"))
            .push(readout)
            .push(step_btn("+", format!("Increase {}", self.name), "inc"))
    }
}

impl From<NumberInput> for View {
    fn from(value: NumberInput) -> Self {
        View::Element(value.to_element())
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
        let tokens = DefaultPack.tokens();
        let chars: Vec<char> = self.value.chars().collect();
        let mut row = Element::new(Role::TextInput, self.name.clone())
            .direction(Direction::Row)
            .align(Align::Center)
            .with_gap(6.0);
        for i in 0..self.digits {
            let ch = chars.get(i).map_or(String::from("•"), char::to_string);
            let filled = i < chars.len();
            let active = i == self.active_index;
            row = row.push(
                Element::new(Role::Generic, format!("{} digit {}", self.name, i + 1))
                    .key(format!("otp-{i}"))
                    .width(34.0)
                    .height(40.0)
                    .align(Align::Center)
                    .justify(Justify::Center)
                    .radii([8.0; 4])
                    .border(Stroke {
                        width: if active { 2.0 } else { 1.0 },
                        color: if active {
                            tokens.colors.focus_ring
                        } else {
                            tokens.colors.border
                        },
                    })
                    .fill_role(if active {
                        ColorRole::Surface
                    } else {
                        ColorRole::Background
                    })
                    .push(Text::new(ch).color_role(if filled {
                        ColorRole::Text
                    } else {
                        ColorRole::TextMuted
                    })),
            );
        }
        row
    }
}

impl From<OtpInput> for View {
    fn from(value: OtpInput) -> Self {
        View::Element(value.to_element())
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

    /// 展开为 `Role::ComboBox` 搜索框 + 过滤后下拉列表。
    #[must_use]
    pub fn to_element(&self) -> Element {
        let tokens = DefaultPack.tokens();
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
            .border(Stroke {
                width: 1.0,
                color: tokens.colors.border,
            })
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
                Text::caption(if self.open { "^" } else { "v" }).color_role(ColorRole::TextMuted),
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
                .border(Stroke {
                    width: 1.0,
                    color: tokens.colors.border,
                })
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

impl From<Combobox> for View {
    fn from(value: Combobox) -> Self {
        View::Element(value.to_element())
    }
}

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
    fn form_field_sets_required_and_invalid_ax_bits() {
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
