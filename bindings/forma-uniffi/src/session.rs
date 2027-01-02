//! Single-thread Actor session runtime (`FormaSession`) isolating `!Send` engine state (`ADR-019`).

use std::collections::{BTreeMap, BTreeSet, VecDeque};
use std::sync::mpsc::{self, SyncSender};
use std::sync::{Arc, Mutex};
use std::thread::{self, JoinHandle};

use forma_design::{ColorScheme, ContrastMode, Platform, Theme};
use forma_kernel::{
    AxStates, CommandId, DirtyFlags, EventType, InputSource, KeyModifiers, NodeId, ReactiveGraph,
    Role,
};
use forma_layout::{Point, Size};
use forma_render::{CpuBackend, encode_png};
use forma_runtime::ir_schema::CommandNodeId;
use forma_runtime::{
    EngineInput, FrameEngine, UiCommand, UiCommandExecutor, UiEvent, decode_batch, encode_events,
};
use serde_json::json;

use crate::error::FormaFfiError;
use crate::types::{
    FfiColorScheme, FfiContrastMode, FfiDragPhase, FfiEdgeInsets, FfiFoldPosture, FfiFrameReport,
    FfiKey, FfiModifiers, FfiPixelBuffer, FfiPlatform, FfiPointerPhase, FfiRect, FfiResolvedTokens,
    FfiTextGeometrySnapshot, FfiThemeMode, pack_node_id, unpack_node_id,
};

/// Host-implemented push handler invoked for `FUIC` / `FUEV` events during `FormaSession::tick`.
///
/// Node-scoped callbacks ([`Self::on_drag`] and [`Self::on_overlay_closed`]) emit packed
/// generational `NodeId` `u64` values (`((generation as u64) << 32) | (index as u64)`).
/// Live nodes resolve via `UiCommandExecutor`; unmounted nodes resolve from a bounded historical
/// cache so stale events preserve their authentic generation. Events whose `CommandNodeId` was
/// never observed are dropped instead of fabricating a colliding generation-0 `NodeId`.
#[uniffi::export(with_foreign)]
pub trait FfiActionHandler: Send + Sync {
    /// Invoked when a typed command fires.
    fn on_command(&self, command_id: u64);
    /// Invoked when a local callback ID fires.
    fn on_callback(&self, callback_id: u32);
    /// Invoked on drag lifecycle updates (`node_id` is a packed generational `NodeId`;
    /// `dx`/`dy` are cumulative from drag begin in dp).
    fn on_drag(&self, node_id: u64, phase: FfiDragPhase, dx: f32, dy: f32);
    /// Invoked when an overlay portal closes (`node_id` is a packed generational `NodeId`).
    fn on_overlay_closed(&self, node_id: u64);
    /// Invoked when a registered keyboard shortcut matches a command.
    fn on_key_shortcut(&self, command_id: u64);
}

type Reply<T> = SyncSender<Result<T, FormaFfiError>>;

/// Maximum buffered `FUEV` events kept when no `FfiActionHandler` is attached.
const MAX_PENDING_EVENTS: usize = 4096;
/// Maximum historical `CommandNodeId -> packed NodeId` entries kept after unmount.
const MAX_HISTORICAL_NODE_IDS: usize = 4096;
/// Maximum live `FUIC` nodes permitted in a single `FormaSession`.
const MAX_SESSION_NODES: usize = 16_384;

#[derive(Default)]
struct HistoricalNodeIds {
    map: BTreeMap<CommandNodeId, u64>,
    order: VecDeque<CommandNodeId>,
}

impl HistoricalNodeIds {
    fn record(&mut self, cmd_id: CommandNodeId, packed: u64) {
        if let Some(prev) = self.map.insert(cmd_id, packed) {
            if prev == packed {
                return;
            }
            // Refresh FIFO position so eviction drops the oldest recorded mapping.
            self.order.retain(|&id| id != cmd_id);
        } else if self.map.len() > MAX_HISTORICAL_NODE_IDS
            && let Some(oldest) = self.order.pop_front()
        {
            self.map.remove(&oldest);
        }
        self.order.push_back(cmd_id);
    }

    fn get(&self, cmd_id: CommandNodeId) -> Option<u64> {
        self.map.get(&cmd_id).copied()
    }
}

enum ResolvedTickEvent {
    Command(u64),
    Callback(u32),
    Drag {
        node_id: u64,
        phase: u8,
        dx: f32,
        dy: f32,
    },
    OverlayClosed(u64),
    KeyShortcut(u64),
}

struct TickDispatch {
    report: FfiFrameReport,
    handler: Option<Arc<dyn FfiActionHandler>>,
    events: Vec<ResolvedTickEvent>,
}

enum SessionCmd {
    Resize {
        width: u32,
        height: u32,
        reply: Reply<()>,
    },
    SetPlatform {
        platform: FfiPlatform,
        reply: Reply<()>,
    },
    SetTheme {
        mode: FfiThemeMode,
        reply: Reply<()>,
    },
    SetAppearance {
        color_scheme: FfiColorScheme,
        contrast_mode: FfiContrastMode,
        reduced_motion: bool,
        reply: Reply<()>,
    },
    LoadDtcgThemeJson {
        json: String,
        reply: Reply<String>,
    },
    ResolveTokens {
        reply: Reply<FfiResolvedTokens>,
    },
    ApplyFuic {
        bytes: Vec<u8>,
        reply: Reply<u64>,
    },
    DrainEvents {
        reply: Reply<Vec<u8>>,
    },
    DispatchPointer {
        phase: FfiPointerPhase,
        x: f32,
        y: f32,
        reply: Reply<()>,
    },
    DispatchKey {
        key: FfiKey,
        pressed: bool,
        modifiers: FfiModifiers,
        reply: Reply<()>,
    },
    DispatchKeyModifiers {
        key_name: String,
        modifiers: u8,
        reply: Reply<()>,
    },
    RegisterKeyShortcut {
        key_name: String,
        modifiers: u8,
        command_id: u64,
        reply: Reply<()>,
    },
    DispatchTextInput {
        text: String,
        reply: Reply<bool>,
    },
    BeginComposition {
        reply: Reply<()>,
    },
    UpdateComposition {
        text: String,
        reply: Reply<()>,
    },
    CommitComposition {
        text: String,
        reply: Reply<()>,
    },
    CancelComposition {
        reply: Reply<()>,
    },
    UndoText {
        reply: Reply<bool>,
    },
    RedoText {
        reply: Reply<bool>,
    },
    ScrollBy {
        x: f32,
        y: f32,
        delta_y: f32,
        reply: Reply<bool>,
    },
    Tick {
        reply: Reply<TickDispatch>,
    },
    RenderRgba {
        reply: Reply<FfiPixelBuffer>,
    },
    RenderPng {
        reply: Reply<Vec<u8>>,
    },
    ExportAxTreeJson {
        reply: Reply<String>,
    },
    TakeEncodedAxUpdate {
        reply: Reply<Option<Vec<u8>>>,
    },
    DispatchAxAction {
        node_id: u64,
        action: crate::types::FfiAxAction,
        reply: Reply<bool>,
    },
    HitTest {
        x: f32,
        y: f32,
        reply: Reply<Option<u64>>,
    },
    NodeWorldRect {
        node_id: u64,
        reply: Reply<Option<FfiRect>>,
    },
    FocusedTextGeometry {
        reply: Reply<Option<FfiTextGeometrySnapshot>>,
    },
    ClosestTextByteOffset {
        node_id: u64,
        x: f32,
        y: f32,
        reply: Reply<Option<u32>>,
    },
    SafeArea {
        reply: Reply<FfiEdgeInsets>,
    },
    SetSafeArea {
        insets: FfiEdgeInsets,
        reply: Reply<()>,
    },
    FoldPosture {
        reply: Reply<FfiFoldPosture>,
    },
    SetFoldPosture {
        posture: FfiFoldPosture,
        reply: Reply<()>,
    },
    SetActionHandler {
        handler: Option<Arc<dyn FfiActionHandler>>,
        reply: Reply<()>,
    },
    Shutdown,
}

struct ActorState {
    engine: FrameEngine,
    graph: ReactiveGraph,
    platform: Platform,
    color_scheme: ColorScheme,
    contrast_mode: ContrastMode,
    reduced_motion: bool,
    theme: Arc<Theme>,
    cmd_executor: UiCommandExecutor,
    historical_node_ids: HistoricalNodeIds,
    root: Option<NodeId>,
    action_handler: Option<Arc<dyn FfiActionHandler>>,
    pending_events: Vec<UiEvent>,
    pending_inputs: Vec<EngineInput>,
    last_pointer: Point<f32>,
}

impl ActorState {
    fn new(width: u32, height: u32, platform: FfiPlatform) -> Result<Self, FormaFfiError> {
        let w = validate_dim(width, "width")?;
        let h = validate_dim(height, "height")?;
        let plat = Platform::from(platform);
        let mut engine = FrameEngine::new(Size {
            width: f32::from(w),
            height: f32::from(h),
        });
        engine.set_backend(Box::new(CpuBackend::new(w, h)));
        let theme = Arc::new(Theme::for_platform(
            plat,
            ColorScheme::Light,
            ContrastMode::Standard,
        ));
        let mut state = Self {
            engine,
            graph: ReactiveGraph::new(),
            platform: plat,
            color_scheme: ColorScheme::Light,
            contrast_mode: ContrastMode::Standard,
            reduced_motion: false,
            theme,
            cmd_executor: UiCommandExecutor::with_max_nodes(MAX_SESSION_NODES),
            historical_node_ids: HistoricalNodeIds::default(),
            root: None,
            action_handler: None,
            pending_events: Vec::new(),
            pending_inputs: Vec::new(),
            last_pointer: Point { x: 0.0, y: 0.0 },
        };
        state.apply_theme(Arc::clone(&state.theme))?;
        Ok(state)
    }

    fn apply_theme(&mut self, mut theme: Arc<Theme>) -> Result<(), FormaFfiError> {
        if self.reduced_motion {
            // Re-zero DTCG-supplied or overlaid durations so `reduced_motion` stays enforced.
            let next = Arc::make_mut(&mut theme);
            next.tokens.motion.standard_ms = 0;
            next.tokens.motion.emphasized_ms = 0;
            let zero_spatial = forma_design::SpringSpec::from_milli(1000, 0);
            next.tokens.physics.spatial = forma_design::Springs {
                fast: zero_spatial,
                default: zero_spatial,
                slow: zero_spatial,
            };
        }
        let mut env = self.engine.adaptive_environment();
        env.platform = platform_slug(self.platform).to_owned();
        env.dlp = theme.id.clone();
        env.color_scheme = self.color_scheme;
        env.contrast_mode = self.contrast_mode;
        env.reduced_motion = self.reduced_motion;
        self.engine.set_adaptive_environment(env)?;
        self.engine.set_theme(Arc::clone(&theme));
        self.theme = theme;
        Ok(())
    }

    fn rebuild_platform_theme(&mut self) -> Result<(), FormaFfiError> {
        let mut env = self.engine.adaptive_environment();
        env.platform = platform_slug(self.platform).to_owned();
        env.dlp.clear();
        env.color_scheme = self.color_scheme;
        env.contrast_mode = self.contrast_mode;
        env.reduced_motion = self.reduced_motion;
        let theme = Arc::new(Theme::for_environment(self.platform, &env));
        self.apply_theme(theme)
    }

    fn resolve_tokens(&self) -> FfiResolvedTokens {
        FfiResolvedTokens::from_resolved(self.theme.resolved_tokens(), self.theme.radii)
    }

    fn mark_focus_text_dirty(&mut self) {
        if let Some(node) = self.engine.ax().focus() {
            let _ = self
                .engine
                .mark_node_dirty(node, DirtyFlags::TEXT | DirtyFlags::PAINT);
        }
    }

    fn handle(&mut self, cmd: SessionCmd) -> bool {
        match cmd {
            SessionCmd::Resize {
                width,
                height,
                reply,
            } => {
                let res = (|| {
                    let w = validate_dim(width, "width")?;
                    let h = validate_dim(height, "height")?;
                    self.engine.set_viewport(Size {
                        width: f32::from(w),
                        height: f32::from(h),
                    })?;
                    self.engine.on_backend_resize(w, h);
                    Ok(())
                })();
                let _ = reply.send(res);
            }
            SessionCmd::SetPlatform { platform, reply } => {
                self.platform = Platform::from(platform);
                let res = self.rebuild_platform_theme();
                let _ = reply.send(res);
            }
            SessionCmd::SetTheme { mode, reply } => {
                let (color_scheme, contrast_mode) = match mode {
                    FfiThemeMode::Light => (ColorScheme::Light, ContrastMode::Standard),
                    FfiThemeMode::Dark => (ColorScheme::Dark, ContrastMode::Standard),
                    FfiThemeMode::HighContrast => (ColorScheme::Light, ContrastMode::High),
                    FfiThemeMode::DarkHighContrast => (ColorScheme::Dark, ContrastMode::High),
                };
                self.color_scheme = color_scheme;
                self.contrast_mode = contrast_mode;
                let res = self.rebuild_platform_theme();
                let _ = reply.send(res);
            }
            SessionCmd::SetAppearance {
                color_scheme,
                contrast_mode,
                reduced_motion,
                reply,
            } => {
                self.color_scheme = ColorScheme::from(color_scheme);
                self.contrast_mode = ContrastMode::from(contrast_mode);
                self.reduced_motion = reduced_motion;
                let res = self.rebuild_platform_theme();
                let _ = reply.send(res);
            }
            SessionCmd::LoadDtcgThemeJson { json, reply } => {
                let res = self
                    .theme
                    .as_ref()
                    .clone()
                    .with_dtcg_json(&json)
                    .map_err(FormaFfiError::from)
                    .and_then(|next| {
                        let id = next.id.clone();
                        self.apply_theme(Arc::new(next))?;
                        Ok(id)
                    });
                let _ = reply.send(res);
            }
            SessionCmd::ResolveTokens { reply } => {
                let _ = reply.send(Ok(self.resolve_tokens()));
            }
            SessionCmd::ApplyFuic { bytes, reply } => {
                let _ = reply.send(self.apply_fuic(&bytes));
            }
            SessionCmd::DrainEvents { reply } => {
                let _ = reply.send(self.drain_events());
            }
            SessionCmd::DispatchPointer { phase, x, y, reply } => {
                let _ = reply.send(self.dispatch_pointer(phase, x, y));
            }
            SessionCmd::DispatchKey {
                key,
                pressed,
                modifiers,
                reply,
            } => {
                self.dispatch_key(key, pressed, modifiers);
                let _ = reply.send(Ok(()));
            }
            SessionCmd::DispatchKeyModifiers {
                key_name,
                modifiers,
                reply,
            } => {
                self.dispatch_key_modifiers(key_name, modifiers);
                let _ = reply.send(Ok(()));
            }
            SessionCmd::RegisterKeyShortcut {
                key_name,
                modifiers,
                command_id,
                reply,
            } => {
                self.engine.register_shortcut(
                    key_name,
                    KeyModifiers::from_bits(modifiers),
                    CommandId(command_id),
                );
                let _ = reply.send(Ok(()));
            }
            SessionCmd::DispatchTextInput { text, reply } => {
                let changed = self.engine.insert_text_to_focus(&text);
                if changed {
                    self.mark_focus_text_dirty();
                }
                let _ = reply.send(Ok(changed));
            }
            SessionCmd::BeginComposition { reply } => {
                if self.engine.begin_composition_to_focus() {
                    self.mark_focus_text_dirty();
                }
                let _ = reply.send(Ok(()));
            }
            SessionCmd::UpdateComposition { text, reply } => {
                if self.engine.update_composition_to_focus(&text) {
                    self.mark_focus_text_dirty();
                }
                let _ = reply.send(Ok(()));
            }
            SessionCmd::CommitComposition { text, reply } => {
                if self.engine.commit_composition_to_focus(&text) {
                    self.mark_focus_text_dirty();
                }
                let _ = reply.send(Ok(()));
            }
            SessionCmd::CancelComposition { reply } => {
                if self.engine.cancel_composition_to_focus() {
                    self.mark_focus_text_dirty();
                }
                let _ = reply.send(Ok(()));
            }
            SessionCmd::UndoText { reply } => {
                let changed = self.engine.undo_text_to_focus();
                if changed {
                    self.mark_focus_text_dirty();
                }
                let _ = reply.send(Ok(changed));
            }
            SessionCmd::RedoText { reply } => {
                let changed = self.engine.redo_text_to_focus();
                if changed {
                    self.mark_focus_text_dirty();
                }
                let _ = reply.send(Ok(changed));
            }
            SessionCmd::ScrollBy {
                x,
                y,
                delta_y,
                reply,
            } => {
                let scrolled = if x.is_finite() && y.is_finite() && delta_y.is_finite() {
                    Ok(self.engine.scroll_by(Point { x, y }, delta_y))
                } else {
                    Err(FormaFfiError::InvalidInput {
                        message: "scroll coordinates and delta must be finite".into(),
                    })
                };
                let _ = reply.send(scrolled);
            }
            SessionCmd::Tick { reply } => {
                let _ = reply.send(self.tick());
            }
            SessionCmd::RenderRgba { reply } => {
                let res = self.engine.readback_rgba(None).map(|px| FfiPixelBuffer {
                    width: px.width,
                    height: px.height,
                    rgba: px.rgba,
                });
                let _ = reply.send(res.map_err(FormaFfiError::from));
            }
            SessionCmd::RenderPng { reply } => {
                let res = self
                    .engine
                    .readback_rgba(None)
                    .and_then(|px| encode_png(&px))
                    .map_err(FormaFfiError::from);
                let _ = reply.send(res);
            }
            SessionCmd::ExportAxTreeJson { reply } => {
                let _ = reply.send(self.export_ax_tree_json());
            }
            SessionCmd::TakeEncodedAxUpdate { reply } => {
                let _ = reply.send(Ok(self.engine.take_encoded_ax_update()));
            }
            SessionCmd::DispatchAxAction {
                node_id,
                action,
                reply,
            } => {
                let res = match self.root {
                    None => Ok(false),
                    Some(root) => {
                        let node = unpack_node_id(node_id);
                        let rt_action = match action {
                            crate::types::FfiAxAction::Press => forma_runtime::AxAction::Press,
                            crate::types::FfiAxAction::Focus => forma_runtime::AxAction::Focus,
                            crate::types::FfiAxAction::ScrollBy { dx, dy } => {
                                forma_runtime::AxAction::ScrollBy { dx, dy }
                            }
                            crate::types::FfiAxAction::SetValue { value } => {
                                forma_runtime::AxAction::SetValue(value)
                            }
                        };
                        self.engine
                            .apply_semantic_action(root, node, rt_action)
                            .map_err(FormaFfiError::from)
                    }
                };
                let _ = reply.send(res);
            }
            SessionCmd::HitTest { x, y, reply } => {
                let res = match self.root {
                    None => Ok(None),
                    Some(root) => self
                        .engine
                        .hit_test_scrolled(root, Point { x, y })
                        .map(|opt| opt.map(pack_node_id))
                        .map_err(FormaFfiError::from),
                };
                let _ = reply.send(res);
            }
            SessionCmd::NodeWorldRect { node_id, reply } => {
                let id = unpack_node_id(node_id);
                let rect = self.engine.world_rect(id).map(FfiRect::from);
                let _ = reply.send(Ok(rect));
            }
            SessionCmd::FocusedTextGeometry { reply } => {
                let snap = self.engine.focused_text_geometry().map(|g| {
                    let (selection_start_byte, selection_end_byte) = match g.selection {
                        Some((start, end)) => (u32::try_from(start).ok(), u32::try_from(end).ok()),
                        None => (None, None),
                    };
                    FfiTextGeometrySnapshot {
                        node_id: pack_node_id(g.node),
                        text: g.text,
                        caret_byte_offset: g.caret_byte.and_then(|b| u32::try_from(b).ok()),
                        caret_rect: g.caret_rect.map(FfiRect::from),
                        selection_start_byte,
                        selection_end_byte,
                        selection_rects: g.selection_rects.into_iter().map(FfiRect::from).collect(),
                    }
                });
                let _ = reply.send(Ok(snap));
            }
            SessionCmd::ClosestTextByteOffset {
                node_id,
                x,
                y,
                reply,
            } => {
                let res = if !x.is_finite() || !y.is_finite() {
                    Err(FormaFfiError::InvalidInput {
                        message: format!("non-finite text hit-test coordinate: ({x}, {y})"),
                    })
                } else {
                    let id = unpack_node_id(node_id);
                    Ok(self
                        .engine
                        .closest_text_byte_index(id, x, y)
                        .and_then(|b| u32::try_from(b).ok()))
                };
                let _ = reply.send(res);
            }
            SessionCmd::SafeArea { reply } => {
                let _ = reply.send(Ok(self.engine.safe_area().into()));
            }
            SessionCmd::SetSafeArea { insets, reply } => {
                let res = self.engine.set_safe_area(insets.into()).map_err(|e| {
                    FormaFfiError::InvalidInput {
                        message: e.to_string(),
                    }
                });
                let _ = reply.send(res);
            }
            SessionCmd::FoldPosture { reply } => {
                let _ = reply.send(Ok(self.engine.fold_posture().into()));
            }
            SessionCmd::SetFoldPosture { posture, reply } => {
                let res = self.engine.set_fold_posture(posture.into()).map_err(|e| {
                    FormaFfiError::InvalidInput {
                        message: e.to_string(),
                    }
                });
                let _ = reply.send(res);
            }
            SessionCmd::SetActionHandler { handler, reply } => {
                self.action_handler = handler;
                let _ = reply.send(Ok(()));
            }
            SessionCmd::Shutdown => return false,
        }
        true
    }

    fn collect_subtree_cmd_ids(
        &self,
        root_cmd: CommandNodeId,
        pending_edges: &BTreeMap<CommandNodeId, Vec<CommandNodeId>>,
        out: &mut Vec<(CommandNodeId, u64)>,
    ) {
        let mut stack = vec![root_cmd];
        let mut visited = BTreeSet::new();
        while let Some(cmd_id) = stack.pop() {
            if !visited.insert(cmd_id) {
                continue;
            }
            if let Some(node) = self.cmd_executor.node_id(cmd_id) {
                out.push((cmd_id, pack_node_id(node)));
                if let Ok(children) = self.engine.tree().children(node) {
                    for child in children {
                        if let Some(child_cmd) = self.cmd_executor.command_id_of(child) {
                            stack.push(child_cmd);
                        }
                    }
                }
            }
            if let Some(children) = pending_edges.get(&cmd_id) {
                stack.extend(children.iter().copied());
            }
        }
    }

    fn apply_fuic(&mut self, bytes: &[u8]) -> Result<u64, FormaFfiError> {
        let cmds = decode_batch(bytes)?;
        // Snapshot live packed NodeIds before RemoveSubtree deletes them so stale
        // OverlayClosed/Drag events keep their authentic generation after unmount.
        let mut pending_edges: BTreeMap<CommandNodeId, Vec<CommandNodeId>> = BTreeMap::new();
        let mut removed_snapshot = Vec::new();
        for cmd in &cmds {
            match cmd {
                UiCommand::InsertChild { parent, child, .. } => {
                    pending_edges.entry(*parent).or_default().push(*child);
                }
                UiCommand::RemoveSubtree { id } => {
                    self.collect_subtree_cmd_ids(*id, &pending_edges, &mut removed_snapshot);
                }
                _ => {}
            }
        }
        let root_cmd_id = self.cmd_executor.apply_batch(&mut self.engine, &cmds)?;
        for (cmd_id, packed) in removed_snapshot {
            if self.cmd_executor.node_id(cmd_id).is_none() {
                self.historical_node_ids.record(cmd_id, packed);
            }
        }
        if let Some(root) = self.cmd_executor.node_id(root_cmd_id) {
            self.root = Some(root);
            Ok(pack_node_id(root))
        } else {
            self.root = None;
            Ok(0)
        }
    }

    fn drain_events(&mut self) -> Result<Vec<u8>, FormaFfiError> {
        let events = std::mem::take(&mut self.pending_events);
        encode_events(&events).map_err(FormaFfiError::from)
    }

    fn dispatch_pointer(
        &mut self,
        phase: FfiPointerPhase,
        x: f32,
        y: f32,
    ) -> Result<(), FormaFfiError> {
        if !x.is_finite() || !y.is_finite() {
            return Err(FormaFfiError::InvalidInput {
                message: format!("non-finite pointer coordinate: ({x}, {y})"),
            });
        }
        let at = Point { x, y };
        self.last_pointer = at;
        let event_type = match phase {
            FfiPointerPhase::Down => EventType::PointerDown,
            FfiPointerPhase::Move => EventType::PointerMove,
            FfiPointerPhase::Up => EventType::PointerUp,
            FfiPointerPhase::Cancel => {
                let cleared = self.engine.cancel_pointer(0);
                // Drop queued pointer transitions so no stale down/up fires after cancel.
                self.pending_inputs.retain(|i| {
                    !matches!(
                        i.event_type,
                        EventType::PointerDown | EventType::PointerUp | EventType::PointerMove
                    )
                });
                if cleared && let Some(root) = self.root {
                    let _ = self.engine.mark_node_dirty(root, DirtyFlags::PAINT);
                }
                return Ok(());
            }
        };
        self.pending_inputs.push(EngineInput {
            event_type,
            source: InputSource::Human,
            at,
            delta: 0.0,
            key: None,
            shift: false,
        });
        Ok(())
    }

    fn push_pending_event(&mut self, event: UiEvent) {
        if self.pending_events.len() >= MAX_PENDING_EVENTS {
            let overflow = self.pending_events.len() + 1 - MAX_PENDING_EVENTS;
            self.pending_events.drain(0..overflow);
        }
        self.pending_events.push(event);
    }

    fn extend_pending_events(&mut self, events: impl IntoIterator<Item = UiEvent>) {
        for ev in events {
            self.push_pending_event(ev);
        }
    }

    /// Returns `None` for node-scoped events whose `CommandNodeId` is neither live
    /// nor in the historical unmount cache, avoiding fabricated generation-0 IDs.
    fn resolve_event(&self, event: &UiEvent) -> Option<ResolvedTickEvent> {
        let resolve_node = |cmd_id| {
            self.cmd_executor
                .node_id(cmd_id)
                .map(pack_node_id)
                .or_else(|| self.historical_node_ids.get(cmd_id))
        };
        match event {
            UiEvent::Command(id) => Some(ResolvedTickEvent::Command(id.0)),
            UiEvent::Callback(id) => Some(ResolvedTickEvent::Callback(id.0)),
            UiEvent::Drag {
                node,
                phase,
                dx,
                dy,
            } => resolve_node(*node).map(|node_id| ResolvedTickEvent::Drag {
                node_id,
                phase: *phase,
                dx: *dx,
                dy: *dy,
            }),
            UiEvent::OverlayClosed(node) => {
                resolve_node(*node).map(ResolvedTickEvent::OverlayClosed)
            }
            UiEvent::KeyShortcut(id) => Some(ResolvedTickEvent::KeyShortcut(id.0)),
        }
    }

    fn dispatch_key(&mut self, key: FfiKey, pressed: bool, modifiers: FfiModifiers) {
        let mut bits = KeyModifiers::NONE;
        if modifiers.shift {
            bits |= KeyModifiers::SHIFT;
        }
        if modifiers.ctrl {
            bits |= KeyModifiers::CTRL;
        }
        if modifiers.alt {
            bits |= KeyModifiers::ALT;
        }
        if modifiers.meta {
            bits |= KeyModifiers::META;
        }
        let kernel_key = key.into();
        let key_name = format!("{kernel_key:?}");
        if let Some(cmd) = self.engine.dispatch_key_modifiers(
            &key_name,
            KeyModifiers::from_bits(bits),
            pressed,
            InputSource::Human,
        ) {
            self.push_pending_event(UiEvent::KeyShortcut(cmd));
        }
        self.pending_inputs.push(EngineInput {
            event_type: if pressed {
                EventType::KeyDown
            } else {
                EventType::KeyUp
            },
            source: InputSource::Human,
            at: self.last_pointer,
            delta: 0.0,
            key: Some(kernel_key),
            shift: modifiers.shift,
        });
    }

    fn dispatch_key_modifiers(&mut self, key_name: String, modifiers: u8) {
        let mods = KeyModifiers::from_bits(modifiers);
        if let Some(cmd) =
            self.engine
                .dispatch_key_modifiers(&key_name, mods, true, InputSource::Human)
        {
            self.push_pending_event(UiEvent::KeyShortcut(cmd));
        }
        let mapped_key = forma_runtime::parse_key_name(&key_name);
        if let Some(key) = mapped_key {
            self.pending_inputs.push(EngineInput {
                event_type: EventType::KeyDown,
                source: InputSource::Human,
                at: self.last_pointer,
                delta: 0.0,
                key: Some(key),
                shift: mods.contains(KeyModifiers::SHIFT),
            });
        }
    }

    fn tick(&mut self) -> Result<TickDispatch, FormaFfiError> {
        let Some(root) = self.root else {
            return Err(FormaFfiError::InvalidInput {
                message: "no FUIC root mounted".into(),
            });
        };
        let inputs = std::mem::take(&mut self.pending_inputs);
        let report = self.engine.tick_with_inputs(&self.graph, root, &inputs)?;
        let outcomes = self.engine.drain_gesture_outcomes();
        self.cmd_executor.dispatch_gesture_outcomes(&outcomes);
        let events = self.cmd_executor.drain_events();
        // Defer foreign callbacks until after the actor replies so handlers can reenter
        // `FormaSession` without deadlocking this single-thread loop.
        let dispatch_events = if self.action_handler.is_some() {
            let mut raw = std::mem::take(&mut self.pending_events);
            raw.extend(events);
            raw.iter().filter_map(|ev| self.resolve_event(ev)).collect()
        } else {
            self.extend_pending_events(events);
            Vec::new()
        };
        Ok(TickDispatch {
            report: FfiFrameReport {
                frame_index: report.frame,
                layout_passes: report.layout_passes,
                damage_rects: report.damage.into_iter().map(FfiRect::from).collect(),
            },
            handler: self.action_handler.clone(),
            events: dispatch_events,
        })
    }

    fn export_ax_tree_json(&self) -> Result<String, FormaFfiError> {
        let ax = self.engine.ax();
        let mut nodes = Vec::with_capacity(ax.len());
        for (node, entry) in ax.entries() {
            let rect = self
                .engine
                .world_rect(node)
                .or(entry.rect)
                .map(|r| json!({ "x": r.x, "y": r.y, "width": r.width, "height": r.height }));
            let st = entry.states;
            nodes.push(json!({
                "id": pack_node_id(node),
                "role": role_name(entry.role),
                "name": entry.name,
                "states": {
                    "focused": st.intersects(AxStates::FOCUSED),
                    "disabled": st.intersects(AxStates::DISABLED),
                    "checked": st.intersects(AxStates::CHECKED),
                    "expanded": st.intersects(AxStates::EXPANDED),
                    "selected": st.intersects(AxStates::SELECTED),
                    "required": st.intersects(AxStates::REQUIRED),
                    "readonly": st.intersects(AxStates::READONLY),
                    "multiselectable": st.intersects(AxStates::MULTISELECTABLE),
                    "invalid": st.intersects(AxStates::INVALID),
                    "busy": st.intersects(AxStates::BUSY),
                    "pressed": st.intersects(AxStates::PRESSED),
                    "indeterminate": st.intersects(AxStates::INDETERMINATE),
                    "has_popup": st.intersects(AxStates::HAS_POPUP),
                    "modal": st.intersects(AxStates::MODAL),
                },
                "rect": rect,
                "live_region": ax.live_region(node).as_u8(),
                "relations": ax
                    .relations_of(node)
                    .into_iter()
                    .map(|(kind, target)| json!({
                        "kind": kind.as_u8(),
                        "target": pack_node_id(target),
                    }))
                    .collect::<Vec<_>>(),
                "agent_actions": ax
                    .agent_actions(node)
                    .into_iter()
                    .map(|act| json!({
                        "name": act.name,
                        "description": act.description,
                        "risk": act.risk.as_u8(),
                    }))
                    .collect::<Vec<_>>(),
            }));
        }
        let doc = json!({
            "focus": ax.focus().map(pack_node_id),
            "nodes": nodes,
        });
        serde_json::to_string(&doc).map_err(|e| FormaFfiError::Internal {
            message: format!("failed to serialize AX tree JSON: {e}"),
        })
    }
}

/// Thread-safe headless FormaUI session isolated on a dedicated Actor thread (`ADR-019`).
#[derive(uniffi::Object)]
pub struct FormaSession {
    tx: Mutex<Option<SyncSender<SessionCmd>>>,
    worker: Mutex<Option<JoinHandle<()>>>,
}

#[uniffi::export]
impl FormaSession {
    /// Start a new headless session on a dedicated worker thread.
    #[uniffi::constructor]
    pub fn new(width: u32, height: u32, platform: FfiPlatform) -> Result<Self, FormaFfiError> {
        let (tx, rx) = mpsc::sync_channel::<SessionCmd>(64);
        let (init_tx, init_rx) = mpsc::sync_channel::<Result<(), FormaFfiError>>(1);
        let handle = thread::Builder::new()
            .name("forma-uniffi-session".into())
            .spawn(move || match ActorState::new(width, height, platform) {
                Ok(mut state) => {
                    let _ = init_tx.send(Ok(()));
                    while let Ok(cmd) = rx.recv() {
                        if !state.handle(cmd) {
                            break;
                        }
                    }
                }
                Err(err) => {
                    let _ = init_tx.send(Err(err));
                }
            })
            .map_err(|e| FormaFfiError::Internal {
                message: format!("failed to spawn session thread: {e}"),
            })?;

        match init_rx.recv() {
            Ok(Ok(())) => Ok(Self {
                tx: Mutex::new(Some(tx)),
                worker: Mutex::new(Some(handle)),
            }),
            Ok(Err(err)) => {
                let _ = handle.join();
                Err(err)
            }
            Err(_) => {
                let _ = handle.join();
                Err(FormaFfiError::SessionClosed)
            }
        }
    }

    /// Resize the session viewport and backing raster buffer.
    pub fn resize(&self, width: u32, height: u32) -> Result<(), FormaFfiError> {
        self.call(|reply| SessionCmd::Resize {
            width,
            height,
            reply,
        })
    }

    /// Switch the target platform profile and refresh the active `Theme`.
    pub fn set_platform(&self, platform: FfiPlatform) -> Result<(), FormaFfiError> {
        self.call(|reply| SessionCmd::SetPlatform { platform, reply })
    }

    /// Switch light, dark, high-contrast light, or high-contrast dark theme mode.
    ///
    /// Preserves the active `reduced_motion` flag set via [`Self::set_appearance`].
    pub fn set_theme(&self, mode: FfiThemeMode) -> Result<(), FormaFfiError> {
        self.call(|reply| SessionCmd::SetTheme { mode, reply })
    }

    /// Update color scheme, contrast mode, and reduced-motion flag atomically.
    pub fn set_appearance(
        &self,
        color_scheme: FfiColorScheme,
        contrast_mode: FfiContrastMode,
        reduced_motion: bool,
    ) -> Result<(), FormaFfiError> {
        self.call(|reply| SessionCmd::SetAppearance {
            color_scheme,
            contrast_mode,
            reduced_motion,
            reply,
        })
    }

    /// Parse and apply a W3C DTCG 2025.10 JSON override on top of the active `Theme`.
    pub fn load_dtcg_theme_json(&self, json: String) -> Result<String, FormaFfiError> {
        self.call(|reply| SessionCmd::LoadDtcgThemeJson { json, reply })
    }

    /// Return the resolved semantic colors (13/13 `ColorRole`) and corner radii (`ADR-024`).
    pub fn resolve_tokens(&self) -> Result<FfiResolvedTokens, FormaFfiError> {
        self.call(|reply| SessionCmd::ResolveTokens { reply })
    }

    /// Decode and apply a binary `FUIC` command batch in a single call.
    ///
    /// Returns the packed generational `NodeId` of the active root. Note that `0` is a valid
    /// packed `NodeId` (`index = 0, generation = 0`), and is also returned when a batch removes
    /// the prior root without committing a replacement.
    pub fn apply_fuic(&self, bytes: Vec<u8>) -> Result<u64, FormaFfiError> {
        self.call(|reply| SessionCmd::ApplyFuic { bytes, reply })
    }

    /// Atomically drain pending `FUEV` v2 wire bytes buffered when no [`FfiActionHandler`] is set.
    ///
    /// Node references inside the returned `FUEV` v2 frame (`Drag`, `OverlayClosed`) use raw
    /// `CommandNodeId` (`u32`) values, unlike [`FfiActionHandler`] callbacks which emit packed
    /// generational `NodeId` (`u64`) handles.
    pub fn drain_events(&self) -> Result<Vec<u8>, FormaFfiError> {
        self.call(|reply| SessionCmd::DrainEvents { reply })
    }

    /// Queue a pointer event for the next `tick()`.
    pub fn dispatch_pointer(
        &self,
        phase: FfiPointerPhase,
        x: f32,
        y: f32,
    ) -> Result<(), FormaFfiError> {
        self.call(|reply| SessionCmd::DispatchPointer { phase, x, y, reply })
    }

    /// Queue a typed keyboard event for the next `tick()`, forwarding all 4 modifier flags.
    pub fn dispatch_key(
        &self,
        key: FfiKey,
        pressed: bool,
        modifiers: FfiModifiers,
    ) -> Result<(), FormaFfiError> {
        self.call(|reply| SessionCmd::DispatchKey {
            key,
            pressed,
            modifiers,
            reply,
        })
    }

    /// Queue a named key event with full `KeyModifiers` bitmask (`SHIFT=1, CTRL=2, ALT=4, META=8`).
    pub fn dispatch_key_modifiers(
        &self,
        key_name: String,
        modifiers: u8,
    ) -> Result<(), FormaFfiError> {
        self.call(|reply| SessionCmd::DispatchKeyModifiers {
            key_name,
            modifiers,
            reply,
        })
    }

    /// Register a keyboard shortcut mapping `(key_name, modifiers)` to a command ID.
    pub fn register_key_shortcut(
        &self,
        key_name: String,
        modifiers: u8,
        command_id: u64,
    ) -> Result<(), FormaFfiError> {
        self.call(|reply| SessionCmd::RegisterKeyShortcut {
            key_name,
            modifiers,
            command_id,
            reply,
        })
    }

    /// Insert committed text into the currently focused editable node, returning whether it changed.
    pub fn dispatch_text_input(&self, text: String) -> Result<bool, FormaFfiError> {
        self.call(|reply| SessionCmd::DispatchTextInput { text, reply })
    }

    /// Begin an IME composition session on the currently focused editable node.
    pub fn begin_composition(&self) -> Result<(), FormaFfiError> {
        self.call(|reply| SessionCmd::BeginComposition { reply })
    }

    /// Update the active IME preedit text on the currently focused editable node.
    pub fn update_composition(&self, text: String) -> Result<(), FormaFfiError> {
        self.call(|reply| SessionCmd::UpdateComposition { text, reply })
    }

    /// Commit final IME composition text into the currently focused editable node.
    pub fn commit_composition(&self, text: String) -> Result<(), FormaFfiError> {
        self.call(|reply| SessionCmd::CommitComposition { text, reply })
    }

    /// Cancel the active IME composition session on the currently focused editable node.
    pub fn cancel_composition(&self) -> Result<(), FormaFfiError> {
        self.call(|reply| SessionCmd::CancelComposition { reply })
    }

    /// Undo the most recent text edit on the currently focused editable node.
    pub fn undo_text(&self) -> Result<bool, FormaFfiError> {
        self.call(|reply| SessionCmd::UndoText { reply })
    }

    /// Redo the most recently undone text edit on the currently focused editable node.
    pub fn redo_text(&self) -> Result<bool, FormaFfiError> {
        self.call(|reply| SessionCmd::RedoText { reply })
    }

    /// Apply immediate vertical scrolling at `(x, y)` and return whether any container scrolled.
    pub fn scroll_by(&self, x: f32, y: f32, delta_y: f32) -> Result<bool, FormaFfiError> {
        self.call(|reply| SessionCmd::ScrollBy {
            x,
            y,
            delta_y,
            reply,
        })
    }

    /// Advance the deterministic P0–P7 frame loop and return the frame report.
    pub fn tick(&self) -> Result<FfiFrameReport, FormaFfiError> {
        let dispatch = self.call(|reply| SessionCmd::Tick { reply })?;
        Ok(invoke_tick_dispatch(dispatch))
    }

    /// Read back the current raster framebuffer in straight RGBA8 format.
    pub fn render_rgba(&self) -> Result<FfiPixelBuffer, FormaFfiError> {
        self.call(|reply| SessionCmd::RenderRgba { reply })
    }

    /// Encode the current raster framebuffer as deterministic PNG bytes.
    pub fn render_png(&self) -> Result<Vec<u8>, FormaFfiError> {
        self.call(|reply| SessionCmd::RenderPng { reply })
    }

    /// Export the current accessibility tree as structured JSON.
    pub fn export_ax_tree_json(&self) -> Result<String, FormaFfiError> {
        self.call(|reply| SessionCmd::ExportAxTreeJson { reply })
    }

    /// Take the latest incremental AccessKit wire v4 update bytes, if any.
    pub fn take_encoded_ax_update(&self) -> Result<Option<Vec<u8>>, FormaFfiError> {
        self.call(|reply| SessionCmd::TakeEncodedAxUpdate { reply })
    }

    /// Dispatch a reverse semantic action targeting a UniFFI `(generation << 32) | index` node ID.
    pub fn dispatch_ax_action(
        &self,
        node_id: u64,
        action: crate::types::FfiAxAction,
    ) -> Result<bool, FormaFfiError> {
        self.call(|reply| SessionCmd::DispatchAxAction {
            node_id,
            action,
            reply,
        })
    }

    /// Hit-test the scrolled geometry index at `(x, y)`.
    pub fn hit_test(&self, x: f32, y: f32) -> Result<Option<u64>, FormaFfiError> {
        self.call(|reply| SessionCmd::HitTest { x, y, reply })
    }

    /// Query the world-space rectangle for a packed `node_id`.
    pub fn node_world_rect(&self, node_id: u64) -> Result<Option<FfiRect>, FormaFfiError> {
        self.call(|reply| SessionCmd::NodeWorldRect { node_id, reply })
    }

    /// Return the focused editable node's text geometry snapshot in world coordinates.
    pub fn focused_text_geometry(&self) -> Result<Option<FfiTextGeometrySnapshot>, FormaFfiError> {
        self.call(|reply| SessionCmd::FocusedTextGeometry { reply })
    }

    /// Hit-test a world-space point `(x, y)` inside `node_id`'s text layout and return the nearest
    /// UTF-8 byte offset (`Err(InvalidInput)` for non-finite coordinates).
    pub fn closest_text_byte_offset(
        &self,
        node_id: u64,
        x: f32,
        y: f32,
    ) -> Result<Option<u32>, FormaFfiError> {
        if !x.is_finite() || !y.is_finite() {
            return Err(FormaFfiError::InvalidInput {
                message: format!("non-finite text hit-test coordinate: ({x}, {y})"),
            });
        }
        self.call(|reply| SessionCmd::ClosestTextByteOffset {
            node_id,
            x,
            y,
            reply,
        })
    }

    /// Read the active live safe-area insets applied to root layout.
    pub fn safe_area(&self) -> Result<FfiEdgeInsets, FormaFfiError> {
        self.call(|reply| SessionCmd::SafeArea { reply })
    }

    /// Update live safe-area insets (including IME keyboard inset) on root layout.
    pub fn set_safe_area(&self, insets: FfiEdgeInsets) -> Result<(), FormaFfiError> {
        self.call(|reply| SessionCmd::SetSafeArea { insets, reply })
    }

    /// Read the active canonicalized foldable posture.
    pub fn fold_posture(&self) -> Result<FfiFoldPosture, FormaFfiError> {
        self.call(|reply| SessionCmd::FoldPosture { reply })
    }

    /// Update foldable posture and optional hinge rect (zero-area normalizes to `None`).
    pub fn set_fold_posture(&self, posture: FfiFoldPosture) -> Result<(), FormaFfiError> {
        self.call(|reply| SessionCmd::SetFoldPosture { posture, reply })
    }

    /// Register or clear a foreign push callback handler for `FUIC` / `FUEV` events.
    pub fn set_action_handler(
        &self,
        handler: Option<Arc<dyn FfiActionHandler>>,
    ) -> Result<(), FormaFfiError> {
        self.call(|reply| SessionCmd::SetActionHandler { handler, reply })
    }
}

impl FormaSession {
    fn call<T>(&self, make_cmd: impl FnOnce(Reply<T>) -> SessionCmd) -> Result<T, FormaFfiError> {
        let (reply_tx, reply_rx) = mpsc::sync_channel::<Result<T, FormaFfiError>>(1);
        let guard = self.tx.lock().map_err(|_| FormaFfiError::Internal {
            message: "session channel mutex poisoned".into(),
        })?;
        let tx = guard.as_ref().ok_or(FormaFfiError::SessionClosed)?;
        tx.send(make_cmd(reply_tx))
            .map_err(|_| FormaFfiError::SessionClosed)?;
        drop(guard);
        reply_rx.recv().map_err(|_| FormaFfiError::SessionClosed)?
    }
}

impl Drop for FormaSession {
    fn drop(&mut self) {
        if let Ok(mut guard) = self.tx.lock()
            && let Some(tx) = guard.take()
        {
            let _ = tx.send(SessionCmd::Shutdown);
        }
        if let Ok(mut guard) = self.worker.lock()
            && let Some(handle) = guard.take()
        {
            let _ = handle.join();
        }
    }
}

fn validate_dim(value: u32, name: &str) -> Result<u16, FormaFfiError> {
    if value == 0 || value > u32::from(u16::MAX) {
        return Err(FormaFfiError::InvalidInput {
            message: format!("{name} must be in 1..={}", u16::MAX),
        });
    }
    Ok(value as u16)
}

const fn platform_slug(platform: Platform) -> &'static str {
    match platform {
        Platform::MacOS => "macos",
        Platform::Windows => "windows",
        Platform::LinuxGnome => "linux-gnome",
        Platform::HarmonyPc => "harmonyos-pc",
        Platform::Ios => "ios",
        Platform::Android => "android",
        Platform::HarmonyMobile => "harmonyos-mobile",
        Platform::Web => "web",
    }
}

const fn role_name(role: Role) -> &'static str {
    match role {
        Role::Button => "button",
        Role::TextInput => "text_input",
        Role::Switch => "switch",
        Role::Checkbox => "checkbox",
        Role::Radio => "radio",
        Role::Link => "link",
        Role::Slider => "slider",
        Role::Tab => "tab",
        Role::TabPanel => "tab_panel",
        Role::Dialog => "dialog",
        Role::Image => "image",
        Role::Text => "text",
        Role::Heading => "heading",
        Role::List => "list",
        Role::ListItem => "list_item",
        Role::Navigation => "navigation",
        Role::Generic => "generic",
        Role::ProgressBar => "progress_bar",
        Role::Alert => "alert",
        Role::Menu => "menu",
        Role::MenuItem => "menu_item",
        Role::Tree => "tree",
        Role::Grid => "grid",
        Role::ComboBox => "combobox",
        Role::Tooltip => "tooltip",
        Role::TabList => "tab_list",
        Role::Status => "status",
    }
}

fn invoke_tick_dispatch(dispatch: TickDispatch) -> FfiFrameReport {
    // Invoke callbacks on the caller thread after the actor reply arrives so reentrant
    // session calls proceed without deadlocking the actor. Isolate panics per event so
    // remaining queued events in the batch still reach the handler before re-unwinding.
    let mut first_panic: Option<Box<dyn std::any::Any + Send>> = None;
    if let Some(ref handler) = dispatch.handler {
        for ev in &dispatch.events {
            let res = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
                dispatch_event_to_handler(handler.as_ref(), ev);
            }));
            if let Err(payload) = res
                && first_panic.is_none()
            {
                first_panic = Some(payload);
            }
        }
    }
    if let Some(payload) = first_panic {
        std::panic::resume_unwind(payload);
    }
    dispatch.report
}

fn dispatch_event_to_handler(handler: &dyn FfiActionHandler, event: &ResolvedTickEvent) {
    match event {
        ResolvedTickEvent::Command(id) => handler.on_command(*id),
        ResolvedTickEvent::Callback(id) => handler.on_callback(*id),
        ResolvedTickEvent::Drag {
            node_id,
            phase,
            dx,
            dy,
        } => {
            let drag_phase =
                FfiDragPhase::from_wire_byte(*phase).unwrap_or(FfiDragPhase::Cancelled);
            handler.on_drag(*node_id, drag_phase, *dx, *dy);
        }
        ResolvedTickEvent::OverlayClosed(node_id) => handler.on_overlay_closed(*node_id),
        ResolvedTickEvent::KeyShortcut(id) => handler.on_key_shortcut(*id),
    }
}

#[cfg(test)]
#[allow(clippy::unwrap_used, clippy::expect_used)]
mod tests {
    use std::sync::Weak;

    use forma_kernel::{CommandId, Role};
    use forma_runtime::ir_schema::NodeKind;
    use forma_runtime::{
        CallbackEvent, CallbackId, ModifierMode, ModifierOp, OverlayCommand, OverlayKind, SizeSpec,
        encode_batch,
    };

    use super::*;

    struct ReentrantHandler {
        session: Mutex<Option<Weak<FormaSession>>>,
        observed_callback: Mutex<Option<(u32, bool, bool)>>,
    }

    impl FfiActionHandler for ReentrantHandler {
        fn on_command(&self, _command_id: u64) {}

        fn on_callback(&self, callback_id: u32) {
            let session = self
                .session
                .lock()
                .unwrap()
                .as_ref()
                .and_then(Weak::upgrade)
                .expect("session alive during callback");
            let tokens_ok = session.resolve_tokens().is_ok();
            let hit_some = session.hit_test(40.0, 24.0).unwrap().is_some();
            *self.observed_callback.lock().unwrap() = Some((callback_id, tokens_ok, hit_some));
        }

        fn on_drag(&self, _node_id: u64, _phase: FfiDragPhase, _dx: f32, _dy: f32) {}

        fn on_overlay_closed(&self, _node_id: u64) {}

        fn on_key_shortcut(&self, _command_id: u64) {}
    }

    #[test]
    fn tick_callback_can_reenter_session_without_deadlock() {
        let session = Arc::new(FormaSession::new(320, 240, FfiPlatform::MacOs).unwrap());
        let handler = Arc::new(ReentrantHandler {
            session: Mutex::new(Some(Arc::downgrade(&session))),
            observed_callback: Mutex::new(None),
        });
        session.set_action_handler(Some(handler.clone())).unwrap();

        let bytes = encode_batch(&[
            UiCommand::CreateNode {
                id: CommandNodeId(1),
                kind: NodeKind::Button,
                key: Some("btn".into()),
            },
            UiCommand::SetModifiers {
                id: CommandNodeId(1),
                mode: ModifierMode::Replace,
                ops: vec![
                    ModifierOp::Width(SizeSpec::Fixed(160.0)),
                    ModifierOp::Height(SizeSpec::Fixed(48.0)),
                    ModifierOp::AxRole(Role::Button),
                    ModifierOp::AxName("Tap".into()),
                    ModifierOp::BindCallback {
                        event: CallbackEvent::Click,
                        id: CallbackId(7),
                    },
                ],
            },
            UiCommand::SetText {
                id: CommandNodeId(1),
                text: "Tap".into(),
                role_discriminant: 3,
                multiline: false,
            },
            UiCommand::Commit {
                root: CommandNodeId(1),
            },
        ])
        .unwrap();
        let _ = session.apply_fuic(bytes).unwrap();
        let _ = session.tick().unwrap();

        session
            .dispatch_pointer(FfiPointerPhase::Down, 40.0, 24.0)
            .unwrap();
        session
            .dispatch_pointer(FfiPointerPhase::Up, 40.0, 24.0)
            .unwrap();
        let report = session.tick().unwrap();
        assert_eq!(report.frame_index, 1);
        assert_eq!(
            *handler.observed_callback.lock().unwrap(),
            Some((7, true, true))
        );
    }

    struct PanicFirstHandler {
        seen: Arc<Mutex<Vec<u32>>>,
    }

    impl FfiActionHandler for PanicFirstHandler {
        fn on_command(&self, _command_id: u64) {}

        fn on_callback(&self, callback_id: u32) {
            self.seen.lock().unwrap().push(callback_id);
            if callback_id == 1 {
                panic!("handler boom");
            }
        }

        fn on_drag(&self, _node_id: u64, _phase: FfiDragPhase, _dx: f32, _dy: f32) {}

        fn on_overlay_closed(&self, _node_id: u64) {}

        fn on_key_shortcut(&self, _command_id: u64) {}
    }

    #[test]
    fn tick_isolates_handler_panic_and_delivers_remaining_events() {
        let seen = Arc::new(Mutex::new(Vec::new()));
        let dispatch = TickDispatch {
            report: FfiFrameReport {
                frame_index: 1,
                layout_passes: 1,
                damage_rects: Vec::new(),
            },
            handler: Some(Arc::new(PanicFirstHandler {
                seen: Arc::clone(&seen),
            })),
            events: vec![
                ResolvedTickEvent::Callback(1),
                ResolvedTickEvent::Callback(9),
            ],
        };
        let panic_res = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
            invoke_tick_dispatch(dispatch)
        }));
        assert!(panic_res.is_err());
        assert_eq!(*seen.lock().unwrap(), vec![1, 9]);
    }

    #[test]
    fn pointer_cancel_clears_engine_capture_and_marks_root_dirty() {
        let mut state = ActorState::new(320, 240, FfiPlatform::MacOs).unwrap();
        let bytes = encode_batch(&[
            UiCommand::CreateNode {
                id: CommandNodeId(1),
                kind: NodeKind::Button,
                key: Some("btn".into()),
            },
            UiCommand::SetModifiers {
                id: CommandNodeId(1),
                mode: ModifierMode::Replace,
                ops: vec![
                    ModifierOp::Width(SizeSpec::Fixed(160.0)),
                    ModifierOp::Height(SizeSpec::Fixed(48.0)),
                    ModifierOp::AxRole(Role::Button),
                    ModifierOp::AxName("Tap".into()),
                ],
            },
            UiCommand::BindCommand {
                id: CommandNodeId(1),
                command: CommandId(42),
                event: CallbackEvent::Click,
            },
            UiCommand::Commit {
                root: CommandNodeId(1),
            },
        ])
        .unwrap();
        let _ = state.apply_fuic(&bytes).unwrap();
        let _ = state.tick().unwrap();

        // Capture pointer 0 on the button in frame 1.
        state
            .dispatch_pointer(FfiPointerPhase::Down, 40.0, 24.0)
            .unwrap();
        let _ = state.tick().unwrap();

        // Cancel must clear engine capture and mark the root dirty for repaint.
        state
            .dispatch_pointer(FfiPointerPhase::Cancel, 40.0, 24.0)
            .unwrap();
        assert!(!state.engine.cancel_pointer(0));

        // Releasing pointer 0 at the button must not fire the click command.
        state
            .dispatch_pointer(FfiPointerPhase::Up, 40.0, 24.0)
            .unwrap();
        let dispatch = state.tick().unwrap();
        assert!(dispatch.events.is_empty());
        assert!(state.pending_events.is_empty());
    }

    #[test]
    fn uniffi_dispatch_key_modifiers_fires_ctrl_shift_k() {
        let session = FormaSession::new(320, 240, FfiPlatform::MacOs).unwrap();
        let bytes = encode_batch(&[
            UiCommand::CreateNode {
                id: CommandNodeId(1),
                kind: NodeKind::View,
                key: Some("root".into()),
            },
            UiCommand::Commit {
                root: CommandNodeId(1),
            },
        ])
        .unwrap();
        let _ = session.apply_fuic(bytes).unwrap();
        let seen = Arc::new(Mutex::new(Vec::<u64>::new()));
        struct ShortcutHandler(Arc<Mutex<Vec<u64>>>);
        impl FfiActionHandler for ShortcutHandler {
            fn on_command(&self, _command_id: u64) {}
            fn on_callback(&self, _callback_id: u32) {}
            fn on_drag(&self, _node_id: u64, _phase: FfiDragPhase, _dx: f32, _dy: f32) {}
            fn on_overlay_closed(&self, _node_id: u64) {}
            fn on_key_shortcut(&self, command_id: u64) {
                self.0.lock().unwrap().push(command_id);
            }
        }
        session
            .set_action_handler(Some(Arc::new(ShortcutHandler(Arc::clone(&seen)))))
            .unwrap();

        let ctrl_shift = KeyModifiers::CTRL | KeyModifiers::SHIFT;
        session
            .register_key_shortcut("k".into(), ctrl_shift, 9001)
            .unwrap();
        session
            .dispatch_key_modifiers("k".into(), ctrl_shift)
            .unwrap();
        let _ = session.tick().unwrap();
        assert_eq!(*seen.lock().unwrap(), vec![9001]);
    }

    #[test]
    fn drag_and_overlay_closed_emit_packed_node_ids() {
        let mut state = ActorState::new(320, 240, FfiPlatform::MacOs).unwrap();
        // Force a non-zero generation so packed NodeId differs from raw CommandNodeId.
        let recycled = state.engine.create_node();
        state.engine.unmount_subtree(recycled).unwrap();
        let bytes = encode_batch(&[
            UiCommand::CreateNode {
                id: CommandNodeId(1),
                kind: NodeKind::View,
                key: None,
            },
            UiCommand::Commit {
                root: CommandNodeId(1),
            },
        ])
        .unwrap();
        let packed_root = state.apply_fuic(&bytes).unwrap();
        let kernel_root = state.cmd_executor.node_id(CommandNodeId(1)).unwrap();
        assert!(kernel_root.generation >= 1);
        assert_eq!(packed_root, pack_node_id(kernel_root));
        assert_ne!(packed_root, u64::from(CommandNodeId(1).0));

        let drag_resolved = state.resolve_event(&UiEvent::Drag {
            node: CommandNodeId(1),
            phase: 1,
            dx: 4.0,
            dy: 5.0,
        });
        assert!(matches!(
            drag_resolved,
            Some(ResolvedTickEvent::Drag { node_id, .. }) if node_id == packed_root
        ));
        let overlay_resolved = state.resolve_event(&UiEvent::OverlayClosed(CommandNodeId(1)));
        assert!(matches!(
            overlay_resolved,
            Some(ResolvedTickEvent::OverlayClosed(node_id)) if node_id == packed_root
        ));
    }

    #[test]
    fn remove_subtree_and_slot_reuse_emit_authentic_historical_overlay_id() {
        let mut state = ActorState::new(320, 240, FfiPlatform::MacOs).unwrap();
        // Force non-zero generations so packed NodeIds never match raw CommandNodeIds.
        let recycled_a = state.engine.create_node();
        let recycled_b = state.engine.create_node();
        state.engine.unmount_subtree(recycled_a).unwrap();
        state.engine.unmount_subtree(recycled_b).unwrap();

        let mount = encode_batch(&[
            UiCommand::CreateNode {
                id: CommandNodeId(1),
                kind: NodeKind::View,
                key: None,
            },
            UiCommand::CreateNode {
                id: CommandNodeId(2),
                kind: NodeKind::Overlay,
                key: None,
            },
            UiCommand::OverlayOp {
                id: CommandNodeId(2),
                op: OverlayCommand::Open {
                    kind: OverlayKind::Modal,
                    anchor: None,
                    dismiss_on_outside: true,
                    modal_scrim: true,
                },
            },
            UiCommand::Commit {
                root: CommandNodeId(1),
            },
        ])
        .unwrap();
        let _ = state.apply_fuic(&mount).unwrap();
        let old_overlay = state.cmd_executor.node_id(CommandNodeId(2)).unwrap();
        let old_overlay_packed = pack_node_id(old_overlay);
        assert!(old_overlay.generation >= 1);
        assert_ne!(old_overlay_packed, u64::from(CommandNodeId(2).0));

        // Close overlay 2, remove it, and reuse its freed slot for CommandNodeId(3).
        let replace = encode_batch(&[
            UiCommand::OverlayOp {
                id: CommandNodeId(2),
                op: OverlayCommand::Close,
            },
            UiCommand::RemoveSubtree {
                id: CommandNodeId(2),
            },
            UiCommand::CreateNode {
                id: CommandNodeId(3),
                kind: NodeKind::View,
                key: None,
            },
            UiCommand::Commit {
                root: CommandNodeId(1),
            },
        ])
        .unwrap();
        let _ = state.apply_fuic(&replace).unwrap();
        let reused = state.cmd_executor.node_id(CommandNodeId(3)).unwrap();
        assert_eq!(reused.index, old_overlay.index);
        assert_eq!(reused.generation, old_overlay.generation + 1);
        let reused_packed = pack_node_id(reused);

        let closed = Arc::new(Mutex::new(Vec::new()));
        struct OverlayRecorder(Arc<Mutex<Vec<u64>>>);
        impl FfiActionHandler for OverlayRecorder {
            fn on_command(&self, _command_id: u64) {}
            fn on_callback(&self, _callback_id: u32) {}
            fn on_drag(&self, _node_id: u64, _phase: FfiDragPhase, _dx: f32, _dy: f32) {}
            fn on_overlay_closed(&self, node_id: u64) {
                self.0.lock().unwrap().push(node_id);
            }
            fn on_key_shortcut(&self, _command_id: u64) {}
        }
        state.action_handler = Some(Arc::new(OverlayRecorder(Arc::clone(&closed))));
        let dispatch = state.tick().unwrap();
        let _ = invoke_tick_dispatch(dispatch);

        assert_eq!(*closed.lock().unwrap(), vec![old_overlay_packed]);
        assert_ne!(old_overlay_packed, reused_packed);

        // Stale Drag for the unmounted CommandNodeId(2) must still resolve to old_overlay_packed.
        let stale_drag = state.resolve_event(&UiEvent::Drag {
            node: CommandNodeId(2),
            phase: 2,
            dx: 6.0,
            dy: 8.0,
        });
        assert!(matches!(
            stale_drag,
            Some(ResolvedTickEvent::Drag { node_id, .. }) if node_id == old_overlay_packed
        ));
    }

    #[test]
    fn unknown_command_node_id_is_dropped_without_fabricating_gen_zero() {
        let mut state = ActorState::new(320, 240, FfiPlatform::MacOs).unwrap();
        // Mount CommandNodeId(1) at live NodeId { index: 0, generation: 0 } (packed 0).
        let mount = encode_batch(&[
            UiCommand::CreateNode {
                id: CommandNodeId(1),
                kind: NodeKind::View,
                key: None,
            },
            UiCommand::Commit {
                root: CommandNodeId(1),
            },
        ])
        .unwrap();
        assert_eq!(state.apply_fuic(&mount).unwrap(), 0);

        for unknown in [CommandNodeId(0), CommandNodeId(99)] {
            assert!(
                state
                    .resolve_event(&UiEvent::OverlayClosed(unknown))
                    .is_none()
            );
            assert!(
                state
                    .resolve_event(&UiEvent::Drag {
                        node: unknown,
                        phase: 0,
                        dx: 0.0,
                        dy: 0.0,
                    })
                    .is_none()
            );
        }

        // Verify tick() drops unresolvable node events without invoking the handler.
        let calls = Arc::new(Mutex::new(Vec::<u64>::new()));
        struct Recorder(Arc<Mutex<Vec<u64>>>);
        impl FfiActionHandler for Recorder {
            fn on_command(&self, _command_id: u64) {}
            fn on_callback(&self, _callback_id: u32) {}
            fn on_drag(&self, node_id: u64, _phase: FfiDragPhase, _dx: f32, _dy: f32) {
                self.0.lock().unwrap().push(node_id);
            }
            fn on_overlay_closed(&self, node_id: u64) {
                self.0.lock().unwrap().push(node_id);
            }
            fn on_key_shortcut(&self, _command_id: u64) {}
        }
        state.action_handler = Some(Arc::new(Recorder(Arc::clone(&calls))));
        state.push_pending_event(UiEvent::OverlayClosed(CommandNodeId(0)));
        state.push_pending_event(UiEvent::Drag {
            node: CommandNodeId(99),
            phase: 1,
            dx: 1.0,
            dy: 2.0,
        });
        let dispatch = state.tick().unwrap();
        let _ = invoke_tick_dispatch(dispatch);
        assert!(calls.lock().unwrap().is_empty());
    }

    #[test]
    fn remove_subtree_parent_captures_descendants_and_failed_batch_keeps_cache_clean() {
        let mut state = ActorState::new(320, 240, FfiPlatform::MacOs).unwrap();
        let recycled = state.engine.create_node();
        state.engine.unmount_subtree(recycled).unwrap();

        let mount = encode_batch(&[
            UiCommand::CreateNode {
                id: CommandNodeId(1),
                kind: NodeKind::View,
                key: None,
            },
            UiCommand::CreateNode {
                id: CommandNodeId(10),
                kind: NodeKind::View,
                key: None,
            },
            UiCommand::CreateNode {
                id: CommandNodeId(20),
                kind: NodeKind::Overlay,
                key: None,
            },
            UiCommand::CreateNode {
                id: CommandNodeId(30),
                kind: NodeKind::View,
                key: None,
            },
            UiCommand::InsertChild {
                parent: CommandNodeId(10),
                child: CommandNodeId(20),
                index: None,
            },
            UiCommand::Commit {
                root: CommandNodeId(1),
            },
        ])
        .unwrap();
        let _ = state.apply_fuic(&mount).unwrap();
        let child_packed = pack_node_id(state.cmd_executor.node_id(CommandNodeId(20)).unwrap());
        let moved_packed = pack_node_id(state.cmd_executor.node_id(CommandNodeId(30)).unwrap());

        // Failed batch (missing Commit + invalid cycle/drag) must not record history.
        let bad = encode_batch(&[
            UiCommand::RemoveSubtree {
                id: CommandNodeId(10),
            },
            UiCommand::DragOp {
                id: CommandNodeId(1),
                op: forma_runtime::DragCommand::End,
            },
        ])
        .unwrap();
        assert!(state.apply_fuic(&bad).is_err());
        assert_eq!(state.historical_node_ids.get(CommandNodeId(10)), None);
        assert_eq!(state.historical_node_ids.get(CommandNodeId(20)), None);

        // Move live node 30 under 10 right before removing 10; both 20 and 30 must be recorded.
        let remove = encode_batch(&[
            UiCommand::InsertChild {
                parent: CommandNodeId(10),
                child: CommandNodeId(30),
                index: None,
            },
            UiCommand::RemoveSubtree {
                id: CommandNodeId(10),
            },
            UiCommand::Commit {
                root: CommandNodeId(1),
            },
        ])
        .unwrap();
        let _ = state.apply_fuic(&remove).unwrap();
        assert_eq!(
            state.historical_node_ids.get(CommandNodeId(20)),
            Some(child_packed)
        );
        assert_eq!(
            state.historical_node_ids.get(CommandNodeId(30)),
            Some(moved_packed)
        );
    }

    #[test]
    fn historical_node_ids_cache_evicts_oldest_at_cap() {
        let mut cache = HistoricalNodeIds::default();
        for i in 0..(MAX_HISTORICAL_NODE_IDS + 5) {
            cache.record(CommandNodeId(i as u32), (1u64 << 32) | (i as u64));
        }
        assert_eq!(cache.map.len(), MAX_HISTORICAL_NODE_IDS);
        assert_eq!(cache.order.len(), MAX_HISTORICAL_NODE_IDS);
        for i in 0..5 {
            assert_eq!(cache.get(CommandNodeId(i as u32)), None);
        }
        assert_eq!(cache.get(CommandNodeId(5)), Some((1u64 << 32) | 5));
        // Re-recording key 5 with a newer generation refreshes FIFO position.
        cache.record(CommandNodeId(5), (2u64 << 32) | 5);
        cache.record(
            CommandNodeId((MAX_HISTORICAL_NODE_IDS + 5) as u32),
            (1u64 << 32) | ((MAX_HISTORICAL_NODE_IDS + 5) as u64),
        );
        assert_eq!(cache.get(CommandNodeId(6)), None);
        assert_eq!(cache.get(CommandNodeId(5)), Some((2u64 << 32) | 5));
        assert_eq!(cache.map.len(), MAX_HISTORICAL_NODE_IDS);
        assert_eq!(cache.order.len(), MAX_HISTORICAL_NODE_IDS);
    }

    #[test]
    fn export_ax_tree_json_exports_all_14_ax_state_bits() {
        let mut state = ActorState::new(320, 240, FfiPlatform::MacOs).unwrap();
        let node = state.engine.create_node();
        state
            .engine
            .register_ax(node, Role::Button, "AllStates")
            .unwrap();
        let all_bits = AxStates::FOCUSED
            .union(AxStates::DISABLED)
            .union(AxStates::CHECKED)
            .union(AxStates::EXPANDED)
            .union(AxStates::SELECTED)
            .union(AxStates::REQUIRED)
            .union(AxStates::READONLY)
            .union(AxStates::MULTISELECTABLE)
            .union(AxStates::INVALID)
            .union(AxStates::BUSY)
            .union(AxStates::PRESSED)
            .union(AxStates::INDETERMINATE)
            .union(AxStates::HAS_POPUP)
            .union(AxStates::MODAL);
        state.engine.set_ax_states(node, all_bits).unwrap();
        let json_str = state.export_ax_tree_json().unwrap();
        let parsed: serde_json::Value = serde_json::from_str(&json_str).unwrap();
        let states = &parsed["nodes"][0]["states"];
        for key in [
            "focused",
            "disabled",
            "checked",
            "expanded",
            "selected",
            "required",
            "readonly",
            "multiselectable",
            "invalid",
            "busy",
            "pressed",
            "indeterminate",
            "has_popup",
            "modal",
        ] {
            assert_eq!(states[key].as_bool(), Some(true), "missing state {key}");
        }
    }

    #[test]
    fn pending_events_queue_is_capped() {
        let mut state = ActorState::new(320, 240, FfiPlatform::MacOs).unwrap();
        for i in 0..(MAX_PENDING_EVENTS + 50) {
            state.push_pending_event(UiEvent::Callback(CallbackId(i as u32)));
        }
        assert_eq!(state.pending_events.len(), MAX_PENDING_EVENTS);
        assert_eq!(
            state.pending_events.first(),
            Some(&UiEvent::Callback(CallbackId(50)))
        );
    }

    #[test]
    fn dispatch_key_forwards_non_shift_modifiers_to_engine() {
        let mut state = ActorState::new(320, 240, FfiPlatform::MacOs).unwrap();
        state.engine.register_shortcut(
            "Tab",
            KeyModifiers::from_bits(KeyModifiers::CTRL | KeyModifiers::ALT),
            CommandId(77),
        );
        state.dispatch_key(
            FfiKey::Tab,
            true,
            FfiModifiers {
                shift: false,
                ctrl: true,
                alt: true,
                meta: false,
            },
        );
        assert_eq!(
            state.engine.last_key_modifiers().bits(),
            KeyModifiers::CTRL | KeyModifiers::ALT
        );
        assert_eq!(
            state.pending_events,
            vec![UiEvent::KeyShortcut(CommandId(77))]
        );
    }

    #[test]
    fn set_appearance_preserves_dark_high_contrast_and_reduced_motion() {
        let mut state = ActorState::new(320, 240, FfiPlatform::Ios).unwrap();
        let cases = [
            (
                FfiColorScheme::Light,
                FfiContrastMode::Standard,
                ColorScheme::Light,
                ContrastMode::Standard,
            ),
            (
                FfiColorScheme::Light,
                FfiContrastMode::High,
                ColorScheme::Light,
                ContrastMode::High,
            ),
            (
                FfiColorScheme::Dark,
                FfiContrastMode::Standard,
                ColorScheme::Dark,
                ContrastMode::Standard,
            ),
            (
                FfiColorScheme::Dark,
                FfiContrastMode::High,
                ColorScheme::Dark,
                ContrastMode::High,
            ),
        ];

        for (ffi_scheme, ffi_contrast, expected_scheme, expected_contrast) in cases {
            let (tx, rx) = mpsc::sync_channel(1);
            assert!(state.handle(SessionCmd::SetAppearance {
                color_scheme: ffi_scheme,
                contrast_mode: ffi_contrast,
                reduced_motion: true,
                reply: tx,
            }));
            rx.recv().unwrap().unwrap();
            let env = state.engine.adaptive_environment();
            assert_eq!(env.color_scheme, expected_scheme);
            assert_eq!(env.contrast_mode, expected_contrast);
            assert!(env.reduced_motion);
            assert_eq!(state.theme.tokens.motion.standard_ms, 0);
            assert_eq!(state.theme.tokens.motion.emphasized_ms, 0);
        }

        // ForcedColors also penetrates AdaptiveEnvironment cleanly.
        let (tx, rx) = mpsc::sync_channel(1);
        assert!(state.handle(SessionCmd::SetAppearance {
            color_scheme: FfiColorScheme::Dark,
            contrast_mode: FfiContrastMode::ForcedColors,
            reduced_motion: true,
            reply: tx,
        }));
        rx.recv().unwrap().unwrap();
        let forced_env = state.engine.adaptive_environment();
        assert_eq!(forced_env.color_scheme, ColorScheme::Dark);
        assert_eq!(forced_env.contrast_mode, ContrastMode::ForcedColors);
        assert!(forced_env.reduced_motion);

        // Legacy set_theme supports DarkHighContrast and preserves reduced_motion = true.
        let (tx, rx) = mpsc::sync_channel(1);
        assert!(state.handle(SessionCmd::SetTheme {
            mode: FfiThemeMode::DarkHighContrast,
            reply: tx,
        }));
        rx.recv().unwrap().unwrap();
        let legacy_env = state.engine.adaptive_environment();
        assert_eq!(legacy_env.color_scheme, ColorScheme::Dark);
        assert_eq!(legacy_env.contrast_mode, ContrastMode::High);
        assert!(legacy_env.reduced_motion);

        // Switching platform or applying DTCG overrides must preserve reduced_motion = true.
        let (tx, rx) = mpsc::sync_channel(1);
        assert!(state.handle(SessionCmd::SetPlatform {
            platform: FfiPlatform::MacOs,
            reply: tx,
        }));
        rx.recv().unwrap().unwrap();
        let plat_env = state.engine.adaptive_environment();
        assert_eq!(plat_env.color_scheme, ColorScheme::Dark);
        assert_eq!(plat_env.contrast_mode, ContrastMode::High);
        assert!(plat_env.reduced_motion);

        // Public FormaSession API round-trips DarkHighContrast + set_appearance without error.
        let session = FormaSession::new(320, 240, FfiPlatform::Ios).unwrap();
        session
            .set_appearance(FfiColorScheme::Dark, FfiContrastMode::High, true)
            .unwrap();
        let dark_hc_tokens = session.resolve_tokens().unwrap();
        session.set_theme(FfiThemeMode::Light).unwrap();
        let light_tokens = session.resolve_tokens().unwrap();
        assert_ne!(dark_hc_tokens.background, light_tokens.background);
        session.set_theme(FfiThemeMode::DarkHighContrast).unwrap();
        let legacy_dark_hc_tokens = session.resolve_tokens().unwrap();
        assert_eq!(legacy_dark_hc_tokens.background, dark_hc_tokens.background);
    }

    #[test]
    fn load_dtcg_theme_json_preserves_appearance_and_zeroes_reduced_motion() {
        let mut state = ActorState::new(320, 240, FfiPlatform::Ios).unwrap();
        let (tx, rx) = mpsc::sync_channel(1);
        assert!(state.handle(SessionCmd::SetAppearance {
            color_scheme: FfiColorScheme::Dark,
            contrast_mode: FfiContrastMode::High,
            reduced_motion: true,
            reply: tx,
        }));
        rx.recv().unwrap().unwrap();

        let dtcg = r##"{
            "$id": "custom-dtcg",
            "color": {
                "dark": {
                    "primary": { "$value": "#3366ff" }
                }
            },
            "motion": {
                "standard_ms": { "$value": 240 },
                "emphasized_ms": { "$value": 420 }
            }
        }"##;
        let (tx, rx) = mpsc::sync_channel(1);
        assert!(state.handle(SessionCmd::LoadDtcgThemeJson {
            json: dtcg.to_owned(),
            reply: tx,
        }));
        assert_eq!(rx.recv().unwrap().unwrap(), "custom-dtcg");

        let zero_spatial = forma_design::SpringSpec::from_milli(1000, 0);
        let env = state.engine.adaptive_environment();
        assert_eq!(env.color_scheme, ColorScheme::Dark);
        assert_eq!(env.contrast_mode, ContrastMode::High);
        assert!(env.reduced_motion);
        assert_eq!(state.theme.tokens.motion.standard_ms, 0);
        assert_eq!(state.theme.tokens.motion.emphasized_ms, 0);
        assert_eq!(state.theme.tokens.physics.spatial.fast, zero_spatial);
        assert_eq!(state.theme.tokens.physics.spatial.default, zero_spatial);
        assert_eq!(state.theme.tokens.physics.spatial.slow, zero_spatial);

        // Also confirm `apply_theme` re-zeroes non-zero durations/springs injected directly.
        let mut dirty = state.theme.as_ref().clone();
        dirty.tokens.motion.standard_ms = 240;
        dirty.tokens.motion.emphasized_ms = 420;
        dirty.tokens.physics.spatial.default = forma_design::SpringSpec::from_milli(860, 380);
        state.apply_theme(Arc::new(dirty)).unwrap();
        assert_eq!(state.theme.tokens.motion.standard_ms, 0);
        assert_eq!(state.theme.tokens.motion.emphasized_ms, 0);
        assert_eq!(state.theme.tokens.physics.spatial.fast, zero_spatial);
        assert_eq!(state.theme.tokens.physics.spatial.default, zero_spatial);
        assert_eq!(state.theme.tokens.physics.spatial.slow, zero_spatial);
    }
}
