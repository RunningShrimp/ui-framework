//! 文本编辑与字形缓存服务(`TextEditorService`, SPEC-02-R2.1/R2.5, SPEC-V4-04-R3)。
//!
//! 集中管理光标、选区、锚点、增量可逆 `EditOp` 撤销/重做历史、IME 组合态、
//! 富剪贴板载荷、拖拽选区与字形轮廓缓存。

use forma_kernel::{
    AccessibilityTree, ClipboardPayload, DirtyFlags, GlyphRunData, Key, NodeArena, NodeId,
    NodeTable, Rect, Role,
};
use forma_layout::{LeafFontFamily, LeafSpan, LeafText, LeafTextAlign, LeafTextOverflow};

use crate::scene::SceneGraph;

/// 文本编辑历史深度上限(文本 M8.3;超出丢弃最旧撤销步)。
pub const MAX_EDIT_HISTORY: usize = 32;

/// 仅记录与 `[at, at + removed_len)` 相交的 `LeafSpan` 增量补丁。
///
/// 未相交前缀保持不动,未相交后缀在应用/回滚时分别按 `+delta`/`-delta` 平移。
#[derive(Clone, Debug, Default)]
pub(crate) struct SpanPatch {
    /// `(original_index, original_span)` 按 `original_index` 升序排列。
    removed_overlapping: Vec<(usize, LeafSpan)>,
    /// `(post_index, migrated_span)` 按 `post_index` 升序排列。
    after_overlapping: Vec<(usize, LeafSpan)>,
}

impl SpanPatch {
    fn is_empty(&self) -> bool {
        self.removed_overlapping.is_empty() && self.after_overlapping.is_empty()
    }
}

/// 单条严格可逆的增量文本与 span 变更操作(零全文 `String`/`Vec<LeafSpan>` 克隆)。
#[derive(Clone, Debug)]
pub(crate) struct EditOp {
    at: usize,
    removed_text: String,
    inserted_text: String,
    caret_before: usize,
    caret_after: usize,
    selection_before: Option<(usize, usize)>,
    selection_after: Option<(usize, usize)>,
    span_patch: SpanPatch,
}

/// 用户可见的单个撤销/重做步(上限 `MAX_EDIT_HISTORY = 32`)。
#[derive(Clone, Debug)]
pub(crate) struct EditStep {
    ops: Vec<EditOp>,
}

/// 文本编辑类型(文本 M8.3b:同类连续编辑合并为一个撤销步)。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum EditKind {
    Insert,
    Backspace,
    Delete,
}

/// 输入法组合态(文本 M8.4):保留不可变 `orig_end` 与增量 `active_op`,零全文克隆。
#[derive(Clone, Debug)]
pub(crate) struct CompositionState {
    start: usize,
    orig_end: usize,
    caret_before: usize,
    selection_before: Option<(usize, usize)>,
    active_op: Option<EditOp>,
}

#[inline]
fn shift_offset_clamped(offset: u32, delta: isize) -> u32 {
    (offset as isize)
        .saturating_add(delta)
        .clamp(0, u32::MAX as isize) as u32
}

/// 在原地替换 `[start, end)` 为 `replacement` 并返回严格可逆 [`EditOp`]。
#[allow(clippy::too_many_arguments)]
fn apply_splice_with_op(
    leaf: &mut LeafText,
    start: usize,
    end: usize,
    replacement: &str,
    caret_before: usize,
    caret_after: usize,
    selection_before: Option<(usize, usize)>,
    selection_after: Option<(usize, usize)>,
) -> EditOp {
    let len = leaf.content.len();
    let a = leaf.content.floor_char_boundary(start.min(len));
    let b = leaf.content.floor_char_boundary(end.min(len));
    let (start, end) = if a <= b { (a, b) } else { (b, a) };
    let removed_text = leaf.content.get(start..end).unwrap_or("").to_owned();
    let removed_len = end - start;
    let inserted_len = replacement.len();
    let delta = inserted_len as isize - removed_len as isize;

    let mut new_spans = Vec::with_capacity(leaf.spans.len());
    let mut removed_overlapping = Vec::new();
    let mut after_overlapping = Vec::new();
    for (orig_idx, &span) in leaf.spans.iter().enumerate() {
        let (s, e) = (span.start as usize, span.end as usize);
        if e <= start {
            new_spans.push(span);
            continue;
        }
        if s >= end {
            let ns = shift_offset_clamped(span.start, delta);
            let ne = shift_offset_clamped(span.end, delta);
            if ne > ns {
                new_spans.push(LeafSpan {
                    start: ns,
                    end: ne,
                    ..span
                });
            }
            continue;
        }
        removed_overlapping.push((orig_idx, span));
        let left = span.start.min(start as u32);
        let right = if e >= end {
            shift_offset_clamped(span.end, delta)
        } else {
            start.saturating_add(inserted_len).min(u32::MAX as usize) as u32
        };
        if right > left {
            let migrated = LeafSpan {
                start: left,
                end: right,
                ..span
            };
            after_overlapping.push((new_spans.len(), migrated));
            new_spans.push(migrated);
        }
    }
    leaf.spans = new_spans;
    leaf.content.replace_range(start..end, replacement);

    EditOp {
        at: start,
        removed_text,
        inserted_text: replacement.to_owned(),
        caret_before,
        caret_after,
        selection_before,
        selection_after,
        span_patch: SpanPatch {
            removed_overlapping,
            after_overlapping,
        },
    }
}

impl EditOp {
    fn delta(&self) -> isize {
        self.inserted_text.len() as isize - self.removed_text.len() as isize
    }

    fn apply_onto(&self, leaf: &mut LeafText) {
        let len = leaf.content.len();
        let lo = leaf.content.floor_char_boundary(self.at.min(len));
        let hi = leaf
            .content
            .floor_char_boundary(lo.saturating_add(self.removed_text.len()).min(len));
        let delta = self.delta();
        leaf.content.replace_range(lo..hi, &self.inserted_text);
        for &(orig_idx, _) in self.span_patch.removed_overlapping.iter().rev() {
            if orig_idx < leaf.spans.len() {
                leaf.spans.remove(orig_idx);
            }
        }
        for span in &mut leaf.spans {
            if span.start as usize >= hi {
                span.start = shift_offset_clamped(span.start, delta);
                span.end = shift_offset_clamped(span.end, delta);
            }
        }
        for &(post_idx, span) in &self.span_patch.after_overlapping {
            leaf.spans.insert(post_idx.min(leaf.spans.len()), span);
        }
    }

    fn revert_onto(&self, leaf: &mut LeafText) {
        let len = leaf.content.len();
        let lo = leaf.content.floor_char_boundary(self.at.min(len));
        let hi = leaf
            .content
            .floor_char_boundary(lo.saturating_add(self.inserted_text.len()).min(len));
        let neg_delta = -self.delta();
        leaf.content.replace_range(lo..hi, &self.removed_text);
        for &(post_idx, _) in self.span_patch.after_overlapping.iter().rev() {
            if post_idx < leaf.spans.len() {
                leaf.spans.remove(post_idx);
            }
        }
        for span in &mut leaf.spans {
            if span.start as usize >= hi {
                span.start = shift_offset_clamped(span.start, neg_delta);
                span.end = shift_offset_clamped(span.end, neg_delta);
            }
        }
        for &(orig_idx, span) in &self.span_patch.removed_overlapping {
            leaf.spans.insert(orig_idx.min(leaf.spans.len()), span);
        }
    }
}

fn push_step(table: &mut NodeTable<Vec<EditStep>>, node: NodeId, step: EditStep) {
    let mut stack = table.remove(node).unwrap_or_default();
    if stack.len() >= MAX_EDIT_HISTORY {
        stack.remove(0);
    }
    stack.push(step);
    table.insert(node, stack);
}

fn escape_html(input: &str, out: &mut String) {
    for ch in input.chars() {
        match ch {
            '&' => out.push_str("&amp;"),
            '<' => out.push_str("&lt;"),
            '>' => out.push_str("&gt;"),
            '"' => out.push_str("&quot;"),
            '\'' => out.push_str("&#39;"),
            c => out.push(c),
        }
    }
}

/// 若选区内存在相交富文本 span,生成带 HTML 转义的内联 `<span>` 片段;否则返回 `None`。
fn build_selection_html(
    slice: &str,
    spans: &[LeafSpan],
    sel_start: usize,
    sel_end: usize,
) -> Option<String> {
    let overlapping: Vec<LeafSpan> = spans
        .iter()
        .copied()
        .filter_map(|span| {
            let s = (span.start as usize).max(sel_start);
            let e = (span.end as usize).min(sel_end);
            (s < e).then_some(LeafSpan {
                start: (s - sel_start) as u32,
                end: (e - sel_start) as u32,
                ..span
            })
        })
        .collect();
    if overlapping.is_empty() {
        return None;
    }
    let mut boundaries = vec![0usize, slice.len()];
    for span in &overlapping {
        let s = slice.floor_char_boundary((span.start as usize).min(slice.len()));
        let e = slice.floor_char_boundary((span.end as usize).min(slice.len()));
        if s < e {
            boundaries.push(s);
            boundaries.push(e);
        }
    }
    boundaries.sort_unstable();
    boundaries.dedup();
    let mut html = String::with_capacity(slice.len().saturating_mul(2));
    for pair in boundaries.windows(2) {
        let (a, b) = (pair[0], pair[1]);
        let Some(seg) = slice.get(a..b) else {
            continue;
        };
        let active = overlapping
            .iter()
            .rev()
            .find(|sp| (sp.start as usize) <= a && (sp.end as usize) >= b);
        if let Some(sp) = active {
            html.push_str("<span style=\"");
            if sp.weight >= 600 {
                html.push_str("font-weight:");
                html.push_str(&sp.weight.to_string());
                html.push(';');
            }
            if sp.italic {
                html.push_str("font-style:italic;");
            }
            if sp.underline {
                html.push_str("text-decoration:underline;");
            }
            if let Some([r, g, bl, al]) = sp.color {
                html.push_str("color:rgba(");
                html.push_str(&format!("{r},{g},{bl},{:.3}", f32::from(al) / 255.0));
                html.push_str(");");
            }
            if let Some([r, g, bl, al]) = sp.background {
                html.push_str("background:rgba(");
                html.push_str(&format!("{r},{g},{bl},{:.3}", f32::from(al) / 255.0));
                html.push_str(");");
            }
            html.push_str("\">");
            escape_html(seg, &mut html);
            html.push_str("</span>");
        } else {
            escape_html(seg, &mut html);
        }
    }
    Some(html)
}

/// 位精确的富文本 Span 缓存键(避免 `f32` NaN 导致 `Eq` 不一致)。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct CachedSpanKey {
    start: u32,
    end: u32,
    weight: u16,
    size_bits: u32,
    color: Option<[u8; 4]>,
    italic: bool,
    underline: bool,
    background: Option<[u8; 4]>,
}

impl CachedSpanKey {
    pub(crate) fn from_span(span: &LeafSpan) -> Self {
        Self {
            start: span.start,
            end: span.end,
            weight: span.weight,
            size_bits: span.size.to_bits(),
            color: span.color,
            italic: span.italic,
            underline: span.underline,
            background: span.background,
        }
    }
}

/// 节点级字形轮廓缓存键(仅当任意影响轮廓或位置的参数变化时重塑)。
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct GlyphCacheKey {
    pub(crate) content: String,
    pub(crate) font_size_bits: u32,
    pub(crate) font_weight: u16,
    pub(crate) italic: bool,
    pub(crate) line_height_bits: Option<u32>,
    pub(crate) align: LeafTextAlign,
    pub(crate) max_lines: Option<usize>,
    pub(crate) overflow: LeafTextOverflow,
    pub(crate) font_family: LeafFontFamily,
    pub(crate) scale_factor_bits: u32,
    pub(crate) spans: Vec<CachedSpanKey>,
    pub(crate) text_scale_bits: u32,
    pub(crate) x_bits: u32,
    pub(crate) y_bits: u32,
    pub(crate) available_bits: u32,
}

/// 缓存的单个字形运行批次及其可选富文本色覆盖与包围盒(SPEC-V3-01-R2)。
#[derive(Clone, Debug, PartialEq)]
pub(crate) struct CachedGlyphRun {
    pub(crate) run: GlyphRunData,
    pub(crate) bounds: Rect,
    pub(crate) color_override: Option<[u8; 4]>,
}

/// 文本编辑与字形缓存服务。
#[derive(Default)]
pub(crate) struct TextEditorService {
    /// 文本选区(节点 → `[start, end)` 字节区间)。
    pub(crate) selection: NodeTable<(usize, usize)>,
    /// 选区矩形缓存(节点 → 世界坐标矩形)。
    pub(crate) selection_rects: NodeTable<Vec<Rect>>,
    /// 文本光标请求(节点 → 字节索引)。
    pub(crate) caret: NodeTable<usize>,
    /// BiDi 边界光标亲和性(节点 → [`forma_text::CaretAffinity`])。
    pub(crate) caret_affinity: NodeTable<forma_text::CaretAffinity>,
    /// 光标矩形缓存(节点 → 世界坐标)。
    pub(crate) caret_rects: NodeTable<Rect>,
    /// 文本编辑锚点(Shift 扩展选区的起点)。
    pub(crate) text_edit_anchor: NodeTable<usize>,
    /// 上下方向键保持的理想横向位置(物理布局 px)。
    pub(crate) preferred_caret_x: NodeTable<f32>,
    /// 增量文本编辑撤销栈。
    pub(crate) text_history: NodeTable<Vec<EditStep>>,
    /// 增量文本编辑重做栈。
    pub(crate) text_redo: NodeTable<Vec<EditStep>>,
    /// 连续编辑合并锚点。
    pub(crate) last_edit: NodeTable<(EditKind, usize)>,
    /// 输入法组合态。
    pub(crate) composition: NodeTable<CompositionState>,
    /// 当前拖拽选区目标文本节点。
    pub(crate) dragging_node: Option<NodeId>,
    /// 当前发起拖拽选区的指针 ID。
    pub(crate) dragging_pointer: Option<u32>,
    /// 本次指针按下期间是否实际拖动并改变了选区(决定是否抑制 Click)。
    pub(crate) drag_selection_moved: bool,
    /// 引擎内富剪贴板回退缓存(与 OS `OsShellBridge` 同步)。
    pub(crate) clipboard: Option<ClipboardPayload>,
    /// 待宿主刷出至 OS `OsShellBridge::write_clipboard_payload` 的剪贴板载荷。
    pub(crate) pending_clipboard_write: Option<ClipboardPayload>,
    /// 单调递增的内容/样式修订号(用于 IME 命中快照缓存失效,即使文本等长替换也会更新)。
    pub(crate) edit_revision: u64,
    /// 节点级字形轮廓缓存键。
    pub(crate) glyph_keys: NodeTable<GlyphCacheKey>,
    /// 字形轮廓缓存命中累计。
    pub(crate) glyph_cache_hits: u64,
    /// 字形轮廓缓存未命中(重塑)累计。
    pub(crate) glyph_cache_misses: u64,
    /// 文本节点字形运行批次缓存(节点 → `GlyphRunData`,零 `Path` 克隆;SPEC-V3-01-R2)。
    pub(crate) glyph_runs: NodeTable<Vec<CachedGlyphRun>>,
    /// 已向当前渲染后端注册的 `font_id` 集合(切换后端时清空)。
    pub(crate) registered_font_ids: Vec<u64>,
    /// `backend.register_font_bytes` 失败累计次数(诊断计数,避免静默吞错)。
    pub(crate) font_register_failures: u64,
    /// 富文本 Span 背景高亮矩形(节点 → 世界坐标矩形与 RGBA8)。
    pub(crate) text_backgrounds: NodeTable<Vec<(Rect, [u8; 4])>>,
    /// 富文本 Span 下划线矩形(节点 → 世界坐标矩形与 RGBA8)。
    pub(crate) text_underlines: NodeTable<Vec<(Rect, [u8; 4])>>,
}

type ColoredRect = (Rect, [u8; 4]);

/// Per-node snapshot of all [`TextEditorService`] tables keyed by `NodeId` (`ADR-027`).
pub(crate) struct NodeEditorSnapshot {
    selection: Option<(usize, usize)>,
    selection_rects: Option<Vec<Rect>>,
    caret: Option<usize>,
    caret_affinity: Option<forma_text::CaretAffinity>,
    caret_rects: Option<Rect>,
    text_edit_anchor: Option<usize>,
    preferred_caret_x: Option<f32>,
    text_history: Option<Vec<EditStep>>,
    text_redo: Option<Vec<EditStep>>,
    last_edit: Option<(EditKind, usize)>,
    composition: Option<CompositionState>,
    glyph_keys: Option<GlyphCacheKey>,
    glyph_runs: Option<Vec<CachedGlyphRun>>,
    text_backgrounds: Option<Vec<ColoredRect>>,
    text_underlines: Option<Vec<ColoredRect>>,
}

/// Full [`TextEditorService`] rollback snapshot covering all 25 fields (`ADR-027`).
pub(crate) struct EditorRollbackSnapshot {
    selection: Vec<(NodeId, (usize, usize))>,
    selection_rects: Vec<(NodeId, Vec<Rect>)>,
    caret: Vec<(NodeId, usize)>,
    caret_affinity: Vec<(NodeId, forma_text::CaretAffinity)>,
    caret_rects: Vec<(NodeId, Rect)>,
    text_edit_anchor: Vec<(NodeId, usize)>,
    preferred_caret_x: Vec<(NodeId, f32)>,
    text_history: Vec<(NodeId, Vec<EditStep>)>,
    text_redo: Vec<(NodeId, Vec<EditStep>)>,
    last_edit: Vec<(NodeId, (EditKind, usize))>,
    composition: Vec<(NodeId, CompositionState)>,
    dragging_node: Option<NodeId>,
    dragging_pointer: Option<u32>,
    drag_selection_moved: bool,
    clipboard: Option<ClipboardPayload>,
    pending_clipboard_write: Option<ClipboardPayload>,
    edit_revision: u64,
    glyph_keys: Vec<(NodeId, GlyphCacheKey)>,
    glyph_cache_hits: u64,
    glyph_cache_misses: u64,
    glyph_runs: Vec<(NodeId, Vec<CachedGlyphRun>)>,
    registered_font_ids: Vec<u64>,
    font_register_failures: u64,
    text_backgrounds: Vec<(NodeId, Vec<ColoredRect>)>,
    text_underlines: Vec<(NodeId, Vec<ColoredRect>)>,
}

fn clone_editor_table<T: Clone>(table: &NodeTable<T>) -> Vec<(NodeId, T)> {
    let mut out = Vec::new();
    table.for_each(|id, val| out.push((id, val.clone())));
    out
}

fn restore_editor_table<T>(table: &mut NodeTable<T>, entries: Vec<(NodeId, T)>) {
    table.clear();
    for (id, val) in entries {
        table.insert(id, val);
    }
}

impl TextEditorService {
    pub(crate) fn new() -> Self {
        Self::default()
    }

    pub(crate) fn bump_revision(&mut self) {
        self.edit_revision = self.edit_revision.wrapping_add(1);
    }

    /// Capture all per-node editor state for transactional undo (`ADR-027`).
    pub(crate) fn snapshot_node(&self, node: NodeId) -> NodeEditorSnapshot {
        NodeEditorSnapshot {
            selection: self.selection.get(node).copied(),
            selection_rects: self.selection_rects.get(node).cloned(),
            caret: self.caret.get(node).copied(),
            caret_affinity: self.caret_affinity.get(node).copied(),
            caret_rects: self.caret_rects.get(node).copied(),
            text_edit_anchor: self.text_edit_anchor.get(node).copied(),
            preferred_caret_x: self.preferred_caret_x.get(node).copied(),
            text_history: self.text_history.get(node).cloned(),
            text_redo: self.text_redo.get(node).cloned(),
            last_edit: self.last_edit.get(node).copied(),
            composition: self.composition.get(node).cloned(),
            glyph_keys: self.glyph_keys.get(node).cloned(),
            glyph_runs: self.glyph_runs.get(node).cloned(),
            text_backgrounds: self.text_backgrounds.get(node).cloned(),
            text_underlines: self.text_underlines.get(node).cloned(),
        }
    }

    /// Restore all per-node editor state for `node` (`ADR-027`).
    pub(crate) fn restore_node(&mut self, node: NodeId, snap: NodeEditorSnapshot) {
        macro_rules! restore_opt {
            ($table:expr, $val:expr) => {
                match $val {
                    Some(v) => {
                        $table.insert(node, v);
                    }
                    None => {
                        $table.remove(node);
                    }
                }
            };
        }
        restore_opt!(self.selection, snap.selection);
        restore_opt!(self.selection_rects, snap.selection_rects);
        restore_opt!(self.caret, snap.caret);
        restore_opt!(self.caret_affinity, snap.caret_affinity);
        restore_opt!(self.caret_rects, snap.caret_rects);
        restore_opt!(self.text_edit_anchor, snap.text_edit_anchor);
        restore_opt!(self.preferred_caret_x, snap.preferred_caret_x);
        restore_opt!(self.text_history, snap.text_history);
        restore_opt!(self.text_redo, snap.text_redo);
        restore_opt!(self.last_edit, snap.last_edit);
        restore_opt!(self.composition, snap.composition);
        restore_opt!(self.glyph_keys, snap.glyph_keys);
        restore_opt!(self.glyph_runs, snap.glyph_runs);
        restore_opt!(self.text_backgrounds, snap.text_backgrounds);
        restore_opt!(self.text_underlines, snap.text_underlines);
    }

    /// Capture a complete rollback snapshot of all 25 [`TextEditorService`] fields (`ADR-027`).
    pub(crate) fn capture_rollback_snapshot(&self) -> EditorRollbackSnapshot {
        EditorRollbackSnapshot {
            selection: clone_editor_table(&self.selection),
            selection_rects: clone_editor_table(&self.selection_rects),
            caret: clone_editor_table(&self.caret),
            caret_affinity: clone_editor_table(&self.caret_affinity),
            caret_rects: clone_editor_table(&self.caret_rects),
            text_edit_anchor: clone_editor_table(&self.text_edit_anchor),
            preferred_caret_x: clone_editor_table(&self.preferred_caret_x),
            text_history: clone_editor_table(&self.text_history),
            text_redo: clone_editor_table(&self.text_redo),
            last_edit: clone_editor_table(&self.last_edit),
            composition: clone_editor_table(&self.composition),
            dragging_node: self.dragging_node,
            dragging_pointer: self.dragging_pointer,
            drag_selection_moved: self.drag_selection_moved,
            clipboard: self.clipboard.clone(),
            pending_clipboard_write: self.pending_clipboard_write.clone(),
            edit_revision: self.edit_revision,
            glyph_keys: clone_editor_table(&self.glyph_keys),
            glyph_cache_hits: self.glyph_cache_hits,
            glyph_cache_misses: self.glyph_cache_misses,
            glyph_runs: clone_editor_table(&self.glyph_runs),
            registered_font_ids: self.registered_font_ids.clone(),
            font_register_failures: self.font_register_failures,
            text_backgrounds: clone_editor_table(&self.text_backgrounds),
            text_underlines: clone_editor_table(&self.text_underlines),
        }
    }

    /// Restore a complete rollback snapshot of all 25 [`TextEditorService`] fields (`ADR-027`).
    pub(crate) fn restore_rollback_snapshot(&mut self, snap: EditorRollbackSnapshot) {
        restore_editor_table(&mut self.selection, snap.selection);
        restore_editor_table(&mut self.selection_rects, snap.selection_rects);
        restore_editor_table(&mut self.caret, snap.caret);
        restore_editor_table(&mut self.caret_affinity, snap.caret_affinity);
        restore_editor_table(&mut self.caret_rects, snap.caret_rects);
        restore_editor_table(&mut self.text_edit_anchor, snap.text_edit_anchor);
        restore_editor_table(&mut self.preferred_caret_x, snap.preferred_caret_x);
        restore_editor_table(&mut self.text_history, snap.text_history);
        restore_editor_table(&mut self.text_redo, snap.text_redo);
        restore_editor_table(&mut self.last_edit, snap.last_edit);
        restore_editor_table(&mut self.composition, snap.composition);
        self.dragging_node = snap.dragging_node;
        self.dragging_pointer = snap.dragging_pointer;
        self.drag_selection_moved = snap.drag_selection_moved;
        self.clipboard = snap.clipboard;
        self.pending_clipboard_write = snap.pending_clipboard_write;
        self.edit_revision = snap.edit_revision;
        restore_editor_table(&mut self.glyph_keys, snap.glyph_keys);
        self.glyph_cache_hits = snap.glyph_cache_hits;
        self.glyph_cache_misses = snap.glyph_cache_misses;
        restore_editor_table(&mut self.glyph_runs, snap.glyph_runs);
        self.registered_font_ids = snap.registered_font_ids;
        self.font_register_failures = snap.font_register_failures;
        restore_editor_table(&mut self.text_backgrounds, snap.text_backgrounds);
        restore_editor_table(&mut self.text_underlines, snap.text_underlines);
    }

    /// 原子卸载单节点的全部文本编辑与字形缓存条目。
    pub(crate) fn remove_node(&mut self, node: NodeId) {
        self.selection.remove(node);
        self.selection_rects.remove(node);
        self.caret.remove(node);
        self.caret_affinity.remove(node);
        self.caret_rects.remove(node);
        self.text_edit_anchor.remove(node);
        self.preferred_caret_x.remove(node);
        self.text_history.remove(node);
        self.text_redo.remove(node);
        self.last_edit.remove(node);
        self.composition.remove(node);
        if self.dragging_node == Some(node) {
            self.dragging_node = None;
            self.dragging_pointer = None;
            self.drag_selection_moved = false;
        }
        self.glyph_keys.remove(node);
        self.glyph_runs.remove(node);
        self.text_backgrounds.remove(node);
        self.text_underlines.remove(node);
        self.bump_revision();
    }

    /// 外部替换文本或 spans 时对齐光标/选区并丢弃过期撤销/重做/组合历史(避免 stale `SpanPatch`)。
    pub(crate) fn on_content_replaced(&mut self, node: NodeId, new_content: &str) {
        for table in [&mut self.caret, &mut self.text_edit_anchor] {
            if let Some(pos) = table.get_mut(node) {
                *pos = new_content.floor_char_boundary(*pos);
            }
        }
        if let Some((start, end)) = self.selection.get_mut(node) {
            *start = new_content.floor_char_boundary(*start);
            *end = new_content.floor_char_boundary(*end);
        }
        self.text_history.remove(node);
        self.text_redo.remove(node);
        self.composition.remove(node);
        self.last_edit.remove(node);
        self.preferred_caret_x.remove(node);
        if self.dragging_node == Some(node) {
            self.dragging_node = None;
            self.dragging_pointer = None;
            self.drag_selection_moved = false;
        }
        self.bump_revision();
    }

    /// 设置节点文本选区(字节闭开区间)。
    pub(crate) fn set_selection(
        &mut self,
        scene: &SceneGraph,
        node: NodeId,
        start: usize,
        end: usize,
    ) {
        let range = scene.leaf_texts.get(node).map_or((start, end), |leaf| {
            let a = leaf
                .content
                .floor_char_boundary(start.min(leaf.content.len()));
            let b = leaf
                .content
                .floor_char_boundary(end.min(leaf.content.len()));
            if a <= b { (a, b) } else { (b, a) }
        });
        if range.0 == range.1 {
            self.selection.remove(node);
        } else {
            self.selection.insert(node, range);
        }
    }

    /// 清除节点文本选区。
    pub(crate) fn clear_selection(&mut self, node: NodeId) {
        self.selection.remove(node);
    }

    /// 设置节点文本光标(字节索引)并同步重置锚点与理想横向位置。
    pub(crate) fn set_caret(&mut self, scene: &SceneGraph, node: NodeId, byte_index: usize) {
        let byte_index = scene.leaf_texts.get(node).map_or(byte_index, |leaf| {
            leaf.content
                .floor_char_boundary(byte_index.min(leaf.content.len()))
        });
        self.caret.insert(node, byte_index);
        self.caret_affinity.remove(node);
        self.text_edit_anchor.insert(node, byte_index);
        self.preferred_caret_x.remove(node);
        self.last_edit.remove(node);
    }

    /// 清除节点文本光标。
    pub(crate) fn clear_caret(&mut self, node: NodeId) {
        self.caret.remove(node);
        self.caret_affinity.remove(node);
        self.preferred_caret_x.remove(node);
    }

    /// 全选节点文本并把光标置于末尾。
    pub(crate) fn select_all(&mut self, scene: &SceneGraph, node: NodeId) -> bool {
        let Some(leaf) = scene.leaf_texts.get(node) else {
            return false;
        };
        let len = leaf.content.len();
        self.text_edit_anchor.insert(node, 0);
        self.caret.insert(node, len);
        if len == 0 {
            self.selection.remove(node);
        } else {
            self.selection.insert(node, (0, len));
        }
        self.preferred_caret_x.remove(node);
        self.last_edit.remove(node);
        true
    }

    /// 复制当前选区为 [`ClipboardPayload`](含转义富文本 HTML);无选区或空选区返回 `None`。
    pub(crate) fn copy_selection(
        &mut self,
        scene: &SceneGraph,
        node: NodeId,
    ) -> Option<ClipboardPayload> {
        let leaf = scene.leaf_texts.get(node)?;
        let (raw_s, raw_e) = self.selection.get(node).copied()?;
        let s = leaf
            .content
            .floor_char_boundary(raw_s.min(leaf.content.len()));
        let e = leaf
            .content
            .floor_char_boundary(raw_e.min(leaf.content.len()));
        let (s, e) = if s <= e { (s, e) } else { (e, s) };
        if s == e {
            return None;
        }
        let slice = leaf.content.get(s..e)?;
        let html = build_selection_html(slice, &leaf.spans, s, e);
        let payload = ClipboardPayload {
            plain_text: Some(slice.to_owned()),
            html,
            image_rgba: None,
            file_uris: Vec::new(),
        };
        self.clipboard = Some(payload.clone());
        self.pending_clipboard_write = Some(payload.clone());
        Some(payload)
    }

    /// 剪切当前选区(单撤销步)并返回 [`ClipboardPayload`]。
    pub(crate) fn cut_selection(
        &mut self,
        scene: &mut SceneGraph,
        node: NodeId,
    ) -> Option<ClipboardPayload> {
        let payload = self.copy_selection(scene, node)?;
        let _ = self.apply_edit_splice(
            scene,
            node,
            EditKind::Delete,
            true,
            |_content, _caret, selection| selection,
            "",
        );
        Some(payload)
    }

    /// 粘贴经 `validate()` 校验的 [`ClipboardPayload`] 纯文本内容(忽略图像/文件 URI)。
    pub(crate) fn paste_payload(
        &mut self,
        scene: &mut SceneGraph,
        node: NodeId,
        payload: &ClipboardPayload,
    ) -> bool {
        if payload.validate().is_err() {
            return false;
        }
        let Some(text) = payload.plain_text.as_deref() else {
            return false;
        };
        if text.is_empty() {
            return false;
        }
        // 粘贴作为独立撤销步,不与先前键入合并。
        self.last_edit.remove(node);
        let ok = self.insert_text(scene, node, text);
        self.last_edit.remove(node);
        ok
    }

    /// 更新光标位置并按 `shift` 扩展或折叠选区。
    pub(crate) fn move_caret_to(
        &mut self,
        node: NodeId,
        len: usize,
        current: usize,
        next: usize,
        shift: bool,
        preserve_preferred_x: bool,
    ) {
        if shift {
            let anchor = self
                .text_edit_anchor
                .get(node)
                .copied()
                .unwrap_or(current)
                .min(len);
            self.text_edit_anchor.insert(node, anchor);
            self.caret.insert(node, next);
            let (start, end) = if anchor < next {
                (anchor, next)
            } else {
                (next, anchor)
            };
            if start == end {
                self.selection.remove(node);
            } else {
                self.selection.insert(node, (start, end));
            }
        } else {
            self.caret.insert(node, next);
            self.text_edit_anchor.insert(node, next);
            self.selection.remove(node);
        }
        self.caret_affinity.remove(node);
        if !preserve_preferred_x {
            self.preferred_caret_x.remove(node);
        }
        self.last_edit.remove(node);
    }

    /// 处理词级移动快捷键(`Ctrl/Alt + ArrowLeft/ArrowRight`)。
    pub(crate) fn apply_word_key(
        &mut self,
        scene: &SceneGraph,
        node: NodeId,
        forward: bool,
        shift: bool,
    ) -> bool {
        let Some(leaf) = scene.leaf_texts.get(node) else {
            return false;
        };
        let len = leaf.content.len();
        let current = self.caret.get(node).copied().unwrap_or(0).min(len);
        let next = if forward {
            forma_text::editing::next_word_boundary(&leaf.content, current)
        } else {
            forma_text::editing::prev_word_boundary(&leaf.content, current)
        };
        self.move_caret_to(node, len, current, next, shift, false);
        true
    }

    /// 处理文本编辑按键:方向键左右/Home/End/Backspace/Delete,`shift` 时扩展选区。
    pub(crate) fn apply_text_key(
        &mut self,
        scene: &mut SceneGraph,
        node: NodeId,
        key: Key,
        shift: bool,
    ) -> bool {
        match key {
            Key::Backspace => return self.backspace(scene, node),
            Key::Delete => return self.delete_forward(scene, node),
            _ => {}
        }
        let Some(leaf) = scene.leaf_texts.get(node) else {
            return false;
        };
        let text = &leaf.content;
        let len = text.len();
        let current = self.caret.get(node).copied().unwrap_or(0).min(len);
        let next = match key {
            Key::ArrowLeft => forma_text::editing::prev_grapheme_boundary(text, current),
            Key::ArrowRight => forma_text::editing::next_grapheme_boundary(text, current),
            Key::Home => 0,
            Key::End => len,
            _ => return false,
        };
        self.move_caret_to(node, len, current, next, shift, false);
        true
    }

    /// 计算选区或回退区间并执行一次可合并/可撤销的增量编辑。
    fn apply_edit_splice(
        &mut self,
        scene: &mut SceneGraph,
        node: NodeId,
        kind: EditKind,
        require_non_empty: bool,
        resolve_range: impl FnOnce(&str, usize, Option<(usize, usize)>) -> Option<(usize, usize)>,
        replacement: &str,
    ) -> bool {
        let Some(leaf_ro) = scene.leaf_texts.get(node) else {
            return false;
        };
        if require_non_empty && leaf_ro.content.is_empty() {
            return false;
        }
        let len = leaf_ro.content.len();
        let caret_before = self.caret.get(node).copied().unwrap_or(0).min(len);
        let selection_before = self.selection.get(node).copied();
        let Some((raw_start, raw_end)) =
            resolve_range(&leaf_ro.content, caret_before, selection_before)
        else {
            return false;
        };
        self.composition.remove(node);
        let start = leaf_ro.content.floor_char_boundary(raw_start.min(len));
        let end = leaf_ro.content.floor_char_boundary(raw_end.min(len));
        let (start, end) = if start <= end {
            (start, end)
        } else {
            (end, start)
        };
        let new_caret = start.saturating_add(replacement.len());
        let Some(leaf) = scene.leaf_texts.get_mut(node) else {
            return false;
        };
        let op = apply_splice_with_op(
            leaf,
            start,
            end,
            replacement,
            caret_before,
            new_caret,
            selection_before,
            None,
        );

        let can_merge =
            selection_before.is_none() && self.last_edit.get(node) == Some(&(kind, caret_before));
        let mut pending_op = Some(op);
        if can_merge
            && let Some(stack) = self.text_history.get_mut(node)
            && let Some(last_step) = stack.last_mut()
            && let Some(last_op) = last_step.ops.last_mut()
            && let Some(cur) = pending_op.take()
        {
            match kind {
                EditKind::Insert
                    if last_op.removed_text.is_empty()
                        && cur.removed_text.is_empty()
                        && last_op.at.saturating_add(last_op.inserted_text.len()) == cur.at =>
                {
                    last_op.inserted_text.push_str(&cur.inserted_text);
                    last_op.span_patch.after_overlapping = cur.span_patch.after_overlapping;
                    last_op.caret_after = cur.caret_after;
                    last_op.selection_after = cur.selection_after;
                }
                EditKind::Backspace
                    if last_op.inserted_text.is_empty()
                        && cur.inserted_text.is_empty()
                        && cur.at.saturating_add(cur.removed_text.len()) == last_op.at =>
                {
                    if last_op.span_patch.is_empty() && cur.span_patch.is_empty() {
                        let mut combined = String::with_capacity(
                            cur.removed_text.len() + last_op.removed_text.len(),
                        );
                        combined.push_str(&cur.removed_text);
                        combined.push_str(&last_op.removed_text);
                        last_op.removed_text = combined;
                        last_op.at = cur.at;
                        last_op.caret_after = cur.caret_after;
                        last_op.selection_after = cur.selection_after;
                    } else {
                        last_step.ops.push(cur);
                    }
                }
                EditKind::Delete
                    if last_op.inserted_text.is_empty()
                        && cur.inserted_text.is_empty()
                        && cur.at == last_op.at =>
                {
                    if last_op.span_patch.is_empty() && cur.span_patch.is_empty() {
                        last_op.removed_text.push_str(&cur.removed_text);
                        last_op.caret_after = cur.caret_after;
                        last_op.selection_after = cur.selection_after;
                    } else {
                        last_step.ops.push(cur);
                    }
                }
                _ => {
                    pending_op = Some(cur);
                }
            }
        }
        if let Some(unmerged) = pending_op {
            push_step(
                &mut self.text_history,
                node,
                EditStep {
                    ops: vec![unmerged],
                },
            );
        }
        self.text_redo.remove(node);
        self.caret.insert(node, new_caret);
        self.text_edit_anchor.insert(node, new_caret);
        self.selection.remove(node);
        self.preferred_caret_x.remove(node);
        self.last_edit.insert(node, (kind, new_caret));
        scene.mark_layout_node_dirty(node);
        let _ = scene.tree.propagate_dirty(node, DirtyFlags::TEXT);
        self.bump_revision();
        true
    }

    /// 在文本节点插入字符(有选区时替换选区)。
    pub(crate) fn insert_text(&mut self, scene: &mut SceneGraph, node: NodeId, text: &str) -> bool {
        if text.is_empty() {
            return false;
        }
        self.apply_edit_splice(
            scene,
            node,
            EditKind::Insert,
            false,
            |_content, caret, selection| Some(selection.unwrap_or((caret, caret))),
            text,
        )
    }

    /// 退格:删除选区或光标前一个 UAX #29 字素簇(ADR-021)。
    pub(crate) fn backspace(&mut self, scene: &mut SceneGraph, node: NodeId) -> bool {
        self.apply_edit_splice(
            scene,
            node,
            EditKind::Backspace,
            true,
            |content, caret, selection| match selection {
                Some(range) => Some(range),
                None => {
                    let prev = forma_text::editing::prev_grapheme_boundary(content, caret);
                    (prev != caret).then_some((prev, caret))
                }
            },
            "",
        )
    }

    /// 前向删除:删除选区或光标后一个 UAX #29 字素簇(ADR-021)。
    pub(crate) fn delete_forward(&mut self, scene: &mut SceneGraph, node: NodeId) -> bool {
        self.apply_edit_splice(
            scene,
            node,
            EditKind::Delete,
            true,
            |content, caret, selection| match selection {
                Some(range) => Some(range),
                None => {
                    let next = forma_text::editing::next_grapheme_boundary(content, caret);
                    (next != caret).then_some((caret, next))
                }
            },
            "",
        )
    }

    /// 词级删除(`Ctrl/Alt + Backspace` / `Ctrl/Alt + Delete`,记录独立可逆 `EditOp`)。
    pub(crate) fn delete_word(
        &mut self,
        scene: &mut SceneGraph,
        node: NodeId,
        forward: bool,
    ) -> bool {
        let kind = if forward {
            EditKind::Delete
        } else {
            EditKind::Backspace
        };
        self.last_edit.remove(node);
        let ok = self.apply_edit_splice(
            scene,
            node,
            kind,
            true,
            |content, caret, selection| match selection {
                Some(range) => Some(range),
                None if forward => {
                    let next = forma_text::editing::next_word_boundary(content, caret);
                    (next != caret).then_some((caret, next))
                }
                None => {
                    let prev = forma_text::editing::prev_word_boundary(content, caret);
                    (prev != caret).then_some((prev, caret))
                }
            },
            "",
        );
        self.last_edit.remove(node);
        ok
    }

    fn apply_caret_and_selection(
        &mut self,
        node: NodeId,
        caret: usize,
        selection: Option<(usize, usize)>,
    ) {
        self.caret.insert(node, caret);
        self.text_edit_anchor.insert(node, caret);
        match selection {
            Some((s, e)) if s != e => {
                self.selection.insert(node, (s, e));
            }
            _ => {
                self.selection.remove(node);
            }
        }
        self.preferred_caret_x.remove(node);
        self.last_edit.remove(node);
    }

    /// 撤销最近一次增量文本编辑步。
    pub(crate) fn undo_text(&mut self, scene: &mut SceneGraph, node: NodeId) -> bool {
        let Some(step) = self.text_history.get_mut(node).and_then(Vec::pop) else {
            return false;
        };
        let Some(first_op) = step.ops.first() else {
            return false;
        };
        let (caret_before, selection_before) = (first_op.caret_before, first_op.selection_before);
        if let Some(leaf) = scene.leaf_texts.get_mut(node) {
            for op in step.ops.iter().rev() {
                op.revert_onto(leaf);
            }
        } else {
            return false;
        }
        self.apply_caret_and_selection(node, caret_before, selection_before);
        push_step(&mut self.text_redo, node, step);
        scene.mark_layout_node_dirty(node);
        let _ = scene.tree.propagate_dirty(node, DirtyFlags::TEXT);
        self.bump_revision();
        true
    }

    /// 重做最近一次被撤销的增量文本编辑步(同步恢复选区)。
    pub(crate) fn redo_text(&mut self, scene: &mut SceneGraph, node: NodeId) -> bool {
        let Some(step) = self.text_redo.get_mut(node).and_then(Vec::pop) else {
            return false;
        };
        let Some(last_op) = step.ops.last() else {
            return false;
        };
        let (caret_after, selection_after) = (last_op.caret_after, last_op.selection_after);
        if let Some(leaf) = scene.leaf_texts.get_mut(node) {
            for op in &step.ops {
                op.apply_onto(leaf);
            }
        } else {
            return false;
        }
        self.apply_caret_and_selection(node, caret_after, selection_after);
        push_step(&mut self.text_history, node, step);
        scene.mark_layout_node_dirty(node);
        let _ = scene.tree.propagate_dirty(node, DirtyFlags::TEXT);
        self.bump_revision();
        true
    }

    pub(crate) fn can_undo(&self, node: NodeId) -> bool {
        self.text_history.get(node).is_some_and(|s| !s.is_empty())
    }

    pub(crate) fn can_redo(&self, node: NodeId) -> bool {
        self.text_redo.get(node).is_some_and(|s| !s.is_empty())
    }

    /// 焦点节点的编辑目标:文档序 DFS 先序查找首个文本叶子(SPEC-02-R2.5)。
    pub(crate) fn text_edit_target(
        &self,
        tree: &NodeArena,
        ax: &AccessibilityTree,
        scene: &SceneGraph,
        node: NodeId,
    ) -> Option<NodeId> {
        if ax.role(node) != Ok(Role::TextInput) {
            return None;
        }
        let mut stack = vec![node];
        while let Some(current) = stack.pop() {
            if scene.leaf_texts.get(current).is_some() {
                return Some(current);
            }
            if let Ok(mut children) = tree.children(current) {
                children.reverse();
                stack.extend(children);
            }
        }
        None
    }

    /// 开始输入法组合(零全文克隆,固定 `orig_end`)。
    pub(crate) fn begin_composition(&mut self, scene: &SceneGraph, node: NodeId) -> bool {
        let Some(leaf) = scene.leaf_texts.get(node) else {
            return false;
        };
        let len = leaf.content.len();
        let caret_before = self.caret.get(node).copied().unwrap_or(0).min(len);
        let selection_before = self.selection.get(node).copied();
        self.composition.remove(node);
        let (start, orig_end) = match selection_before {
            Some((s, e)) if s != e => (
                leaf.content.floor_char_boundary(s.min(len)),
                leaf.content.floor_char_boundary(e.min(len)),
            ),
            _ => (caret_before, caret_before),
        };
        let (start, orig_end) = if start <= orig_end {
            (start, orig_end)
        } else {
            (orig_end, start)
        };
        self.composition.insert(
            node,
            CompositionState {
                start,
                orig_end,
                caret_before,
                selection_before,
                active_op: None,
            },
        );
        true
    }

    /// 更新输入法预编辑文本:先回滚上一个 `active_op` 再从不可变 `[start, orig_end)` 重插。
    pub(crate) fn update_composition(
        &mut self,
        scene: &mut SceneGraph,
        node: NodeId,
        preedit: &str,
    ) -> bool {
        if self.composition.get(node).is_none() && !self.begin_composition(scene, node) {
            return false;
        }
        let Some(mut state) = self.composition.remove(node) else {
            return false;
        };
        let Some(leaf) = scene.leaf_texts.get_mut(node) else {
            return false;
        };
        if let Some(prev) = state.active_op.take() {
            prev.revert_onto(leaf);
        }
        let new_caret = state.start.saturating_add(preedit.len());
        let op = apply_splice_with_op(
            leaf,
            state.start,
            state.orig_end,
            preedit,
            state.caret_before,
            new_caret,
            state.selection_before,
            None,
        );
        state.active_op = Some(op);
        self.composition.insert(node, state);
        self.apply_caret_and_selection(node, new_caret, None);
        scene.mark_layout_node_dirty(node);
        let _ = scene.tree.propagate_dirty(node, DirtyFlags::TEXT);
        self.bump_revision();
        true
    }

    /// 提交输入法组合(整体作为单个增量撤销步入史)。
    pub(crate) fn commit_composition(
        &mut self,
        scene: &mut SceneGraph,
        node: NodeId,
        final_text: &str,
    ) -> bool {
        let Some(mut state) = self.composition.remove(node) else {
            return false;
        };
        let Some(leaf) = scene.leaf_texts.get_mut(node) else {
            return false;
        };
        if let Some(prev) = state.active_op.take() {
            prev.revert_onto(leaf);
        }
        if state.start == state.orig_end && final_text.is_empty() {
            self.apply_caret_and_selection(node, state.caret_before, state.selection_before);
            scene.mark_layout_node_dirty(node);
            let _ = scene.tree.propagate_dirty(node, DirtyFlags::TEXT);
            self.bump_revision();
            return true;
        }
        let new_caret = state.start.saturating_add(final_text.len());
        let op = apply_splice_with_op(
            leaf,
            state.start,
            state.orig_end,
            final_text,
            state.caret_before,
            new_caret,
            state.selection_before,
            None,
        );
        push_step(&mut self.text_history, node, EditStep { ops: vec![op] });
        self.text_redo.remove(node);
        self.apply_caret_and_selection(node, new_caret, None);
        scene.mark_layout_node_dirty(node);
        let _ = scene.tree.propagate_dirty(node, DirtyFlags::TEXT);
        self.bump_revision();
        true
    }

    /// 取消输入法组合(回滚 `active_op`,不产生历史)。
    pub(crate) fn cancel_composition(&mut self, scene: &mut SceneGraph, node: NodeId) -> bool {
        let Some(mut state) = self.composition.remove(node) else {
            return false;
        };
        if let Some(prev) = state.active_op.take()
            && let Some(leaf) = scene.leaf_texts.get_mut(node)
        {
            prev.revert_onto(leaf);
        }
        self.apply_caret_and_selection(node, state.caret_before, state.selection_before);
        scene.mark_layout_node_dirty(node);
        let _ = scene.tree.propagate_dirty(node, DirtyFlags::TEXT);
        self.bump_revision();
        true
    }
}
