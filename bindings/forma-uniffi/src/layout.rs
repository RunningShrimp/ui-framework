//! Standalone cross-language layout engine (`FormaLayoutEngine`) with dual-mode
//! text measurement: built-in Parley (`forma-text`) or host [`ForeignTextMeasurer`] (`ADR-019`).

use std::cell::RefCell;
use std::collections::{BTreeMap, BTreeSet};
use std::sync::{Arc, Mutex};

thread_local! {
    static ACTIVE_ENGINES: RefCell<Vec<usize>> = const { RefCell::new(Vec::new()) };
}

struct ActiveEngineGuard {
    token: usize,
}

impl ActiveEngineGuard {
    fn enter(engine: &FormaLayoutEngine) -> Self {
        // Pure address identity token (never dereferenced) to detect same-thread reentrancy
        // while allowing concurrent callers from other threads to block normally.
        let token = std::ptr::from_ref(engine).addr();
        ACTIVE_ENGINES.with(|active| active.borrow_mut().push(token));
        Self { token }
    }
}

impl Drop for ActiveEngineGuard {
    fn drop(&mut self) {
        ACTIVE_ENGINES.with(|active| {
            let mut stack = active.borrow_mut();
            if let Some(pos) = stack.iter().rposition(|&entry| entry == self.token) {
                stack.remove(pos);
            }
        });
    }
}

use forma_kernel::{InsertPos, NodeArena, NodeId, NodeTable};
use forma_layout::{
    Layout, LayoutCacheTable, LeafFontFamily, LeafText, LeafTextAlign, LeafTextBridge,
    LeafTextDirection, LeafTextOverflow, Size, StyleTable, run_layout_with_text,
};
use forma_runtime::TextBridgeAdapter;
use forma_text::TextEngine;

use crate::error::FormaFfiError;
use crate::types::{
    FfiEdgeInsets, FfiLayoutBox, FfiLayoutStyle, FfiNodeLayout, FfiRect, FfiSize, pack_node_id,
    unpack_node_id,
};

/// Host-implemented synchronous text measurement callback (zero thread hop).
#[uniffi::export(with_foreign)]
pub trait ForeignTextMeasurer: Send + Sync {
    /// Measure `text` at `font_size` (px), optionally wrapped to `max_width`.
    fn measure_text(&self, text: String, font_size: f32, max_width: Option<f32>) -> FfiSize;
}

struct ForeignBridge<'a> {
    measurer: &'a dyn ForeignTextMeasurer,
    texts: &'a NodeTable<LeafText>,
}

impl LeafTextBridge for ForeignBridge<'_> {
    fn leaf_text(&mut self, node: NodeId) -> Option<LeafText> {
        self.texts.get(node).cloned()
    }

    fn measure(&mut self, leaf: &LeafText, available: Option<f32>) -> (f32, f32) {
        let size = self
            .measurer
            .measure_text(leaf.content.clone(), leaf.font_size, available);
        (size.width.max(0.0), size.height.max(0.0))
    }
}

struct LayoutEngineInner {
    tree: NodeArena,
    /// Stored as flat `FfiLayoutStyle` because `taffy::Style` carries a non-`Send` raw pointer (`CompactLengthInner`).
    styles: BTreeMap<NodeId, FfiLayoutStyle>,
    cache: LayoutCacheTable,
    texts: NodeTable<LeafText>,
    live_nodes: BTreeSet<NodeId>,
    text_engine: Option<TextEngine>,
    foreign_measurer: Option<Arc<dyn ForeignTextMeasurer>>,
    last_root: Option<NodeId>,
}

impl LayoutEngineInner {
    fn new(with_builtin_text: bool) -> Self {
        let text_engine = with_builtin_text.then(TextEngine::new);
        Self {
            tree: NodeArena::new(),
            styles: BTreeMap::new(),
            cache: LayoutCacheTable::new(),
            texts: NodeTable::new(),
            live_nodes: BTreeSet::new(),
            text_engine,
            foreign_measurer: None,
            last_root: None,
        }
    }

    fn content_size(layout: Layout) -> FfiSize {
        FfiSize {
            width: (layout.size.width
                - layout.padding.left
                - layout.padding.right
                - layout.border.left
                - layout.border.right)
                .max(0.0),
            height: (layout.size.height
                - layout.padding.top
                - layout.padding.bottom
                - layout.border.top
                - layout.border.bottom)
                .max(0.0),
        }
    }

    fn layout_to_box(layout: Layout) -> FfiLayoutBox {
        FfiLayoutBox {
            rect: FfiRect {
                x: layout.location.x,
                y: layout.location.y,
                width: layout.size.width,
                height: layout.size.height,
            },
            content_size: Self::content_size(layout),
            padding: FfiEdgeInsets {
                top: layout.padding.top,
                right: layout.padding.right,
                bottom: layout.padding.bottom,
                left: layout.padding.left,
            },
        }
    }

    fn compute_world_origin(&self, node: NodeId) -> (f32, f32) {
        let mut ox = 0.0f32;
        let mut oy = 0.0f32;
        let mut cur = Some(node);
        while let Some(id) = cur {
            if let Some(layout) = self.cache.final_layout(id) {
                ox += layout.location.x;
                oy += layout.location.y;
            }
            cur = self.tree.parent(id).ok().flatten();
        }
        (ox, oy)
    }

    fn collect_node_layouts(
        &self,
        node: NodeId,
        parent_ox: f32,
        parent_oy: f32,
        out: &mut Vec<FfiNodeLayout>,
    ) -> Result<(), FormaFfiError> {
        let layout = self
            .cache
            .final_layout(node)
            .ok_or_else(|| FormaFfiError::InvalidInput {
                message: format!("layout missing for node {}", pack_node_id(node)),
            })?;
        let wx = parent_ox + layout.location.x;
        let wy = parent_oy + layout.location.y;
        out.push(FfiNodeLayout {
            node_id: pack_node_id(node),
            rect: FfiRect {
                x: layout.location.x,
                y: layout.location.y,
                width: layout.size.width,
                height: layout.size.height,
            },
            world_rect: FfiRect {
                x: wx,
                y: wy,
                width: layout.size.width,
                height: layout.size.height,
            },
            content_size: Self::content_size(layout),
            padding: FfiEdgeInsets {
                top: layout.padding.top,
                right: layout.padding.right,
                bottom: layout.padding.bottom,
                left: layout.padding.left,
            },
        });
        for child in self.tree.children(node)? {
            self.collect_node_layouts(child, wx, wy, out)?;
        }
        Ok(())
    }

    fn run_layout(&mut self, root: NodeId, width: f32, height: f32) -> Result<(), FormaFfiError> {
        if !width.is_finite() || !height.is_finite() || width < 0.0 || height < 0.0 {
            return Err(FormaFfiError::InvalidInput {
                message: format!("invalid layout viewport: {width}x{height}"),
            });
        }
        let viewport = Size { width, height };
        let mut style_table = StyleTable::new();
        for (&id, s) in &self.styles {
            style_table.insert(id, s.to_taffy_style());
        }
        if let Some(measurer) = self.foreign_measurer.clone() {
            let mut bridge = ForeignBridge {
                measurer: measurer.as_ref(),
                texts: &self.texts,
            };
            run_layout_with_text(
                &self.tree,
                root,
                viewport,
                &style_table,
                &mut self.cache,
                Some(&mut bridge),
                None,
            )?;
        } else if let Some(ref mut text_engine) = self.text_engine {
            let mut bridge = TextBridgeAdapter::new(text_engine, &self.texts);
            run_layout_with_text(
                &self.tree,
                root,
                viewport,
                &style_table,
                &mut self.cache,
                Some(&mut bridge),
                None,
            )?;
        } else {
            run_layout_with_text(
                &self.tree,
                root,
                viewport,
                &style_table,
                &mut self.cache,
                None,
                None,
            )?;
        }
        self.last_root = Some(root);
        Ok(())
    }

    fn collect_subtree(&self, node: NodeId, out: &mut Vec<NodeId>) {
        out.push(node);
        if let Ok(children) = self.tree.children(node) {
            for child in children {
                self.collect_subtree(child, out);
            }
        }
    }
}

/// Standalone embeddable layout engine exported via UniFFI (`ADR-019`).
#[derive(uniffi::Object)]
pub struct FormaLayoutEngine {
    inner: Mutex<LayoutEngineInner>,
}

impl Default for FormaLayoutEngine {
    fn default() -> Self {
        Self::new()
    }
}

#[uniffi::export]
impl FormaLayoutEngine {
    /// Create a layout engine with no built-in text engine (style-driven or foreign measurer).
    #[uniffi::constructor]
    pub fn new() -> Self {
        Self {
            inner: Mutex::new(LayoutEngineInner::new(false)),
        }
    }

    /// Create a layout engine wired to the built-in Parley `forma-text` engine.
    #[uniffi::constructor]
    pub fn new_with_builtin_text() -> Self {
        Self {
            inner: Mutex::new(LayoutEngineInner::new(true)),
        }
    }

    /// Install or clear a synchronous host [`ForeignTextMeasurer`] callback.
    pub fn set_text_measurer(
        &self,
        measurer: Option<Arc<dyn ForeignTextMeasurer>>,
    ) -> Result<(), FormaFfiError> {
        let mut inner = self.lock_inner()?;
        inner.foreign_measurer = measurer;
        inner.cache.clear();
        Ok(())
    }

    /// Create a layout node with the given style and return its packed `NodeId`.
    pub fn create_node(&self, style: FfiLayoutStyle) -> Result<u64, FormaFfiError> {
        let mut inner = self.lock_inner()?;
        let id = inner.tree.create_node();
        inner.styles.insert(id, style);
        inner.live_nodes.insert(id);
        Ok(pack_node_id(id))
    }

    /// Create a text leaf node carrying `text`, `font_size` (px), and `style`.
    pub fn create_text_leaf(
        &self,
        text: String,
        font_size: f32,
        style: FfiLayoutStyle,
    ) -> Result<u64, FormaFfiError> {
        if !font_size.is_finite() || font_size <= 0.0 {
            return Err(FormaFfiError::InvalidInput {
                message: format!("invalid font_size: {font_size}"),
            });
        }
        let mut inner = self.lock_inner()?;
        let id = inner.tree.create_node();
        inner.styles.insert(id, style);
        inner.texts.insert(
            id,
            LeafText {
                content: text,
                font_size,
                weight: 400,
                line_height_px: None,
                spans: Vec::new(),
                multiline: false,
                align: LeafTextAlign::default(),
                overflow: LeafTextOverflow::default(),
                max_lines: None,
                italic: false,
                font_family: LeafFontFamily::default(),
                scale_factor: 1.0,
                direction: LeafTextDirection::Auto,
                locale: None,
            },
        );
        inner.live_nodes.insert(id);
        Ok(pack_node_id(id))
    }

    /// Update the layout style of an existing node.
    pub fn set_style(&self, node_id: u64, style: FfiLayoutStyle) -> Result<(), FormaFfiError> {
        let id = unpack_node_id(node_id);
        let mut inner = self.lock_inner()?;
        inner.tree.flags(id)?;
        inner.styles.insert(id, style);
        inner.cache.clear();
        Ok(())
    }

    /// Set or update the text payload on an existing node.
    pub fn set_text(
        &self,
        node_id: u64,
        text: String,
        font_size: f32,
    ) -> Result<(), FormaFfiError> {
        if !font_size.is_finite() || font_size <= 0.0 {
            return Err(FormaFfiError::InvalidInput {
                message: format!("invalid font_size: {font_size}"),
            });
        }
        let id = unpack_node_id(node_id);
        let mut inner = self.lock_inner()?;
        inner.tree.flags(id)?;
        inner.texts.insert(
            id,
            LeafText {
                content: text,
                font_size,
                weight: 400,
                line_height_px: None,
                spans: Vec::new(),
                multiline: false,
                align: LeafTextAlign::default(),
                overflow: LeafTextOverflow::default(),
                max_lines: None,
                italic: false,
                font_family: LeafFontFamily::default(),
                scale_factor: 1.0,
                direction: LeafTextDirection::Auto,
                locale: None,
            },
        );
        inner.cache.clear();
        Ok(())
    }

    /// Insert `child_id` under `parent_id` at `index` (or append when `None`).
    pub fn insert_child(
        &self,
        parent_id: u64,
        child_id: u64,
        index: Option<u32>,
    ) -> Result<(), FormaFfiError> {
        let parent = unpack_node_id(parent_id);
        let child = unpack_node_id(child_id);
        let pos = index.map_or(InsertPos::Append, InsertPos::At);
        let mut inner = self.lock_inner()?;
        inner.tree.insert_child(parent, child, pos)?;
        inner.cache.clear();
        Ok(())
    }

    /// Remove `node_id` and its entire subtree, returning the number of removed nodes.
    pub fn remove_subtree(&self, node_id: u64) -> Result<u32, FormaFfiError> {
        let id = unpack_node_id(node_id);
        let mut inner = self.lock_inner()?;
        inner.tree.flags(id)?;
        let mut to_remove = Vec::new();
        inner.collect_subtree(id, &mut to_remove);
        let removed = inner.tree.remove_subtree(id)?;
        for node in to_remove {
            inner.styles.remove(&node);
            inner.texts.remove(node);
            inner.cache.remove_node(node);
            inner.live_nodes.remove(&node);
        }
        if inner.last_root == Some(id) {
            inner.last_root = None;
        }
        Ok(removed)
    }

    /// Compute layout for the tree rooted at `root_id` inside `width × height`.
    pub fn compute_layout(
        &self,
        root_id: u64,
        width: f32,
        height: f32,
    ) -> Result<(), FormaFfiError> {
        let root = unpack_node_id(root_id);
        let mut inner = self.lock_inner()?;
        let _active = ActiveEngineGuard::enter(self);
        inner.run_layout(root, width, height)
    }

    /// Read the computed local layout box for a single node.
    pub fn get_layout(&self, node_id: u64) -> Result<FfiLayoutBox, FormaFfiError> {
        let id = unpack_node_id(node_id);
        let inner = self.lock_inner()?;
        inner.tree.flags(id)?;
        let layout = inner
            .cache
            .final_layout(id)
            .ok_or_else(|| FormaFfiError::InvalidInput {
                message: format!("layout not computed for node {node_id}"),
            })?;
        Ok(LayoutEngineInner::layout_to_box(layout))
    }

    /// Compute layout and return every node's local and world coordinates in one FFI call.
    pub fn compute_all_layouts(
        &self,
        root_id: u64,
        width: f32,
        height: f32,
    ) -> Result<Vec<FfiNodeLayout>, FormaFfiError> {
        let root = unpack_node_id(root_id);
        let mut inner = self.lock_inner()?;
        let active = ActiveEngineGuard::enter(self);
        inner.run_layout(root, width, height)?;
        drop(active);
        let (ox, oy) = inner
            .tree
            .parent(root)
            .ok()
            .flatten()
            .map_or((0.0, 0.0), |p| inner.compute_world_origin(p));
        let mut out = Vec::with_capacity(inner.live_nodes.len());
        inner.collect_node_layouts(root, ox, oy, &mut out)?;
        Ok(out)
    }

    /// Return the number of currently live layout nodes.
    pub fn node_count(&self) -> Result<u32, FormaFfiError> {
        let inner = self.lock_inner()?;
        Ok(u32::try_from(inner.live_nodes.len()).unwrap_or(u32::MAX))
    }
}

impl FormaLayoutEngine {
    fn lock_inner(&self) -> Result<std::sync::MutexGuard<'_, LayoutEngineInner>, FormaFfiError> {
        let token = std::ptr::from_ref(self).addr();
        let is_reentrant = ACTIVE_ENGINES.with(|active| active.borrow().contains(&token));
        if is_reentrant {
            // ForeignTextMeasurer runs synchronously while this thread holds the mutex; fail fast
            // instead of self-deadlocking, while leaving cross-thread callers free to block.
            return Err(FormaFfiError::InvalidInput {
                message: "reentrant FormaLayoutEngine call from ForeignTextMeasurer".into(),
            });
        }
        self.inner.lock().map_err(|_| FormaFfiError::Internal {
            message: "layout engine mutex poisoned".into(),
        })
    }
}

#[cfg(test)]
#[allow(clippy::unwrap_used, clippy::expect_used)]
mod tests {
    use std::sync::Weak;

    use super::*;
    use crate::types::{
        FfiAlign, FfiDisplay, FfiFlexDirection, FfiFlexWrap, FfiJustify, FfiOverflow,
    };

    fn default_style() -> FfiLayoutStyle {
        FfiLayoutStyle {
            display: FfiDisplay::Flex,
            flex_direction: FfiFlexDirection::Column,
            flex_wrap: FfiFlexWrap::NoWrap,
            justify_content: FfiJustify::Start,
            align_items: FfiAlign::Stretch,
            overflow: FfiOverflow::Visible,
            width: None,
            height: None,
            min_width: None,
            min_height: None,
            max_width: None,
            max_height: None,
            padding: FfiEdgeInsets::default(),
            margin: FfiEdgeInsets::default(),
            gap: 0.0,
            flex_grow: 0.0,
            flex_shrink: 1.0,
        }
    }

    struct ReentrantMeasurer {
        engine: Mutex<Option<Weak<FormaLayoutEngine>>>,
        observed_err: Mutex<Option<FormaFfiError>>,
    }

    impl ForeignTextMeasurer for ReentrantMeasurer {
        fn measure_text(&self, _text: String, _font_size: f32, _max_width: Option<f32>) -> FfiSize {
            let engine = self
                .engine
                .lock()
                .unwrap()
                .as_ref()
                .and_then(Weak::upgrade)
                .expect("layout engine alive during measure_text");
            let err = engine
                .node_count()
                .expect_err("reentrant call must fail instead of deadlocking");
            *self.observed_err.lock().unwrap() = Some(err);
            FfiSize {
                width: 40.0,
                height: 16.0,
            }
        }
    }

    #[test]
    fn reentrant_foreign_text_measurer_returns_invalid_input_instead_of_deadlocking() {
        let engine = Arc::new(FormaLayoutEngine::new());
        let measurer = Arc::new(ReentrantMeasurer {
            engine: Mutex::new(Some(Arc::downgrade(&engine))),
            observed_err: Mutex::new(None),
        });
        engine.set_text_measurer(Some(measurer.clone())).unwrap();

        let root = engine
            .create_node(FfiLayoutStyle {
                width: Some(200.0),
                height: Some(100.0),
                ..default_style()
            })
            .unwrap();
        let leaf = engine
            .create_text_leaf("Measure me".into(), 14.0, default_style())
            .unwrap();
        engine.insert_child(root, leaf, None).unwrap();

        engine.compute_layout(root, 200.0, 100.0).unwrap();
        assert_eq!(
            *measurer.observed_err.lock().unwrap(),
            Some(FormaFfiError::InvalidInput {
                message: "reentrant FormaLayoutEngine call from ForeignTextMeasurer".into(),
            })
        );
        // Ensure the mutex was cleanly released after layout finished.
        assert_eq!(engine.node_count().unwrap(), 2);
    }

    struct BlockingMeasurer {
        blocked_once: std::sync::atomic::AtomicBool,
        entered_tx: std::sync::mpsc::SyncSender<()>,
        release_rx: Mutex<std::sync::mpsc::Receiver<()>>,
    }

    impl ForeignTextMeasurer for BlockingMeasurer {
        fn measure_text(&self, _text: String, _font_size: f32, _max_width: Option<f32>) -> FfiSize {
            if !self
                .blocked_once
                .swap(true, std::sync::atomic::Ordering::Relaxed)
            {
                let _ = self.entered_tx.send(());
                let _ = self.release_rx.lock().unwrap().recv();
            }
            FfiSize {
                width: 40.0,
                height: 16.0,
            }
        }
    }

    #[test]
    fn concurrent_layout_engine_call_blocks_cleanly_and_returns_ok() {
        let engine = Arc::new(FormaLayoutEngine::new());
        let (entered_tx, entered_rx) = std::sync::mpsc::sync_channel(1);
        let (release_tx, release_rx) = std::sync::mpsc::sync_channel(1);
        let (t2_ready_tx, t2_ready_rx) = std::sync::mpsc::sync_channel(1);
        engine
            .set_text_measurer(Some(Arc::new(BlockingMeasurer {
                blocked_once: std::sync::atomic::AtomicBool::new(false),
                entered_tx,
                release_rx: Mutex::new(release_rx),
            })))
            .unwrap();

        let root = engine
            .create_node(FfiLayoutStyle {
                width: Some(200.0),
                height: Some(100.0),
                ..default_style()
            })
            .unwrap();
        let leaf = engine
            .create_text_leaf("Block briefly".into(), 14.0, default_style())
            .unwrap();
        engine.insert_child(root, leaf, None).unwrap();

        let engine_t1 = Arc::clone(&engine);
        let t1 = std::thread::spawn(move || engine_t1.compute_layout(root, 200.0, 100.0));
        entered_rx.recv().unwrap();

        let engine_t2 = Arc::clone(&engine);
        let t2 = std::thread::spawn(move || {
            let _ = t2_ready_tx.send(());
            engine_t2.node_count()
        });
        t2_ready_rx.recv().unwrap();
        std::thread::sleep(std::time::Duration::from_millis(20));

        release_tx.send(()).unwrap();
        assert_eq!(t1.join().unwrap(), Ok(()));
        assert_eq!(t2.join().unwrap(), Ok(2));
    }
}
