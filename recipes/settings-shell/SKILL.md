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
