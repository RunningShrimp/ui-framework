# {{SLICE}} (`settings-shell`)

Ejectable Tier-3 settings & onboarding recipe installed via `forma add settings-shell`.

## Exports

- `SettingsShellState`: step clamping and compact stacking state.
- `SettingsRow`: responsive label/description + trailing control slot.
- `SettingsSection`: titled card grouping rows with horizontal dividers.
- `Wizard`: `Stepper`-backed multi-step flow with Back / Skip / Next controls.

## Wiring

Import from `src/features/{{SLICE}}/mod.rs` and compose rows inside `SettingsSection::new(...)`.
Bind `wiz:back`, `wiz:skip`, and `wiz:next` actions to `SettingsShellState::prev_step` / `next_step`.

## Running Behavior Tests After Ejection

`forma add` ejects `behavior_test.rs` to `tests/{{SLICE}}_behavior.rs`. Replace `#[path = "mod.rs"]` with `#[path = "../src/features/{{SLICE}}/mod.rs"]` (or replace `mod recipe;` with `use <your_crate>::features::{{SLICE}} as recipe;`) so the standalone integration test resolves your ejected module.
