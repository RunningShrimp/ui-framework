# {{SLICE}} (`ai-chat-stream`)

Ejectable Tier-3 AI-native chat & human-in-the-loop recipe installed via `forma add ai-chat-stream`.

## Exports

- `ChatStreamState`: draft prompt, streaming flag, and reasoning toggle state.
- `ChatMessageBubble`, `ChatRole`: role-aligned transcript messages with streaming badge.
- `ThinkingDisclosure`: collapsible reasoning trace with elapsed ms and token badges.
- `ToolCallCard`, `ToolStatus`: agent tool invocation card with JSON args preview.
- `HitlApprovalCard`: `HitlLedger`-backed approval card enforcing `EI-07` human-only confirmation.
- `PromptComposer`, `ArtifactPreviewCard`, `CitationBadge`: composer and rich citation helpers.

## Security Invariant (`EI-07`)

Always call `card.arm_shield(&mut engine, &mounted)` after mounting a `HitlApprovalCard` so
`InputSource::Agent` synthetic clicks are rejected with `FormaError::SyntheticInputBlocked`.

## Running Behavior Tests After Ejection

`forma add` ejects `behavior_test.rs` to `tests/{{SLICE}}_behavior.rs`. Replace `#[path = "mod.rs"]` with `#[path = "../src/features/{{SLICE}}/mod.rs"]` (or replace `mod recipe;` with `use <your_crate>::features::{{SLICE}} as recipe;`) so the standalone integration test resolves your ejected module.
