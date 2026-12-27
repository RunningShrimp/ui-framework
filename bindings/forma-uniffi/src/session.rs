//! Single-thread Actor session runtime (`FormaSession`) isolating `!Send` engine state (`ADR-019`).

use std::cell::RefCell;
use std::collections::{BTreeMap, BTreeSet};
use std::rc::Rc;
use std::sync::mpsc::{self, SyncSender};
use std::sync::{Arc, Mutex};
use std::thread::{self, JoinHandle};

use forma_design::dlp::ColorScheme;
use forma_design::{ContrastMode, DlpRegistry, Platform, resolve_tokens_from};
use forma_kernel::{
    AdaptiveEnvironment, AxStates, CommandId, EventType, InputSource, Key, KeyChord, ListenerId,
    NodeId, ReactiveGraph, Role,
};
use forma_layout::{Point, Size};
use forma_render::{CpuBackend, encode_png};
use forma_runtime::ir_schema::{
    ALL_AX_STATES_MASK, CommandNodeId, LayoutAlign, LayoutDirection, LayoutJustify,
    MAX_WHEN_STATE_DEPTH, decode_ax_states,
};
use forma_runtime::{
    BorderSpec, CallbackId, EngineInput, FrameEngine, Insets, ModifierMode, ModifierOp,
    UiCommandExecutorV2, UiCommandV2, UiEventV2, decode_batch_v2, encode_events_v2,
};
use forma_rust_dsl::{
    Align, Button, Checkbox, Direction, EdgeInsets, Element, Input, Justify, Mounted, Radio, Text,
    View, bind, mount, sync_mounted, unmount, update,
};
use serde_json::json;

use crate::error::FormaFfiError;
use crate::types::{
    FfiAlign, FfiCallbackEvent, FfiDragPhase, FfiEdgeInsets, FfiFlexDirection, FfiFrameReport,
    FfiJustify, FfiModifierOp, FfiPixelBuffer, FfiPlatform, FfiPointerPhase, FfiRect,
    FfiResolvedTokens, FfiResolvedTokensV2, FfiThemeMode, FfiTreeDiffReport, FfiViewNode,
    FfiViewNodeKind, FfiViewNodeKindV2, FfiViewNodeV2, pack_node_id, unpack_node_id,
};

/// Host-implemented listener invoked when DSL v1 UI actions fire during `FormaSession::tick`.
#[uniffi::export(with_foreign)]
pub trait FfiActionListener: Send + Sync {
    /// Called once for each fired action name in dispatch order.
    fn on_action(&self, action_name: String);
}

/// Host-implemented handler invoked for `FUIC` v2 / `FUEV` v2 events during `FormaSession::tick`.
#[uniffi::export(with_foreign)]
pub trait FfiActionHandler: Send + Sync {
    /// Invoked when a typed command fires.
    fn on_command(&self, command_id: u64);
    /// Invoked when a local callback ID fires.
    fn on_callback(&self, callback_id: u32);
    /// Invoked on drag lifecycle updates (`dx`/`dy` cumulative from drag begin in dp).
    fn on_drag(&self, node_id: u64, phase: FfiDragPhase, dx: f32, dy: f32);
    /// Invoked when an overlay portal closes.
    fn on_overlay_closed(&self, node_id: u64);
    /// Invoked when a registered keyboard shortcut matches a command.
    fn on_key_shortcut(&self, command_id: u64);
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum RootOwner {
    None,
    DslV1,
    SyncTreeV2,
    FuicBytesV2,
}

struct TreeNodeV2Snapshot {
    cmd_id: CommandNodeId,
    node: FfiViewNodeV2,
    children: Vec<TreeNodeV2Snapshot>,
}

type Reply<T> = SyncSender<Result<T, FormaFfiError>>;

struct TickDispatch {
    report: FfiFrameReport,
    listener: Option<Arc<dyn FfiActionListener>>,
    fired: Vec<String>,
    handler: Option<Arc<dyn FfiActionHandler>>,
    events: Vec<UiEventV2>,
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
    LoadDtcgThemeJson {
        json: String,
        reply: Reply<String>,
    },
    ResolveTokens {
        reply: Reply<FfiResolvedTokens>,
    },
    ResolveTokensV2 {
        reply: Reply<FfiResolvedTokensV2>,
    },
    MountViewTree {
        root: Box<FfiViewNode>,
        reply: Reply<u64>,
    },
    SyncTree {
        root: Box<FfiViewNodeV2>,
        reply: Reply<FfiTreeDiffReport>,
    },
    ApplyFuicV2 {
        bytes: Vec<u8>,
        reply: Reply<u64>,
    },
    DrainEventsV2 {
        reply: Reply<Vec<u8>>,
    },
    DispatchPointer {
        phase: FfiPointerPhase,
        x: f32,
        y: f32,
        reply: Reply<()>,
    },
    DispatchKey {
        key_name: String,
        shift: bool,
        reply: Reply<()>,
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
    HitTest {
        x: f32,
        y: f32,
        reply: Reply<Option<u64>>,
    },
    NodeWorldRect {
        node_id: u64,
        reply: Reply<Option<FfiRect>>,
    },
    ActionCenter {
        action_name: String,
        reply: Reply<Option<crate::types::FfiPoint>>,
    },
    SetActionListener {
        listener: Option<Arc<dyn FfiActionListener>>,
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
    registry: DlpRegistry,
    platform: Platform,
    theme_mode: FfiThemeMode,
    active_dlp_id: String,
    root_owner: RootOwner,
    mounted: Option<Mounted>,
    mounted_root_kind: Option<FfiViewNodeKind>,
    cmd_executor_v2: UiCommandExecutorV2,
    prev_tree_v2: Option<TreeNodeV2Snapshot>,
    next_cmd_id_v2: u32,
    root: Option<NodeId>,
    action_nodes: BTreeMap<String, NodeId>,
    bound_listeners: Vec<ListenerId>,
    action_listener: Option<Arc<dyn FfiActionListener>>,
    action_handler: Option<Arc<dyn FfiActionHandler>>,
    fired_actions: Rc<RefCell<Vec<String>>>,
    pending_events_v2: Vec<UiEventV2>,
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
        let registry = DlpRegistry::with_builtins();
        let active_dlp_id = plat.profile().dlp_id.to_owned();
        let mut state = Self {
            engine,
            graph: ReactiveGraph::new(),
            registry,
            platform: plat,
            theme_mode: FfiThemeMode::Light,
            active_dlp_id,
            root_owner: RootOwner::None,
            mounted: None,
            mounted_root_kind: None,
            cmd_executor_v2: UiCommandExecutorV2::new(),
            prev_tree_v2: None,
            next_cmd_id_v2: 1,
            root: None,
            action_nodes: BTreeMap::new(),
            bound_listeners: Vec::new(),
            action_listener: None,
            action_handler: None,
            fired_actions: Rc::new(RefCell::new(Vec::new())),
            pending_events_v2: Vec::new(),
            pending_inputs: Vec::new(),
            last_pointer: Point { x: 0.0, y: 0.0 },
        };
        state.apply_environment_and_tokens()?;
        Ok(state)
    }

    fn reset_active_root(&mut self) -> Result<(), FormaFfiError> {
        for lid in self.bound_listeners.drain(..) {
            self.engine.remove_listener(lid);
        }
        self.action_nodes.clear();
        self.fired_actions.borrow_mut().clear();
        if let Some(old) = self.mounted.take() {
            unmount(&mut self.engine, old)?;
        } else if let Some(old_root) = self.root {
            let _ = self.engine.unmount_subtree(old_root);
        }
        self.mounted_root_kind = None;
        self.prev_tree_v2 = None;
        self.next_cmd_id_v2 = 1;
        self.cmd_executor_v2 = UiCommandExecutorV2::new();
        self.pending_events_v2.clear();
        self.root = None;
        self.root_owner = RootOwner::None;
        Ok(())
    }

    fn apply_environment_and_tokens(&mut self) -> Result<(), FormaFfiError> {
        let (color_scheme, contrast_mode) = match self.theme_mode {
            FfiThemeMode::Light => (ColorScheme::Light, ContrastMode::Standard),
            FfiThemeMode::Dark => (ColorScheme::Dark, ContrastMode::Standard),
            FfiThemeMode::HighContrast => (ColorScheme::Light, ContrastMode::High),
        };
        let env = AdaptiveEnvironment {
            platform: platform_slug(self.platform).to_owned(),
            dlp: self.active_dlp_id.clone(),
            color_scheme,
            contrast_mode,
            ..AdaptiveEnvironment::default()
        };
        self.engine.set_adaptive_environment(env)?;
        let style = self.registry.resolve_style(&self.active_dlp_id)?;
        let resolved = match self.theme_mode {
            FfiThemeMode::HighContrast => {
                let tokens = style.tokens_for(color_scheme);
                resolve_tokens_from(&tokens, forma_design::MaterialTier::HighContrast)
            }
            FfiThemeMode::Light | FfiThemeMode::Dark => {
                let tokens = style.tokens_for(color_scheme);
                resolve_tokens_from(&tokens, forma_design::MaterialTier::Full)
            }
        };
        self.engine.set_resolved_tokens(resolved);
        Ok(())
    }

    fn resolve_tokens(&self) -> Result<FfiResolvedTokens, FormaFfiError> {
        let style = self.registry.resolve_style(&self.active_dlp_id)?;
        let scheme = match self.theme_mode {
            FfiThemeMode::Dark => ColorScheme::Dark,
            FfiThemeMode::Light | FfiThemeMode::HighContrast => ColorScheme::Light,
        };
        let tier = match self.theme_mode {
            FfiThemeMode::HighContrast => forma_design::MaterialTier::HighContrast,
            FfiThemeMode::Light | FfiThemeMode::Dark => forma_design::MaterialTier::Full,
        };
        let resolved = self
            .engine
            .resolved_tokens()
            .unwrap_or_else(|| resolve_tokens_from(&style.tokens_for(scheme), tier));
        Ok(FfiResolvedTokens::from_resolved(resolved, style.radii()))
    }

    fn resolve_tokens_v2(&self) -> Result<FfiResolvedTokensV2, FormaFfiError> {
        let style = self.registry.resolve_style(&self.active_dlp_id)?;
        let scheme = match self.theme_mode {
            FfiThemeMode::Dark => ColorScheme::Dark,
            FfiThemeMode::Light | FfiThemeMode::HighContrast => ColorScheme::Light,
        };
        let tier = match self.theme_mode {
            FfiThemeMode::HighContrast => forma_design::MaterialTier::HighContrast,
            FfiThemeMode::Light | FfiThemeMode::Dark => forma_design::MaterialTier::Full,
        };
        let resolved = self
            .engine
            .resolved_tokens()
            .unwrap_or_else(|| resolve_tokens_from(&style.tokens_for(scheme), tier));
        Ok(FfiResolvedTokensV2::from_resolved(resolved, style.radii()))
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
                self.active_dlp_id = self.platform.profile().dlp_id.to_owned();
                let res = self.apply_environment_and_tokens();
                let _ = reply.send(res);
            }
            SessionCmd::SetTheme { mode, reply } => {
                self.theme_mode = mode;
                let res = self.apply_environment_and_tokens();
                let _ = reply.send(res);
            }
            SessionCmd::LoadDtcgThemeJson { json, reply } => {
                let res = self
                    .registry
                    .register_dtcg_json(&json)
                    .map_err(FormaFfiError::from)
                    .and_then(|id| {
                        self.active_dlp_id = id.clone();
                        self.apply_environment_and_tokens()?;
                        Ok(id)
                    });
                let _ = reply.send(res);
            }
            SessionCmd::ResolveTokens { reply } => {
                let _ = reply.send(self.resolve_tokens());
            }
            SessionCmd::ResolveTokensV2 { reply } => {
                let _ = reply.send(self.resolve_tokens_v2());
            }
            SessionCmd::MountViewTree { root, reply } => {
                let res = self.mount_view_tree(&root);
                let _ = reply.send(res);
            }
            SessionCmd::SyncTree { root, reply } => {
                let res = self.sync_tree(&root);
                let _ = reply.send(res);
            }
            SessionCmd::ApplyFuicV2 { bytes, reply } => {
                let res = self.apply_fuic_v2(&bytes);
                let _ = reply.send(res);
            }
            SessionCmd::DrainEventsV2 { reply } => {
                let _ = reply.send(self.drain_events_v2());
            }
            SessionCmd::DispatchPointer { phase, x, y, reply } => {
                let res = self.dispatch_pointer(phase, x, y);
                let _ = reply.send(res);
            }
            SessionCmd::DispatchKey {
                key_name,
                shift,
                reply,
            } => {
                let res = self.dispatch_key(&key_name, shift);
                let _ = reply.send(res);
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
            SessionCmd::ActionCenter { action_name, reply } => {
                let pt = self
                    .action_nodes
                    .get(&action_name)
                    .and_then(|&node| self.engine.world_rect(node))
                    .map(|r| crate::types::FfiPoint {
                        x: r.x + r.width * 0.5,
                        y: r.y + r.height * 0.5,
                    });
                let _ = reply.send(Ok(pt));
            }
            SessionCmd::SetActionListener { listener, reply } => {
                self.action_listener = listener;
                let _ = reply.send(Ok(()));
            }
            SessionCmd::SetActionHandler { handler, reply } => {
                self.action_handler = handler;
                let _ = reply.send(Ok(()));
            }
            SessionCmd::Shutdown => return false,
        }
        true
    }

    fn staging_engine(&self) -> Result<FrameEngine, FormaFfiError> {
        let mut staging = FrameEngine::new(self.engine.viewport());
        staging.set_adaptive_environment(self.engine.adaptive_environment())?;
        if let Some(tokens) = self.engine.resolved_tokens() {
            staging.set_resolved_tokens(tokens);
        }
        staging.set_focus_ring_spec(self.engine.focus_ring_spec());
        Ok(staging)
    }

    fn prevalidate_batch_v2(&self, cmds: &[UiCommandV2]) -> Result<(), FormaFfiError> {
        let mut staging = self.staging_engine()?;
        let mut executor = UiCommandExecutorV2::new();
        let _ = executor.apply_batch(&mut staging, cmds)?;
        Ok(())
    }

    fn prevalidate_dsl_v1(
        &self,
        view: &View,
        resolved: forma_kernel::ResolvedTokenSet,
        focus: forma_kernel::FocusRingSpec,
    ) -> Result<(), FormaFfiError> {
        let mut staging = self.staging_engine()?;
        staging.set_resolved_tokens(resolved);
        staging.set_focus_ring_spec(focus);
        let mounted = mount(&mut staging, None, view)?;
        sync_mounted(&mut staging, &mounted)?;
        Ok(())
    }

    fn mount_view_tree(&mut self, root: &FfiViewNode) -> Result<u64, FormaFfiError> {
        let view = convert_view_node(root)?;
        let style = self.registry.resolve_style(&self.active_dlp_id)?;
        let (color_scheme, tier) = match self.theme_mode {
            FfiThemeMode::Dark => (ColorScheme::Dark, forma_design::MaterialTier::Full),
            FfiThemeMode::Light => (ColorScheme::Light, forma_design::MaterialTier::Full),
            FfiThemeMode::HighContrast => {
                (ColorScheme::Light, forma_design::MaterialTier::HighContrast)
            }
        };
        let resolved = resolve_tokens_from(&style.tokens_for(color_scheme), tier);
        let focus = style.focus_style();
        let focus_spec = forma_kernel::FocusRingSpec {
            kind: focus.kind,
            width: f32::from(focus.width),
            offset: f32::from(focus.offset),
            color: focus.color,
        };
        if self.root_owner != RootOwner::None && self.root_owner != RootOwner::DslV1 {
            // Validate on a staging engine before tearing down the live root and buffered events.
            self.prevalidate_dsl_v1(&view, resolved, focus_spec)?;
            self.reset_active_root()?;
        }
        for lid in self.bound_listeners.drain(..) {
            self.engine.remove_listener(lid);
        }
        self.engine.set_resolved_tokens(resolved);
        self.engine.set_focus_ring_spec(focus_spec);
        let reuse = self.mounted.is_some() && self.mounted_root_kind == Some(root.kind);
        if reuse {
            if let Some(ref mut existing) = self.mounted {
                update(&mut self.engine, existing, &view)?;
                sync_mounted(&mut self.engine, existing)?;
            }
        } else {
            if let Some(old) = self.mounted.take() {
                unmount(&mut self.engine, old)?;
            }
            let mounted = mount(&mut self.engine, None, &view)?;
            sync_mounted(&mut self.engine, &mounted)?;
            self.mounted = Some(mounted);
            self.mounted_root_kind = Some(root.kind);
        }

        self.action_nodes.clear();
        self.fired_actions.borrow_mut().clear();
        let Some(ref mounted) = self.mounted else {
            return Err(FormaFfiError::Internal {
                message: "mounted view unexpectedly absent".into(),
            });
        };
        for action in &mounted.actions {
            let log = Rc::clone(&self.fired_actions);
            let name = action.name.clone();
            let lid = bind(&mut self.engine, action, move || {
                log.borrow_mut().push(name.clone());
            })?;
            self.bound_listeners.push(lid);
            self.action_nodes.insert(action.name.clone(), action.node);
        }
        let root_id = mounted.root;
        self.root = Some(root_id);
        self.root_owner = RootOwner::DslV1;
        Ok(pack_node_id(root_id))
    }

    fn sync_tree(&mut self, root: &FfiViewNodeV2) -> Result<FfiTreeDiffReport, FormaFfiError> {
        let switching_owner =
            self.root_owner != RootOwner::None && self.root_owner != RootOwner::SyncTreeV2;
        let prev = if switching_owner {
            None
        } else {
            self.prev_tree_v2.as_ref()
        };
        let mut next_cmd_id = if switching_owner {
            1
        } else {
            self.next_cmd_id_v2
        };
        let mut cmds = Vec::new();
        let mut report = FfiTreeDiffReport::default();

        let new_snapshot = match prev {
            Some(old_root) if old_root.node.kind == root.kind => {
                reconcile_node_v2(old_root, root, &mut next_cmd_id, &mut cmds, &mut report)?
            }
            Some(old_root) => {
                cmds.push(UiCommandV2::RemoveSubtree {
                    id: old_root.cmd_id,
                });
                report.removed = report
                    .removed
                    .saturating_add(count_snapshot_nodes(old_root));
                build_subtree_v2(root, &mut next_cmd_id, &mut cmds, &mut report)?
            }
            None => build_subtree_v2(root, &mut next_cmd_id, &mut cmds, &mut report)?,
        };
        cmds.push(UiCommandV2::Commit {
            root: new_snapshot.cmd_id,
        });

        if switching_owner {
            // Dry-run the entire batch on a staging engine before destroying the active owner.
            self.prevalidate_batch_v2(&cmds)?;
            self.reset_active_root()?;
        }

        let committed_cmd_id = self.cmd_executor_v2.apply_batch(&mut self.engine, &cmds)?;
        let root_node_id = self
            .cmd_executor_v2
            .node_id(committed_cmd_id)
            .ok_or_else(|| FormaFfiError::Internal {
                message: "committed sync_tree root node missing from executor".into(),
            })?;
        self.root = Some(root_node_id);
        self.root_owner = RootOwner::SyncTreeV2;
        self.next_cmd_id_v2 = next_cmd_id;
        self.prev_tree_v2 = Some(new_snapshot);
        report.root_node_id = pack_node_id(root_node_id);
        Ok(report)
    }

    fn apply_fuic_v2(&mut self, bytes: &[u8]) -> Result<u64, FormaFfiError> {
        let cmds = decode_batch_v2(bytes)?;
        if self.root_owner != RootOwner::None && self.root_owner != RootOwner::FuicBytesV2 {
            // Dry-run before tearing down the live root and buffered events.
            self.prevalidate_batch_v2(&cmds)?;
            self.reset_active_root()?;
        }
        let root_cmd_id = self.cmd_executor_v2.apply_batch(&mut self.engine, &cmds)?;
        self.root_owner = RootOwner::FuicBytesV2;
        if let Some(root) = self.cmd_executor_v2.node_id(root_cmd_id) {
            self.root = Some(root);
            Ok(pack_node_id(root))
        } else {
            self.root = None;
            Ok(0)
        }
    }

    fn drain_events_v2(&mut self) -> Result<Vec<u8>, FormaFfiError> {
        let events = std::mem::take(&mut self.pending_events_v2);
        encode_events_v2(&events).map_err(FormaFfiError::from)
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
                // Move away without synthesizing a click.
                self.pending_inputs.retain(|i| {
                    !matches!(
                        i.event_type,
                        EventType::PointerDown | EventType::PointerUp | EventType::PointerMove
                    )
                });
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

    fn dispatch_key(&mut self, key_name: &str, shift: bool) -> Result<(), FormaFfiError> {
        let key = parse_key(key_name)?;
        self.pending_inputs.push(EngineInput {
            event_type: EventType::KeyDown,
            source: InputSource::Human,
            at: self.last_pointer,
            delta: 0.0,
            key: Some(key),
            shift,
        });
        Ok(())
    }

    fn tick(&mut self) -> Result<TickDispatch, FormaFfiError> {
        let Some(root) = self.root else {
            return Err(FormaFfiError::InvalidInput {
                message: "no view tree or FUIC root mounted".into(),
            });
        };
        let inputs = std::mem::take(&mut self.pending_inputs);
        let report = self.engine.tick_with_inputs(&self.graph, root, &inputs)?;
        let fired = std::mem::take(&mut *self.fired_actions.borrow_mut());
        let outcomes = self.engine.drain_gesture_outcomes();
        self.cmd_executor_v2.dispatch_gesture_outcomes(&outcomes);
        let events = self.cmd_executor_v2.drain_events();
        // Defer foreign callbacks until after the actor replies so handlers can reenter
        // `FormaSession` without deadlocking this single-thread loop.
        let dispatch_events = if self.action_handler.is_some() {
            let mut out = std::mem::take(&mut self.pending_events_v2);
            out.extend(events);
            out
        } else {
            self.pending_events_v2.extend(events);
            Vec::new()
        };
        let fired_for_listener = if self.action_listener.is_some() {
            fired.clone()
        } else {
            Vec::new()
        };
        Ok(TickDispatch {
            report: FfiFrameReport {
                frame_index: report.frame,
                layout_passes: report.layout_passes,
                damage_rects: report.damage.into_iter().map(FfiRect::from).collect(),
                fired_actions: fired,
            },
            listener: self.action_listener.clone(),
            fired: fired_for_listener,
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
                },
                "rect": rect,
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

    /// Switch the target platform profile and refresh semantic tokens.
    pub fn set_platform(&self, platform: FfiPlatform) -> Result<(), FormaFfiError> {
        self.call(|reply| SessionCmd::SetPlatform { platform, reply })
    }

    /// Switch light, dark, or high-contrast theme mode.
    pub fn set_theme(&self, mode: FfiThemeMode) -> Result<(), FormaFfiError> {
        self.call(|reply| SessionCmd::SetTheme { mode, reply })
    }

    /// Parse, register, and activate a W3C DTCG 2025.10 JSON theme package.
    pub fn load_dtcg_theme_json(&self, json: String) -> Result<String, FormaFfiError> {
        self.call(|reply| SessionCmd::LoadDtcgThemeJson { json, reply })
    }

    /// Return the currently resolved semantic colors and corner radii.
    pub fn resolve_tokens(&self) -> Result<FfiResolvedTokens, FormaFfiError> {
        self.call(|reply| SessionCmd::ResolveTokens { reply })
    }

    /// Return the resolved v2 semantic colors (13/13 `ColorRole`) and corner radii (`ADR-024`).
    pub fn resolve_tokens_v2(&self) -> Result<FfiResolvedTokensV2, FormaFfiError> {
        self.call(|reply| SessionCmd::ResolveTokensV2 { reply })
    }

    /// Compile and mount a declarative [`FfiViewNode`] tree in a single call.
    pub fn mount_view_tree(&self, root: FfiViewNode) -> Result<u64, FormaFfiError> {
        self.call(|reply| SessionCmd::MountViewTree {
            root: Box::new(root),
            reply,
        })
    }

    /// Reconcile a declarative [`FfiViewNodeV2`] tree via keyed-then-indexed diff (`SPEC-V2-02-AC11`).
    pub fn sync_tree(&self, root: FfiViewNodeV2) -> Result<FfiTreeDiffReport, FormaFfiError> {
        self.call(|reply| SessionCmd::SyncTree {
            root: Box::new(root),
            reply,
        })
    }

    /// Decode and apply a binary `FUIC` v2 command batch in a single call.
    pub fn apply_fuic_v2(&self, bytes: Vec<u8>) -> Result<u64, FormaFfiError> {
        self.call(|reply| SessionCmd::ApplyFuicV2 { bytes, reply })
    }

    /// Atomically drain pending `FUEV` v2 events buffered when no [`FfiActionHandler`] is set.
    pub fn drain_events_v2(&self) -> Result<Vec<u8>, FormaFfiError> {
        self.call(|reply| SessionCmd::DrainEventsV2 { reply })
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

    /// Queue a keyboard press (`Tab`, `Enter`, `Space`, `Escape`, arrow keys, `Home`, `End`).
    pub fn dispatch_key(&self, key_name: String, shift: bool) -> Result<(), FormaFfiError> {
        self.call(|reply| SessionCmd::DispatchKey {
            key_name,
            shift,
            reply,
        })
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

    /// Hit-test the scrolled geometry index at `(x, y)`.
    pub fn hit_test(&self, x: f32, y: f32) -> Result<Option<u64>, FormaFfiError> {
        self.call(|reply| SessionCmd::HitTest { x, y, reply })
    }

    /// Query the world-space rectangle for a packed `node_id`.
    pub fn node_world_rect(&self, node_id: u64) -> Result<Option<FfiRect>, FormaFfiError> {
        self.call(|reply| SessionCmd::NodeWorldRect { node_id, reply })
    }

    /// Return the world-space center point of the node bound to `action_name`.
    pub fn action_center(
        &self,
        action_name: String,
    ) -> Result<Option<crate::types::FfiPoint>, FormaFfiError> {
        self.call(|reply| SessionCmd::ActionCenter { action_name, reply })
    }

    /// Register or clear a foreign push callback listener invoked for every fired DSL v1 action.
    pub fn set_action_listener(
        &self,
        listener: Option<Arc<dyn FfiActionListener>>,
    ) -> Result<(), FormaFfiError> {
        self.call(|reply| SessionCmd::SetActionListener { listener, reply })
    }

    /// Register or clear a foreign push callback handler for `FUIC` v2 / `FUEV` v2 events.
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

fn parse_key(raw: &str) -> Result<Key, FormaFfiError> {
    match raw.to_ascii_lowercase().as_str() {
        "tab" => Ok(Key::Tab),
        "enter" | "return" => Ok(Key::Enter),
        "space" | " " => Ok(Key::Space),
        "escape" | "esc" => Ok(Key::Escape),
        "arrowup" | "up" => Ok(Key::ArrowUp),
        "arrowdown" | "down" => Ok(Key::ArrowDown),
        "arrowleft" | "left" => Ok(Key::ArrowLeft),
        "arrowright" | "right" => Ok(Key::ArrowRight),
        "home" => Ok(Key::Home),
        "end" => Ok(Key::End),
        "backspace" => Ok(Key::Backspace),
        "delete" | "del" => Ok(Key::Delete),
        _ => Err(FormaFfiError::InvalidInput {
            message: format!("unsupported key name: `{raw}`"),
        }),
    }
}

fn parse_role(raw: Option<&str>, default: Role) -> Result<Role, FormaFfiError> {
    let Some(name) = raw else {
        return Ok(default);
    };
    match name.to_ascii_lowercase().as_str() {
        "button" => Ok(Role::Button),
        "textinput" | "text_input" | "input" => Ok(Role::TextInput),
        "switch" => Ok(Role::Switch),
        "checkbox" => Ok(Role::Checkbox),
        "radio" => Ok(Role::Radio),
        "link" => Ok(Role::Link),
        "slider" => Ok(Role::Slider),
        "tab" => Ok(Role::Tab),
        "tabpanel" | "tab_panel" => Ok(Role::TabPanel),
        "dialog" => Ok(Role::Dialog),
        "image" => Ok(Role::Image),
        "text" => Ok(Role::Text),
        "heading" => Ok(Role::Heading),
        "list" => Ok(Role::List),
        "listitem" | "list_item" => Ok(Role::ListItem),
        "navigation" | "nav" => Ok(Role::Navigation),
        "generic" | "view" => Ok(Role::Generic),
        "progressbar" | "progress_bar" => Ok(Role::ProgressBar),
        "alert" => Ok(Role::Alert),
        "menu" => Ok(Role::Menu),
        "menuitem" | "menu_item" => Ok(Role::MenuItem),
        "tree" => Ok(Role::Tree),
        "grid" => Ok(Role::Grid),
        "combobox" | "combo_box" => Ok(Role::ComboBox),
        "tooltip" => Ok(Role::Tooltip),
        "tablist" | "tab_list" => Ok(Role::TabList),
        "status" => Ok(Role::Status),
        _ => Err(FormaFfiError::InvalidInput {
            message: format!("unsupported role name: `{name}`"),
        }),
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

fn convert_view_node(node: &FfiViewNode) -> Result<View, FormaFfiError> {
    match node.kind {
        FfiViewNodeKind::View => {
            let role = parse_role(node.role.as_deref(), Role::Generic)?;
            let mut el = Element::new(role, node.accessible_name.clone());
            if let Some(ref key) = node.key {
                el.key = Some(key.clone());
            }
            el.direction = match node.style.flex_direction {
                FfiFlexDirection::Row => Direction::Row,
                FfiFlexDirection::Column => Direction::Column,
            };
            el.align = match node.style.align_items {
                FfiAlign::Stretch => Align::Stretch,
                FfiAlign::Start => Align::Start,
                FfiAlign::Center => Align::Center,
                FfiAlign::End => Align::End,
            };
            el.justify = match node.style.justify_content {
                FfiJustify::Start => Justify::Start,
                FfiJustify::Center => Justify::Center,
                FfiJustify::End => Justify::End,
                FfiJustify::SpaceBetween => Justify::SpaceBetween,
                FfiJustify::SpaceAround => Justify::SpaceAround,
            };
            el.gap = node.style.gap;
            let p: FfiEdgeInsets = node.style.padding;
            el.padding_insets = Some(EdgeInsets::only(p.top, p.right, p.bottom, p.left));
            el.width = node.style.width;
            el.height = node.style.height;
            el.min_width = node.style.min_width;
            el.max_width = node.style.max_width;
            el.max_height = node.style.max_height;
            el.flex_grow = (node.style.flex_grow != 0.0).then_some(node.style.flex_grow);
            el.flex_shrink = (node.style.flex_shrink != 1.0).then_some(node.style.flex_shrink);
            el.flex_wrap =
                matches!(node.style.flex_wrap, crate::types::FfiFlexWrap::Wrap).then_some(true);
            el.overflow_hidden = !matches!(node.style.overflow, crate::types::FfiOverflow::Visible);
            if let Some(bg) = node.background {
                el.fill = Some(bg.to_rgba());
            }
            if let Some(ref action) = node.action_name {
                el.action = Some(action.clone());
            }
            let mut states = AxStates::default();
            if node.disabled {
                states = states.union(AxStates::DISABLED);
            }
            if node.checked {
                states = states.union(AxStates::CHECKED);
            }
            if node.selected {
                states = states.union(AxStates::SELECTED);
            }
            el.states = states;
            for child in &node.children {
                el.children.push(convert_view_node(child)?);
            }
            Ok(View::Element(el))
        }
        FfiViewNodeKind::Text => {
            let mut t = Text::new(node.text.clone().unwrap_or_default());
            if let Some(ref key) = node.key {
                t.key = Some(key.clone());
            }
            if let Some(fg) = node.foreground {
                t.color = Some(fg.to_rgba());
            }
            Ok(View::Text(t))
        }
        FfiViewNodeKind::Button => {
            let label = node
                .text
                .clone()
                .filter(|s| !s.is_empty())
                .unwrap_or_else(|| node.accessible_name.clone());
            let mut btn = Button::new(label).disabled(node.disabled);
            if let Some(ref key) = node.key {
                btn = btn.key(key.clone());
            }
            if let Some(bg) = node.background {
                btn = btn.fill(bg.to_rgba());
            }
            if let Some(fg) = node.foreground {
                btn.label_color = fg.to_rgba();
            }
            if let Some(ref action) = node.action_name {
                btn = btn.action(action.clone());
            }
            Ok(View::Button(btn))
        }
        FfiViewNodeKind::Input => {
            let name = if node.accessible_name.is_empty() {
                "input".to_owned()
            } else {
                node.accessible_name.clone()
            };
            let mut inp =
                Input::new(name, node.text.clone().unwrap_or_default()).disabled(node.disabled);
            if let Some(ref key) = node.key {
                inp = inp.key(key.clone());
            }
            if let Some(bg) = node.background {
                inp = inp.fill(bg.to_rgba());
            }
            Ok(View::Input(inp))
        }
        FfiViewNodeKind::Checkbox => {
            let label = node
                .text
                .clone()
                .filter(|s| !s.is_empty())
                .unwrap_or_else(|| node.accessible_name.clone());
            let mut cb = Checkbox::new(label)
                .checked(node.checked)
                .disabled(node.disabled);
            if let Some(ref key) = node.key {
                cb = cb.key(key.clone());
            }
            Ok(View::Checkbox(cb))
        }
        FfiViewNodeKind::Radio => {
            let label = node
                .text
                .clone()
                .filter(|s| !s.is_empty())
                .unwrap_or_else(|| node.accessible_name.clone());
            let mut rb = Radio::new(label)
                .checked(node.checked)
                .disabled(node.disabled);
            if let Some(ref key) = node.key {
                rb = rb.key(key.clone());
            }
            Ok(View::Radio(rb))
        }
    }
}

fn invoke_tick_dispatch(dispatch: TickDispatch) -> FfiFrameReport {
    // Invoke callbacks on the caller thread after the actor reply arrives so reentrant
    // session calls proceed without deadlocking the actor. Isolate listener panics so
    // queued v2 events still reach `dispatch.handler` before re-unwinding.
    let listener_panic = if let Some(ref listener) = dispatch.listener {
        std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
            for name in &dispatch.fired {
                listener.on_action(name.clone());
            }
        }))
        .err()
    } else {
        None
    };
    if let Some(ref handler) = dispatch.handler {
        for ev in &dispatch.events {
            dispatch_event_to_handler(handler.as_ref(), ev);
        }
    }
    if let Some(payload) = listener_panic {
        std::panic::resume_unwind(payload);
    }
    dispatch.report
}

fn dispatch_event_to_handler(handler: &dyn FfiActionHandler, event: &UiEventV2) {
    match event {
        UiEventV2::Command(id) => handler.on_command(id.0),
        UiEventV2::Callback(id) => handler.on_callback(id.0),
        UiEventV2::Drag {
            node,
            phase,
            dx,
            dy,
        } => {
            let drag_phase =
                FfiDragPhase::from_wire_byte(*phase).unwrap_or(FfiDragPhase::Cancelled);
            handler.on_drag(u64::from(node.0), drag_phase, *dx, *dy);
        }
        UiEventV2::OverlayClosed(node) => handler.on_overlay_closed(u64::from(node.0)),
        UiEventV2::KeyShortcut(id) => handler.on_key_shortcut(id.0),
    }
}

fn count_snapshot_nodes(snap: &TreeNodeV2Snapshot) -> u32 {
    let mut total = 1u32;
    for child in &snap.children {
        total = total.saturating_add(count_snapshot_nodes(child));
    }
    total
}

fn alloc_cmd_id(next_cmd_id: &mut u32) -> Result<CommandNodeId, FormaFfiError> {
    let id = *next_cmd_id;
    *next_cmd_id = next_cmd_id
        .checked_add(1)
        .ok_or_else(|| FormaFfiError::Internal {
            message: "CommandNodeId space exhausted".into(),
        })?;
    Ok(CommandNodeId(id))
}

const fn default_role_for_kind_v2(kind: FfiViewNodeKindV2) -> Role {
    match kind {
        FfiViewNodeKindV2::View => Role::Generic,
        FfiViewNodeKindV2::Text => Role::Text,
        FfiViewNodeKindV2::Button => Role::Button,
        FfiViewNodeKindV2::Input => Role::TextInput,
        FfiViewNodeKindV2::Checkbox => Role::Checkbox,
        FfiViewNodeKindV2::Radio => Role::Radio,
        FfiViewNodeKindV2::Overlay => Role::Dialog,
    }
}

fn convert_insets(insets: FfiEdgeInsets) -> Insets {
    Insets {
        top: insets.top,
        right: insets.right,
        bottom: insets.bottom,
        left: insets.left,
    }
}

fn convert_modifier_ops(
    ops: &[FfiModifierOp],
    when_state_depth: usize,
) -> Result<Vec<ModifierOp>, FormaFfiError> {
    let mut out = Vec::with_capacity(ops.len());
    for op in ops {
        let converted = match op {
            FfiModifierOp::Width { spec } => ModifierOp::Width((*spec).into()),
            FfiModifierOp::Height { spec } => ModifierOp::Height((*spec).into()),
            FfiModifierOp::Padding { insets } => ModifierOp::Padding(convert_insets(*insets)),
            FfiModifierOp::Margin { insets } => ModifierOp::Margin(convert_insets(*insets)),
            FfiModifierOp::Gap { dp } => ModifierOp::Gap(*dp),
            FfiModifierOp::Direction { direction } => ModifierOp::Direction(match direction {
                FfiFlexDirection::Row => LayoutDirection::Row,
                FfiFlexDirection::Column => LayoutDirection::Column,
            }),
            FfiModifierOp::FlexGrow { value } => ModifierOp::Flex {
                grow: Some(*value),
                shrink: None,
                basis: None,
                wrap: None,
            },
            FfiModifierOp::FlexShrink { value } => ModifierOp::Flex {
                grow: None,
                shrink: Some(*value),
                basis: None,
                wrap: None,
            },
            FfiModifierOp::FlexWrap { wrap } => ModifierOp::Flex {
                grow: None,
                shrink: None,
                basis: None,
                wrap: Some(*wrap),
            },
            FfiModifierOp::AlignItems { align } => ModifierOp::Align {
                items: Some(match align {
                    FfiAlign::Stretch => LayoutAlign::Stretch,
                    FfiAlign::Start => LayoutAlign::Start,
                    FfiAlign::Center => LayoutAlign::Center,
                    FfiAlign::End => LayoutAlign::End,
                }),
                justify: None,
                align_self: None,
            },
            FfiModifierOp::JustifyContent { justify } => ModifierOp::Align {
                items: None,
                justify: Some(match justify {
                    FfiJustify::Start => LayoutJustify::Start,
                    FfiJustify::Center => LayoutJustify::Center,
                    FfiJustify::End => LayoutJustify::End,
                    FfiJustify::SpaceBetween => LayoutJustify::SpaceBetween,
                    FfiJustify::SpaceAround => LayoutJustify::SpaceAround,
                }),
                align_self: None,
            },
            FfiModifierOp::Scroll { axis, offset } => ModifierOp::Scroll {
                axis: (*axis).into(),
                offset: *offset,
            },
            FfiModifierOp::ZIndex { value } => ModifierOp::ZIndex(*value),
            FfiModifierOp::Background { color } => ModifierOp::Background((*color).into()),
            FfiModifierOp::Foreground { color } => ModifierOp::Foreground((*color).into()),
            FfiModifierOp::Surface { role } => ModifierOp::Surface((*role).into()),
            FfiModifierOp::Border { width, color } => ModifierOp::Border(BorderSpec {
                width: *width,
                color: (*color).into(),
            }),
            FfiModifierOp::CornerRadius { spec } => ModifierOp::CornerRadius((*spec).into()),
            FfiModifierOp::Opacity { value } => ModifierOp::Opacity(*value),
            FfiModifierOp::Clip { shape } => ModifierOp::Clip((*shape).into()),
            FfiModifierOp::WhenState { state, ops } => {
                if when_state_depth >= MAX_WHEN_STATE_DEPTH {
                    return Err(FormaFfiError::InvalidInput {
                        message: format!(
                            "WhenState nesting depth exceeds MAX_WHEN_STATE_DEPTH ({MAX_WHEN_STATE_DEPTH})"
                        ),
                    });
                }
                ModifierOp::WhenState {
                    state: (*state).into(),
                    ops: convert_modifier_ops(ops, when_state_depth + 1)?,
                }
            }
            FfiModifierOp::Command { command_id } => ModifierOp::Command(CommandId(*command_id)),
            FfiModifierOp::BindCallback { event, callback_id } => ModifierOp::BindCallback {
                event: (*event).into(),
                id: CallbackId(*callback_id),
            },
            FfiModifierOp::Drag {
                axis,
                threshold_dp,
                command_id,
                callback_id,
            } => ModifierOp::Drag {
                axis: (*axis).into(),
                threshold_dp: *threshold_dp,
                command: command_id.map(CommandId),
                callback: callback_id.map(CallbackId),
            },
            FfiModifierOp::Shortcut {
                primary,
                shift,
                alt,
                key,
                command_id,
            } => ModifierOp::Shortcut {
                chord: KeyChord {
                    primary: *primary,
                    shift: *shift,
                    alt: *alt,
                    key: (*key).into(),
                },
                command: CommandId(*command_id),
            },
            FfiModifierOp::ActionIntent { intent } => ModifierOp::ActionIntent((*intent).into()),
            FfiModifierOp::AgentAction {
                name,
                description,
                risk,
            } => ModifierOp::AgentAction {
                name: name.clone(),
                description: description.clone(),
                risk: (*risk).into(),
            },
            FfiModifierOp::Cursor { kind } => ModifierOp::Cursor((*kind).into()),
            FfiModifierOp::HitSlop { insets } => ModifierOp::HitSlop(convert_insets(*insets)),
            FfiModifierOp::AxRole { role } => ModifierOp::AxRole((*role).into()),
            FfiModifierOp::AxName { name } => ModifierOp::AxName(name.clone()),
            FfiModifierOp::AxStates {
                set_bits,
                clear_bits,
            } => ModifierOp::AxStates {
                set: decode_ax_states(*set_bits)?,
                clear: decode_ax_states(*clear_bits)?,
            },
            FfiModifierOp::AxLive { region } => ModifierOp::AxLive((*region).into()),
            FfiModifierOp::FocusOrder { order } => ModifierOp::FocusOrder(*order),
            FfiModifierOp::Focusable { focusable } => ModifierOp::Focusable(*focusable),
            FfiModifierOp::FocusTrap { enabled } => ModifierOp::FocusTrap(*enabled),
        };
        out.push(converted);
    }
    Ok(out)
}

fn build_node_v2_ops(node: &FfiViewNodeV2) -> Result<Vec<ModifierOp>, FormaFfiError> {
    let set_states = decode_ax_states(node.ax_states)?;
    let clear_states = decode_ax_states(ALL_AX_STATES_MASK & !node.ax_states)?;
    let converted_mods = convert_modifier_ops(&node.modifiers, 0)?;
    let has_mod_role = converted_mods
        .iter()
        .any(|op| matches!(op, ModifierOp::AxRole(_)));
    let has_mod_name = converted_mods
        .iter()
        .any(|op| matches!(op, ModifierOp::AxName(_)));

    let mut ops = Vec::with_capacity(converted_mods.len() + 3);
    if node.role.is_some() || !has_mod_role {
        let role = node
            .role
            .map_or_else(|| default_role_for_kind_v2(node.kind), Into::into);
        ops.push(ModifierOp::AxRole(role));
    }
    if !node.accessible_name.is_empty() || !has_mod_name {
        ops.push(ModifierOp::AxName(node.accessible_name.clone()));
    }
    ops.push(ModifierOp::AxStates {
        set: set_states,
        clear: clear_states,
    });
    ops.extend(converted_mods);
    Ok(ops)
}

fn emit_node_props_v2(
    id: CommandNodeId,
    node: &FfiViewNodeV2,
    cmds: &mut Vec<UiCommandV2>,
) -> Result<(), FormaFfiError> {
    let ops = build_node_v2_ops(node)?;
    cmds.push(UiCommandV2::SetModifiers {
        id,
        mode: ModifierMode::Replace,
        ops,
    });
    if let Some(ref text) = node.text {
        cmds.push(UiCommandV2::SetText {
            id,
            text: text.clone(),
            role_discriminant: node.text_role,
            multiline: node.multiline,
        });
    }
    if let Some(cmd_id) = node.command_id {
        cmds.push(UiCommandV2::BindCommand {
            id,
            command: CommandId(cmd_id),
            event: node.command_event.unwrap_or(FfiCallbackEvent::Click).into(),
        });
    }
    Ok(())
}

fn build_subtree_v2(
    node: &FfiViewNodeV2,
    next_cmd_id: &mut u32,
    cmds: &mut Vec<UiCommandV2>,
    report: &mut FfiTreeDiffReport,
) -> Result<TreeNodeV2Snapshot, FormaFfiError> {
    let id = alloc_cmd_id(next_cmd_id)?;
    cmds.push(UiCommandV2::CreateNode {
        id,
        kind: node.kind.into(),
        key: node.key.clone(),
    });
    report.created = report.created.saturating_add(1);
    emit_node_props_v2(id, node, cmds)?;

    let mut children = Vec::with_capacity(node.children.len());
    for child in &node.children {
        let child_snap = build_subtree_v2(child, next_cmd_id, cmds, report)?;
        cmds.push(UiCommandV2::InsertChild {
            parent: id,
            child: child_snap.cmd_id,
            index: None,
        });
        children.push(child_snap);
    }

    Ok(TreeNodeV2Snapshot {
        cmd_id: id,
        node: node.clone(),
        children,
    })
}

fn all_unique_keys_prev(children: &[TreeNodeV2Snapshot]) -> bool {
    let mut seen = BTreeSet::new();
    for child in children {
        let Some(ref key) = child.node.key else {
            return false;
        };
        if !seen.insert(key.as_str()) {
            return false;
        }
    }
    true
}

fn all_unique_keys_next(children: &[FfiViewNodeV2]) -> bool {
    let mut seen = BTreeSet::new();
    for child in children {
        let Some(ref key) = child.key else {
            return false;
        };
        if !seen.insert(key.as_str()) {
            return false;
        }
    }
    true
}

fn reconcile_node_v2(
    prev: &TreeNodeV2Snapshot,
    next: &FfiViewNodeV2,
    next_cmd_id: &mut u32,
    cmds: &mut Vec<UiCommandV2>,
    report: &mut FfiTreeDiffReport,
) -> Result<TreeNodeV2Snapshot, FormaFfiError> {
    let id = prev.cmd_id;
    let mods_or_ax_changed = prev.node.role != next.role
        || prev.node.accessible_name != next.accessible_name
        || prev.node.ax_states != next.ax_states
        || prev.node.modifiers != next.modifiers;
    let cmd_changed =
        prev.node.command_id != next.command_id || prev.node.command_event != next.command_event;
    let text_changed = prev.node.text != next.text
        || prev.node.text_role != next.text_role
        || prev.node.multiline != next.multiline;

    if mods_or_ax_changed || cmd_changed {
        let ops = build_node_v2_ops(next)?;
        cmds.push(UiCommandV2::SetModifiers {
            id,
            mode: ModifierMode::Replace,
            ops,
        });
        if let Some(cmd_id) = next.command_id {
            cmds.push(UiCommandV2::BindCommand {
                id,
                command: CommandId(cmd_id),
                event: next.command_event.unwrap_or(FfiCallbackEvent::Click).into(),
            });
        }
    }
    if text_changed && (next.text.is_some() || prev.node.text.is_some()) {
        cmds.push(UiCommandV2::SetText {
            id,
            text: next.text.clone().unwrap_or_default(),
            role_discriminant: next.text_role,
            multiline: next.multiline,
        });
    }
    if mods_or_ax_changed || cmd_changed || text_changed {
        report.updated = report.updated.saturating_add(1);
    }

    let children = if all_unique_keys_prev(&prev.children) && all_unique_keys_next(&next.children) {
        reconcile_children_keyed(
            id,
            &prev.children,
            &next.children,
            next_cmd_id,
            cmds,
            report,
        )?
    } else {
        reconcile_children_positional(
            id,
            &prev.children,
            &next.children,
            next_cmd_id,
            cmds,
            report,
        )?
    };

    Ok(TreeNodeV2Snapshot {
        cmd_id: id,
        node: next.clone(),
        children,
    })
}

fn reconcile_children_keyed(
    parent_id: CommandNodeId,
    prev_children: &[TreeNodeV2Snapshot],
    next_children: &[FfiViewNodeV2],
    next_cmd_id: &mut u32,
    cmds: &mut Vec<UiCommandV2>,
    report: &mut FfiTreeDiffReport,
) -> Result<Vec<TreeNodeV2Snapshot>, FormaFfiError> {
    let next_keys: BTreeSet<&str> = next_children
        .iter()
        .filter_map(|c| c.key.as_deref())
        .collect();
    let mut old_by_key: BTreeMap<&str, &TreeNodeV2Snapshot> = BTreeMap::new();
    let mut current_order = Vec::with_capacity(prev_children.len());

    for old_child in prev_children {
        if let Some(ref key) = old_child.node.key {
            if next_keys.contains(key.as_str()) {
                old_by_key.insert(key.as_str(), old_child);
                current_order.push(old_child.cmd_id);
            } else {
                cmds.push(UiCommandV2::RemoveSubtree {
                    id: old_child.cmd_id,
                });
                report.removed = report
                    .removed
                    .saturating_add(count_snapshot_nodes(old_child));
            }
        }
    }

    let mut new_children = Vec::with_capacity(next_children.len());
    for (target_idx, next_child) in next_children.iter().enumerate() {
        let key = next_child.key.as_deref().unwrap_or_default();
        let target_idx_u32 = u32::try_from(target_idx).map_err(|_| FormaFfiError::Internal {
            message: "child index exceeds u32::MAX".into(),
        })?;
        if let Some(old_child) = old_by_key.remove(key) {
            if old_child.node.kind == next_child.kind {
                let child_snap =
                    reconcile_node_v2(old_child, next_child, next_cmd_id, cmds, report)?;
                if let Some(cur_pos) = current_order
                    .iter()
                    .position(|&cid| cid == old_child.cmd_id)
                    && cur_pos != target_idx
                {
                    cmds.push(UiCommandV2::InsertChild {
                        parent: parent_id,
                        child: old_child.cmd_id,
                        index: Some(target_idx_u32),
                    });
                    let moved_id = current_order.remove(cur_pos);
                    current_order.insert(target_idx, moved_id);
                    report.moved = report.moved.saturating_add(1);
                }
                new_children.push(child_snap);
            } else {
                cmds.push(UiCommandV2::RemoveSubtree {
                    id: old_child.cmd_id,
                });
                report.removed = report
                    .removed
                    .saturating_add(count_snapshot_nodes(old_child));
                current_order.retain(|&cid| cid != old_child.cmd_id);
                let child_snap = build_subtree_v2(next_child, next_cmd_id, cmds, report)?;
                cmds.push(UiCommandV2::InsertChild {
                    parent: parent_id,
                    child: child_snap.cmd_id,
                    index: Some(target_idx_u32),
                });
                current_order.insert(target_idx, child_snap.cmd_id);
                new_children.push(child_snap);
            }
        } else {
            let child_snap = build_subtree_v2(next_child, next_cmd_id, cmds, report)?;
            cmds.push(UiCommandV2::InsertChild {
                parent: parent_id,
                child: child_snap.cmd_id,
                index: Some(target_idx_u32),
            });
            current_order.insert(target_idx, child_snap.cmd_id);
            new_children.push(child_snap);
        }
    }

    Ok(new_children)
}

fn reconcile_children_positional(
    parent_id: CommandNodeId,
    prev_children: &[TreeNodeV2Snapshot],
    next_children: &[FfiViewNodeV2],
    next_cmd_id: &mut u32,
    cmds: &mut Vec<UiCommandV2>,
    report: &mut FfiTreeDiffReport,
) -> Result<Vec<TreeNodeV2Snapshot>, FormaFfiError> {
    let common = prev_children.len().min(next_children.len());
    let mut new_children = Vec::with_capacity(next_children.len());

    for idx in 0..common {
        let old_child = &prev_children[idx];
        let next_child = &next_children[idx];
        if old_child.node.kind == next_child.kind {
            new_children.push(reconcile_node_v2(
                old_child,
                next_child,
                next_cmd_id,
                cmds,
                report,
            )?);
        } else {
            cmds.push(UiCommandV2::RemoveSubtree {
                id: old_child.cmd_id,
            });
            report.removed = report
                .removed
                .saturating_add(count_snapshot_nodes(old_child));
            let child_snap = build_subtree_v2(next_child, next_cmd_id, cmds, report)?;
            let idx_u32 = u32::try_from(idx).map_err(|_| FormaFfiError::Internal {
                message: "child index exceeds u32::MAX".into(),
            })?;
            cmds.push(UiCommandV2::InsertChild {
                parent: parent_id,
                child: child_snap.cmd_id,
                index: Some(idx_u32),
            });
            new_children.push(child_snap);
        }
    }

    for next_child in &next_children[common..] {
        let child_snap = build_subtree_v2(next_child, next_cmd_id, cmds, report)?;
        cmds.push(UiCommandV2::InsertChild {
            parent: parent_id,
            child: child_snap.cmd_id,
            index: None,
        });
        new_children.push(child_snap);
    }

    for old_child in &prev_children[common..] {
        cmds.push(UiCommandV2::RemoveSubtree {
            id: old_child.cmd_id,
        });
        report.removed = report
            .removed
            .saturating_add(count_snapshot_nodes(old_child));
    }

    Ok(new_children)
}

#[cfg(test)]
#[allow(clippy::unwrap_used, clippy::expect_used)]
mod tests {
    use std::sync::Weak;

    use super::*;
    use crate::types::{FfiAxRole, FfiSizeSpec};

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
            let tokens_ok = session.resolve_tokens_v2().is_ok();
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

        let button = FfiViewNodeV2 {
            kind: FfiViewNodeKindV2::Button,
            key: Some("btn".into()),
            text: Some("Tap".into()),
            text_role: 3,
            multiline: false,
            role: Some(FfiAxRole::Button),
            accessible_name: "Tap".into(),
            ax_states: 0,
            command_id: None,
            command_event: None,
            modifiers: vec![
                FfiModifierOp::Width {
                    spec: FfiSizeSpec::Fixed { dp: 160.0 },
                },
                FfiModifierOp::Height {
                    spec: FfiSizeSpec::Fixed { dp: 48.0 },
                },
                FfiModifierOp::BindCallback {
                    event: FfiCallbackEvent::Click,
                    callback_id: 7,
                },
            ],
            children: Vec::new(),
        };
        let _ = session.sync_tree(button).unwrap();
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

    struct PanickingListener;

    impl FfiActionListener for PanickingListener {
        fn on_action(&self, _action_name: String) {
            panic!("listener boom");
        }
    }

    #[test]
    fn tick_dispatches_handler_events_even_when_listener_panics() {
        let seen = Arc::new(Mutex::new(Vec::new()));
        struct RecordingCallbackHandler(Arc<Mutex<Vec<u32>>>);
        impl FfiActionHandler for RecordingCallbackHandler {
            fn on_command(&self, _command_id: u64) {}
            fn on_callback(&self, callback_id: u32) {
                self.0.lock().unwrap().push(callback_id);
            }
            fn on_drag(&self, _node_id: u64, _phase: FfiDragPhase, _dx: f32, _dy: f32) {}
            fn on_overlay_closed(&self, _node_id: u64) {}
            fn on_key_shortcut(&self, _command_id: u64) {}
        }

        let dispatch = TickDispatch {
            report: FfiFrameReport {
                frame_index: 1,
                layout_passes: 1,
                damage_rects: Vec::new(),
                fired_actions: vec!["boom".into()],
            },
            listener: Some(Arc::new(PanickingListener)),
            fired: vec!["boom".into()],
            handler: Some(Arc::new(RecordingCallbackHandler(Arc::clone(&seen)))),
            events: vec![UiEventV2::Callback(CallbackId(9))],
        };
        let panic_res = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
            invoke_tick_dispatch(dispatch)
        }));
        assert!(panic_res.is_err());
        assert_eq!(*seen.lock().unwrap(), vec![9]);
    }
}
