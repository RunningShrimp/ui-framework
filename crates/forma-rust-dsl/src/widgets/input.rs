//! 输入类控件:`Slider`、`SearchInput`、`ColorPicker`。

use forma_design::dlp::DefaultPack;
use forma_design::{
    ControlKind, ControlStyleDelegate, ControlVisualState, DefaultStyleDelegate, SliderState,
    tokens_to_resolved,
};
use forma_kernel::{ColorRole, Rect, Role, Stroke};

use crate::view::{Align, Direction, Element, Justify, Text, View};

/// 数值滑杆(`Role::Slider`,绑定 [`SliderState`])。
#[derive(Clone, Debug)]
pub struct Slider {
    /// 列表键。
    pub key: Option<String>,
    /// 无障碍名。
    pub name: String,
    /// 归一化进度 `[0.0, 1.0]`。
    pub ratio: f32,
    /// 宽度(dp)。
    pub width: f32,
    /// 禁用态。
    pub disabled: bool,
    /// 微调步进按钮行动前缀(`Some(p)` 时渲染 `-`/`+` 触发 `"{p}:dec"` / `"{p}:inc"`)。
    pub action_prefix: Option<String>,
}

impl Slider {
    /// 新建滑杆(从 [`SliderState`] 初始化)。
    #[must_use]
    pub fn from_state(name: impl Into<String>, state: &SliderState) -> Self {
        Self {
            key: None,
            name: name.into(),
            ratio: state.ratio() as f32,
            width: 160.0,
            disabled: false,
            action_prefix: None,
        }
    }

    /// 新建滑杆(指定归一化比例)。
    #[must_use]
    pub fn new(name: impl Into<String>, ratio: f32) -> Self {
        Self {
            key: None,
            name: name.into(),
            ratio: ratio.clamp(0.0, 1.0),
            width: 160.0,
            disabled: false,
            action_prefix: None,
        }
    }

    /// 设置宽度。
    #[must_use]
    pub fn width(mut self, width: f32) -> Self {
        self.width = width;
        self
    }

    /// 设置禁用态。
    #[must_use]
    pub fn disabled(mut self, disabled: bool) -> Self {
        self.disabled = disabled;
        self
    }

    /// 设置微调按钮行动前缀(渲染可点击 `-`/`+`,发射 `"{prefix}:dec"` / `"{prefix}:inc"`)。
    #[must_use]
    pub fn action_prefix(mut self, prefix: impl Into<String>) -> Self {
        self.action_prefix = Some(prefix.into());
        self
    }

    /// 展开为 `Role::Slider` 元素(设 `action_prefix` 时外包横排 `-` / 轨道 / `+` 控件)。
    #[must_use]
    pub fn to_element(&self) -> Element {
        let tokens = DefaultPack.tokens();
        let resolved = tokens_to_resolved(&tokens);
        let kind = ControlKind::Slider {
            ratio: self.ratio.clamp(0.0, 1.0),
        };
        let state = if self.disabled {
            ControlVisualState::disabled()
        } else {
            ControlVisualState::rest()
        };
        let delegate = DefaultStyleDelegate::default();
        let custom = delegate.paint_control(
            kind,
            state,
            &resolved,
            Rect {
                x: 0.0,
                y: 0.0,
                width: self.width,
                height: 24.0,
            },
        );
        let mut track = Element::new(Role::Slider, self.name.clone())
            .width(self.width)
            .height(24.0)
            .control_style(kind, state)
            .custom_paint(custom);
        if let Some(ref key) = self.key {
            track = track.key(key.clone());
        }
        if let Some(ref prefix) = self.action_prefix {
            let step_btn = |symbol: &str, label: String, suffix: &str| {
                Element::new(Role::Button, label)
                    .width(24.0)
                    .height(24.0)
                    .align(Align::Center)
                    .justify(Justify::Center)
                    .radii([6.0; 4])
                    .border(Stroke {
                        width: 1.0,
                        color: tokens.colors.border,
                    })
                    .fill_role(ColorRole::Surface)
                    .action(format!("{prefix}:{suffix}"))
                    .push(Text::caption(symbol).color_role(ColorRole::Text))
            };
            Element::row(6.0)
                .align(Align::Center)
                .push(step_btn("−", format!("Decrease {}", self.name), "dec"))
                .push(track)
                .push(step_btn("+", format!("Increase {}", self.name), "inc"))
        } else {
            track
        }
    }
}

impl From<Slider> for View {
    fn from(value: Slider) -> Self {
        View::Element(value.to_element())
    }
}

/// 搜索输入框(带边框与占位文本)。
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct SearchInput {
    /// 无障碍名。
    pub name: String,
    /// 当前查询文本。
    pub query: String,
    /// 占位提示。
    pub placeholder: String,
}

impl SearchInput {
    /// 新搜索框。
    #[must_use]
    pub fn new(name: impl Into<String>, query: impl Into<String>) -> Self {
        Self {
            name: name.into(),
            query: query.into(),
            placeholder: String::from("Search…"),
        }
    }

    /// 自定义占位文本。
    #[must_use]
    pub fn placeholder(mut self, text: impl Into<String>) -> Self {
        self.placeholder = text.into();
        self
    }

    /// 展开为带边框和占位文本的 `Role::TextInput` 容器。
    #[must_use]
    pub fn to_element(&self) -> Element {
        let tokens = DefaultPack.tokens();
        let display = if self.query.is_empty() {
            self.placeholder.clone()
        } else {
            self.query.clone()
        };
        let role = if self.query.is_empty() {
            ColorRole::TextMuted
        } else {
            ColorRole::Text
        };
        Element::new(Role::TextInput, self.name.clone())
            .direction(Direction::Row)
            .align(Align::Center)
            .padding(8.0)
            .width(220.0)
            .height(34.0)
            .radii([6.0; 4])
            .border(Stroke {
                width: 1.0,
                color: tokens.colors.border,
            })
            .control_style(
                ControlKind::TextInput {
                    focused: false,
                    has_value: !self.query.is_empty(),
                },
                ControlVisualState::rest(),
            )
            .push(Text::new(display).color_role(role))
    }
}

impl From<SearchInput> for View {
    fn from(value: SearchInput) -> Self {
        View::Element(value.to_element())
    }
}

/// 颜色选择器(色板预览块 + HEX 文本读数)。
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct ColorPicker {
    /// 无障碍名。
    pub name: String,
    /// 当前选中颜色。
    pub selected: [u8; 4],
    /// 预设色板。
    pub palette: Vec<[u8; 4]>,
}

impl ColorPicker {
    /// 新建颜色选择器。
    #[must_use]
    pub fn new(name: impl Into<String>, selected: [u8; 4], palette: Vec<[u8; 4]>) -> Self {
        Self {
            name: name.into(),
            selected,
            palette,
        }
    }

    /// 展开为色块行 + HEX 文本。
    #[must_use]
    pub fn to_element(&self) -> Element {
        let tokens = DefaultPack.tokens();
        let hex = format!(
            "#{:02X}{:02X}{:02X}",
            self.selected[0], self.selected[1], self.selected[2]
        );
        let mut swatches = Element::row(6.0);
        for (i, &rgba) in self.palette.iter().enumerate() {
            let active = rgba == self.selected;
            swatches = swatches.push(
                Element::new(Role::Button, format!("{} swatch {}", self.name, i + 1))
                    .width(24.0)
                    .height(24.0)
                    .radii([12.0; 4])
                    .fill(rgba)
                    .border(Stroke {
                        width: if active { 2.0 } else { 1.0 },
                        color: if active {
                            tokens.colors.focus_ring
                        } else {
                            tokens.colors.border
                        },
                    }),
            );
        }
        Element::new(Role::Generic, self.name.clone())
            .direction(Direction::Column)
            .with_gap(6.0)
            .push(swatches)
            .push(Text::caption(hex).color_role(ColorRole::TextMuted))
    }
}

impl From<ColorPicker> for View {
    fn from(value: ColorPicker) -> Self {
        View::Element(value.to_element())
    }
}
