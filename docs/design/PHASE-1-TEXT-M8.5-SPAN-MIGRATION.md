# 文本 M8.5 · 富文本 span 随编辑迁移(实现级设计)

> 输入:`docs/architecture/core-engine-and-ergonomic-api.md` §3.3(富文本 run 与编辑)、
> `docs/design/PHASE-1-TEXT-M4-RICH-TEXT.md`(span 模型)、
> `docs/design/PHASE-1-TEXT-M8.3-EDIT-HISTORY.md` 与 `PHASE-1-TEXT-M8.4-COMPOSITION-INPUT.md`(编辑/组合态)。
> 宿主:`crates/forma-engine`(编辑事务与快照)、`crates/forma-layout`(`LeafSpan` 区间)。

## 1. 问题

M8.3/M8.4 的插入、退格、组合提交都会**清空**叶子上的富文本 span(`leaf.spans.clear()`),
导致「编辑任意一处 → 整段样式丢失」。M8.5 让 span 区间随替换区间迁移,撤销/重做同样恢复样式。

## 2. 契约

| 项 | 语义 |
| --- | --- |
| `migrate_spans(spans, at, removed, inserted)` | 把一次 `[at, at+removed)` → `inserted` 字节的替换映射到 span 区间;相交区间夹紧,整段被删则丢弃 |
| `EditSnapshot.spans` | 撤销/重做/组合取消同时恢复内容与样式区间 |
| `insert_text` / `backspace` | 调用 `migrate_spans`(替换/删除规则) |
| `update_composition` / `commit_composition` | 预编辑区间替换同样迁移(预编辑文本继承区间样式) |
| `cancel_composition` | 还原组合前快照(含 spans) |

## 3. 迁移规则(确定性,无时钟)

1. `end <= at`:完全在替换点之前,保持不变(插入文本不继承样式)。
2. `start >= at + removed`:完全在替换区之后,整体平移 `inserted - removed`。
3. 与替换区相交:
   - 左缘 `min(start, at)`;
   - 右缘:跨过替换区尾部时 `end + (inserted - removed)`,否则 `at + inserted`;
   - 右缘 ≤ 左缘时丢弃(整段样式随被删文本消失)。

## 4. 不变量

- span 区间始终落在 `[0, content.len()]` 内且 `start < end`(helper 负责裁剪/丢弃);
- 撤销/重做后 `leaf.spans` 与历史时刻逐位一致;
- 组合提交仍是**单个撤销步**,且提交后样式区间与预编辑一致迁移;
- 编辑路径不引入新历史条目(除既有撤销/重做条目)。

## 5. 测试(`crates/forma-engine/src/engine.rs` tests)

- `insert_before_span_shifts_offsets`、`insert_inside_span_extends_span`;
- `backspace_before_span_shifts_offsets`、`deleting_selection_inside_span_drops_span`;
- `undo_restores_spans_and_redo_reapplies`、`composition_commit_migrates_spans`。

## 6. 门禁

`cargo fmt --all --check && cargo clippy --workspace --all-targets --all-features -- -D warnings && cargo test --workspace`,
podman Linux 交叉(`rust:1.99-trixie`)、kernel no_std、wasm32 构建照旧。
