//! Behavior tests for the {{SLICE}} settings-shell recipe.

#![allow(clippy::unwrap_used, clippy::expect_used)]

// When ejected to `tests/{{SLICE}}_behavior.rs`, replace `#[path = "mod.rs"]`
// with `#[path = "../src/features/{{SLICE}}/mod.rs"]` (or replace `mod recipe;`
// with `use <your_crate>::features::{{SLICE}} as recipe;`).
#[allow(dead_code, unused_imports)]
#[path = "mod.rs"]
mod recipe;
use forma_kernel::{ReactiveGraph, Role};
use forma_layout::Size;
use forma_runtime::FrameEngine;
use forma_rust_dsl::prelude::{Button, Element, Text, View, mount, sync_semantics};
use recipe::state::SettingsShellState;
use recipe::view::{SettingsRow, SettingsSection, Wizard};

#[test]
fn settings_shell_state_clamps_steps() {
    let mut state = SettingsShellState::new(3);
    assert_eq!(state.current_step, 0);
    state.prev_step();
    assert_eq!(state.current_step, 0);
    state.next_step();
    state.next_step();
    state.next_step();
    assert_eq!(state.current_step, 2);
}

#[test]
fn settings_section_and_wizard_mount_semantic_views() {
    let section = SettingsSection::new("Workspace")
        .push(SettingsRow::new("Region", "Primary cluster", Button::new("Change")).stacked(true));
    let wizard = Wizard::new("Setup", ["Profile", "Security", "Ready"], 1)
        .body(Text::caption("Configure defaults"))
        .actions("wiz:back", "wiz:skip", "wiz:next");
    let view: View = Element::column(8.0).push(section).push(wizard).into();

    let mut engine = FrameEngine::new(Size {
        width: 800.0,
        height: 600.0,
    });
    let graph = ReactiveGraph::new();
    let mounted = mount(&mut engine, None, &view).unwrap();
    sync_semantics(&mut engine, &mounted.semantics).unwrap();
    engine.tick(&graph, mounted.root).unwrap();

    let names: Vec<String> = mounted.semantics.iter().map(|s| s.name.clone()).collect();
    assert!(names.iter().any(|n| n.contains("Workspace")));
    assert!(names.iter().any(|n| n.contains("Region")));
    assert!(names.iter().any(|n| n.contains("Setup")));
    assert!(
        mounted
            .semantics
            .iter()
            .any(|s| s.role == Role::Button && s.name == "Change")
    );
    for action_name in ["wiz:back", "wiz:skip", "wiz:next"] {
        assert!(
            mounted.actions.iter().any(|a| a.name == action_name),
            "missing wizard action `{action_name}`"
        );
    }
}
