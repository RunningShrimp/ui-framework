//! Single-thread Actor session runtime (`FormaSession`) isolating `!Send` engine state (`ADR-019`).

use std::cell::RefCell;
use std::collections::BTreeMap;
use std::rc::Rc;
use std::sync::mpsc::{self, SyncSender};
use std::sync::{Arc, Mutex};
use std::thread::{self, JoinHandle};

use forma_design::dlp::ColorScheme;
use forma_design::{ContrastMode, DlpRegistry, Platform, resolve_tokens_from};
use forma_kernel::{
    AdaptiveEnvironment, AxStates, EventType, InputSource, Key, ListenerId, NodeId, ReactiveGraph,
    Role,
};
use forma_layout::{Point, Size};
use forma_render::{CpuBackend, encode_png};
use forma_runtime::{EngineInput, FrameEngine, UiCommandExecutor, decode_batch};
use forma_rust_dsl::{
    Align, Button, Checkbox, Direction, EdgeInsets, Element, Input, Justify, Mounted, Radio, Text,
    View, bind, mount, sync_mounted, unmount, update,
};
use serde_json::json;

use crate::error::FormaFfiError;
use crate::types::{
    FfiAlign, FfiEdgeInsets, FfiFlexDirection, FfiFrameReport, FfiJustify, FfiPixelBuffer,
    FfiPlatform, FfiPointerPhase, FfiRect, FfiResolvedTokens, FfiThemeMode, FfiViewNode,
    FfiViewNodeKind, pack_node_id, unpack_node_id,
};

/// Host-implemented listener invoked when UI actions fire during `FormaSession::tick`.
#[uniffi::export(with_foreign)]
pub trait FfiActionListener: Send + Sync {
    /// Called once for each fired action name in dispatch order.
    fn on_action(&self, action_name: String);
}

type Reply<T> = SyncSender<Result<T, FormaFfiError>>;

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
    MountViewTree {
        root: Box<FfiViewNode>,
        reply: Reply<u64>,
    },
    ApplyCommandBatch {
        fuic_bytes: Vec<u8>,
        reply: Reply<u64>,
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
        reply: Reply<FfiFrameReport>,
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
    Shutdown,
}

struct ActorState {
    engine: FrameEngine,
    graph: ReactiveGraph,
    registry: DlpRegistry,
    platform: Platform,
    theme_mode: FfiThemeMode,
    active_dlp_id: String,
    mounted: Option<Mounted>,
    mounted_root_kind: Option<FfiViewNodeKind>,
    cmd_executor: UiCommandExecutor,
    root: Option<NodeId>,
    action_nodes: BTreeMap<String, NodeId>,
    bound_listeners: Vec<ListenerId>,
    action_listener: Option<Arc<dyn FfiActionListener>>,
    fired_actions: Rc<RefCell<Vec<String>>>,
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
            mounted: None,
            mounted_root_kind: None,
            cmd_executor: UiCommandExecutor::new(),
            root: None,
            action_nodes: BTreeMap::new(),
            bound_listeners: Vec::new(),
            action_listener: None,
            fired_actions: Rc::new(RefCell::new(Vec::new())),
            pending_inputs: Vec::new(),
            last_pointer: Point { x: 0.0, y: 0.0 },
        };
        state.apply_environment_and_tokens()?;
        Ok(state)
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
            SessionCmd::MountViewTree { root, reply } => {
                let res = self.mount_view_tree(&root);
                let _ = reply.send(res);
            }
            SessionCmd::ApplyCommandBatch { fuic_bytes, reply } => {
                let res = self.apply_command_batch(&fuic_bytes);
                let _ = reply.send(res);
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
            SessionCmd::Shutdown => return false,
        }
        true
    }

    fn mount_view_tree(&mut self, root: &FfiViewNode) -> Result<u64, FormaFfiError> {
        let view = convert_view_node(root)?;
        for lid in self.bound_listeners.drain(..) {
            self.engine.remove_listener(lid);
        }
        let style = self.registry.resolve_style(&self.active_dlp_id)?;
        let (color_scheme, tier) = match self.theme_mode {
            FfiThemeMode::Dark => (ColorScheme::Dark, forma_design::MaterialTier::Full),
            FfiThemeMode::Light => (ColorScheme::Light, forma_design::MaterialTier::Full),
            FfiThemeMode::HighContrast => {
                (ColorScheme::Light, forma_design::MaterialTier::HighContrast)
            }
        };
        let resolved = resolve_tokens_from(&style.tokens_for(color_scheme), tier);
        self.engine.set_resolved_tokens(resolved);
        let focus = style.focus_style();
        self.engine
            .set_focus_ring_spec(forma_kernel::FocusRingSpec {
                kind: focus.kind,
                width: f32::from(focus.width),
                offset: f32::from(focus.offset),
                color: focus.color,
            });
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
        Ok(pack_node_id(root_id))
    }

    fn apply_command_batch(&mut self, fuic_bytes: &[u8]) -> Result<u64, FormaFfiError> {
        let commands = decode_batch(fuic_bytes)?;
        self.cmd_executor
            .execute_batch(&mut self.engine, commands)?;
        if let Some(root) = self.cmd_executor.root() {
            self.root = Some(root);
            Ok(pack_node_id(root))
        } else {
            Ok(0)
        }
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

    fn tick(&mut self) -> Result<FfiFrameReport, FormaFfiError> {
        let Some(root) = self.root else {
            return Err(FormaFfiError::InvalidInput {
                message: "no view tree or FUIC root mounted".into(),
            });
        };
        let inputs = std::mem::take(&mut self.pending_inputs);
        let report = self.engine.tick_with_inputs(&self.graph, root, &inputs)?;
        let mut fired = std::mem::take(&mut *self.fired_actions.borrow_mut());
        for action_id in self.cmd_executor.drain_fired_actions() {
            fired.push(format!("action:{}", action_id.0));
        }
        if let Some(ref listener) = self.action_listener {
            for name in &fired {
                listener.on_action(name.clone());
            }
        }
        Ok(FfiFrameReport {
            frame_index: report.frame,
            layout_passes: report.layout_passes,
            damage_rects: report.damage.into_iter().map(FfiRect::from).collect(),
            fired_actions: fired,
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

    /// Compile and mount a declarative [`FfiViewNode`] tree in a single call.
    pub fn mount_view_tree(&self, root: FfiViewNode) -> Result<u64, FormaFfiError> {
        self.call(|reply| SessionCmd::MountViewTree {
            root: Box::new(root),
            reply,
        })
    }

    /// Decode and apply a binary `FUIC` v1 command batch in a single call.
    pub fn apply_command_batch(&self, fuic_bytes: Vec<u8>) -> Result<u64, FormaFfiError> {
        self.call(|reply| SessionCmd::ApplyCommandBatch { fuic_bytes, reply })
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
        self.call(|reply| SessionCmd::Tick { reply })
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

    /// Register or clear a foreign push callback listener invoked for every fired action.
    pub fn set_action_listener(
        &self,
        listener: Option<Arc<dyn FfiActionListener>>,
    ) -> Result<(), FormaFfiError> {
        self.call(|reply| SessionCmd::SetActionListener { listener, reply })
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
