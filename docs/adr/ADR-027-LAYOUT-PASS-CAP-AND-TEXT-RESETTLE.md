# ADR-027: Composite Layout Pass Cap, Sparse Style Overlays, Selective Text Re-Settle, and Rollback Snapshots

- **Status**: Accepted (Wave 52 Task 1, `SPEC-V6-05-R1`, `P1-4`)
- **Related**: [ADR-005](./ADR-005-frame-loop-engine-crate.md) · [ADR-017](./ADR-017-CODE-IS-A-LIABILITY.md) · [ADR-018](./ADR-018-RADICAL-REFACTOR-AND-BOUNDARY-CONSOLIDATION.md) · [ADR-023](./ADR-023-SIZE-RESPONSIVE-REACTOR-COMPUTE-HIGHLIGHT.md) · [ADR-025](./ADR-025-V1-API-STABILITY-CONTRACT.md) · [core-engine §6.1](../architecture/core-engine-and-ergonomic-api.md)
- **Enforcement**: `forma_runtime::engine::tests::{composite_layout_cap_equals_registered_bound, style_table_no_full_clone, text_resettle_partial_invalidation}` and `forma_runtime::ir::tests::apply_bytes_rollback_safe_restores_editor_and_state_store`

## Context

`docs/architecture/core-engine-and-ergonomic-api.md` §6.1 and `forma_runtime::engine::composite_layout_cap()` already enforced a composite per-frame ceiling of `8` layout passes (`MAX_LAYOUT_PASSES = 4`, `MAX_TEXT_SETTLE_ROUNDS = 1`, `LAYOUT_HYSTERESIS_DP = 4.0`), citing the archived `PHASE-8-FRAMELOOP-GUARDS-M1` note without a formal ADR. Meanwhile, three runtime inefficiencies and one transactional rollback gap remained in `forma-runtime`:

1. **Full `StyleTable` clone on every inset/clamp relayout**: Whenever `content_clamps` was non-empty or effective root safe-area/hinge insets were `> 0`, `FrameEngine::run_layout_phase` cloned every node's `taffy::Style` into a temporary `StyleTable` even when only `root` and clamped leaves differed.
2. **Full `LayoutCacheTable::clear()` on text re-settle**: When a text leaf's wrapped height differed from its pass-1 height by `> LAYOUT_HYSTERESIS_DP`, `run_layout_phase` wiped the entire `LayoutCacheTable`, forcing unrelated sibling subtrees to re-measure and re-layout.
3. **Incomplete `.fuic` rollback checkpoints**: `NodeUndoSnapshot` and `EngineRollbackCheckpoint` omitted `TextEditorService` (caret, selection, `caret_affinity`, `preferred_caret_x`, IME `composition` preedit, edit history, glyph cache metadata) and `NodeStateStore`, so a mid-commit failure after `SetText` or `RemoveSubtree` left stale editor or widget state.

## Decision

1. **Formalize the composite P3 layout pass bound (`8`)**:
   - `forma_kernel::MAX_LAYOUT_PASSES = 4` (inner hysteresis loop ceiling per settle round).
   - `forma_kernel::LAYOUT_HYSTERESIS_DP = 4.0` (stability threshold in logical dp).
   - `forma_runtime::engine::MAX_TEXT_SETTLE_ROUNDS = 1` (at most one additional text re-settle round per frame).
   - `forma_runtime::engine::composite_layout_cap() = (MAX_TEXT_SETTLE_ROUNDS + 1) * MAX_LAYOUT_PASSES = 8` (exceeding triggers `FormaError::LayoutThrash`).
   - Any future change to these constants requires an ADR amending this decision before editing `forma-kernel` or `forma-runtime`.

2. **Sparse style overlay without cloning untouched nodes**:
   - `forma-layout` adds `run_layout_with_text_dpr_dir_overrides(..., style_overrides: Option<&StyleTable>, ...)` (`no_std`, zero dependencies, flat public API with no returned `<'a>` lifetimes). `LayoutWorld` consults `style_overrides` first, then `styles`, then `default_style`.
   - `FrameEngine::run_layout_phase` inserts only clamped nodes and (when `has_root_insets` is true) `root` into the sparse overlay; untouched nodes are never cloned or allocated.

3. **Selective text-resettle cache invalidation**:
   - `FrameEngine::changed_text_resettles()` collects only text leaves requiring height re-settle (`|measured_h / dpr - layout_h| > LAYOUT_HYSTERESIS_DP`).
   - `invalidate_text_resettle_ancestors(cache, tree, changed)` removes cached entries only for `changed` leaves and their ancestor chain up to `root`, preserving `final_layout`, `unrounded`, and `measure` cache entries on untouched sibling subtrees.
   - `run_layout_phase` passes `round_dirty = Some(changed)` on the resettle round instead of calling `cache.clear()`.

4. **Complete `editor` and `state_store` rollback snapshots**:
   - `TextEditorService` provides `EditorRollbackSnapshot` (all 25 fields, including caret, selection, `caret_affinity`, `preferred_caret_x`, active IME `composition`, undo/redo history, clipboard buffers, drag selection pointers, `edit_revision`, and glyph caches).
   - `EngineRollbackCheckpoint` stores `editor_snapshot: EditorRollbackSnapshot` and `state_store_snapshot: StateStoreCheckpoint` as the single source of truth (no redundant per-node editor copy on `NodeUndoSnapshot`).
   - `NodeStateStore` preserves its v1 `get_or_insert_with<T: 'static>` signature (no `Clone` bound added per ADR-025) by recording a zero-`Clone` LIFO undo log (`checkpoint_markers`) while a checkpoint is active: `get_or_insert_with` logs newly inserted `(key, node)` slots for removal on rollback, `remove_all_for_node` (used by `FrameEngine::unmount_subtree`) moves removed entries into the undo stash for exact restoration on rollback, and `restore_rollback_checkpoint` calls `prune_stale` so zero dangling `NodeId` entries survive. `UiCommandExecutor::apply_bytes_rollback_safe` calls `commit_rollback_checkpoint` on success to clear the undo log.
   - Boundary note: direct external calls to `NodeStateStore::remove` (which moves `T` back to the caller) or `get_mut` are not invoked by `apply_bytes_rollback_safe` and cannot snapshot arbitrary non-`Clone` `T: 'static` values without breaking the v1 API.

## Consequences

- Relayouts with safe-area/hinge insets or `content_clamp_ch` allocate only for overridden nodes (`style_table_clones == 0`).
- Text re-settle preserves sibling subtree layout caches instead of flushing the entire frame cache.
- Mid-commit `.fuic` rollback restores exact editor cursor/selection/affinity/IME preedit state and `state_store` entries without dangling `NodeId`s.
- No changes were made to `crates/forma-kernel`, no external dependencies were added, and `forma-layout` stays `no_std`-compatible.
