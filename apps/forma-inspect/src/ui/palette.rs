//! Global `Cmd/Ctrl+K` `CommandPalette` actions for `Forma-Inspect` (`FI-FD4`).

use forma_rust_dsl::{CommandItem, CommandPalette, View};

use crate::ui::InspectAppState;

/// Build the default command catalog exposed in the global palette.
#[must_use]
pub fn default_commands() -> Vec<CommandItem> {
    vec![
        CommandItem::new("tab:overlay", "Open Visual Overlay")
            .category("View")
            .shortcut("Cmd+1"),
        CommandItem::new("tab:calls", "Open Protocol Calls")
            .category("View")
            .shortcut("Cmd+2"),
        CommandItem::new("tab:logs", "Open Protocol Logs")
            .category("View")
            .shortcut("Cmd+3"),
        CommandItem::new("tab:a2ui", "Open A2UI Sandbox")
            .category("View")
            .shortcut("Cmd+4"),
        CommandItem::new("tab:audit", "Open Audit Journal")
            .category("View")
            .shortcut("Cmd+5"),
        CommandItem::new("overlay:toggle:hit_rects", "Toggle Hit Rects Overlay")
            .category("Overlay"),
        CommandItem::new("overlay:toggle:apca", "Toggle APCA Overlay").category("Overlay"),
        CommandItem::new("tree:toggle_diff", "Toggle Diff Only Filter").category("Tree"),
        CommandItem::new("audit:verify", "Verify SHA-256 Audit Chain").category("Security"),
        CommandItem::new("bundle:export", "Export Diagnostic Bundle (<2k tok)")
            .category("Export")
            .shortcut("Cmd+E"),
        CommandItem::new("inspect:self", "Run Self-Inspect Audit").category("Self"),
    ]
}

/// Build the modal `CommandPalette` view (`Role::Dialog` + `AxStates::MODAL`).
#[must_use]
pub fn build_palette(state: &InspectAppState) -> View {
    CommandPalette::new("Command Palette", &state.palette_query, default_commands())
        .active_index(state.palette_active_index)
        .close_action("palette:close")
        .select_action_prefix("palette:run")
        .into()
}
