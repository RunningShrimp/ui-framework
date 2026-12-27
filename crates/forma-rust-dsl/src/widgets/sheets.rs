//! 侧滑与底部抽屉面板(ADR-021 Wave 8B):`DrawerSide`、`Drawer`、`SheetDetent`、`BottomSheet`。

use forma_design::dlp::DefaultPack;
use forma_design::primitives::SurfaceRole;
use forma_kernel::{AxStates, BoxShadowSpec, ColorRole, Role, Stroke};

use crate::view::{Align, Direction, Element, Justify, Text, View};

/// 侧滑抽屉停靠边。
#[derive(Copy, Clone, Debug, Default, Eq, PartialEq, Hash)]
pub enum DrawerSide {
    /// 左侧滑出。
    Left,
    /// 右侧滑出。
    #[default]
    Right,
}

/// 侧滑抽屉面板(`Role::Dialog` + `AxStates::MODAL` + Scrim 遮罩)。
#[derive(Clone, Debug)]
pub struct Drawer {
    /// 无障碍名。
    pub name: String,
    /// 标题。
    pub title: String,
    /// 停靠边。
    pub side: DrawerSide,
    /// 抽屉宽度(dp)。
    pub width: f32,
    /// 可选关闭行动名。
    pub close_action: Option<String>,
    /// 主体内容。
    pub children: Vec<View>,
}

impl Drawer {
    /// 新建侧滑抽屉。
    #[must_use]
    pub fn new(name: impl Into<String>, title: impl Into<String>) -> Self {
        Self {
            name: name.into(),
            title: title.into(),
            side: DrawerSide::Right,
            width: 300.0,
            close_action: None,
            children: Vec::new(),
        }
    }

    /// 设置停靠边。
    #[must_use]
    pub fn side(mut self, side: DrawerSide) -> Self {
        self.side = side;
        self
    }

    /// 设置宽度(dp)。
    #[must_use]
    pub fn width(mut self, width: f32) -> Self {
        self.width = width.max(120.0);
        self
    }

    /// 设置关闭按钮行动名。
    #[must_use]
    pub fn close_action(mut self, action: impl Into<String>) -> Self {
        self.close_action = Some(action.into());
        self
    }

    /// 追加主体子视图。
    #[must_use]
    pub fn push(mut self, child: impl Into<View>) -> Self {
        self.children.push(child.into());
        self
    }

    /// 展开为 Scrim 遮罩 + 侧靠 `Role::Dialog` 抽屉面板。
    #[must_use]
    pub fn to_element(&self) -> Element {
        let tokens = DefaultPack.tokens();
        let mut header = Element::row(8.0)
            .align(Align::Center)
            .justify(Justify::SpaceBetween)
            .push(Text::title(self.title.clone()).color_role(ColorRole::Text));
        if let Some(ref close) = self.close_action {
            header = header.push(
                Element::new(Role::Button, format!("Close {}", self.title))
                    .padding_xy(8.0, 4.0)
                    .radii([6.0; 4])
                    .action(close.clone())
                    .push(Text::caption("×").color_role(ColorRole::TextMuted)),
            );
        }
        let mut panel = Element::new(Role::Dialog, self.name.clone())
            .direction(Direction::Column)
            .with_gap(10.0)
            .padding(16.0)
            .width(self.width)
            .border(Stroke {
                width: 1.0,
                color: tokens.colors.border,
            })
            .shadow(BoxShadowSpec {
                color: [0, 0, 0, 56],
                blur: 24.0,
                spread: 0.0,
                offset: (0.0, 8.0),
            })
            .states(AxStates::MODAL)
            .surface(SurfaceRole::Elevated)
            .push(header);
        for child in &self.children {
            panel = panel.push(child.clone());
        }
        let justify = match self.side {
            DrawerSide::Left => Justify::Start,
            DrawerSide::Right => Justify::End,
        };
        Element::new(Role::Generic, format!("{} Scrim", self.name))
            .direction(Direction::Row)
            .justify(justify)
            .align(Align::Stretch)
            .surface(SurfaceRole::Scrim)
            .push(panel)
    }
}

impl From<Drawer> for View {
    fn from(value: Drawer) -> Self {
        View::Element(value.to_element())
    }
}

/// 底部抽屉吸附档位。
#[derive(Copy, Clone, Debug, Default, Eq, PartialEq, Hash)]
pub enum SheetDetent {
    /// 预览高度。
    Peek,
    /// 半屏高度。
    #[default]
    Half,
    /// 全屏高度。
    Full,
}

/// 底部抽屉面板(`BottomSheet`: 拖拽指示胶囊 + 三档高度吸附 + 关闭按钮)。
#[derive(Clone, Debug)]
pub struct BottomSheet {
    /// 无障碍名。
    pub name: String,
    /// 标题。
    pub title: String,
    /// 高度档位。
    pub detent: SheetDetent,
    /// 是否声明 `AxStates::MODAL`。
    pub modal: bool,
    /// 可选关闭行动名。
    pub close_action: Option<String>,
    /// 主体内容。
    pub children: Vec<View>,
}

impl BottomSheet {
    /// 新建底部抽屉。
    #[must_use]
    pub fn new(name: impl Into<String>, title: impl Into<String>) -> Self {
        Self {
            name: name.into(),
            title: title.into(),
            detent: SheetDetent::Half,
            modal: true,
            close_action: None,
            children: Vec::new(),
        }
    }

    /// 设置高度档位。
    #[must_use]
    pub fn detent(mut self, detent: SheetDetent) -> Self {
        self.detent = detent;
        self
    }

    /// 设置是否模态。
    #[must_use]
    pub fn modal(mut self, modal: bool) -> Self {
        self.modal = modal;
        self
    }

    /// 设置关闭行动名。
    #[must_use]
    pub fn close_action(mut self, action: impl Into<String>) -> Self {
        self.close_action = Some(action.into());
        self
    }

    /// 追加主体子视图。
    #[must_use]
    pub fn push(mut self, child: impl Into<View>) -> Self {
        self.children.push(child.into());
        self
    }

    /// 展开为带拖拽手柄的底部 `Role::Dialog` 面板。
    #[must_use]
    pub fn to_element(&self) -> Element {
        let tokens = DefaultPack.tokens();
        let min_h = match self.detent {
            SheetDetent::Peek => 120.0,
            SheetDetent::Half => 220.0,
            SheetDetent::Full => 360.0,
        };
        let handle = Element::row(0.0).justify(Justify::Center).push(
            Element::new(Role::Generic, "Sheet Handle")
                .width(36.0)
                .height(4.0)
                .radii([2.0; 4])
                .fill_role(ColorRole::Border),
        );
        let mut header = Element::row(8.0)
            .align(Align::Center)
            .justify(Justify::SpaceBetween)
            .push(Text::title(self.title.clone()).color_role(ColorRole::Text));
        if let Some(ref close) = self.close_action {
            header = header.push(
                Element::new(Role::Button, format!("Close {}", self.title))
                    .padding_xy(8.0, 4.0)
                    .radii([6.0; 4])
                    .action(close.clone())
                    .push(Text::caption("×").color_role(ColorRole::TextMuted)),
            );
        }
        let mut sheet = Element::new(Role::Dialog, self.name.clone())
            .direction(Direction::Column)
            .with_gap(8.0)
            .padding(14.0)
            .height(min_h)
            .radii([16.0, 16.0, 0.0, 0.0])
            .border(Stroke {
                width: 1.0,
                color: tokens.colors.border,
            })
            .shadow(BoxShadowSpec {
                color: [0, 0, 0, 56],
                blur: 20.0,
                spread: 0.0,
                offset: (0.0, -4.0),
            })
            .states(if self.modal {
                AxStates::MODAL
            } else {
                AxStates::default()
            })
            .surface(SurfaceRole::Elevated)
            .push(handle)
            .push(header);
        for child in &self.children {
            sheet = sheet.push(child.clone());
        }
        sheet
    }
}

impl From<BottomSheet> for View {
    fn from(value: BottomSheet) -> Self {
        View::Element(value.to_element())
    }
}

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used, clippy::expect_used)]

    use super::*;
    use crate::mount::{mount, sync_semantics};
    use forma_layout::Size;
    use forma_runtime::FrameEngine;

    #[test]
    fn drawer_and_bottom_sheet_expose_modal_dialog_and_close_actions() {
        let view: View = Element::column(8.0)
            .push(
                Drawer::new("Inspector", "Details")
                    .side(DrawerSide::Left)
                    .width(280.0)
                    .close_action("drawer:close")
                    .push(Text::caption("Body")),
            )
            .push(
                BottomSheet::new("Filters", "Filter options")
                    .detent(SheetDetent::Peek)
                    .close_action("sheet:close")
                    .push(Text::caption("Sheet body")),
            )
            .into();
        let mut engine = FrameEngine::new(Size {
            width: 640.0,
            height: 600.0,
        });
        let mounted = mount(&mut engine, None, &view).unwrap();
        sync_semantics(&mut engine, &mounted.semantics).unwrap();
        let dialogs: Vec<_> = mounted
            .semantics
            .iter()
            .filter(|s| s.role == Role::Dialog && s.states.intersects(AxStates::MODAL))
            .collect();
        assert_eq!(dialogs.len(), 2);
        let names: Vec<&str> = mounted.actions.iter().map(|a| a.name.as_str()).collect();
        assert!(names.contains(&"drawer:close"));
        assert!(names.contains(&"sheet:close"));
    }
}
