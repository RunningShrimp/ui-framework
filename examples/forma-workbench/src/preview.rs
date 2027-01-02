//! Persistent isolated preview viewport hosting a live `FrameEngine` and `TsRuntime` (`SPEC-04-R3.2`).

use std::cell::RefCell;
use std::rc::Rc;
use std::sync::Arc;
use std::sync::atomic::{AtomicU64, Ordering};

#[cfg(feature = "full-showcase")]
use forma_design::TabsState;
#[cfg(feature = "full-showcase")]
use forma_design::dlp::ButtonOrder;
use forma_design::primitives::TriggerIntent;
#[cfg(feature = "full-showcase")]
use forma_design::schema::{FieldSchema, FormSchema};
use forma_design::{ControlKind, ControlVisualState, Theme};
#[cfg(feature = "full-showcase")]
use forma_kernel::ActionIntent;
#[cfg(any(not(target_arch = "wasm32"), feature = "full-showcase"))]
use forma_kernel::contrast_ratio;
use forma_kernel::{
    AdaptiveEnvironment, ColorRole, EventType, FormaError, InputSource, Key, ListenerId,
    PixelBuffer, ReactiveGraph, Rect, ResolvedTokenSet, Role,
};
use forma_layout::{Point, Size};
use forma_render::CpuBackend;
use forma_runtime::{CustomPaint, EngineInput, FrameEngine};
#[cfg(feature = "ts")]
use forma_runtime_ts::TsRuntime;
#[cfg(feature = "full-showcase")]
use forma_rust_dsl::context::ViewContext;
#[cfg(feature = "full-showcase")]
use forma_rust_dsl::form::FormController;
use forma_rust_dsl::mount::{Mounted, bind, mount, sync_semantics, unmount, update};
#[cfg(feature = "full-showcase")]
use forma_rust_dsl::primitives::CollectionView;
use forma_rust_dsl::primitives::Toggle;
use forma_rust_dsl::view::{Align, Button, Checkbox, Element, Input, Justify, Radio, Text, View};
#[cfg(feature = "full-showcase")]
use forma_rust_dsl::widgets::{
    Accordion, AlertBanner, AutoForm, Badge, BadgeTone, Card, Chip, DataTable, Divider,
    ModalDialog, ProgressBar, SegmentedControl, Select, Tabs, TreeNode, TreeView,
};
use forma_rust_dsl::widgets::{SearchInput, Slider};
#[cfg(feature = "json-export")]
use serde_json::Value;
#[cfg(any(feature = "json-export", feature = "ts"))]
use serde_json::json;

use crate::addons::{AddonState, BrandMode, ThemeMode, platform_slug};
#[cfg(feature = "full-showcase")]
use crate::addons::{SUNSET_DTCG_JSON, load_sunset_dtcg_pack};
use crate::catalog::{FrontendKind, UseCaseEntry};
use crate::knobs::{KnobState, KnobValue};

static NEXT_INSTANCE_ID: AtomicU64 = AtomicU64::new(1);

/// Live preview overlay rectangle exported from the preview engine.
#[derive(Clone, Debug)]
pub struct OverlayEntry {
    /// Preview-local layout rectangle.
    pub rect: Rect,
    /// Accessible role label.
    pub role: String,
    /// Accessible name.
    pub name: String,
    /// Whether this node is interactive.
    pub interactive: bool,
    /// Whether this node currently holds focus.
    pub focused: bool,
    /// 1-based focus traversal index when interactive.
    pub focus_index: usize,
}

/// Persistent preview viewport whose `instance_id` and `FrameEngine` stay alive across
/// knob edits, theme switches, brand switches, text scaling, and RTL toggles (`SPEC-04-AC6`).
pub struct PreviewViewport {
    instance_id: u64,
    graph: ReactiveGraph,
    engine: FrameEngine,
    mounted: Option<Mounted>,
    story_listeners: Vec<ListenerId>,
    pending_actions: Rc<RefCell<Vec<String>>>,
    #[cfg(feature = "ts")]
    ts_runtime: Option<TsRuntime>,
    env: AdaptiveEnvironment,
    theme: Arc<Theme>,
    resolved_tokens: ResolvedTokenSet,
    active_case: UseCaseEntry,
    knobs: KnobState,
    addons: AddonState,
    width: u32,
    height: u32,
    raw_frame: PixelBuffer,
    last_frame: PixelBuffer,
    action_log: Vec<String>,
    interactive_clicks: u64,
    ts_clicks: u64,
}

impl PreviewViewport {
    /// Create a persistent live preview viewport for the given initial story.
    ///
    /// # Errors
    /// Returns [`FormaError`] if mounting, ticking, or initial rasterization fails.
    pub fn new(entry: UseCaseEntry, addons: AddonState) -> Result<Self, FormaError> {
        let (width, height) = addons.device.dimensions();
        let instance_id = NEXT_INSTANCE_ID.fetch_add(1, Ordering::Relaxed);
        let (env, theme, _) = addons.apply_all();
        let theme = Arc::new(theme);
        let resolved_tokens = theme.resolved_tokens();
        let mut engine = FrameEngine::new(Size {
            width: width as f32,
            height: height as f32,
        });
        engine.set_backend(Box::new(CpuBackend::new(width as u16, height as u16)));
        engine.set_adaptive_environment(env.clone())?;
        engine.set_theme(Arc::clone(&theme));
        let knobs = KnobState::from_specs(&entry.knobs);

        let mut viewport = Self {
            instance_id,
            graph: ReactiveGraph::new(),
            engine,
            mounted: None,
            story_listeners: Vec::new(),
            pending_actions: Rc::new(RefCell::new(Vec::new())),
            #[cfg(feature = "ts")]
            ts_runtime: None,
            env,
            theme,
            resolved_tokens,
            active_case: entry,
            knobs,
            addons,
            width,
            height,
            raw_frame: PixelBuffer {
                width,
                height,
                rgba: vec![0; (width * height * 4) as usize],
            },
            last_frame: PixelBuffer {
                width,
                height,
                rgba: vec![0; (width * height * 4) as usize],
            },
            action_log: Vec::new(),
            interactive_clicks: 0,
            ts_clicks: 0,
        };
        viewport.mount_active_case()?;
        viewport.render()?;
        Ok(viewport)
    }

    /// Stable instance identifier — must remain unchanged across live knob/addon updates.
    #[must_use]
    pub const fn instance_id(&self) -> u64 {
        self.instance_id
    }

    /// Active story metadata.
    #[must_use]
    pub fn active_case(&self) -> &UseCaseEntry {
        &self.active_case
    }

    /// Current knob values.
    #[must_use]
    pub fn knobs(&self) -> &KnobState {
        &self.knobs
    }

    /// Current addon state.
    #[must_use]
    pub fn addons(&self) -> AddonState {
        self.addons
    }

    /// Active composed [`Theme`] snapshot after ergonomic guards.
    #[must_use]
    pub fn theme(&self) -> &Theme {
        &self.theme
    }

    /// Cheap shared handle to the active [`Theme`].
    #[must_use]
    pub fn theme_arc(&self) -> Arc<Theme> {
        Arc::clone(&self.theme)
    }

    /// Cached 13-role resolved token set derived from [`Self::theme`].
    #[must_use]
    pub const fn resolved_tokens(&self) -> &ResolvedTokenSet {
        &self.resolved_tokens
    }

    /// Effective adaptive environment.
    #[must_use]
    pub fn env(&self) -> AdaptiveEnvironment {
        self.env.clone()
    }

    /// Active preview dimensions `(width, height)`.
    #[must_use]
    pub const fn dimensions(&self) -> (u32, u32) {
        (self.width, self.height)
    }

    /// Latest rendered RGBA8 frame (including non-mutating post-frame `EI-01..08` overlays).
    #[must_use]
    pub fn pixel_buffer(&self) -> &PixelBuffer {
        &self.last_frame
    }

    /// Underlying untouched scene readback frame before post-frame `EI-01..08` overlays.
    #[must_use]
    pub fn raw_pixel_buffer(&self) -> &PixelBuffer {
        &self.raw_frame
    }

    /// Recorded interactive action log entries.
    #[must_use]
    pub fn action_log(&self) -> &[String] {
        &self.action_log
    }

    /// Count of recorded interactive clicks on Rust preview widgets.
    #[must_use]
    pub const fn interactive_clicks(&self) -> u64 {
        self.interactive_clicks
    }

    /// Count of recorded interactive triggers on TS preview widgets.
    #[must_use]
    pub const fn ts_clicks(&self) -> u64 {
        self.ts_clicks
    }

    /// Forward dynamically loaded font bytes to the isolated preview engine.
    pub(crate) fn register_font_data(&mut self, data: Vec<u8>) {
        self.engine.register_font_data(data);
    }

    /// Switch the active story while keeping `self.instance_id` and `self.engine` alive.
    ///
    /// # Errors
    /// Returns [`FormaError`] if mounting or rendering the new story fails.
    pub fn load_case(&mut self, entry: UseCaseEntry) -> Result<(), FormaError> {
        self.active_case = entry;
        self.knobs = KnobState::from_specs(&self.active_case.knobs);
        self.action_log.push(format!(
            "case:{} ({})",
            self.active_case.id,
            self.active_case.frontend.badge()
        ));
        self.mount_active_case()?;
        self.render()
    }

    /// Update a single knob in place without destroying the preview instance.
    ///
    /// # Errors
    /// Returns [`FormaError`] if the update or render fails.
    pub fn set_knob(&mut self, name: &str, value: KnobValue) -> Result<(), FormaError> {
        self.action_log
            .push(format!("knob:{name}={}", value.display_value()));
        self.knobs.set(name.to_owned(), value);
        self.sync_live_view()?;
        self.render()
    }

    /// Apply encoded knob values (used by `RouterState` restore).
    ///
    /// # Errors
    /// Returns [`FormaError`] if decoding or syncing fails.
    pub fn apply_encoded_knobs(&mut self, encoded: &[(String, String)]) -> Result<(), FormaError> {
        for (name, raw) in encoded {
            if let Some(existing) = self.knobs.get(name).cloned() {
                let mut updated = existing;
                updated.decode_into(raw)?;
                self.knobs.set(name.clone(), updated);
            }
        }
        self.sync_live_view()?;
        self.render()
    }

    /// Update addons live without destroying the preview instance (`SPEC-04-AC6`).
    ///
    /// # Errors
    /// Returns [`FormaError`] if applying environment/style/resize or rendering fails.
    pub fn apply_addons(&mut self, addons: AddonState) -> Result<(), FormaError> {
        let prev = self.addons;
        self.addons = addons;
        let (env, theme, _) = addons.apply_all();
        self.env = env;
        self.theme = Arc::new(theme);
        self.resolved_tokens = self.theme.resolved_tokens();

        let (new_w, new_h) = addons.device.dimensions();
        if new_w != self.width || new_h != self.height {
            self.width = new_w;
            self.height = new_h;
            self.engine.set_viewport(Size {
                width: new_w as f32,
                height: new_h as f32,
            })?;
            self.engine
                .set_backend(Box::new(CpuBackend::new(new_w as u16, new_h as u16)));
            #[cfg(feature = "ts")]
            if let Some(ts) = self.ts_runtime.as_mut() {
                let mut ts_eng = ts.engine_mut();
                ts_eng.set_viewport(Size {
                    width: new_w as f32,
                    height: new_h as f32,
                })?;
                ts_eng.set_backend(Box::new(CpuBackend::new(new_w as u16, new_h as u16)));
            }
        }

        self.engine.set_adaptive_environment(self.env.clone())?;
        self.engine.set_theme(Arc::clone(&self.theme));

        #[cfg(feature = "ts")]
        if let Some(ts) = self.ts_runtime.as_mut() {
            let mut ts_eng = ts.engine_mut();
            ts_eng.set_adaptive_environment(self.env.clone())?;
            ts_eng.set_theme(Arc::clone(&self.theme));
        }

        if prev.platform != addons.platform {
            self.action_log
                .push(format!("addon:platform={}", platform_slug(addons.platform)));
        }
        if prev.theme != addons.theme {
            self.action_log
                .push(format!("addon:theme={}", addons.theme.slug()));
        }
        if prev.brand != addons.brand {
            self.action_log
                .push(format!("addon:brand={}", addons.brand.slug()));
        }
        if prev.locale != addons.locale {
            self.action_log
                .push(format!("addon:locale={}", addons.locale.tag()));
        }
        if (prev.text_scale - addons.text_scale).abs() > 0.001 {
            self.action_log.push(format!(
                "addon:text_scale={:.0}%",
                addons.text_scale * 100.0
            ));
        }

        self.sync_live_view()?;
        self.render()
    }

    /// Resize the preview viewport live without altering `instance_id` or `addons.device`.
    ///
    /// # Errors
    /// Returns [`FormaError`] if resizing or re-rendering fails.
    pub fn set_viewport_size(&mut self, width: u32, height: u32) -> Result<(), FormaError> {
        let w = width.clamp(240, 1920);
        let h = height.clamp(200, 1920);
        if w == self.width && h == self.height {
            return Ok(());
        }
        self.width = w;
        self.height = h;
        self.engine.set_viewport(Size {
            width: w as f32,
            height: h as f32,
        })?;
        self.engine
            .set_backend(Box::new(CpuBackend::new(w as u16, h as u16)));
        #[cfg(feature = "ts")]
        if let Some(ts) = self.ts_runtime.as_mut() {
            let mut ts_eng = ts.engine_mut();
            ts_eng.set_viewport(Size {
                width: w as f32,
                height: h as f32,
            })?;
            ts_eng.set_backend(Box::new(CpuBackend::new(w as u16, h as u16)));
        }
        self.sync_live_view()?;
        self.render()
    }

    /// Return the preview-local center `(x, y)` of a mounted story action button/control.
    #[must_use]
    pub fn action_center(&self, action_name: &str) -> Option<(f32, f32)> {
        let mounted = self.mounted.as_ref()?;
        let act = mounted.actions.iter().find(|a| a.name == action_name)?;
        let rect = self.engine.world_rect(act.node)?;
        Some((rect.x + rect.width * 0.5, rect.y + rect.height * 0.5))
    }

    /// Forward a pointer click into the live preview canvas (`x`, `y` in preview logical dp).
    ///
    /// # Errors
    /// Returns [`FormaError`] if ticking or rendering fails.
    pub fn click(&mut self, x: f32, y: f32) -> Result<(), FormaError> {
        let down = EngineInput {
            event_type: EventType::PointerDown,
            source: InputSource::Human,
            at: Point { x, y },
            delta: 0.0,
            key: None,
            shift: false,
        };
        let up = EngineInput {
            event_type: EventType::PointerUp,
            ..down
        };
        match self.active_case.frontend {
            FrontendKind::Rust => {
                self.pending_actions.borrow_mut().clear();
                if let Some(root) = self.mounted.as_ref().map(|m| m.root) {
                    let _ = self
                        .engine
                        .tick_with_inputs(&self.graph, root, &[down, up])?;
                }
                let actions: Vec<String> = self.pending_actions.borrow_mut().drain(..).collect();
                let handled = self.apply_story_actions(&actions);
                self.interactive_clicks += 1;
                if !handled {
                    self.apply_rust_story_click()?;
                }
                self.action_log.push(format!(
                    "click:rust({x:.0},{y:.0}) case={} count={}",
                    self.active_case.id, self.interactive_clicks
                ));
                self.sync_live_view()?;
            }
            FrontendKind::TypeScript => {
                #[cfg(feature = "ts")]
                {
                    if let Some(ts) = self.ts_runtime.as_ref() {
                        let _ = ts.tick_with_inputs(&[down, up])?;
                        let _ = ts.dispatch_actions()?;
                        match self.active_case.id.as_str() {
                            "ts-counter" => {
                                ts.eval("if (globalThis.__wb_bump) globalThis.__wb_bump();")?;
                            }
                            "ts-selection-card" => {
                                ts.eval("if (globalThis.__wb_toggle) globalThis.__wb_toggle();")?;
                            }
                            "ts-agent-approval" => {
                                ts.eval("if (globalThis.__wb_approve) globalThis.__wb_approve();")?;
                            }
                            _ => {}
                        }
                    }
                    self.ts_clicks += 1;
                    self.action_log.push(format!(
                        "click:ts({x:.0},{y:.0}) case={} count={}",
                        self.active_case.id, self.ts_clicks
                    ));
                }
                #[cfg(not(feature = "ts"))]
                {
                    self.action_log.push(format!(
                        "click:ts-disabled({x:.0},{y:.0}) case={}",
                        self.active_case.id
                    ));
                }
            }
        }
        self.render()
    }

    /// Forward a key event into the live preview engine.
    ///
    /// # Errors
    /// Returns [`FormaError`] if ticking or rendering fails.
    pub fn key_down(&mut self, key: Key, shift: bool) -> Result<(), FormaError> {
        let input = EngineInput {
            event_type: EventType::KeyDown,
            source: InputSource::Human,
            at: Point { x: 0.0, y: 0.0 },
            delta: 0.0,
            key: Some(key),
            shift,
        };
        match self.active_case.frontend {
            FrontendKind::Rust => {
                if let Some(root) = self.mounted.as_ref().map(|m| m.root) {
                    let _ = self.engine.tick_with_inputs(&self.graph, root, &[input])?;
                }
                if key == Key::Enter || key == Key::Space {
                    self.interactive_clicks += 1;
                    self.apply_rust_story_click()?;
                    self.sync_live_view()?;
                }
            }
            FrontendKind::TypeScript => {
                #[cfg(feature = "ts")]
                if let Some(ts) = self.ts_runtime.as_ref() {
                    let _ = ts.tick_with_inputs(&[input])?;
                    if key == Key::Enter || key == Key::Space {
                        match self.active_case.id.as_str() {
                            "ts-counter" => {
                                ts.eval("if (globalThis.__wb_bump) globalThis.__wb_bump();")?;
                            }
                            "ts-selection-card" => {
                                ts.eval("if (globalThis.__wb_toggle) globalThis.__wb_toggle();")?;
                            }
                            "ts-agent-approval" => {
                                ts.eval("if (globalThis.__wb_approve) globalThis.__wb_approve();")?;
                            }
                            _ => {}
                        }
                        self.ts_clicks += 1;
                    }
                }
                #[cfg(not(feature = "ts"))]
                let _ = input;
            }
        }
        self.action_log.push(format!("key:{key:?} shift={shift}"));
        self.render()
    }

    /// Forward a scroll wheel event into the live preview engine.
    ///
    /// # Errors
    /// Returns [`FormaError`] if ticking or rendering fails.
    pub fn wheel(&mut self, delta: f32) -> Result<(), FormaError> {
        #[cfg(feature = "full-showcase")]
        if self.active_case.id == "collection-view-10k" {
            let cur = self.knobs.number_or("scroll_px", 0.0);
            let next = (cur + f64::from(delta)).clamp(0.0, 2400.0);
            self.knobs.set(
                "scroll_px",
                KnobValue::Slider {
                    value: next,
                    min: 0.0,
                    max: 2400.0,
                    step: 40.0,
                },
            );
            self.sync_live_view()?;
            self.action_log.push(format!("wheel:{delta:.1}"));
            return self.render();
        }
        if let Some(root) = self.mounted.as_ref().map(|m| m.root) {
            let input = EngineInput {
                event_type: EventType::Wheel,
                source: InputSource::Human,
                at: Point {
                    x: self.width as f32 * 0.5,
                    y: self.height as f32 * 0.5,
                },
                delta,
                key: None,
                shift: false,
            };
            let _ = self.engine.tick_with_inputs(&self.graph, root, &[input])?;
        }
        self.action_log.push(format!("wheel:{delta:.1}"));
        self.render()
    }

    /// Re-render the active preview frame in place without recreating `self.engine`.
    ///
    /// # Errors
    /// Returns [`FormaError`] if ticking or rasterization fails.
    pub fn render(&mut self) -> Result<(), FormaError> {
        let frame = match self.active_case.frontend {
            FrontendKind::Rust => {
                if let Some(root) = self.mounted.as_ref().map(|m| m.root) {
                    let _ = self.engine.tick(&self.graph, root)?;
                }
                self.engine.capture_rgba()?
            }
            FrontendKind::TypeScript => {
                #[cfg(feature = "ts")]
                {
                    if let Some(ts) = self.ts_runtime.as_ref() {
                        ts.render()?
                    } else {
                        self.engine.capture_rgba()?
                    }
                }
                #[cfg(not(feature = "ts"))]
                {
                    if let Some(root) = self.mounted.as_ref().map(|m| m.root) {
                        let _ = self.engine.tick(&self.graph, root)?;
                    }
                    self.engine.capture_rgba()?
                }
            }
        };
        self.raw_frame = frame;
        self.last_frame = self.apply_ei_overlays(&self.raw_frame);
        Ok(())
    }

    #[cfg(not(target_arch = "wasm32"))]
    fn apply_ei_overlays(&self, base: &PixelBuffer) -> PixelBuffer {
        let flags = self.addons.overlay;
        if !(flags.voronoi || flags.apca || flags.ax_tags || flags.focus_order) {
            return base.clone();
        }
        let mut copy = base.clone();
        let entries = self.overlay_entries();
        let hit_rects: Vec<[i32; 4]> = entries
            .iter()
            .filter(|e| e.interactive)
            .map(|e| rect_i32(e.rect))
            .collect();
        if flags.voronoi {
            forma_ax::overlay::paint_voronoi_overlay(&mut copy, &hit_rects, (0, 0));
        }
        if flags.apca {
            let fg = self.resolved_tokens.get(ColorRole::Text);
            let bg = self.resolved_tokens.get(ColorRole::Background);
            let lc = forma_ax::audit::apca_lc(fg, bg);
            let color = apca_overlay_color(lc.abs());
            let label = format!("{}", lc.round() as i32);
            for entry in entries
                .iter()
                .filter(|e| e.role == "Text" || e.role == "Button")
            {
                let [x, y, w, h] = rect_i32(entry.rect);
                forma_ax::overlay::stroke_rect(&mut copy, x, y, w, h, color);
                forma_ax::overlay::draw_tag(&mut copy, x + 1, y + 1, &label);
            }
        }
        if flags.focus_order {
            forma_ax::overlay::paint_focus_order_overlay(&mut copy, &hit_rects, (0, 0));
        }
        if flags.ax_tags {
            let tags: Vec<(String, [i32; 4], bool)> = entries
                .iter()
                .enumerate()
                .map(|(idx, e)| {
                    (
                        format!("@e{}", idx + 1),
                        rect_i32(e.rect),
                        e.name.trim().is_empty(),
                    )
                })
                .collect();
            forma_ax::overlay::paint_ax_tags_overlay(&mut copy, &tags, (0, 0));
        }
        copy
    }

    #[cfg(target_arch = "wasm32")]
    fn apply_ei_overlays(&self, base: &PixelBuffer) -> PixelBuffer {
        base.clone()
    }

    /// Export a deterministic JSON snapshot of the active preview AX tree.
    #[cfg(feature = "json-export")]
    #[must_use]
    pub fn ax_snapshot_json(&self) -> Value {
        let mut nodes: Vec<Value> = Vec::new();
        let collect = |eng: &FrameEngine, out: &mut Vec<Value>| {
            for (id, entry) in eng.ax().entries() {
                let rect = eng.world_rect(id).or(entry.rect).map(|r| {
                    json!([
                        r.x.round() as i32,
                        r.y.round() as i32,
                        r.width.round() as i32,
                        r.height.round() as i32
                    ])
                });
                out.push(json!({
                    "role": format!("{:?}", entry.role),
                    "name": entry.name,
                    "states": format!("{:?}", entry.states),
                    "rect": rect,
                }));
            }
        };
        match self.active_case.frontend {
            FrontendKind::Rust => collect(&self.engine, &mut nodes),
            FrontendKind::TypeScript => {
                #[cfg(feature = "ts")]
                if let Some(ts) = self.ts_runtime.as_ref() {
                    collect(&ts.engine(), &mut nodes);
                }
                #[cfg(not(feature = "ts"))]
                collect(&self.engine, &mut nodes);
            }
        }
        nodes.sort_by_key(|a| a.to_string());
        json!({
            "instance_id": self.instance_id,
            "case_id": self.active_case.id,
            "frontend": self.active_case.frontend.badge(),
            "platform": platform_slug(self.addons.platform),
            "dlp_id": self.addons.platform_dlp_id(),
            "theme": self.addons.theme.slug(),
            "brand": self.addons.brand.slug(),
            "locale": self.addons.locale.tag(),
            "rtl": self.addons.locale.is_rtl(),
            "text_scale": format!("{:.2}", self.addons.text_scale),
            "node_count": nodes.len(),
            "nodes": nodes,
        })
    }

    /// Return current live overlay entries for `InspectorOverlayAddon`.
    #[cfg(any(not(target_arch = "wasm32"), feature = "full-showcase"))]
    #[must_use]
    pub fn overlay_entries(&self) -> Vec<OverlayEntry> {
        let mut out = Vec::new();
        let mut focus_idx = 0usize;
        let collect = |eng: &FrameEngine, out: &mut Vec<OverlayEntry>, focus_idx: &mut usize| {
            let focused = eng.focus();
            for (id, entry) in eng.ax().entries() {
                let Some(rect) = eng.world_rect(id).or(entry.rect) else {
                    continue;
                };
                if rect.width <= 1.0 || rect.height <= 1.0 {
                    continue;
                }
                let interactive = entry.role.is_interactive();
                let idx = if interactive {
                    *focus_idx += 1;
                    *focus_idx
                } else {
                    0
                };
                out.push(OverlayEntry {
                    rect,
                    role: format!("{:?}", entry.role),
                    name: entry.name,
                    interactive,
                    focused: focused == Some(id),
                    focus_index: idx,
                });
            }
        };
        match self.active_case.frontend {
            FrontendKind::Rust => collect(&self.engine, &mut out, &mut focus_idx),
            FrontendKind::TypeScript => {
                #[cfg(feature = "ts")]
                if let Some(ts) = self.ts_runtime.as_ref() {
                    collect(&ts.engine(), &mut out, &mut focus_idx);
                }
                #[cfg(not(feature = "ts"))]
                collect(&self.engine, &mut out, &mut focus_idx);
            }
        }
        out
    }

    /// Export semantic token table values currently applied to the preview, including WCAG ratios.
    #[cfg(any(not(target_arch = "wasm32"), feature = "full-showcase"))]
    #[must_use]
    pub fn token_summary_lines(&self) -> Vec<String> {
        let tokens = &self.resolved_tokens;
        let hex = |c: [u8; 4]| format!("#{:02X}{:02X}{:02X}", c[0], c[1], c[2]);
        let bg = tokens.get(ColorRole::Background);
        let surface = tokens.get(ColorRole::Surface);
        let text = tokens.get(ColorRole::Text);
        let muted = tokens.get(ColorRole::TextMuted);
        let accent = tokens.get(ColorRole::Accent);
        let on_accent = tokens.get(ColorRole::OnAccent);
        let focus = tokens.get(ColorRole::FocusRing);
        vec![
            format!("dlp: {}", self.addons.platform_dlp_id()),
            format!("brand: {}", self.addons.brand.label()),
            format!("bg: {}", hex(bg)),
            format!("surface: {}", hex(surface)),
            format!("accent: {}", hex(accent)),
            format!("text: {}", hex(text)),
            format!("focus: {}", hex(focus)),
            format!(
                "Text/Bg: {:.1}:1 ({})",
                contrast_ratio(text, bg),
                wcag_grade(contrast_ratio(text, bg))
            ),
            format!(
                "Accent/On: {:.1}:1 ({})",
                contrast_ratio(accent, on_accent),
                wcag_grade(contrast_ratio(accent, on_accent))
            ),
            format!(
                "Muted/Surf: {:.1}:1 ({})",
                contrast_ratio(muted, surface),
                wcag_grade(contrast_ratio(muted, surface))
            ),
            format!("motion: {}ms", self.theme.tokens.motion.standard_ms),
            format!("min_hit: {:.0}dp", self.env.primary_pointer.min_hit_px()),
        ]
    }

    #[cfg(feature = "full-showcase")]
    fn apply_story_actions(&mut self, actions: &[String]) -> bool {
        let mut handled = false;
        for name in actions {
            if let Some(col_raw) = name.strip_prefix("table:sort:")
                && let Ok(col) = col_raw.parse::<usize>()
            {
                let cur_col = self.knobs.enum_index_or("sort_col", 0);
                let cur_asc = self.knobs.bool_or("sort_asc", true);
                let next_asc = if cur_col == col { !cur_asc } else { true };
                self.knobs.set(
                    "sort_col",
                    KnobValue::Enum {
                        index: col.min(3),
                        options: vec![
                            String::from("Component"),
                            String::from("Platform"),
                            String::from("Status"),
                            String::from("Latency"),
                        ],
                    },
                );
                self.knobs.set("sort_asc", KnobValue::Bool(next_asc));
                self.action_log.push(format!(
                    "table:sort col={col} dir={}",
                    if next_asc { "asc" } else { "desc" }
                ));
                handled = true;
            } else if name == "fb:dismiss" {
                let dismissed = !self.knobs.bool_or("dismissed", false);
                self.knobs.set("dismissed", KnobValue::Bool(dismissed));
                handled = true;
            } else if name == "fb:accordion" {
                let expanded = !self.knobs.bool_or("expanded", true);
                self.knobs.set("expanded", KnobValue::Bool(expanded));
                handled = true;
            } else if let Some(tone_raw) = name.strip_prefix("fb:tone:")
                && let Ok(idx) = tone_raw.parse::<usize>()
            {
                self.knobs.set(
                    "tone",
                    KnobValue::Enum {
                        index: idx.min(3),
                        options: vec![
                            String::from("Info"),
                            String::from("Success"),
                            String::from("Warning"),
                            String::from("Error"),
                        ],
                    },
                );
                self.knobs.set("dismissed", KnobValue::Bool(false));
                handled = true;
            } else if let Some(seg_raw) = name.strip_prefix("form:seg:")
                && let Ok(idx) = seg_raw.parse::<usize>()
            {
                self.knobs.set(
                    "section",
                    KnobValue::Enum {
                        index: idx.min(2),
                        options: vec![
                            String::from("Profile"),
                            String::from("Security"),
                            String::from("Billing"),
                        ],
                    },
                );
                handled = true;
            } else if name == "form:submit" {
                self.action_log.push(String::from("story:form:submit"));
                handled = true;
            } else if name == "form:cancel" {
                self.action_log.push(String::from("story:form:cancel"));
                handled = true;
            } else if name == "story:open-modal" {
                self.knobs.set("open", KnobValue::Bool(true));
                handled = true;
            } else if name == "agent:thinking" {
                let next = !self.knobs.bool_or("show_thinking", true);
                self.knobs.set("show_thinking", KnobValue::Bool(next));
                handled = true;
            } else if name == "agent:send" {
                self.knobs.set("streaming", KnobValue::Bool(true));
                handled = true;
            } else if name == "agent:stop" {
                self.knobs.set("streaming", KnobValue::Bool(false));
                handled = true;
            } else if name.starts_with("hitl:approve:") {
                self.knobs.set("approved", KnobValue::Bool(true));
                self.action_log.push(name.clone());
                handled = true;
            } else if name == "ide:palette:open" {
                self.knobs.set("show_palette", KnobValue::Bool(true));
                handled = true;
            } else if name == "ide:palette:close" {
                self.knobs.set("show_palette", KnobValue::Bool(false));
                handled = true;
            } else if let Some(tab_id) = name.strip_prefix("ide:tab:") {
                let idx = match tab_id {
                    "lib" => 1,
                    "cargo" => 2,
                    _ => 0,
                };
                self.knobs.set(
                    "active_tab",
                    KnobValue::Enum {
                        index: idx,
                        options: vec![
                            String::from("main.rs"),
                            String::from("lib.rs"),
                            String::from("Cargo.toml"),
                        ],
                    },
                );
                handled = true;
            } else if name.starts_with("kb:move:right:") {
                let cur = self.knobs.number_or("moved_tasks", 0.0);
                self.knobs.set(
                    "moved_tasks",
                    KnobValue::Slider {
                        value: (cur + 1.0).min(2.0),
                        min: 0.0,
                        max: 2.0,
                        step: 1.0,
                    },
                );
                handled = true;
            } else if name.starts_with("kb:move:left:") {
                let cur = self.knobs.number_or("moved_tasks", 0.0);
                self.knobs.set(
                    "moved_tasks",
                    KnobValue::Slider {
                        value: (cur - 1.0).max(0.0),
                        min: 0.0,
                        max: 2.0,
                        step: 1.0,
                    },
                );
                handled = true;
            } else if name == "doc:edit" {
                self.knobs.set("editing_title", KnobValue::Bool(true));
                handled = true;
            } else if name == "doc:save" || name == "doc:cancel" {
                self.knobs.set("editing_title", KnobValue::Bool(false));
                handled = true;
            } else if let Some(day_raw) = name.strip_prefix("cal:day:")
                && let Ok(day) = day_raw.parse::<f64>()
            {
                self.knobs.set(
                    "selected_day",
                    KnobValue::Slider {
                        value: day.clamp(1.0, 31.0),
                        min: 1.0,
                        max: 31.0,
                        step: 1.0,
                    },
                );
                handled = true;
            } else if name == "cmt:resolve" {
                let next = !self.knobs.bool_or("thread_resolved", false);
                self.knobs.set("thread_resolved", KnobValue::Bool(next));
                handled = true;
            }
        }
        handled
    }

    #[cfg(not(feature = "full-showcase"))]
    fn apply_story_actions(&mut self, _actions: &[String]) -> bool {
        false
    }

    fn clear_story_listeners(&mut self) {
        for id in self.story_listeners.drain(..) {
            let _ = self.engine.remove_listener(id);
        }
    }

    fn bind_story_actions(&mut self) {
        self.clear_story_listeners();
        let Some(mounted) = self.mounted.as_ref() else {
            return;
        };
        for action in &mounted.actions {
            let queue = Rc::clone(&self.pending_actions);
            let name = action.name.clone();
            if let Ok(lid) = bind(&mut self.engine, action, move || {
                queue.borrow_mut().push(name.clone());
            }) {
                self.story_listeners.push(lid);
            }
            #[cfg(feature = "full-showcase")]
            if self.active_case.id == "ai-agent-workspace"
                && action.name.starts_with("hitl:approve:")
            {
                self.engine.arm_approval_shield([action.node]);
            }
        }
    }

    fn apply_rust_story_click(&mut self) -> Result<(), FormaError> {
        match self.active_case.id.as_str() {
            "selection-controls" => {
                let next = !self.knobs.bool_or("checked", true);
                self.knobs.set("checked", KnobValue::Bool(next));
                let sw = !self.knobs.bool_or("switch_on", true);
                self.knobs.set("switch_on", KnobValue::Bool(sw));
            }
            #[cfg(feature = "full-showcase")]
            "tabs-and-tree" => {
                let next = (self.knobs.enum_index_or("tab_index", 0) + 1) % 3;
                self.knobs.set(
                    "tab_index",
                    KnobValue::Enum {
                        index: next,
                        options: vec![
                            String::from("Overview"),
                            String::from("Tokens"),
                            String::from("Events"),
                        ],
                    },
                );
            }
            #[cfg(feature = "full-showcase")]
            "modal-dialog" => {
                let open = !self.knobs.bool_or("open", true);
                self.knobs.set("open", KnobValue::Bool(open));
            }
            _ => {}
        }
        Ok(())
    }

    fn mount_active_case(&mut self) -> Result<(), FormaError> {
        self.clear_story_listeners();
        if let Some(old) = self.mounted.take() {
            let _ = unmount(&mut self.engine, old);
        }
        match self.active_case.frontend {
            FrontendKind::Rust => {
                #[cfg(feature = "ts")]
                {
                    self.ts_runtime = None;
                }
                let view = self.build_rust_story_view();
                let mounted = mount(&mut self.engine, None, &view)?;
                sync_semantics(&mut self.engine, &mounted.semantics)?;
                if let Some(first_btn) = mounted
                    .semantics
                    .iter()
                    .find(|s| s.role.is_interactive())
                    .map(|s| s.node)
                {
                    self.engine.set_focus(Some(first_btn))?;
                }
                self.mounted = Some(mounted);
                self.bind_story_actions();
            }
            FrontendKind::TypeScript => {
                #[cfg(feature = "ts")]
                {
                    let ts = TsRuntime::with_backend(
                        self.width as u16,
                        self.height as u16,
                        forma_render::make_backend(
                            self.width as u16,
                            self.height as u16,
                            forma_render::gpu_env_requested(),
                        ),
                    );
                    {
                        let mut ts_eng = ts.engine_mut();
                        ts_eng.set_adaptive_environment(self.env.clone())?;
                        ts_eng.set_theme(Arc::clone(&self.theme));
                    }
                    if let Some(script) = self.active_case.ts_script.as_deref() {
                        ts.eval(script)?;
                    }
                    self.ts_runtime = Some(ts);
                    self.sync_ts_knobs()?;
                }
                #[cfg(all(not(feature = "ts"), feature = "full-showcase"))]
                {
                    let view = self.build_ts_disabled_view();
                    let mounted = mount(&mut self.engine, None, &view)?;
                    sync_semantics(&mut self.engine, &mounted.semantics)?;
                    self.mounted = Some(mounted);
                    self.bind_story_actions();
                }
                #[cfg(all(not(feature = "ts"), not(feature = "full-showcase")))]
                {
                    let view = Text::new(&self.active_case.case_name).into();
                    let mounted = mount(&mut self.engine, None, &view)?;
                    sync_semantics(&mut self.engine, &mounted.semantics)?;
                    self.mounted = Some(mounted);
                    self.bind_story_actions();
                }
            }
        }
        Ok(())
    }

    fn sync_live_view(&mut self) -> Result<(), FormaError> {
        match self.active_case.frontend {
            FrontendKind::Rust => {
                let view = self.build_rust_story_view();
                if let Some(mut mounted) = self.mounted.take() {
                    let update_res = update(&mut self.engine, &mut mounted, &view);
                    if update_res.is_err() {
                        let _ = unmount(&mut self.engine, mounted);
                        let remounted = mount(&mut self.engine, None, &view)?;
                        sync_semantics(&mut self.engine, &remounted.semantics)?;
                        self.mounted = Some(remounted);
                    } else {
                        sync_semantics(&mut self.engine, &mounted.semantics)?;
                        self.mounted = Some(mounted);
                    }
                } else {
                    let mounted = mount(&mut self.engine, None, &view)?;
                    sync_semantics(&mut self.engine, &mounted.semantics)?;
                    self.mounted = Some(mounted);
                }
                self.bind_story_actions();
            }
            FrontendKind::TypeScript => {
                #[cfg(feature = "ts")]
                self.sync_ts_knobs()?;
                #[cfg(all(not(feature = "ts"), feature = "full-showcase"))]
                {
                    let view = self.build_ts_disabled_view();
                    if let Some(mut mounted) = self.mounted.take() {
                        if update(&mut self.engine, &mut mounted, &view).is_err() {
                            let _ = unmount(&mut self.engine, mounted);
                            let remounted = mount(&mut self.engine, None, &view)?;
                            sync_semantics(&mut self.engine, &remounted.semantics)?;
                            self.mounted = Some(remounted);
                        } else {
                            sync_semantics(&mut self.engine, &mounted.semantics)?;
                            self.mounted = Some(mounted);
                        }
                    }
                }
                #[cfg(all(not(feature = "ts"), not(feature = "full-showcase")))]
                {
                    let view = Text::new(&self.active_case.case_name).into();
                    if let Some(mut mounted) = self.mounted.take() {
                        if update(&mut self.engine, &mut mounted, &view).is_err() {
                            let _ = unmount(&mut self.engine, mounted);
                            let remounted = mount(&mut self.engine, None, &view)?;
                            sync_semantics(&mut self.engine, &remounted.semantics)?;
                            self.mounted = Some(remounted);
                        } else {
                            sync_semantics(&mut self.engine, &mounted.semantics)?;
                            self.mounted = Some(mounted);
                        }
                    }
                }
            }
        }
        Ok(())
    }

    #[cfg(feature = "ts")]
    fn sync_ts_knobs(&mut self) -> Result<(), FormaError> {
        let Some(ts) = self.ts_runtime.as_ref() else {
            return Ok(());
        };
        let bg = self.resolved_tokens.get(ColorRole::Background);
        let root = ts.root_node();
        {
            let mut ts_eng = ts.engine_mut();
            ts_eng.set_theme(Arc::clone(&self.theme));
            ts_eng.set_adaptive_environment(self.env.clone())?;
            if let Some(root) = root {
                ts_eng.set_color(root, bg);
            }
        }
        match self.active_case.id.as_str() {
            "ts-counter" => {
                let title = json!(self.knobs.string_or("title", "TS Counter")).to_string();
                let step = self.knobs.int_or("step", 1);
                let suffix = if self.addons.locale.is_rtl() {
                    " [RTL]"
                } else {
                    ""
                };
                ts.eval(&format!(
                    "globalThis.__wb_label = {title} + {suffix_q}; globalThis.__wb_step = {step}; if (globalThis.__wb_app && globalThis.__wb_app.state && globalThis.__wb_app.state.count) {{ const c = globalThis.__wb_app.state.count.get(); globalThis.__wb_app.state.count.set(c); }}",
                    suffix_q = json!(suffix)
                ))?;
                if let Some(root) = ts.root_node() {
                    let _ = root;
                }
                let _ = ts.render()?;
            }
            "ts-selection-card" => {
                let title = json!(self.knobs.string_or("title", "TS Selection Card")).to_string();
                let selected = self.knobs.bool_or("selected", false);
                ts.eval(&format!(
                    "globalThis.__wb_title = {title}; if (globalThis.__wb_app && globalThis.__wb_app.state && globalThis.__wb_app.state.selected) globalThis.__wb_app.state.selected.set({selected});"
                ))?;
                let _ = ts.render()?;
            }
            "ts-agent-approval" => {
                let risk = json!(self.knobs.string_or("risk_tier", "Destructive")).to_string();
                ts.eval(&format!(
                    "globalThis.__wb_risk = {risk}; if (globalThis.__wb_app && globalThis.__wb_app.state && globalThis.__wb_app.state.approvals) {{ const n = globalThis.__wb_app.state.approvals.get(); globalThis.__wb_app.state.approvals.set(n); }}"
                ))?;
                let _ = ts.render()?;
            }
            _ => {}
        }
        Ok(())
    }

    #[cfg(all(not(feature = "ts"), feature = "full-showcase"))]
    fn build_ts_disabled_view(&self) -> View {
        let tokens = &self.resolved_tokens;
        let bg = tokens.get(ColorRole::Background);
        let surface = tokens.get(ColorRole::Surface);
        let text = tokens.get(ColorRole::Text);
        let muted = tokens.get(ColorRole::TextMuted);
        let border = tokens.get(ColorRole::Border);
        Element::column(12.0)
            .width(self.width as f32)
            .height(self.height as f32)
            .padding(24.0)
            .fill(bg)
            .push(
                Element::column(8.0)
                    .padding(18.0)
                    .radii([self.theme.radii.md; 4])
                    .fill(surface)
                    .border(forma_kernel::Stroke {
                        width: 1.5,
                        color: border,
                    })
                    .push(Text::title(&self.active_case.case_name).color(text))
                    .push(Text::new("Forma-TS runtime disabled (feature `ts` is off).").color(text))
                    .push(
                        Text::caption(
                            "Rebuild with `--features ts` on targets supported by rquickjs-sys.",
                        )
                        .color(muted),
                    ),
            )
            .into()
    }

    fn build_rust_story_view(&self) -> View {
        let tokens = &self.resolved_tokens;
        let bg = tokens.get(ColorRole::Background);
        let surface = tokens.get(ColorRole::Surface);
        let text = tokens.get(ColorRole::Text);
        let muted = tokens.get(ColorRole::TextMuted);
        let accent = tokens.get(ColorRole::Accent);
        #[cfg(feature = "full-showcase")]
        let on_accent = tokens.get(ColorRole::OnAccent);
        let border = tokens.get(ColorRole::Border);
        let rtl = self.addons.locale.is_rtl();
        let scale = self.addons.text_scale.clamp(0.8, 3.0);
        let compact_w = self.width < 460;
        let gap = ((if compact_w { 8.0 } else { 10.0 }) * scale.min(1.5)).round();
        let pad = ((if compact_w { 12.0 } else { 18.0 }) * scale.min(1.4)).round();
        let inner_w = (self.width as f32 - pad * 2.0).max(200.0);
        let card_w = inner_w.min(680.0);
        let ctrl_w = (card_w - pad * 2.0).clamp(160.0, 320.0);
        let align = if rtl { Align::End } else { Align::Start };
        let row_justify = if rtl { Justify::End } else { Justify::Start };
        let dir_badge = if rtl { "RTL" } else { "LTR" };
        let scale_pct = (scale * 100.0).round() as u32;

        let mut header = Element::row(8.0)
            .flex_wrap(true)
            .align(Align::Center)
            .justify(row_justify)
            .max_width(inner_w)
            .push(Text::title(&self.active_case.case_name).color(text))
            .push(
                Text::caption(format!(
                    "[{} · {} · {} · {scale_pct}% · {dir_badge}]",
                    self.addons.platform_dlp_id(),
                    self.addons.theme.label(),
                    self.addons.brand.label(),
                ))
                .color(muted),
            );
        if self.addons.device == crate::addons::DevicePreset::Foldable {
            header = header.push(Text::caption("[Hinge]").color(accent));
        }

        let body: View = match self.active_case.id.as_str() {
            "buttons-variants" => {
                let label = self.knobs.string_or("label", "Save");
                let disabled = self.knobs.bool_or("disabled", false);
                let accent_override = self.knobs.color_or("accent", accent);
                let variant_idx = self.knobs.enum_index_or("variant", 0);
                let primary_intent = match variant_idx {
                    1 => TriggerIntent::Secondary,
                    2 => TriggerIntent::Subtle,
                    3 => TriggerIntent::Ghost,
                    _ => TriggerIntent::Primary,
                };
                let mut row = Element::row(if compact_w { 8.0 } else { gap + 8.0 })
                    .flex_wrap(true)
                    .max_width(card_w - pad * 2.0)
                    .justify(row_justify);
                let primary_btn = Button::new(label)
                    .variant(primary_intent)
                    .disabled(disabled)
                    .fill(if self.addons.brand != BrandMode::NativeFirst {
                        accent
                    } else {
                        accent_override
                    })
                    .action("story:primary");
                let sec_btn = Button::new("Secondary")
                    .variant(TriggerIntent::Secondary)
                    .disabled(disabled)
                    .action("story:secondary");
                let del_btn = Button::new("Delete")
                    .destructive()
                    .disabled(disabled)
                    .action("story:delete");
                if rtl {
                    row = row.push(del_btn).push(sec_btn).push(primary_btn);
                } else {
                    row = row.push(primary_btn).push(sec_btn).push(del_btn);
                }
                let status_line = Text::caption(format!(
                    "Clicks: {} | Variant: {} | Disabled: {disabled}",
                    self.interactive_clicks,
                    match variant_idx {
                        1 => "Secondary",
                        2 => "Subtle",
                        3 => "Ghost",
                        _ => "Primary",
                    }
                ))
                .color(muted);
                Element::column(gap)
                    .max_width(card_w)
                    .align(align)
                    .padding(pad)
                    .radii([self.theme.radii.md; 4])
                    .fill(surface)
                    .border(forma_kernel::Stroke {
                        width: 1.5,
                        color: border,
                    })
                    .push(row)
                    .push(status_line)
                    .into()
            }
            "selection-controls" => {
                let checked = self.knobs.bool_or("checked", true);
                let switch_on = self.knobs.bool_or("switch_on", true);
                let disabled = self.knobs.bool_or("disabled", false);
                let radio_idx = self.knobs.enum_index_or("radio_option", 0);
                let sw_items = self.theme.paint_control_with_tokens(
                    ControlKind::Switch { checked: switch_on },
                    if disabled {
                        ControlVisualState::disabled()
                    } else {
                        ControlVisualState::rest()
                    },
                    Rect {
                        x: 0.0,
                        y: 0.0,
                        width: 48.0,
                        height: 24.0,
                    },
                    tokens,
                );
                let switch_visual = Element::new(Role::Switch, "Custom Styled Switch")
                    .width(48.0)
                    .height(24.0)
                    .custom_paint(CustomPaint::Static(sw_items));
                Element::column(gap)
                    .max_width(card_w)
                    .align(align)
                    .padding(pad)
                    .radii([self.theme.radii.md; 4])
                    .fill(surface)
                    .border(forma_kernel::Stroke {
                        width: 1.5,
                        color: border,
                    })
                    .push(
                        Checkbox::new("Enable auto-save")
                            .checked(checked)
                            .disabled(disabled),
                    )
                    .push(
                        Element::row(12.0)
                            .flex_wrap(true)
                            .align(Align::Center)
                            .push(Radio::new("Balanced").checked(radio_idx == 0))
                            .push(Radio::new("Performance").checked(radio_idx == 1)),
                    )
                    .push(
                        Element::row(10.0)
                            .flex_wrap(true)
                            .align(Align::Center)
                            .push(Toggle::new("Sync Cloud").checked(switch_on))
                            .push(switch_visual),
                    )
                    .into()
            }
            "slider-and-input" => {
                let ratio = self.knobs.number_or("value", 0.62) as f32;
                let value = self.knobs.string_or("text", "FormaUI Studio");
                let disabled = self.knobs.bool_or("disabled", false);
                let slider_w = ctrl_w.min(240.0);
                let slider_paint = self.theme.paint_control_with_tokens(
                    ControlKind::Slider { ratio },
                    if disabled {
                        ControlVisualState::disabled()
                    } else {
                        ControlVisualState::rest()
                    },
                    Rect {
                        x: 0.0,
                        y: 0.0,
                        width: slider_w,
                        height: 24.0,
                    },
                    tokens,
                );
                Element::column(gap)
                    .max_width(card_w)
                    .align(align)
                    .padding(pad)
                    .radii([self.theme.radii.md; 4])
                    .fill(surface)
                    .border(forma_kernel::Stroke {
                        width: 1.5,
                        color: border,
                    })
                    .push(Text::caption(format!("Volume: {:.0}%", ratio * 100.0)).color(text))
                    .push(
                        Element::new(Role::Slider, "Styled Volume Slider")
                            .width(slider_w)
                            .height(24.0)
                            .custom_paint(CustomPaint::Static(slider_paint)),
                    )
                    .push(
                        Slider::new("Default Slider", ratio)
                            .width(slider_w)
                            .disabled(disabled),
                    )
                    .push(Input::new("Display Name", value).disabled(disabled))
                    .push(SearchInput::new("Filter Tokens", ""))
                    .into()
            }
            #[cfg(feature = "full-showcase")]
            "modal-dialog" => {
                let title = self.knobs.string_or("title", "Publish Design Tokens?");
                let open = self.knobs.bool_or("open", true);
                let destructive = self.knobs.bool_or("destructive", false);
                if open {
                    let confirm = if destructive {
                        Button::new("Publish Now").destructive()
                    } else {
                        Button::new("Confirm").variant(TriggerIntent::Primary)
                    };
                    let cancel = Button::new("Cancel").variant(TriggerIntent::Secondary);
                    let mut dialog = ModalDialog::new("Publish Dialog", title).push(
                        Text::new("Applies resolved tokens to all active native windows.")
                            .color(muted),
                    );
                    if self.theme.anatomy.button_order == ButtonOrder::PrimaryLeading {
                        dialog = dialog.action(confirm).action(cancel);
                    } else {
                        dialog = dialog.action(cancel).action(confirm);
                    }
                    dialog.into()
                } else {
                    Element::column(gap)
                        .max_width(card_w)
                        .padding(pad)
                        .push(Text::new("Dialog closed. Click preview to reopen.").color(muted))
                        .push(Button::new("Open Modal").action("story:open-modal"))
                        .into()
                }
            }
            #[cfg(feature = "full-showcase")]
            "tabs-and-tree" => {
                let tab_idx = self.knobs.enum_index_or("tab_index", 0);
                let expanded = self.knobs.bool_or("expanded", true);
                let mut tabs_state = TabsState::new(3);
                let _ = tabs_state.select(tab_idx);
                let mut tree = TreeView::new(
                    "Package Tree",
                    vec![
                        TreeNode::new("core", "crates/")
                            .push(TreeNode::new("kernel", "forma-kernel"))
                            .push(TreeNode::new("design", "forma-design"))
                            .push(TreeNode::new("render", "forma-render")),
                    ],
                );
                if expanded {
                    tree.toggle_expanded("core");
                }
                Element::column(gap)
                    .max_width(card_w)
                    .align(align)
                    .padding(pad)
                    .radii([self.theme.radii.md; 4])
                    .fill(surface)
                    .border(forma_kernel::Stroke {
                        width: 1.5,
                        color: border,
                    })
                    .push(Tabs::new(
                        "Workspace Tabs",
                        ["Overview", "Tokens", "Events"],
                        &tabs_state,
                    ))
                    .push(tree)
                    .into()
            }
            #[cfg(feature = "full-showcase")]
            "collection-view-10k" => {
                let scroll_px = self.knobs.number_or("scroll_px", 0.0) as f32;
                let total = self.knobs.int_or("total_rows", 10_000).max(1) as usize;
                let row_text_color = text;
                let row_muted = muted;
                CollectionView::new("Virtual Rows", total, move |index| {
                    Element::row(8.0)
                        .padding(6.0)
                        .push(Text::new(format!("Item #{index:05}")).color(row_text_color))
                        .push(Text::caption("virtualized").color(row_muted))
                        .into()
                })
                .key("wb-collection-10k")
                .height((self.height as f32 - 140.0).max(160.0))
                .row_height(36.0)
                .scroll_offset(scroll_px)
                .into()
            }
            #[cfg(feature = "full-showcase")]
            "data-table-sortable" => {
                let compact = self.knobs.bool_or("compact", false);
                let sort_col = self.knobs.enum_index_or("sort_col", 0).min(3);
                let sort_asc = self.knobs.bool_or("sort_asc", true);
                let filter_lc = self.knobs.string_or("filter", "").to_ascii_lowercase();
                let mut rows: Vec<Vec<String>> = vec![
                    vec!["Button", "macOS", "GA", "1.2ms"],
                    vec!["DataTable", "Windows", "GA", "2.4ms"],
                    vec!["Toggle", "Linux", "GA", "0.9ms"],
                    vec!["TabBar", "iOS", "GA", "1.5ms"],
                    vec!["Slider", "Android", "GA", "1.8ms"],
                    vec!["Accordion", "HarmonyOS", "GA", "1.4ms"],
                    vec!["Card", "Web", "GA", "2.1ms"],
                ]
                .into_iter()
                .map(|r| r.into_iter().map(String::from).collect())
                .filter(|r: &Vec<String>| {
                    filter_lc.is_empty()
                        || r.iter()
                            .any(|c| c.to_ascii_lowercase().contains(&filter_lc))
                })
                .collect();
                rows.sort_by(|a, b| {
                    let av = a.get(sort_col).map_or("", String::as_str);
                    let bv = b.get(sort_col).map_or("", String::as_str);
                    if sort_asc { av.cmp(bv) } else { bv.cmp(av) }
                });
                let ga_count = rows
                    .iter()
                    .filter(|r| r.get(2).map(String::as_str) == Some("GA"))
                    .count();
                let summary = Element::row(8.0)
                    .flex_wrap(true)
                    .align(Align::Center)
                    .push(Badge::new(format!("{} rows", rows.len())).tone(BadgeTone::Accent))
                    .push(Badge::new(format!("{ga_count} GA")).tone(BadgeTone::Success))
                    .push(
                        Badge::new(if sort_asc { "ASC" } else { "DESC" }).tone(BadgeTone::Neutral),
                    );
                Element::column(gap)
                    .width(card_w)
                    .max_width(card_w)
                    .padding(pad)
                    .radii([self.theme.radii.md; 4])
                    .fill(surface)
                    .border(forma_kernel::Stroke {
                        width: 1.5,
                        color: border,
                    })
                    .push(summary)
                    .push(
                        DataTable::new(
                            "Runtime Benchmarks",
                            ["Component", "Platform", "Status", "Latency"],
                            rows,
                        )
                        .sort_col(Some((sort_col, sort_asc)))
                        .compact(compact)
                        .sort_action_prefix("table:sort"),
                    )
                    .push(
                        Text::caption("Click any column header to toggle sort order.").color(muted),
                    )
                    .into()
            }
            #[cfg(feature = "full-showcase")]
            "feedback-and-progress" => {
                let progress = self.knobs.number_or("progress", 0.68) as f32;
                let tone_idx = self.knobs.enum_index_or("tone", 0).min(3);
                let expanded = self.knobs.bool_or("expanded", true);
                let dismissed = self.knobs.bool_or("dismissed", false);
                let (tone, tone_title, tone_msg) = match tone_idx {
                    1 => (
                        BadgeTone::Success,
                        "Tokens Synced",
                        "All 8 platform DLP packs passed WCAG checks.",
                    ),
                    2 => (
                        BadgeTone::Warning,
                        "Compact Viewport",
                        "Wrapping toolbar controls for narrow screens.",
                    ),
                    3 => (
                        BadgeTone::Danger,
                        "Contrast Violation",
                        "Accent swatch fell below 4.5:1 ratio.",
                    ),
                    _ => (
                        BadgeTone::Accent,
                        "Live Preview",
                        "Editing knobs updates without remounting engine.",
                    ),
                };
                let chips = Element::row(6.0)
                    .flex_wrap(true)
                    .push(
                        Chip::new("Info")
                            .selected(tone_idx == 0)
                            .tone(BadgeTone::Accent)
                            .action("fb:tone:0"),
                    )
                    .push(
                        Chip::new("Success")
                            .selected(tone_idx == 1)
                            .tone(BadgeTone::Success)
                            .action("fb:tone:1"),
                    )
                    .push(
                        Chip::new("Warning")
                            .selected(tone_idx == 2)
                            .tone(BadgeTone::Warning)
                            .action("fb:tone:2"),
                    )
                    .push(
                        Chip::new("Error")
                            .selected(tone_idx == 3)
                            .tone(BadgeTone::Danger)
                            .action("fb:tone:3"),
                    );
                let mut col = Element::column(gap)
                    .width(card_w)
                    .max_width(card_w)
                    .padding(pad)
                    .radii([self.theme.radii.md; 4])
                    .fill(surface)
                    .border(forma_kernel::Stroke {
                        width: 1.5,
                        color: border,
                    })
                    .push(
                        ProgressBar::new("Token Sync Progress", progress)
                            .width((ctrl_w - 42.0).max(120.0))
                            .height(10.0)
                            .show_label(true),
                    )
                    .push(chips);
                if !dismissed {
                    col = col.push(
                        AlertBanner::new(tone, tone_title, tone_msg).dismiss_action("fb:dismiss"),
                    );
                } else {
                    col = col.push(
                        Element::row(8.0)
                            .align(Align::Center)
                            .push(Text::caption("Banner dismissed.").color(muted))
                            .push(Button::new("Restore").action("fb:dismiss")),
                    );
                }
                col = col.push(
                    Accordion::new("Build Diagnostics", expanded)
                        .action("fb:accordion")
                        .push(
                            Text::caption(format!(
                                "DLP: {} · Brand: {} · Scale: {:.0}%",
                                self.addons.platform_dlp_id(),
                                self.addons.brand.label(),
                                self.addons.text_scale * 100.0
                            ))
                            .color(text),
                        )
                        .push(
                            Element::row(6.0)
                                .flex_wrap(true)
                                .push(Badge::new("0 unsafe").tone(BadgeTone::Success))
                                .push(Badge::new("0 unwrap").tone(BadgeTone::Success))
                                .push(Badge::new("arch-lint OK").tone(BadgeTone::Accent)),
                        ),
                );
                col.into()
            }
            #[cfg(feature = "full-showcase")]
            "ergonomic-form-card" => {
                let sec_idx = self.knobs.enum_index_or("section", 0).min(2);
                let name = self.knobs.string_or("display_name", "Elena Vance");
                let terms = self.knobs.bool_or("accepted_terms", true);
                let sync = self.knobs.bool_or("cloud_sync", true);
                let hz = self.knobs.number_or("refresh_hz", 60.0) as f32;
                let hz_ratio = ((hz - 30.0) / 90.0).clamp(0.0, 1.0);
                let button_order = self.theme.anatomy.button_order;
                let valid = !name.trim().is_empty() && terms;
                let validation = if valid {
                    AlertBanner::new(
                        BadgeTone::Success,
                        "Ready to Save",
                        format!("All checks passed ({} order).", order_label(button_order)),
                    )
                } else if name.trim().is_empty() {
                    AlertBanner::new(
                        BadgeTone::Danger,
                        "Display Name Required",
                        "Enter a non-empty name to continue.",
                    )
                } else {
                    AlertBanner::new(
                        BadgeTone::Warning,
                        "Terms Required",
                        "Check Accept Terms before submitting.",
                    )
                };
                let cancel_btn = Button::new("Cancel")
                    .variant(TriggerIntent::Secondary)
                    .action("form:cancel");
                let submit_btn = Button::new("Submit")
                    .variant(TriggerIntent::Primary)
                    .disabled(!valid)
                    .action("form:submit");
                let mut actions_row = Element::row(8.0)
                    .flex_wrap(true)
                    .align(Align::Center)
                    .justify(if button_order == ButtonOrder::PrimaryLeading {
                        Justify::Start
                    } else {
                        Justify::End
                    });
                if button_order == ButtonOrder::PrimaryLeading {
                    actions_row = actions_row.push(submit_btn).push(cancel_btn);
                } else {
                    actions_row = actions_row.push(cancel_btn).push(submit_btn);
                }
                let card = Card::new("Preferences Card")
                    .radii([self.theme.radii.md; 4])
                    .border(forma_kernel::Stroke {
                        width: 1.5,
                        color: border,
                    })
                    .push(
                        SegmentedControl::new(
                            "Form Section",
                            ["Profile", "Security", "Billing"],
                            sec_idx,
                        )
                        .action_prefix("form:seg"),
                    )
                    .push(Input::new("Display Name", name).placeholder("Enter name..."))
                    .push(Checkbox::new("Accept Terms & Privacy").checked(terms))
                    .push(Toggle::new("Enable Cloud Sync").checked(sync))
                    .push(Text::caption(format!("Display Refresh Rate: {hz:.0} Hz")).color(muted))
                    .push(Slider::new("Refresh Rate", hz_ratio).width(ctrl_w.min(260.0)))
                    .push(Divider::horizontal())
                    .push(validation)
                    .push(actions_row)
                    .push(
                        Text::caption(format!(
                            "ButtonOrder: {:?} ({})",
                            button_order,
                            platform_slug(self.addons.platform)
                        ))
                        .color(muted),
                    );
                Element::column(gap)
                    .width(card_w)
                    .max_width(card_w)
                    .push(card)
                    .into()
            }
            #[cfg(feature = "full-showcase")]
            "adaptive-design-gallery" => {
                let show_anatomy = self.knobs.bool_or("show_anatomy", true);
                let show_dtcg = self.knobs.bool_or("show_dtcg", true);
                let profile = self.addons.platform.profile();
                let muted_tok = tokens.get(ColorRole::TextMuted);
                let pairs = [
                    ("Text/Bg", text, bg),
                    ("Accent/OnAccent", accent, on_accent),
                    ("Muted/Surface", muted_tok, surface),
                ];
                let mut swatches = Element::column(6.0);
                for (label, fg, bg_c) in pairs {
                    let ratio = contrast_ratio(fg, bg_c);
                    let grade = wcag_grade(ratio);
                    let tone = if ratio >= 7.0 {
                        BadgeTone::Success
                    } else if ratio >= 4.5 {
                        BadgeTone::Accent
                    } else if ratio >= 3.0 {
                        BadgeTone::Warning
                    } else {
                        BadgeTone::Danger
                    };
                    swatches = swatches.push(
                        Element::row(8.0)
                            .flex_wrap(true)
                            .align(Align::Center)
                            .push(
                                Element::new(Role::Generic, format!("{label} swatch"))
                                    .width(28.0)
                                    .height(18.0)
                                    .radii([4.0; 4])
                                    .fill(fg)
                                    .border(forma_kernel::Stroke {
                                        width: 1.0,
                                        color: border,
                                    }),
                            )
                            .push(Text::caption(format!("{label}: {ratio:.1}:1")).color(text))
                            .push(Badge::new(grade).tone(tone)),
                    );
                }
                let mut card = Card::new("Adaptive Design Gallery")
                    .radii([self.theme.radii.md; 4])
                    .border(forma_kernel::Stroke {
                        width: 1.5,
                        color: border,
                    })
                    .push(
                        Element::row(6.0)
                            .flex_wrap(true)
                            .push(Badge::new(profile.dlp_id).tone(BadgeTone::Accent))
                            .push(
                                Badge::new(if rtl { "RTL Active" } else { "LTR Active" }).tone(
                                    if rtl {
                                        BadgeTone::Warning
                                    } else {
                                        BadgeTone::Neutral
                                    },
                                ),
                            )
                            .push(Badge::new(self.addons.brand.label()).tone(
                                if self.addons.brand == BrandMode::DtcgJson {
                                    BadgeTone::Success
                                } else {
                                    BadgeTone::Neutral
                                },
                            )),
                    )
                    .push(swatches);
                if show_anatomy {
                    card = card.push(Divider::horizontal()).push(
                        Text::caption(format!(
                            "order={:?} · mod={:?} · scroll={:?} · focus={:?} · win={:?}",
                            profile.anatomy.button_order,
                            profile.anatomy.primary_modifier,
                            profile.anatomy.scroll_physics,
                            profile.focus_kind,
                            profile.window_decoration,
                        ))
                        .color(muted),
                    );
                }
                if show_dtcg {
                    let dtcg_info = match load_sunset_dtcg_pack() {
                        Ok(spec) => format!(
                            "DTCG 2025.10 `{}` loaded ({} bytes JSON)",
                            spec.id,
                            SUNSET_DTCG_JSON.len()
                        ),
                        Err(e) => format!("DTCG error: {e}"),
                    };
                    card = card.push(Text::caption(dtcg_info).color(text));
                }
                Element::column(gap)
                    .width(card_w)
                    .max_width(card_w)
                    .push(card)
                    .into()
            }
            #[cfg(feature = "full-showcase")]
            "select" => {
                let open = self.knobs.bool_or("open", false);
                let selected = self.knobs.int_or("selected", 0).max(0) as usize;
                Select::new("Country", ["CN", "US", "JP", "DE"], selected.min(3))
                    .open(open)
                    .into()
            }
            #[cfg(feature = "full-showcase")]
            "data-table" => {
                let compact = self.knobs.bool_or("compact", false);
                let rows = vec![
                    vec![String::from("Ada"), String::from("Admin")],
                    vec![String::from("Linus"), String::from("Maintainer")],
                ];
                DataTable::new("Users", ["Name", "Role"], rows)
                    .compact(compact)
                    .into()
            }
            #[cfg(feature = "full-showcase")]
            "tabs" => {
                let selected = self.knobs.int_or("selected", 0).max(0) as usize;
                let mut tabs_state = TabsState::new(2);
                let _ = tabs_state.select(selected.min(1));
                Tabs::new("NavTabs", ["Overview", "Settings"], &tabs_state).into()
            }
            #[cfg(feature = "full-showcase")]
            "accordion" => {
                let expanded = self.knobs.bool_or("expanded", false);
                Accordion::new("Details", expanded)
                    .push(Text::new("Body"))
                    .into()
            }
            #[cfg(feature = "full-showcase")]
            "card" => {
                let accent_border = self.knobs.bool_or("accent_border", false);
                Card::new("Summary")
                    .accent_border(accent_border)
                    .push(Text::new("Body"))
                    .into()
            }
            #[cfg(feature = "full-showcase")]
            "auto-form" => {
                let submit_label = self.knobs.string_or("submit_label", "Submit").to_owned();
                let schema = FormSchema {
                    id: String::from("workbench-auto-form"),
                    title: Some(String::from("Profile Form")),
                    fields: vec![FieldSchema::text("name", "Full Name")],
                    cross_rules: Vec::new(),
                    submit_intent: ActionIntent::Primary,
                    submit_label,
                    require_confirm_phrase: None,
                };
                let cx = ViewContext::new(ReactiveGraph::new());
                match FormController::new(&cx, schema) {
                    Ok(controller) => AutoForm::new(controller).into(),
                    Err(e) => Text::new(format!("AutoForm error: {e}")).color(text).into(),
                }
            }
            #[cfg(feature = "full-showcase")]
            other => {
                crate::preview_wave8b::build_wave8b_story(other, &self.knobs, compact_w, card_w)
                    .or_else(|| {
                        crate::preview_wave8c::build_wave8c_story(
                            other,
                            &self.knobs,
                            compact_w,
                            card_w,
                        )
                    })
                    .or_else(|| {
                        crate::preview_wave8d::build_wave8d_story(
                            other,
                            &self.knobs,
                            compact_w,
                            card_w,
                        )
                    })
                    .unwrap_or_else(|| {
                        Element::column(gap)
                            .push(Text::new("Unknown story").color(text))
                            .into()
                    })
            }
            #[cfg(not(feature = "full-showcase"))]
            _ => Element::column(gap)
                .push(Text::new("Unknown story").color(text))
                .into(),
        };

        let mut root = Element::column(gap)
            .width(self.width as f32)
            .height(self.height as f32)
            .padding(pad)
            .align(align)
            .fill(bg)
            .push(header)
            .push(body);
        if self.addons.theme == ThemeMode::HighContrast {
            root = root.border(forma_kernel::Stroke {
                width: 2.0,
                color: [255, 255, 0, 255],
            });
        } else if self.addons.brand == BrandMode::CustomStyle {
            root = root.border(forma_kernel::Stroke {
                width: 2.0,
                color: [0, 245, 255, 255],
            });
        }
        // Append an invisible-to-layout scale marker node so AX unambiguously exposes text_scale & RTL.
        let marker_label = format!(
            "env:{} {} {:.0}% {}",
            platform_slug(self.addons.platform),
            self.addons.theme.slug(),
            scale * 100.0,
            dir_badge
        );
        root = root.push(Text::caption(marker_label).color(muted));
        root.into()
    }
}

#[cfg(not(target_arch = "wasm32"))]
fn apca_overlay_color(abs_lc: f32) -> [u8; 4] {
    if abs_lc < forma_ax::audit::MIN_LARGE_TEXT_APCA_LC {
        forma_ax::overlay::APCA_FAIL_RGBA
    } else if abs_lc < forma_ax::audit::MIN_TEXT_APCA_LC {
        forma_ax::overlay::APCA_LARGE_ONLY_RGBA
    } else {
        forma_ax::overlay::APCA_PASS_RGBA
    }
}

#[cfg(not(target_arch = "wasm32"))]
fn rect_i32(r: Rect) -> [i32; 4] {
    [
        r.x.round() as i32,
        r.y.round() as i32,
        r.width.round() as i32,
        r.height.round() as i32,
    ]
}

#[cfg(any(not(target_arch = "wasm32"), feature = "full-showcase"))]
fn wcag_grade(ratio: f32) -> &'static str {
    if ratio >= 7.0 {
        "AAA"
    } else if ratio >= 4.5 {
        "AA"
    } else if ratio >= 3.0 {
        "AA-Large"
    } else {
        "Fail"
    }
}

#[cfg(feature = "full-showcase")]
fn order_label(order: ButtonOrder) -> &'static str {
    match order {
        ButtonOrder::PrimaryLeading => "PrimaryLeading",
        ButtonOrder::PrimaryTrailing => "PrimaryTrailing",
    }
}

#[cfg(all(test, not(target_arch = "wasm32")))]
mod tests {
    use super::apca_overlay_color;

    #[test]
    fn apca_overlay_thresholds_match_forma_ax_audit_constants() {
        assert_eq!(
            apca_overlay_color(50.0),
            forma_ax::overlay::APCA_FAIL_RGBA,
            "Lc 50 is below MIN_LARGE_TEXT_APCA_LC (60.0) and must fail"
        );
        assert_eq!(
            apca_overlay_color(62.0),
            forma_ax::overlay::APCA_LARGE_ONLY_RGBA,
            "Lc 62 is between 60.0 and 75.0 and must be large-only"
        );
        assert_eq!(
            apca_overlay_color(75.0),
            forma_ax::overlay::APCA_PASS_RGBA,
            "Lc 75 meets MIN_TEXT_APCA_LC (75.0) and must pass"
        );
    }
}
