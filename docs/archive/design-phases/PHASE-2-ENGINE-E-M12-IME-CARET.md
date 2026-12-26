# PHASE-2-ENGINE · E-M12 · IME CaretRect 引擎侧贯通(详设)

日期:2026-12-10(Round 130)。规范锚点:core-engine §4.4 L330「每帧焦点文本域的精确 `CaretRect` 实时上报 `OsShellBridge::update_ime_caret_rect` 对齐系统输入法候选窗」。

## 现状审计

- kernel `extension.rs:269` 已定义 `OsShellBridge::update_ime_caret_rect(&self, rect: Rect)`,但全 workspace **无任何 `impl OsShellBridge`**——§5.2 桥接契约整体未落地(M1 占位时代遗留)。
- 引擎已有数据面:`engine.caret_rects: BTreeMap<NodeId, Rect>`(engine.rs:337,每帧 P5 后按焦点文本域写入,1398–1406;`begin_frame` 清空,1323)。
- 缺口:引擎没有「焦点文本域的 CaretRect」单值出口;壳层/AX 无法按规范口径每帧推送。

## 本轮范围(引擎侧)

1. `FormaEngine::focused_caret_rect(&self) -> Option<(NodeId, Rect)>`:`ax.focus()` → `text_edit_target(node)`(仅 `Role::TextInput`)→ 查 `caret_rects`;无焦点/非文本域/无矩形均返回 `None`。公共 API 无借用生命周期,返回 `(NodeId, Rect)` 值(红线 4)。
2. 行为测试(一个测试一个行为):
   - `focused_caret_rect_returns_focused_text_caret`:聚焦文本域返回其矩形;
   - `focused_caret_rect_is_none_without_text_focus`:焦点在按钮(非 TextInput)→ `None`;
   - `focused_caret_rect_tracks_typing_cursor`(或复用现有 y 偏移测试口径 L5487 附近的断言风格):换行/换行后矩形跟随。

## 非目标(留后续里程碑)

- 壳层实现 `OsShellBridge`(macOS `setImeCandidateOrigin`、Win32 `ImmSetCandidateWindow`、Web 隐藏 input 定位)——桥接实现方独立立项;
- 候选窗尺寸/朝向裁剪(平台特性)。

## 门禁

fmt + clippy(-D warnings)+ workspace test + no_std 线 + podman Linux 全绿后提交。
