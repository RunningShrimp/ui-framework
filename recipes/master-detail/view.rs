//! View builder for the {{SLICE}} responsive master-detail recipe.

use forma_design::IconId;
use forma_design::environment::WindowSizeClass;
use forma_kernel::{ColorRole, Role};
use forma_rust_dsl::prelude::{
    Badge, BadgeTone, Button, Card, Direction, Element, Icon, SplitPane, Text, View,
};
use forma_rust_dsl::{Align, Justify};

use super::state::MasterDetailState;

/// Responsive master-detail view switching between [`SplitPane`] and a single-column stack.
#[derive(Clone, Debug)]
pub struct MasterDetailView {
    /// Accessible workspace title.
    pub title: String,
    /// Current master-detail selection state.
    pub state: MasterDetailState,
    /// Active window size class driving stack vs split layout.
    pub size_class: WindowSizeClass,
    /// Action prefix for item selection and compact back navigation.
    pub action_prefix: String,
}

impl MasterDetailView {
    /// Create a new master-detail view for the given window size class.
    #[must_use]
    pub fn new(
        title: impl Into<String>,
        state: MasterDetailState,
        size_class: WindowSizeClass,
    ) -> Self {
        Self {
            title: title.into(),
            state,
            size_class,
            action_prefix: String::from("master_detail"),
        }
    }

    /// Override the action prefix for list selection and back navigation.
    #[must_use]
    pub fn action_prefix(mut self, prefix: impl Into<String>) -> Self {
        self.action_prefix = prefix.into();
        self
    }

    /// Render either a stacked single-column view (`Compact`) or a horizontal `SplitPane`.
    #[must_use]
    pub fn to_element(&self) -> Element {
        let master = self.build_master_pane();
        let detail = self.build_detail_pane(MasterDetailState::is_stacked(self.size_class));

        if MasterDetailState::is_stacked(self.size_class) {
            let active_pane = if self.state.detail_open_compact {
                detail
            } else {
                master
            };
            Element::new(Role::Generic, &self.title)
                .direction(Direction::Column)
                .with_gap(8.0)
                .push(active_pane)
        } else {
            let ratio = (f32::from(self.state.split_ratio_pct) / 100.0).clamp(0.1, 0.9);
            SplitPane::new(&self.title, 280.0, master, detail)
                .ratio(ratio)
                .handle_action(format!("{}:split", self.action_prefix))
                .to_element()
        }
    }

    fn build_master_pane(&self) -> Element {
        let mut col = Element::new(Role::Generic, format!("{} List", self.title))
            .direction(Direction::Column)
            .with_gap(6.0);
        for (idx, item) in self.state.items.iter().enumerate() {
            let selected = self.state.selected == Some(idx);
            let row = Element::new(Role::Button, &item.title)
                .direction(Direction::Row)
                .align(Align::Center)
                .justify(Justify::SpaceBetween)
                .padding_xy(10.0, 8.0)
                .radii([8.0; 4])
                .fill_role(if selected {
                    ColorRole::Elevated
                } else {
                    ColorRole::Surface
                })
                .border_role(
                    1.0,
                    if selected {
                        ColorRole::Accent
                    } else {
                        ColorRole::Border
                    },
                )
                .action(format!("{}:select:{idx}", self.action_prefix))
                .push(
                    Element::column(2.0)
                        .flex_grow(1.0)
                        .push(Text::new(&item.title).color_role(ColorRole::Text))
                        .push(Text::caption(&item.summary).color_role(ColorRole::TextMuted)),
                )
                .push(
                    Icon::new(IconId::ChevronRight)
                        .size(14.0)
                        .color_role(ColorRole::TextMuted),
                );
            col = col.push(row);
        }
        Card::new(format!("{} Items", self.title))
            .push(col)
            .to_element()
    }

    fn build_detail_pane(&self, show_back: bool) -> Element {
        let mut card = Card::new(format!("{} Detail", self.title));
        if show_back {
            card = card.push(Button::new("Back").action(format!("{}:back", self.action_prefix)));
        }
        if let Some(item) = self.state.active_item() {
            card = card
                .push(
                    Element::row(8.0)
                        .align(Align::Center)
                        .justify(Justify::SpaceBetween)
                        .push(Text::title(&item.title).color_role(ColorRole::Text))
                        .push(Badge::new(&item.id).tone(BadgeTone::Info)),
                )
                .push(Text::caption(&item.summary).color_role(ColorRole::TextMuted))
                .push(Text::new(&item.body).color_role(ColorRole::Text));
        } else {
            card = card
                .push(Text::caption("Select an item to inspect.").color_role(ColorRole::TextMuted));
        }
        card.to_element()
    }
}

impl From<MasterDetailView> for View {
    fn from(value: MasterDetailView) -> Self {
        View::Element(value.to_element())
    }
}
