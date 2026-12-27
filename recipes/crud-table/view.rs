//! View builder for the {{SLICE}} CRUD table recipe.

use forma_design::IconId;
use forma_kernel::{ColorRole, Role};
use forma_rust_dsl::prelude::{
    Button, Card, DataTable, Direction, Element, FilterBar, Icon, Pagination, Text, View,
};
use forma_rust_dsl::{Align, Justify};

use super::state::CrudTableState;

/// Filterable, paginated CRUD table with duplicate/copy action and HITL delete trigger.
#[derive(Clone, Debug)]
pub struct CrudTableView {
    /// Accessible table title.
    pub title: String,
    /// Backing state snapshot.
    pub state: CrudTableState,
    /// Action prefix for row/toolbar commands.
    pub action_prefix: String,
}

impl CrudTableView {
    /// Create a new CRUD table view bound to a state snapshot.
    #[must_use]
    pub fn new(title: impl Into<String>, state: CrudTableState) -> Self {
        Self {
            title: title.into(),
            state,
            action_prefix: String::from("crud"),
        }
    }

    /// Override the action prefix used for filter, sort, select, copy, and delete commands.
    #[must_use]
    pub fn action_prefix(mut self, prefix: impl Into<String>) -> Self {
        self.action_prefix = prefix.into();
        self
    }

    /// Expand into a card containing `FilterBar`, action bar, `DataTable`, and `Pagination`.
    #[must_use]
    pub fn to_element(&self) -> Element {
        let filter_bar = FilterBar::new(
            format!("{} Filters", self.title),
            self.state.filters.clone(),
        )
        .placeholder("Filter rows")
        .remove_action_prefix(format!("{}:filter:remove", self.action_prefix))
        .add_action(format!("{}:filter:add", self.action_prefix));

        let selected_count = self.state.selected_ids.len();
        let copy_btn = Element::new(Role::Button, "Copy selected row")
            .direction(Direction::Row)
            .align(Align::Center)
            .with_gap(6.0)
            .padding_xy(10.0, 6.0)
            .radii([6.0; 4])
            .fill_role(ColorRole::Surface)
            .border_role(1.0, ColorRole::Border)
            .action(format!("{}:row:copy", self.action_prefix))
            .push(
                Icon::new(IconId::Copy)
                    .size(14.0)
                    .color_role(ColorRole::Text),
            )
            .push(Text::caption("Copy").color_role(ColorRole::Text));

        let delete_label = if selected_count > 0 {
            format!("Delete ({selected_count})")
        } else {
            String::from("Delete")
        };
        let delete_btn = Button::new(delete_label)
            .destructive()
            .disabled(selected_count == 0)
            .action(format!("{}:row:delete", self.action_prefix));

        let toolbar = Element::row(8.0)
            .align(Align::Center)
            .justify(Justify::SpaceBetween)
            .flex_wrap(true)
            .push(
                Element::row(6.0)
                    .align(Align::Center)
                    .push(
                        Icon::new(IconId::Search)
                            .size(14.0)
                            .color_role(ColorRole::TextMuted),
                    )
                    .push(
                        Text::caption(format!("{} records", self.state.pagination.total_items()))
                            .color_role(ColorRole::TextMuted),
                    ),
            )
            .push(
                Element::row(8.0)
                    .align(Align::Center)
                    .push(copy_btn)
                    .push(delete_btn),
            );

        let visible_selected = self.state.page_selected_indices();
        let table = DataTable::new(
            &self.title,
            self.state.columns.clone(),
            self.state.page_cells(),
        )
        .sort_col(self.state.sort_col)
        .sticky_header(true)
        .selectable(&visible_selected)
        .sort_action_prefix(format!("{}:sort", self.action_prefix))
        .row_select_action_prefix(format!("{}:select", self.action_prefix));

        let pagination =
            Pagination::from_state(format!("{} Pagination", self.title), &self.state.pagination)
                .action_prefix(format!("{}:page", self.action_prefix));

        Card::new(&self.title)
            .push(filter_bar)
            .push(toolbar)
            .push(table)
            .push(pagination)
            .to_element()
    }
}

impl From<CrudTableView> for View {
    fn from(value: CrudTableView) -> Self {
        View::Element(value.to_element())
    }
}
