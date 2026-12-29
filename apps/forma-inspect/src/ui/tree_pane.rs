//! Left `@eN` semantic tree pane reusing `TreeView`, `SearchInput`, `Chip`, and `Badge` (`FI-FD2`).

use forma_kernel::{ColorRole, Role};
use forma_rust_dsl::{
    Align, Badge, BadgeTone, Chip, Direction, Element, SearchInput, Text, TreeNode, TreeView, View,
};

use crate::domain::{DiffKind, TreeNodeRecord};
use crate::ui::InspectAppState;

/// Build the left semantic tree panel exposing `Role::Tree` and diff/search controls.
#[must_use]
pub fn build_tree_pane(state: &InspectAppState) -> View {
    let needle = state.tree_query.trim().to_ascii_lowercase();
    let mut roots = Vec::new();
    for rec in &state.tree_roots {
        if let Some(node) = convert_node(rec, state.diff_only, &needle) {
            roots.push(node);
        }
    }

    let mut tree = TreeView::new("Semantic Tree", roots)
        .select_action_prefix("tree:sel")
        .toggle_action_prefix("tree:tog");
    tree.selected = Some(state.selected_node_eid.clone());
    // Expand roots by default so self-inspection exposes child nodes immediately.
    for rec in &state.tree_roots {
        tree.expanded.insert(rec.eid.clone());
    }

    let diff_chip = Chip::new("Diff Only")
        .selected(state.diff_only)
        .tone(BadgeTone::Warning)
        .action("tree:toggle_diff");

    Element::new(Role::Generic, "Semantic Tree Panel")
        .direction(Direction::Column)
        .with_gap(8.0)
        .padding(8.0)
        .fill_role(ColorRole::Surface)
        .border_role(1.0, ColorRole::Border)
        .radii([8.0; 4])
        .push(
            Element::row(6.0)
                .align(Align::Center)
                .push(Text::title("Tree").color_role(ColorRole::Text))
                .push(
                    Badge::new(format!(
                        "{}/{}",
                        state.session.node_count, state.session.node_budget
                    ))
                    .tone(BadgeTone::Info),
                ),
        )
        .push(SearchInput::new("Search Tree", &state.tree_query).placeholder("Search @eN / Role"))
        .push(diff_chip)
        .push(tree)
        .into()
}

fn convert_node(rec: &TreeNodeRecord, diff_only: bool, needle: &str) -> Option<TreeNode> {
    let mut children = Vec::new();
    for child in &rec.children {
        if let Some(converted) = convert_node(child, diff_only, needle) {
            children.push(converted);
        }
    }
    let self_diff_ok = !diff_only || rec.diff != DiffKind::Unchanged;
    let self_query_ok = needle.is_empty()
        || rec.eid.to_ascii_lowercase().contains(needle)
        || rec.role.to_ascii_lowercase().contains(needle)
        || rec.name.to_ascii_lowercase().contains(needle);
    if !children.is_empty() || (self_diff_ok && self_query_ok) {
        let label = format!("{}{} {} {}", rec.diff.badge(), rec.eid, rec.role, rec.name);
        let mut node = TreeNode::new(rec.eid.clone(), label);
        node.children = children;
        Some(node)
    } else {
        None
    }
}
