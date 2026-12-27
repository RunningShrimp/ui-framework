//! 布局容器控件:`SplitPane`、`Accordion`。

use forma_kernel::{AxStates, ColorRole, Role};

use crate::view::{Align, Direction, EdgeInsets, Element, Justify, Text, View};
use crate::widgets::display::Divider;

/// 可调整宽度的分栏容器(`SplitPane`: 支持水平/垂直分割、百分比比例与拖拽握把)。
#[derive(Clone, Debug)]
pub struct SplitPane {
    /// 无障碍名。
    pub name: String,
    /// 前导面板尺寸(dp; 未设置 `ratio` 时生效)。
    pub split_px: f32,
    /// 最小尺寸(dp)。
    pub min_px: f32,
    /// 最大尺寸(dp)。
    pub max_px: f32,
    /// 可选归一化分割比例(`0.1..=0.9`,设置后优先于 `split_px`)。
    pub ratio: Option<f32>,
    /// 是否垂直上下分割(`false` = 左右分栏)。
    pub vertical: bool,
    /// 可选分隔条拖拽/调整行动前缀(`"{prefix}:dec"` / `"{prefix}:inc"`)。
    pub handle_action: Option<String>,
    /// 前导面板内容。
    pub leading: View,
    /// 尾随面板内容。
    pub trailing: View,
}

impl SplitPane {
    /// 新建左右分栏。
    #[must_use]
    pub fn new(
        name: impl Into<String>,
        split_px: f32,
        leading: impl Into<View>,
        trailing: impl Into<View>,
    ) -> Self {
        Self {
            name: name.into(),
            split_px,
            min_px: 120.0,
            max_px: 640.0,
            ratio: None,
            vertical: false,
            handle_action: None,
            leading: leading.into(),
            trailing: trailing.into(),
        }
    }

    /// 设置归一化分割比例(自动夹取到 `0.1..=0.9`)。
    #[must_use]
    pub fn ratio(mut self, ratio: f32) -> Self {
        self.ratio = Some(ratio.clamp(0.1, 0.9));
        self
    }

    /// 切换水平(`false`)或垂直(`true`)分割方向。
    #[must_use]
    pub fn vertical(mut self, vertical: bool) -> Self {
        self.vertical = vertical;
        self
    }

    /// 绑定分隔条拖拽/调整行动前缀。
    #[must_use]
    pub fn handle_action(mut self, prefix: impl Into<String>) -> Self {
        self.handle_action = Some(prefix.into());
        self
    }

    /// 按约束调整分栏位置(px)。
    pub fn set_split(&mut self, px: f32) {
        self.split_px = px.clamp(self.min_px, self.max_px);
    }

    /// 按 `FrameEngine::DragSession` 位移增量调整分栏比例或像素宽度。
    pub fn apply_drag_delta(&mut self, delta: forma_layout::Point<f32>, total_extent: f32) {
        let axis = if self.vertical { delta.y } else { delta.x };
        if !axis.is_finite() {
            return;
        }
        if let Some(r) = self.ratio {
            if total_extent.is_finite() && total_extent > 0.0 {
                self.ratio = Some((r + axis / total_extent).clamp(0.1, 0.9));
            }
        } else {
            self.set_split(self.split_px + axis);
        }
    }

    /// 展开为「前导栏 + 可拖拽握把分隔条 + 尾随栏」容器。
    #[must_use]
    pub fn to_element(&self) -> Element {
        let mut grip = Element::new(Role::Generic, format!("{} Grip", self.name))
            .radii([999.0; 4])
            .fill_role(ColorRole::TextMuted);
        let mut sash = Element::new(Role::Button, format!("Resize {}", self.name))
            .align(Align::Center)
            .justify(Justify::Center)
            .fill_role(ColorRole::Border);
        if self.vertical {
            grip = grip.width(28.0).height(3.0);
            sash = sash.height(8.0).direction(Direction::Row);
        } else {
            grip = grip.width(3.0).height(28.0);
            sash = sash.width(8.0).direction(Direction::Column);
        }
        sash = sash.push(grip);
        if let Some(ref prefix) = self.handle_action {
            sash = sash.action(format!("{prefix}:drag"));
        }

        let mut leading = Element::new(Role::Generic, "").push(self.leading.clone());
        let mut trailing = Element::new(Role::Generic, "").push(self.trailing.clone());
        if let Some(r) = self.ratio {
            let clamped = r.clamp(0.1, 0.9);
            leading = leading.flex_grow(clamped);
            trailing = trailing.flex_grow(1.0 - clamped);
        } else {
            let clamped = self.split_px.clamp(self.min_px, self.max_px);
            if self.vertical {
                leading = leading.height(clamped);
            } else {
                leading = leading.width(clamped);
            }
            trailing = trailing.flex_grow(1.0);
        }

        let dir = if self.vertical {
            Direction::Column
        } else {
            Direction::Row
        };
        Element::new(Role::Generic, self.name.clone())
            .direction(dir)
            .push(leading)
            .push(sash)
            .push(trailing)
    }
}

impl From<SplitPane> for View {
    fn from(value: SplitPane) -> Self {
        View::Element(value.to_element())
    }
}

/// 可折叠手风琴面板(`Accordion`: 标题行带 `v`/`>` 指示器,展开时显示内容)。
#[derive(Clone, Debug)]
pub struct Accordion {
    /// 标题(同时作为头部按钮无障碍名)。
    pub title: String,
    /// 是否展开。
    pub expanded: bool,
    /// 头部点击行动名。
    pub action: Option<String>,
    /// 展开态子视图。
    pub children: Vec<View>,
}

impl Accordion {
    /// 新建手风琴面板。
    #[must_use]
    pub fn new(title: impl Into<String>, expanded: bool) -> Self {
        Self {
            title: title.into(),
            expanded,
            action: None,
            children: Vec::new(),
        }
    }

    /// 绑定头部展开/折叠行动名。
    #[must_use]
    pub fn action(mut self, action: impl Into<String>) -> Self {
        self.action = Some(action.into());
        self
    }

    /// 追加内容子视图(仅在 `expanded == true` 时显示)。
    #[must_use]
    pub fn push(mut self, child: impl Into<View>) -> Self {
        self.children.push(child.into());
        self
    }

    /// 展开为标题按钮 + 可选内容容器。
    #[must_use]
    pub fn to_element(&self) -> Element {
        let chevron = if self.expanded { "v" } else { ">" };
        let mut header = Element::new(Role::Button, self.title.clone())
            .direction(Direction::Row)
            .align(Align::Center)
            .with_gap(6.0)
            .padding_xy(12.0, 8.0)
            .fill_role(ColorRole::Surface)
            .states(if self.expanded {
                AxStates::EXPANDED
            } else {
                AxStates::default()
            })
            .push(Text::caption(chevron).color_role(ColorRole::TextMuted))
            .push(Text::new(self.title.clone()).color_role(ColorRole::Text));
        if let Some(ref action) = self.action {
            header = header.action(action.clone());
        }
        let mut root = Element::new(Role::Generic, format!("{} Accordion", self.title))
            .direction(Direction::Column)
            .radii([8.0; 4])
            .border_role(1.0, ColorRole::Border)
            .fill_role(ColorRole::Background)
            .clip()
            .push(header);
        if self.expanded {
            let mut body = Element::column(6.0).padding_insets(EdgeInsets::all(12.0));
            for child in &self.children {
                body = body.push(child.clone());
            }
            root = root.push(Divider::horizontal()).push(body);
        }
        root
    }
}

impl From<Accordion> for View {
    fn from(value: Accordion) -> Self {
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
    fn split_pane_clamps_ratio_and_supports_vertical_handle() {
        let h_split = SplitPane::new("MainSplit", 200.0, Text::new("Left"), Text::new("Right"))
            .ratio(0.99)
            .handle_action("split");
        assert_eq!(h_split.ratio, Some(0.9));
        let h_el = h_split.to_element();
        assert_eq!(h_el.direction, Direction::Row);

        let v_split = SplitPane::new("VertSplit", 180.0, Text::new("Top"), Text::new("Bottom"))
            .ratio(0.01)
            .vertical(true)
            .handle_action("vsplit");
        assert_eq!(v_split.ratio, Some(0.1));
        let v_el = v_split.to_element();
        assert_eq!(v_el.direction, Direction::Column);

        let mut engine = FrameEngine::new(Size {
            width: 640.0,
            height: 480.0,
        });
        let mounted = mount(&mut engine, None, &View::Element(h_el)).unwrap();
        sync_semantics(&mut engine, &mounted.semantics).unwrap();
        assert!(mounted.actions.iter().any(|a| a.name == "split:drag"));
        assert!(
            mounted
                .semantics
                .iter()
                .any(|s| s.name == "Resize MainSplit")
        );
    }

    #[test]
    fn slider_and_split_pane_drive_updates_from_drag_session() {
        use crate::mount::active_drag_for_action;
        use crate::widgets::Slider;
        use forma_kernel::{EventType, InputSource, ReactiveGraph};
        use forma_layout::Point;
        use forma_runtime::EngineInput;

        let mut slider = Slider::new("Volume", 0.5).width(200.0).action_prefix("vol");
        let mut split = SplitPane::new("Split", 200.0, Text::new("L"), Text::new("R"))
            .ratio(0.5)
            .handle_action("split");
        let view: View = Element::column(12.0)
            .push(slider.clone())
            .push(split.clone())
            .into();

        let mut engine = FrameEngine::new(Size {
            width: 640.0,
            height: 480.0,
        });
        let graph = ReactiveGraph::new();
        let mounted = mount(&mut engine, None, &view).unwrap();
        sync_semantics(&mut engine, &mounted.semantics).unwrap();
        engine.tick(&graph, mounted.root).unwrap();

        let drag_node = mounted
            .actions
            .iter()
            .find(|a| a.name == "vol:drag")
            .unwrap()
            .node;
        let rect = engine.world_rect(drag_node).unwrap();
        let start = Point {
            x: rect.x + rect.width * 0.5,
            y: rect.y + rect.height * 0.5,
        };
        let end = Point {
            x: start.x + 50.0,
            y: start.y,
        };
        engine
            .tick_with_inputs(
                &graph,
                mounted.root,
                &[
                    EngineInput {
                        event_type: EventType::PointerDown,
                        source: InputSource::Human,
                        at: start,
                        delta: 0.0,
                        key: None,
                        shift: false,
                    },
                    EngineInput {
                        event_type: EventType::PointerMove,
                        source: InputSource::Human,
                        at: end,
                        delta: 0.0,
                        key: None,
                        shift: false,
                    },
                ],
            )
            .unwrap();
        let delta = active_drag_for_action(&engine, &mounted, "vol:drag").unwrap();
        slider.apply_drag_delta(delta.x, 200.0);
        assert!((slider.ratio - 0.75).abs() < 0.01);

        split.apply_drag_delta(Point { x: 64.0, y: 0.0 }, 640.0);
        assert!((split.ratio.unwrap() - 0.6).abs() < 0.01);
    }
}
