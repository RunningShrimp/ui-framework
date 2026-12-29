//! Single-thread Actor session runtime (`FormaSession`) isolating `!Send` engine state (`ADR-019`).

use std::sync::mpsc::{self, SyncSender};
use std::sync::{Arc, Mutex};
use std::thread::{self, JoinHandle};

use forma_design::{ColorScheme, ContrastMode, Platform, Theme};
use forma_kernel::{
    AdaptiveEnvironment, AxStates, CommandId, DirtyFlags, EventType, InputSource, KeyModifiers,
    NodeId, ReactiveGraph, Role,
};
use forma_layout::{Point, Size};
use forma_render::{CpuBackend, encode_png};
use forma_runtime::{
    EngineInput, FrameEngine, UiCommandExecutor, UiEvent, decode_batch, encode_events,
};
use serde_json::json;

use crate::error::FormaFfiError;
use crate::types::{
    FfiDragPhase, FfiFrameReport, FfiKey, FfiModifiers, FfiPixelBuffer, FfiPlatform,
    FfiPointerPhase, FfiRect, FfiResolvedTokens, FfiThemeMode, pack_node_id, unpack_node_id,
};

/// Host-implemented handler invoked for `FUIC` / `FUEV` events during `FormaSession::tick`.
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

type Reply<T> = SyncSender<Result<T, FormaFfiError>>;

/// Maximum buffered `FUEV` events kept when no `FfiActionHandler` is attached.
const MAX_PENDING_EVENTS: usize = 4096;
/// Maximum live `FUIC` nodes permitted in a single `FormaSession`.
const MAX_SESSION_NODES: usize = 16_384;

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
    HitTest {
        x: f32,
        y: f32,
        reply: Reply<Option<u64>>,
    },
    NodeWorldRect {
        node_id: u64,
        reply: Reply<Option<FfiRect>>,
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
    theme_mode: FfiThemeMode,
    theme: Arc<Theme>,
    cmd_executor: UiCommandExecutor,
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
            theme_mode: FfiThemeMode::Light,
            theme,
            cmd_executor: UiCommandExecutor::with_max_nodes(MAX_SESSION_NODES),
            root: None,
            action_handler: None,
            pending_events: Vec::new(),
            pending_inputs: Vec::new(),
            last_pointer: Point { x: 0.0, y: 0.0 },
        };
        state.apply_theme(Arc::clone(&state.theme))?;
        Ok(state)
    }

    fn theme_params(&self) -> (ColorScheme, ContrastMode) {
        match self.theme_mode {
            FfiThemeMode::Light => (ColorScheme::Light, ContrastMode::Standard),
            FfiThemeMode::Dark => (ColorScheme::Dark, ContrastMode::Standard),
            FfiThemeMode::HighContrast => (ColorScheme::Light, ContrastMode::High),
        }
    }

    fn apply_theme(&mut self, theme: Arc<Theme>) -> Result<(), FormaFfiError> {
        let (color_scheme, contrast_mode) = self.theme_params();
        let env = AdaptiveEnvironment {
            platform: platform_slug(self.platform).to_owned(),
            dlp: theme.id.clone(),
            color_scheme,
            contrast_mode,
            ..AdaptiveEnvironment::default()
        };
        self.engine.set_adaptive_environment(env)?;
        self.engine.set_theme(Arc::clone(&theme));
        self.theme = theme;
        Ok(())
    }

    fn rebuild_platform_theme(&mut self) -> Result<(), FormaFfiError> {
        let (color_scheme, contrast_mode) = self.theme_params();
        let theme = Arc::new(Theme::for_platform(
            self.platform,
            color_scheme,
            contrast_mode,
        ));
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
                self.theme_mode = mode;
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
            SessionCmd::SetActionHandler { handler, reply } => {
                self.action_handler = handler;
                let _ = reply.send(Ok(()));
            }
            SessionCmd::Shutdown => return false,
        }
        true
    }

    fn apply_fuic(&mut self, bytes: &[u8]) -> Result<u64, FormaFfiError> {
        let cmds = decode_batch(bytes)?;
        let root_cmd_id = self.cmd_executor.apply_batch(&mut self.engine, &cmds)?;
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

    fn resolve_event(&self, event: &UiEvent) -> ResolvedTickEvent {
        let resolve_node = |cmd_id| {
            self.cmd_executor
                .node_id(cmd_id)
                .map_or(u64::from(cmd_id.0), pack_node_id)
        };
        match event {
            UiEvent::Command(id) => ResolvedTickEvent::Command(id.0),
            UiEvent::Callback(id) => ResolvedTickEvent::Callback(id.0),
            UiEvent::Drag {
                node,
                phase,
                dx,
                dy,
            } => ResolvedTickEvent::Drag {
                node_id: resolve_node(*node),
                phase: *phase,
                dx: *dx,
                dy: *dy,
            },
            UiEvent::OverlayClosed(node) => ResolvedTickEvent::OverlayClosed(resolve_node(*node)),
            UiEvent::KeyShortcut(id) => ResolvedTickEvent::KeyShortcut(id.0),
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
            raw.iter().map(|ev| self.resolve_event(ev)).collect()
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

    /// Switch light, dark, or high-contrast theme mode.
    pub fn set_theme(&self, mode: FfiThemeMode) -> Result<(), FormaFfiError> {
        self.call(|reply| SessionCmd::SetTheme { mode, reply })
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
    pub fn apply_fuic(&self, bytes: Vec<u8>) -> Result<u64, FormaFfiError> {
        self.call(|reply| SessionCmd::ApplyFuic { bytes, reply })
    }

    /// Atomically drain pending `FUEV` events buffered when no [`FfiActionHandler`] is set.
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

    /// Hit-test the scrolled geometry index at `(x, y)`.
    pub fn hit_test(&self, x: f32, y: f32) -> Result<Option<u64>, FormaFfiError> {
        self.call(|reply| SessionCmd::HitTest { x, y, reply })
    }

    /// Query the world-space rectangle for a packed `node_id`.
    pub fn node_world_rect(&self, node_id: u64) -> Result<Option<FfiRect>, FormaFfiError> {
        self.call(|reply| SessionCmd::NodeWorldRect { node_id, reply })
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
    use forma_runtime::ir_schema::{CommandNodeId, NodeKind};
    use forma_runtime::{
        CallbackEvent, CallbackId, ModifierMode, ModifierOp, SizeSpec, UiCommand, encode_batch,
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
            ResolvedTickEvent::Drag { node_id, .. } if node_id == packed_root
        ));
        let overlay_resolved = state.resolve_event(&UiEvent::OverlayClosed(CommandNodeId(1)));
        assert!(matches!(
            overlay_resolved,
            ResolvedTickEvent::OverlayClosed(node_id) if node_id == packed_root
        ));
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
}
