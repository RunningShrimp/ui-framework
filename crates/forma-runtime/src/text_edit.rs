//! 文本编辑与字形缓存服务(`TextEditorService`, SPEC-02-R2.1/R2.5)。
//!
//! 集中管理光标、选区、锚点、撤销/重做历史、IME 组合态以及字形轮廓缓存。
//! 修复 `text_edit_target` 的逆序 DFS Bug(保证返回文档序首个文本叶子)。

use std::collections::BTreeMap;

use forma_kernel::{AccessibilityTree, DirtyFlags, Key, NodeArena, NodeId, Path, Rect, Role};
use forma_layout::LeafSpan;

use crate::scene::SceneGraph;

/// 文本编辑历史深度上限(文本 M8.3;超出丢弃最旧快照)。
pub const MAX_EDIT_HISTORY: usize = 32;

/// 一次文本编辑前的快照(文本 M8.3;undo 用)。
#[derive(Clone, Debug, Default)]
pub(crate) struct EditSnapshot {
    content: String,
    caret: usize,
    selection: Option<(usize, usize)>,
    spans: Vec<LeafSpan>,
}

/// 文本编辑类型(文本 M8.3b:同类连续编辑合并为一个撤销步)。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum EditKind {
    Insert,
    Backspace,
    Delete,
}

/// 输入法组合态(文本 M8.4):预编辑文本内联进内容,提交时整体替换并只记一个撤销步。
#[derive(Clone, Debug)]
pub(crate) struct CompositionState {
    snapshot: EditSnapshot,
    start: usize,
    end: usize,
}

/// 按一次「把 `[at, at + removed)` 替换为 `inserted` 字节」迁移富文本 span。
pub(crate) fn migrate_spans(
    spans: &[LeafSpan],
    at: usize,
    removed: usize,
    inserted: usize,
) -> Vec<LeafSpan> {
    let replace_end = at.saturating_add(removed);
    let delta = inserted as isize - removed as isize;
    let mut out = Vec::with_capacity(spans.len());
    for span in spans {
        let (start, end) = (span.start as usize, span.end as usize);
        if end <= at {
            out.push(*span);
            continue;
        }
        if start >= replace_end {
            let start = (start as isize + delta).max(0) as u32;
            let end = (end as isize + delta).max(0) as u32;
            if end > start {
                out.push(LeafSpan {
                    start,
                    end,
                    weight: span.weight,
                    size: span.size,
                    color: span.color,
                    italic: span.italic,
                    underline: span.underline,
                    background: span.background,
                });
            }
            continue;
        }
        let left = start.min(at);
        let right = if end >= replace_end {
            (end as isize + delta).max(0) as usize
        } else {
            at + inserted
        };
        if right > left {
            out.push(LeafSpan {
                start: left as u32,
                end: right as u32,
                weight: span.weight,
                size: span.size,
                color: span.color,
                italic: span.italic,
                underline: span.underline,
                background: span.background,
            });
        }
    }
    out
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
    pub(crate) line_height_bits: Option<u32>,
    pub(crate) spans: Vec<CachedSpanKey>,
    pub(crate) text_scale_bits: u32,
    pub(crate) x_bits: u32,
    pub(crate) y_bits: u32,
    pub(crate) available_bits: u32,
}

/// 文本编辑与字形缓存服务。
#[derive(Default)]
pub(crate) struct TextEditorService {
    /// 文本选区(节点 → `[start, end)` 字节区间)。
    pub(crate) selection: BTreeMap<NodeId, (usize, usize)>,
    /// 选区矩形缓存(节点 → 世界坐标矩形)。
    pub(crate) selection_rects: BTreeMap<NodeId, Vec<Rect>>,
    /// 文本光标请求(节点 → 字节索引)。
    pub(crate) caret: BTreeMap<NodeId, usize>,
    /// 光标矩形缓存(节点 → 世界坐标)。
    pub(crate) caret_rects: BTreeMap<NodeId, Rect>,
    /// 文本编辑锚点(Shift 扩展选区的起点)。
    pub(crate) text_edit_anchor: BTreeMap<NodeId, usize>,
    /// 文本编辑历史栈。
    pub(crate) text_history: BTreeMap<NodeId, Vec<EditSnapshot>>,
    /// 文本重做栈。
    pub(crate) text_redo: BTreeMap<NodeId, Vec<EditSnapshot>>,
    /// 连续编辑合并锚点。
    pub(crate) last_edit: BTreeMap<NodeId, (EditKind, usize)>,
    /// 输入法组合态。
    pub(crate) composition: BTreeMap<NodeId, CompositionState>,
    /// 节点级字形轮廓缓存键。
    pub(crate) glyph_keys: BTreeMap<NodeId, GlyphCacheKey>,
    /// 字形轮廓缓存命中累计。
    pub(crate) glyph_cache_hits: u64,
    /// 字形轮廓缓存未命中(重塑)累计。
    pub(crate) glyph_cache_misses: u64,
    /// 文本节点字形轮廓缓存(节点 → 世界坐标路径)。
    pub(crate) glyphs: BTreeMap<NodeId, Vec<Path>>,
    /// 富文本字形前景色覆盖(与 `glyphs` 等长;仅含 Span 颜色的节点存在)。
    pub(crate) glyph_colors: BTreeMap<NodeId, Vec<Option<[u8; 4]>>>,
    /// 富文本 Span 背景高亮矩形(节点 → 世界坐标矩形与 RGBA8)。
    pub(crate) text_backgrounds: BTreeMap<NodeId, Vec<(Rect, [u8; 4])>>,
    /// 富文本 Span 下划线矩形(节点 → 世界坐标矩形与 RGBA8)。
    pub(crate) text_underlines: BTreeMap<NodeId, Vec<(Rect, [u8; 4])>>,
}

impl TextEditorService {
    pub(crate) fn new() -> Self {
        Self::default()
    }

    /// 原子卸载单节点的全部文本编辑与字形缓存条目。
    pub(crate) fn remove_node(&mut self, node: NodeId) {
        self.selection.remove(&node);
        self.selection_rects.remove(&node);
        self.caret.remove(&node);
        self.caret_rects.remove(&node);
        self.text_edit_anchor.remove(&node);
        self.text_history.remove(&node);
        self.text_redo.remove(&node);
        self.last_edit.remove(&node);
        self.composition.remove(&node);
        self.glyph_keys.remove(&node);
        self.glyphs.remove(&node);
        self.glyph_colors.remove(&node);
        self.text_backgrounds.remove(&node);
        self.text_underlines.remove(&node);
    }

    /// 文本内容变更时将光标/选区对齐新 UTF-8 边界,清理过期预编辑与合并锚点。
    pub(crate) fn on_content_replaced(&mut self, node: NodeId, new_content: &str) {
        for table in [&mut self.caret, &mut self.text_edit_anchor] {
            if let Some(pos) = table.get_mut(&node) {
                *pos = new_content.floor_char_boundary(*pos);
            }
        }
        if let Some((start, end)) = self.selection.get_mut(&node) {
            *start = new_content.floor_char_boundary(*start);
            *end = new_content.floor_char_boundary(*end);
        }
        self.composition.remove(&node);
        self.last_edit.remove(&node);
    }

    /// 设置节点文本选区(字节闭开区间)。
    pub(crate) fn set_selection(
        &mut self,
        scene: &SceneGraph,
        node: NodeId,
        start: usize,
        end: usize,
    ) {
        let range = scene.leaf_texts.get(&node).map_or((start, end), |leaf| {
            (
                leaf.content.floor_char_boundary(start),
                leaf.content.floor_char_boundary(end),
            )
        });
        self.selection.insert(node, range);
    }

    /// 清除节点文本选区。
    pub(crate) fn clear_selection(&mut self, node: NodeId) {
        self.selection.remove(&node);
    }

    /// 设置节点文本光标(字节索引)并同步重置锚点。
    pub(crate) fn set_caret(&mut self, scene: &SceneGraph, node: NodeId, byte_index: usize) {
        let byte_index = scene.leaf_texts.get(&node).map_or(byte_index, |leaf| {
            leaf.content.floor_char_boundary(byte_index)
        });
        self.caret.insert(node, byte_index);
        self.text_edit_anchor.insert(node, byte_index);
        self.last_edit.remove(&node);
    }

    /// 清除节点文本光标。
    pub(crate) fn clear_caret(&mut self, node: NodeId) {
        self.caret.remove(&node);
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
        let Some(leaf) = scene.leaf_texts.get(&node) else {
            return false;
        };
        let text = &leaf.content;
        let len = text.len();
        let current = self.caret.get(&node).copied().unwrap_or(0).min(len);
        let next = match key {
            Key::ArrowLeft => forma_text::editing::prev_grapheme_boundary(text, current),
            Key::ArrowRight => forma_text::editing::next_grapheme_boundary(text, current),
            Key::Home => 0,
            Key::End => len,
            _ => return false,
        };
        if shift {
            let anchor = self
                .text_edit_anchor
                .get(&node)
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
                self.selection.remove(&node);
            } else {
                self.selection.insert(node, (start, end));
            }
        } else {
            self.caret.insert(node, next);
            self.text_edit_anchor.insert(node, next);
            self.selection.remove(&node);
        }
        self.last_edit.remove(&node);
        true
    }

    /// 记录一次编辑快照(深度超限丢最旧)。
    fn push_edit_snapshot(
        &mut self,
        scene: &SceneGraph,
        node: NodeId,
        content: &str,
        caret: usize,
    ) {
        let selection = self.selection.get(&node).copied();
        let spans = scene
            .leaf_texts
            .get(&node)
            .map(|leaf| leaf.spans.clone())
            .unwrap_or_default();
        let history = self.text_history.entry(node).or_default();
        if history.len() >= MAX_EDIT_HISTORY {
            history.remove(0);
        }
        history.push(EditSnapshot {
            content: content.to_owned(),
            caret,
            selection,
            spans,
        });
    }

    /// 在文本节点插入字符(有选区时替换选区)。
    pub(crate) fn insert_text(&mut self, scene: &mut SceneGraph, node: NodeId, text: &str) -> bool {
        if text.is_empty() {
            return false;
        }
        let Some(leaf) = scene.leaf_texts.get(&node) else {
            return false;
        };
        let content = leaf.content.clone();
        let caret = self
            .caret
            .get(&node)
            .copied()
            .unwrap_or(0)
            .min(content.len());
        self.composition.remove(&node);
        let merged = !self.selection.contains_key(&node)
            && self.last_edit.get(&node) == Some(&(EditKind::Insert, caret));
        if !merged {
            self.push_edit_snapshot(scene, node, &content, caret);
        }
        self.text_redo.remove(&node);
        let (start, end) = match self.selection.get(&node).copied() {
            Some((s, e)) => (s.min(content.len()), e.min(content.len())),
            None => (caret, caret),
        };
        let (start, end) = if start <= end {
            (start, end)
        } else {
            (end, start)
        };
        let mut updated = String::with_capacity(content.len() + text.len());
        updated.push_str(&content[..start]);
        updated.push_str(text);
        updated.push_str(&content[end..]);
        let new_caret = start + text.len();
        if let Some(leaf) = scene.leaf_texts.get_mut(&node) {
            leaf.spans = migrate_spans(&leaf.spans, start, end - start, text.len());
            leaf.content = updated;
        }
        self.caret.insert(node, new_caret);
        self.text_edit_anchor.insert(node, new_caret);
        self.selection.remove(&node);
        self.last_edit.insert(node, (EditKind::Insert, new_caret));
        scene.mark_layout_node_dirty(node);
        let _ = scene.tree.propagate_dirty(node, DirtyFlags::TEXT);
        true
    }

    /// 退格:删除选区或光标前一个 UAX #29 字素簇(ADR-021)。
    pub(crate) fn backspace(&mut self, scene: &mut SceneGraph, node: NodeId) -> bool {
        let Some(leaf) = scene.leaf_texts.get(&node) else {
            return false;
        };
        let content = leaf.content.clone();
        if content.is_empty() {
            return false;
        }
        let caret = self
            .caret
            .get(&node)
            .copied()
            .unwrap_or(0)
            .min(content.len());
        self.composition.remove(&node);
        let merged = !self.selection.contains_key(&node)
            && self.last_edit.get(&node) == Some(&(EditKind::Backspace, caret));
        if !merged {
            self.push_edit_snapshot(scene, node, &content, caret);
        }
        self.text_redo.remove(&node);
        let (start, end) = match self.selection.get(&node).copied() {
            Some((s, e)) => (s.min(content.len()), e.min(content.len())),
            None => (
                forma_text::editing::prev_grapheme_boundary(&content, caret),
                caret,
            ),
        };
        let (start, end) = if start <= end {
            (start, end)
        } else {
            (end, start)
        };
        let mut updated = String::with_capacity(content.len());
        updated.push_str(&content[..start]);
        updated.push_str(&content[end..]);
        if let Some(leaf) = scene.leaf_texts.get_mut(&node) {
            leaf.spans = migrate_spans(&leaf.spans, start, end - start, 0);
            leaf.content = updated;
        }
        self.caret.insert(node, start);
        self.text_edit_anchor.insert(node, start);
        self.selection.remove(&node);
        self.last_edit.insert(node, (EditKind::Backspace, start));
        scene.mark_layout_node_dirty(node);
        let _ = scene.tree.propagate_dirty(node, DirtyFlags::TEXT);
        true
    }

    /// 前向删除:删除选区或光标后一个 UAX #29 字素簇(ADR-021)。
    pub(crate) fn delete_forward(&mut self, scene: &mut SceneGraph, node: NodeId) -> bool {
        let Some(leaf) = scene.leaf_texts.get(&node) else {
            return false;
        };
        let content = leaf.content.clone();
        if content.is_empty() {
            return false;
        }
        let caret = self
            .caret
            .get(&node)
            .copied()
            .unwrap_or(0)
            .min(content.len());
        let (start, end) = match self.selection.get(&node).copied() {
            Some((s, e)) => (s.min(content.len()), e.min(content.len())),
            None => {
                let next = forma_text::editing::next_grapheme_boundary(&content, caret);
                if next == caret {
                    return false;
                }
                (caret, next)
            }
        };
        let (start, end) = if start <= end {
            (start, end)
        } else {
            (end, start)
        };
        self.composition.remove(&node);
        let merged = !self.selection.contains_key(&node)
            && self.last_edit.get(&node) == Some(&(EditKind::Delete, caret));
        if !merged {
            self.push_edit_snapshot(scene, node, &content, caret);
        }
        self.text_redo.remove(&node);
        let mut updated = String::with_capacity(content.len());
        updated.push_str(&content[..start]);
        updated.push_str(&content[end..]);
        if let Some(leaf) = scene.leaf_texts.get_mut(&node) {
            leaf.spans = migrate_spans(&leaf.spans, start, end - start, 0);
            leaf.content = updated;
        }
        self.caret.insert(node, start);
        self.text_edit_anchor.insert(node, start);
        self.selection.remove(&node);
        self.last_edit.insert(node, (EditKind::Delete, start));
        scene.mark_layout_node_dirty(node);
        let _ = scene.tree.propagate_dirty(node, DirtyFlags::TEXT);
        true
    }

    /// 撤销最近一次文本编辑。
    pub(crate) fn undo_text(&mut self, scene: &mut SceneGraph, node: NodeId) -> bool {
        let Some(leaf) = scene.leaf_texts.get(&node) else {
            return false;
        };
        let content = leaf.content.clone();
        let caret_now = self
            .caret
            .get(&node)
            .copied()
            .unwrap_or(0)
            .min(content.len());
        let selection_now = self.selection.get(&node).copied();
        let Some(snapshot) = self.text_history.get_mut(&node).and_then(Vec::pop) else {
            return false;
        };
        let spans_now = scene
            .leaf_texts
            .get(&node)
            .map(|leaf| leaf.spans.clone())
            .unwrap_or_default();
        let redo = self.text_redo.entry(node).or_default();
        if redo.len() >= MAX_EDIT_HISTORY {
            redo.remove(0);
        }
        redo.push(EditSnapshot {
            content,
            caret: caret_now,
            selection: selection_now,
            spans: spans_now,
        });
        self.last_edit.remove(&node);
        if let Some(leaf) = scene.leaf_texts.get_mut(&node) {
            leaf.content = snapshot.content;
            leaf.spans = snapshot.spans;
        }
        self.caret.insert(node, snapshot.caret);
        self.text_edit_anchor.insert(node, snapshot.caret);
        match snapshot.selection {
            Some((start, end)) => {
                self.selection.insert(node, (start, end));
            }
            None => {
                self.selection.remove(&node);
            }
        }
        scene.mark_layout_node_dirty(node);
        let _ = scene.tree.propagate_dirty(node, DirtyFlags::TEXT);
        true
    }

    /// 重做最近一次被撤销的文本编辑。
    pub(crate) fn redo_text(&mut self, scene: &mut SceneGraph, node: NodeId) -> bool {
        let Some(leaf) = scene.leaf_texts.get(&node) else {
            return false;
        };
        let content = leaf.content.clone();
        let caret_now = self
            .caret
            .get(&node)
            .copied()
            .unwrap_or(0)
            .min(content.len());
        let Some(snapshot) = self.text_redo.get_mut(&node).and_then(Vec::pop) else {
            return false;
        };
        self.push_edit_snapshot(scene, node, &content, caret_now);
        self.last_edit.remove(&node);
        if let Some(leaf) = scene.leaf_texts.get_mut(&node) {
            leaf.content = snapshot.content;
            leaf.spans = snapshot.spans;
        }
        self.caret.insert(node, snapshot.caret);
        self.text_edit_anchor.insert(node, snapshot.caret);
        match snapshot.selection {
            Some((start, end)) => {
                self.selection.insert(node, (start, end));
            }
            None => {
                self.selection.remove(&node);
            }
        }
        scene.mark_layout_node_dirty(node);
        let _ = scene.tree.propagate_dirty(node, DirtyFlags::TEXT);
        true
    }

    pub(crate) fn can_undo(&self, node: NodeId) -> bool {
        self.text_history.get(&node).is_some_and(|s| !s.is_empty())
    }

    pub(crate) fn can_redo(&self, node: NodeId) -> bool {
        self.text_redo.get(&node).is_some_and(|s| !s.is_empty())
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
            if scene.leaf_texts.contains_key(&current) {
                return Some(current);
            }
            if let Ok(mut children) = tree.children(current) {
                // 逆序压栈以保证文档序先序访问,命中首个文本叶子。
                children.reverse();
                stack.extend(children);
            }
        }
        None
    }

    /// 开始输入法组合。
    pub(crate) fn begin_composition(&mut self, scene: &SceneGraph, node: NodeId) -> bool {
        let Some(leaf) = scene.leaf_texts.get(&node) else {
            return false;
        };
        let content = leaf.content.clone();
        let caret = self
            .caret
            .get(&node)
            .copied()
            .unwrap_or(0)
            .min(content.len());
        let selection = self.selection.get(&node).copied();
        self.composition.remove(&node);
        let (start, end) = match selection {
            Some((s, e)) if s != e => (s.min(content.len()), e.min(content.len())),
            _ => (caret, caret),
        };
        let (start, end) = if start <= end {
            (start, end)
        } else {
            (end, start)
        };
        let spans = leaf.spans.clone();
        self.composition.insert(
            node,
            CompositionState {
                snapshot: EditSnapshot {
                    content,
                    caret,
                    selection,
                    spans,
                },
                start,
                end,
            },
        );
        true
    }

    /// 更新输入法预编辑文本。
    pub(crate) fn update_composition(
        &mut self,
        scene: &mut SceneGraph,
        node: NodeId,
        preedit: &str,
    ) -> bool {
        if !self.composition.contains_key(&node) && !self.begin_composition(scene, node) {
            return false;
        }
        let Some(state) = self.composition.get(&node) else {
            return false;
        };
        let (start, end) = (state.start, state.end);
        let Some(leaf) = scene.leaf_texts.get_mut(&node) else {
            return false;
        };
        let content = leaf.content.clone();
        if start > end || end > content.len() {
            return false;
        }
        let mut updated = String::with_capacity(content.len() + preedit.len());
        updated.push_str(&content[..start]);
        updated.push_str(preedit);
        updated.push_str(&content[end..]);
        leaf.content = updated;
        leaf.spans = migrate_spans(&leaf.spans, start, end - start, preedit.len());
        let new_end = start + preedit.len();
        if let Some(state) = self.composition.get_mut(&node) {
            state.end = new_end;
        }
        self.caret.insert(node, new_end);
        self.text_edit_anchor.insert(node, new_end);
        self.selection.remove(&node);
        scene.mark_layout_node_dirty(node);
        let _ = scene.tree.propagate_dirty(node, DirtyFlags::TEXT);
        true
    }

    /// 提交输入法组合(整体作为单个撤销步入史)。
    pub(crate) fn commit_composition(
        &mut self,
        scene: &mut SceneGraph,
        node: NodeId,
        final_text: &str,
    ) -> bool {
        let Some(state) = self.composition.remove(&node) else {
            return false;
        };
        let Some(leaf) = scene.leaf_texts.get(&node) else {
            return false;
        };
        let content = leaf.content.clone();
        let (start, end) = (state.start.min(content.len()), state.end.min(content.len()));
        let mut updated = String::with_capacity(content.len() + final_text.len());
        updated.push_str(&content[..start]);
        updated.push_str(final_text);
        updated.push_str(&content[end..]);
        if let Some(leaf) = scene.leaf_texts.get_mut(&node) {
            leaf.spans = migrate_spans(&leaf.spans, start, end - start, final_text.len());
            leaf.content = updated;
        }
        let new_caret = start + final_text.len();
        self.caret.insert(node, new_caret);
        self.text_edit_anchor.insert(node, new_caret);
        self.selection.remove(&node);
        self.last_edit.remove(&node);
        let history = self.text_history.entry(node).or_default();
        if history.len() >= MAX_EDIT_HISTORY {
            history.remove(0);
        }
        history.push(state.snapshot);
        self.text_redo.remove(&node);
        scene.mark_layout_node_dirty(node);
        let _ = scene.tree.propagate_dirty(node, DirtyFlags::TEXT);
        true
    }

    /// 取消输入法组合(还原快照,不产生历史)。
    pub(crate) fn cancel_composition(&mut self, scene: &mut SceneGraph, node: NodeId) -> bool {
        let Some(state) = self.composition.remove(&node) else {
            return false;
        };
        if let Some(leaf) = scene.leaf_texts.get_mut(&node) {
            leaf.content = state.snapshot.content;
            leaf.spans = state.snapshot.spans;
        }
        self.caret.insert(node, state.snapshot.caret);
        self.text_edit_anchor.insert(node, state.snapshot.caret);
        match state.snapshot.selection {
            Some((start, end)) => {
                self.selection.insert(node, (start, end));
            }
            None => {
                self.selection.remove(&node);
            }
        }
        self.last_edit.remove(&node);
        scene.mark_layout_node_dirty(node);
        let _ = scene.tree.propagate_dirty(node, DirtyFlags::TEXT);
        true
    }
}
