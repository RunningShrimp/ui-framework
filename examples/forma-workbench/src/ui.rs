//! 100% self-hosted, DLP-native, 3-tier responsive FormaUI Workbench shell (`SPEC-04-R3.1` v2).
//!
//! Zero HTML/CSS/JS — built entirely with `forma-rust-dsl` real widgets across:
//! - Desktop (`width >= 960`): 3-column IDE Workbench
//! - Tablet (`640 <= width < 960`): 2-column adaptive Workbench
//! - Mobile (`width < 640`): SafeArea-aware header + full-width page + 4-tab bottom navigation bar
//!
//! Every button, tab, tree node, chip, knob stepper, addon switch, and Command Palette item is
//! wired through `forma_rust_dsl::mount::bind` into a live `pending_actions` queue drained after
//! each `shell_engine.tick_with_inputs(...)`.

use std::cell::RefCell;
use std::collections::BTreeSet;
use std::rc::Rc;
use std::sync::Arc;

use forma_design::dlp::ButtonOrder;
#[cfg(any(not(target_arch = "wasm32"), feature = "full-showcase"))]
use forma_design::primitives::TriggerIntent;
use forma_design::{Platform, SafeAreaInsets, TabsState, WindowDecoration};
#[cfg(any(not(target_arch = "wasm32"), feature = "full-showcase"))]
use forma_kernel::Paint;
#[cfg(any(not(target_arch = "wasm32"), feature = "full-showcase"))]
use forma_kernel::contrast_ratio;
use forma_kernel::{
    AccessibilityTree, Affine2D, BackendKind, ColorRole, FoldPosture, FormaError, FrameStats,
    ImageBuffer, ImageFit, Key, ListenerId, LuminanceStats, NodeId, PixelBuffer, ReactiveGraph,
    RecordedSceneFrame, Rect, RenderBackend, RenderCapabilities, Role, SceneItem, Stroke,
};
use forma_layout::{Point, Size};
use forma_render::CpuBackend;
use forma_runtime::{
    CustomPaint, EngineInput, ExtendedEngineInput, FrameEngine, NavigationOutcome, Router,
    normalize_route, resolve_effective_root_insets,
};
use forma_rust_dsl::mount::{Mounted, bind, mount, sync_semantics, unmount, update};
use forma_rust_dsl::view::{Align, Button, Direction, Element, Justify, Text, View};
use forma_rust_dsl::widgets::{Badge, BadgeTone, Chip, SearchInput, Tabs, TreeNode, TreeView};
#[cfg(any(not(target_arch = "wasm32"), feature = "full-showcase"))]
use forma_rust_dsl::widgets::{Card, CodeView, Divider};
#[cfg(feature = "json-export")]
use serde_json::{Value, json};

use crate::addons::{
    ALL_PLATFORMS, AddonState, AlignmentOption, BrandMode, DevicePreset, InspectorFlags,
    LocaleOption, ThemeMode, default_host_platform, platform_slug,
};
use crate::catalog::{DefaultCatalog, FrontendKind, UseCaseCatalog, UseCaseEntry};
use crate::knobs::KnobValue;
use crate::preview::PreviewViewport;
use crate::router::RouterState;

/// Default workbench window width (logical dp).
pub const WORKBENCH_WIDTH: u32 = 1120;
/// Default workbench window height (logical dp).
pub const WORKBENCH_HEIGHT: u32 = 700;

const DESKTOP_MIN_W: u32 = 960;
const TABLET_MIN_W: u32 = 640;
const PREVIEW_CLICK_SLOP_DP: f32 = 8.0;
#[cfg(not(target_arch = "wasm32"))]
const INSPECTOR_TAB_COUNT: usize = 5;
#[cfg(target_arch = "wasm32")]
const INSPECTOR_TAB_COUNT: usize = 4;
#[cfg(not(target_arch = "wasm32"))]
const DEFAULT_ATTACH_ENDPOINT: &str = "127.0.0.1:7777";

const CURATED_SWATCHES: [[u8; 4]; 6] = [
    [37, 99, 235, 255],  // Blue
    [124, 58, 237, 255], // Indigo
    [194, 65, 12, 255],  // Sunset Amber
    [15, 118, 110, 255], // Teal
    [22, 163, 74, 255],  // Green
    [190, 24, 93, 255],  // Rose
];

#[derive(Copy, Clone, Debug, Eq, PartialEq)]
enum ShellLayoutMode {
    Desktop,
    Tablet,
    Mobile,
}

impl ShellLayoutMode {
    fn from_width(width: u32) -> Self {
        if width >= DESKTOP_MIN_W {
            Self::Desktop
        } else if width >= TABLET_MIN_W {
            Self::Tablet
        } else {
            Self::Mobile
        }
    }
}

/// Resolved DLP-derived palette and anatomy used across all shell chrome.
#[derive(Copy, Clone, Debug)]
struct ShellPalette {
    chrome_bg: [u8; 4],
    panel_bg: [u8; 4],
    stage_bg: [u8; 4],
    ink: [u8; 4],
    muted: [u8; 4],
    border: [u8; 4],
    accent: [u8; 4],
    on_accent: [u8; 4],
    danger: [u8; 4],
    radius_sm: f32,
    #[cfg(any(not(target_arch = "wasm32"), feature = "full-showcase"))]
    radius_md: f32,
    border_w: f32,
    window_decoration: WindowDecoration,
    button_order: ButtonOrder,
}

impl ShellPalette {
    fn from_preview(preview: &PreviewViewport) -> Self {
        let tokens = preview.resolved_tokens();
        let addons = preview.addons();
        let profile = addons.platform.profile();
        let bg = tokens.get(ColorRole::Background);
        let surface = tokens.get(ColorRole::Surface);
        let elevated = tokens.get(ColorRole::Elevated);
        let border = if addons.theme == ThemeMode::HighContrast {
            [255, 255, 0, 255]
        } else if addons.brand == BrandMode::CustomStyle {
            [0, 245, 255, 255]
        } else {
            tokens.get(ColorRole::Border)
        };
        let radii = preview.theme().radii;
        let border_w =
            if addons.theme == ThemeMode::HighContrast || addons.brand == BrandMode::CustomStyle {
                2.0
            } else {
                1.0
            };
        Self {
            chrome_bg: elevated,
            panel_bg: surface,
            stage_bg: bg,
            ink: tokens.get(ColorRole::Text),
            muted: tokens.get(ColorRole::TextMuted),
            border,
            accent: tokens.get(ColorRole::Accent),
            on_accent: tokens.get(ColorRole::OnAccent),
            danger: tokens.get(ColorRole::Danger),
            radius_sm: radii.sm.max(0.0),
            #[cfg(any(not(target_arch = "wasm32"), feature = "full-showcase"))]
            radius_md: radii.md.max(0.0),
            border_w,
            window_decoration: profile.window_decoration,
            button_order: profile.anatomy.button_order,
        }
    }
}

fn physical_dims(logical_w: u32, logical_h: u32, scale: f32) -> (u16, u16) {
    let eff = if scale.is_finite() && scale > 0.0 {
        f64::from(scale)
    } else {
        1.0
    };
    let pw = (f64::from(logical_w.max(1)) * eff)
        .round()
        .clamp(1.0, f64::from(u16::MAX)) as u16;
    let ph = (f64::from(logical_h.max(1)) * eff)
        .round()
        .clamp(1.0, f64::from(u16::MAX)) as u16;
    (pw, ph)
}

/// Private DPR-scaling wrapper around [`CpuBackend`] keeping shell layout in logical dp
/// while rasterizing directly into a native physical pixel buffer.
struct ScaledCpuBackend {
    inner: CpuBackend,
    dpr: f32,
    scale_x: f32,
    scale_y: f32,
}

impl ScaledCpuBackend {
    fn new(logical_w: u32, logical_h: u32, scale: f32) -> Self {
        let eff = if scale.is_finite() && scale > 0.0 {
            scale
        } else {
            1.0
        };
        let (pw, ph) = physical_dims(logical_w, logical_h, eff);
        Self {
            inner: CpuBackend::new(pw, ph),
            dpr: eff,
            scale_x: eff,
            scale_y: eff,
        }
    }

    fn with_physical_dims(
        physical_w: u16,
        physical_h: u16,
        scale_x: f32,
        scale_y: f32,
        dpr: f32,
    ) -> Self {
        Self {
            inner: CpuBackend::new(physical_w.max(1), physical_h.max(1)),
            dpr,
            scale_x,
            scale_y,
        }
    }

    fn is_identity(&self) -> bool {
        (self.scale_x - 1.0).abs() <= f32::EPSILON && (self.scale_y - 1.0).abs() <= f32::EPSILON
    }

    fn wrap_frame(&self, frame: &RecordedSceneFrame) -> RecordedSceneFrame {
        let mut items = Vec::with_capacity(frame.items.len() + 2);
        items.push(SceneItem::PushLayer {
            clip: None,
            opacity: 1.0,
            transform: Affine2D([
                f64::from(self.scale_x),
                0.0,
                0.0,
                f64::from(self.scale_y),
                0.0,
                0.0,
            ]),
        });
        items.extend(frame.items.iter().cloned());
        items.push(SceneItem::PopLayer);
        RecordedSceneFrame {
            frame_index: frame.frame_index,
            items,
        }
    }

    fn scale_rect(&self, r: Rect) -> Rect {
        Rect {
            x: r.x * self.scale_x,
            y: r.y * self.scale_y,
            width: r.width * self.scale_x,
            height: r.height * self.scale_y,
        }
    }
}

impl RenderBackend for ScaledCpuBackend {
    fn backend_kind(&self) -> BackendKind {
        self.inner.backend_kind()
    }

    fn capabilities(&self) -> RenderCapabilities {
        self.inner.capabilities()
    }

    fn submit_frame(&mut self, frame: &RecordedSceneFrame) -> Result<FrameStats, FormaError> {
        if self.is_identity() {
            self.inner.submit_frame(frame)
        } else {
            self.inner.submit_frame(&self.wrap_frame(frame))
        }
    }

    fn submit_frame_damaged(
        &mut self,
        frame: &RecordedSceneFrame,
        damage: &[Rect],
    ) -> Result<FrameStats, FormaError> {
        if self.is_identity() {
            self.inner.submit_frame_damaged(frame, damage)
        } else {
            // Avoid partial-damage coordinate mismatch against logical-dp damage rects.
            self.inner.submit_frame(&self.wrap_frame(frame))
        }
    }

    fn readback_rgba(&mut self, region: Option<Rect>) -> Result<PixelBuffer, FormaError> {
        let scaled = if self.is_identity() {
            region
        } else {
            region.map(|r| self.scale_rect(r))
        };
        self.inner.readback_rgba(scaled)
    }

    fn sample_luminance_stats(&self, region: Rect) -> Option<LuminanceStats> {
        let scaled = if self.is_identity() {
            region
        } else {
            self.scale_rect(region)
        };
        self.inner.sample_luminance_stats(scaled)
    }

    fn on_resize(&mut self, width: u16, height: u16) {
        let (pw, ph) = physical_dims(u32::from(width), u32::from(height), self.dpr);
        self.inner.resize(pw, ph);
        self.scale_x = self.dpr;
        self.scale_y = self.dpr;
    }

    fn register_font_bytes(&mut self, font_id: u64, bytes: Arc<[u8]>) -> Result<(), FormaError> {
        self.inner.register_font_bytes(font_id, bytes)
    }
}

/// Complete self-hosted FormaUI Workbench application owning both the shell `FrameEngine`
/// and the persistent isolated `PreviewViewport`.
pub struct WorkbenchApp {
    catalog: DefaultCatalog,
    shell_graph: ReactiveGraph,
    pub(crate) shell_engine: FrameEngine,
    shell_mounted: Mounted,
    shell_listeners: Vec<ListenerId>,
    pending_actions: Rc<RefCell<Vec<String>>>,
    pub(crate) preview: PreviewViewport,
    router: Router,
    search_query: String,
    inspector_tab: usize,
    mobile_tab: usize,
    #[cfg(any(not(target_arch = "wasm32"), feature = "full-showcase"))]
    tablet_show_inspector: bool,
    command_palette_open: bool,
    expanded_groups: BTreeSet<String>,
    safe_area: SafeAreaInsets,
    fold_posture: FoldPosture,
    #[cfg(not(target_arch = "wasm32"))]
    attach_endpoint: String,
    #[cfg(not(target_arch = "wasm32"))]
    attach_status: String,
    #[cfg(not(target_arch = "wasm32"))]
    attach_last_snapshot: String,
    width: u32,
    height: u32,
    physical_size: (u16, u16),
    scale_factor: f32,
    preview_primary_press: Option<(f32, f32)>,
}

impl WorkbenchApp {
    /// Construct a fresh workbench targeting the host platform DLP and default safe area.
    ///
    /// # Errors
    /// Returns [`FormaError`] if shell or preview initialization fails.
    pub fn new(width: u32, height: u32) -> Result<Self, FormaError> {
        let host = default_host_platform();
        Self::new_for_platform(host, width, height, SafeAreaInsets::for_platform(host))
    }

    /// Construct a fresh workbench explicitly configured for a target platform and safe area.
    ///
    /// # Errors
    /// Returns [`FormaError`] if shell or preview initialization fails.
    pub fn new_for_platform(
        platform: Platform,
        width: u32,
        height: u32,
        safe_area: SafeAreaInsets,
    ) -> Result<Self, FormaError> {
        let catalog = DefaultCatalog::new();
        let initial =
            catalog
                .entries()
                .first()
                .cloned()
                .ok_or_else(|| FormaError::InvalidOperation {
                    reason: String::from("workbench catalog is empty"),
                })?;
        let addons = AddonState {
            platform,
            device: if width < TABLET_MIN_W {
                DevicePreset::Compact
            } else {
                DevicePreset::Medium
            },
            ..AddonState::default()
        };
        Self::build(catalog, initial, addons, width, height, safe_area)
    }

    /// Construct a workbench restored from a serialized `RouterState` hash (`SPEC-04-AC8`).
    ///
    /// # Errors
    /// Returns [`FormaError`] if parsing, lookup, knob restore, or rendering fails.
    pub fn from_router_hash(hash: &str, width: u32, height: u32) -> Result<Self, FormaError> {
        let canonical = canonical_router_hash(hash)?;
        let _ = Router::new(&canonical)?;
        let state = RouterState::parse_hash(&canonical)?;
        let catalog = DefaultCatalog::new();
        let entry =
            catalog
                .find(&state.case_id)
                .cloned()
                .ok_or_else(|| FormaError::InvalidOperation {
                    reason: format!("unknown story `{}`", state.case_id),
                })?;
        let safe_area = SafeAreaInsets::for_platform(state.addons.platform);
        let mut app = Self::build(catalog, entry, state.addons, width, height, safe_area)?;
        app.preview.apply_encoded_knobs(&state.knobs)?;
        app.sync_shell()?;
        Ok(app)
    }

    fn build(
        catalog: DefaultCatalog,
        initial: UseCaseEntry,
        addons: AddonState,
        width: u32,
        height: u32,
        safe_area: SafeAreaInsets,
    ) -> Result<Self, FormaError> {
        let w = width.max(320);
        let h = height.max(320);
        let preview = PreviewViewport::new(initial, addons)?;
        let shell_graph = ReactiveGraph::new();
        let mut shell_engine = FrameEngine::new(Size {
            width: w as f32,
            height: h as f32,
        });
        let physical_size = physical_dims(w, h, 1.0);
        shell_engine.set_backend(Box::new(ScaledCpuBackend::new(w, h, 1.0)));

        let mut expanded_groups = BTreeSet::new();
        expanded_groups.insert(String::from("group-rust"));
        expanded_groups.insert(String::from("group-ts"));

        let fold_posture = FoldPosture::default();
        let ctx = ShellRenderCtx {
            catalog: &catalog,
            preview: &preview,
            search_query: "",
            inspector_tab: 0,
            #[cfg(any(not(target_arch = "wasm32"), feature = "full-showcase"))]
            mobile_tab: 0,
            #[cfg(any(not(target_arch = "wasm32"), feature = "full-showcase"))]
            tablet_show_inspector: false,
            command_palette_open: false,
            expanded_groups: &expanded_groups,
            safe_area,
            fold_posture,
            #[cfg(not(target_arch = "wasm32"))]
            attach_endpoint: DEFAULT_ATTACH_ENDPOINT,
            #[cfg(not(target_arch = "wasm32"))]
            attach_status: "Idle",
            #[cfg(not(target_arch = "wasm32"))]
            attach_last_snapshot: "(none)",
            width: w,
            height: h,
        };
        let palette = ShellPalette::from_preview(&preview);
        apply_shell_theme(&mut shell_engine, &preview, &palette);
        shell_engine.set_safe_area(safe_area)?;
        shell_engine.set_fold_posture(fold_posture)?;
        let view = build_shell_view(&ctx, &palette);
        let shell_mounted = mount(&mut shell_engine, None, &view)?;
        sync_semantics(&mut shell_engine, &shell_mounted.semantics)?;
        let _ = shell_engine.tick(&shell_graph, shell_mounted.root)?;

        let initial_hash = RouterState::capture(
            preview.active_case().id.clone(),
            preview.knobs(),
            preview.addons(),
        )
        .to_hash();
        let router = Router::new(&initial_hash)?;

        let mut app = Self {
            catalog,
            shell_graph,
            shell_engine,
            shell_mounted,
            shell_listeners: Vec::new(),
            pending_actions: Rc::new(RefCell::new(Vec::new())),
            preview,
            router,
            search_query: String::new(),
            inspector_tab: 0,
            mobile_tab: 0,
            #[cfg(any(not(target_arch = "wasm32"), feature = "full-showcase"))]
            tablet_show_inspector: false,
            command_palette_open: false,
            expanded_groups,
            safe_area,
            fold_posture,
            #[cfg(not(target_arch = "wasm32"))]
            attach_endpoint: String::from(DEFAULT_ATTACH_ENDPOINT),
            #[cfg(not(target_arch = "wasm32"))]
            attach_status: String::from("Idle"),
            #[cfg(not(target_arch = "wasm32"))]
            attach_last_snapshot: String::from("(none)"),
            width: w,
            height: h,
            physical_size,
            scale_factor: 1.0,
            preview_primary_press: None,
        };
        app.rebind_shell_actions();
        Ok(app)
    }

    /// Borrow the story catalog.
    #[must_use]
    pub fn catalog(&self) -> &DefaultCatalog {
        &self.catalog
    }

    /// Borrow the persistent live preview viewport.
    #[must_use]
    pub fn preview(&self) -> &PreviewViewport {
        &self.preview
    }

    /// Mutable borrow of the persistent live preview viewport.
    pub fn preview_mut(&mut self) -> &mut PreviewViewport {
        &mut self.preview
    }

    /// Capture current router state.
    #[must_use]
    pub fn router_state(&self) -> RouterState {
        RouterState::capture(
            self.preview.active_case().id.clone(),
            self.preview.knobs(),
            self.preview.addons(),
        )
    }

    /// Borrow the framework navigation router owning stack, validation, and back history.
    #[must_use]
    pub const fn router(&self) -> &Router {
        &self.router
    }

    /// Most recent frame counter reported by the shell `FrameEngine`.
    #[must_use]
    pub fn shell_last_frame(&self) -> Option<u64> {
        self.shell_engine.last_report().map(|r| r.frame)
    }

    /// Navigate to a hash route, validating syntax, control chars, and story existence before
    /// mutating live workbench state or router history.
    ///
    /// # Errors
    /// Returns [`FormaError`] if the route is malformed, unknown, or fails to restore.
    pub fn navigate_hash(&mut self, hash: &str) -> Result<NavigationOutcome, FormaError> {
        let canonical = canonical_router_hash(hash)?;
        let state = RouterState::parse_hash(&canonical)?;
        let entry = self.catalog.find(&state.case_id).cloned().ok_or_else(|| {
            FormaError::InvalidOperation {
                reason: format!("unknown story `{}`", state.case_id),
            }
        })?;
        self.preview.load_case(entry)?;
        self.preview.apply_addons(state.addons)?;
        self.preview.apply_encoded_knobs(&state.knobs)?;
        let outcome = self.router.push(&canonical)?;
        self.sync_shell()?;
        Ok(outcome)
    }

    /// Pop the previous story route from the navigation router.
    ///
    /// Pre-validates `RouterState::parse_hash` and `catalog.find(&state.case_id)` before calling
    /// `router.pop()`, guaranteeing a failed lookup never mutates the stack.
    ///
    /// # Errors
    /// Returns [`FormaError`] if the previous route cannot be parsed or restored.
    pub fn navigate_back(&mut self) -> Result<bool, FormaError> {
        let entries = self.router.to_entries();
        if entries.len() <= 1 {
            return Ok(false);
        }
        let prev_route = entries[entries.len() - 2].clone();
        let state = RouterState::parse_hash(&prev_route)?;
        let entry = self.catalog.find(&state.case_id).cloned().ok_or_else(|| {
            FormaError::InvalidOperation {
                reason: format!("unknown story `{}`", state.case_id),
            }
        })?;
        let current_before = self.router.current_route();
        match self.router.pop()? {
            NavigationOutcome::Popped { .. } => {
                let restore = (|| -> Result<(), FormaError> {
                    self.preview.load_case(entry)?;
                    self.preview.apply_addons(state.addons)?;
                    self.preview.apply_encoded_knobs(&state.knobs)?;
                    self.sync_shell()
                })();
                if let Err(err) = restore {
                    let _ = self.router.push(&current_before);
                    return Err(err);
                }
                Ok(true)
            }
            _ => Ok(false),
        }
    }

    /// Serialize current router state as a URL hash string.
    #[must_use]
    pub fn router_hash(&self) -> String {
        self.router_state().to_hash()
    }

    /// Active shell dimensions `(width, height)`.
    #[must_use]
    pub const fn dimensions(&self) -> (u32, u32) {
        (self.width, self.height)
    }

    /// Active native display scale factor (`1.0` by default).
    #[must_use]
    pub const fn scale_factor(&self) -> f32 {
        self.scale_factor
    }

    /// Update the native display scale factor without altering logical dp layout dimensions.
    ///
    /// # Errors
    /// Returns [`FormaError::InvalidOperation`] if `scale` is not finite or `<= 0.0`,
    /// or propagates shell sync errors when the scale changes.
    pub fn set_scale_factor(&mut self, scale: f32) -> Result<(), FormaError> {
        if !scale.is_finite() || scale <= 0.0 {
            return Err(FormaError::InvalidOperation {
                reason: format!("scale factor must be finite and > 0.0, got {scale}"),
            });
        }
        if (self.scale_factor - scale).abs() <= f32::EPSILON {
            return Ok(());
        }
        let physical_size = physical_dims(self.width, self.height, scale);
        self.shell_engine.set_viewport(Size {
            width: self.width as f32,
            height: self.height as f32,
        })?;
        self.shell_engine.set_scale_factor(scale)?;
        self.scale_factor = scale;
        self.physical_size = physical_size;
        self.shell_engine
            .set_backend(Box::new(ScaledCpuBackend::new(
                self.width,
                self.height,
                scale,
            )));
        self.sync_shell()
    }

    /// Configure native physical framebuffer dimensions together with display scale factor,
    /// keeping logical layout in dp (so phone displays remain in `Mobile` layout while
    /// rasterizing crisp native pixels).
    ///
    /// # Errors
    /// Returns [`FormaError::InvalidOperation`] if `scale` is non-finite/`<= 0.0` or either
    /// physical dimension is `0`, or propagates viewport/shell sync errors.
    pub fn set_surface_scale(
        &mut self,
        physical_w: u32,
        physical_h: u32,
        scale: f32,
    ) -> Result<(), FormaError> {
        if !scale.is_finite() || scale <= 0.0 || physical_w == 0 || physical_h == 0 {
            return Err(FormaError::InvalidOperation {
                reason: format!(
                    "surface scale requires finite scale > 0 and non-zero dims, got {physical_w}x{physical_h} @ {scale}"
                ),
            });
        }
        let pw = physical_w.clamp(1, u32::from(u16::MAX)) as u16;
        let ph = physical_h.clamp(1, u32::from(u16::MAX)) as u16;
        let logical_w = (f64::from(pw) / f64::from(scale))
            .round()
            .clamp(320.0, f64::from(u16::MAX)) as u32;
        let logical_h = (f64::from(ph) / f64::from(scale))
            .round()
            .clamp(320.0, f64::from(u16::MAX)) as u32;
        if self.width == logical_w
            && self.height == logical_h
            && self.physical_size == (pw, ph)
            && (self.scale_factor - scale).abs() <= f32::EPSILON
        {
            return Ok(());
        }
        self.shell_engine.set_viewport(Size {
            width: logical_w as f32,
            height: logical_h as f32,
        })?;
        self.shell_engine.set_scale_factor(scale)?;
        // Derive per-axis scale from rounded logical dp so pixels fill the buffer edge-to-edge.
        let scale_x = (f64::from(pw) / f64::from(logical_w)) as f32;
        let scale_y = (f64::from(ph) / f64::from(logical_h)) as f32;
        self.width = logical_w;
        self.height = logical_h;
        self.physical_size = (pw, ph);
        self.scale_factor = scale;
        self.shell_engine
            .set_backend(Box::new(ScaledCpuBackend::with_physical_dims(
                pw, ph, scale_x, scale_y, scale,
            )));
        self.sync_shell()
    }

    /// Active mobile bottom navigation tab (`0=Preview, 1=Catalog, 2=Knobs, 3=Addons`).
    #[must_use]
    pub const fn mobile_tab(&self) -> usize {
        self.mobile_tab
    }

    /// Select the active mobile bottom navigation tab (`0=Preview, 1=Catalog, 2=Knobs, 3=Addons`).
    ///
    /// # Errors
    /// Returns [`FormaError`] if shell sync fails.
    pub fn set_mobile_tab(&mut self, index: usize) -> Result<(), FormaError> {
        self.mobile_tab = index.min(3);
        self.sync_shell()
    }

    /// Whether the floating Command Palette overlay is currently open.
    #[must_use]
    pub const fn command_palette_open(&self) -> bool {
        self.command_palette_open
    }

    /// Toggle the floating Command Palette overlay.
    ///
    /// # Errors
    /// Returns [`FormaError`] if shell sync fails.
    pub fn toggle_command_palette(&mut self) -> Result<(), FormaError> {
        self.command_palette_open = !self.command_palette_open;
        self.sync_shell()
    }

    /// Update the active shell [`SafeAreaInsets`] (for notch/home-indicator/IME devices).
    ///
    /// # Errors
    /// Returns [`FormaError`] if `safe_area` is invalid or shell sync fails.
    pub fn set_safe_area(&mut self, safe_area: SafeAreaInsets) -> Result<(), FormaError> {
        let normalized = safe_area.validated_normalized()?;
        self.shell_engine.set_safe_area(normalized)?;
        self.safe_area = normalized;
        self.sync_shell()
    }

    /// Update the active shell [`FoldPosture`] (for foldable hinge avoidance).
    ///
    /// # Errors
    /// Returns [`FormaError`] if `posture` is invalid or shell sync fails.
    pub fn set_fold_posture(&mut self, posture: FoldPosture) -> Result<(), FormaError> {
        posture.validate()?;
        let canonical = posture.canonicalized();
        self.shell_engine.set_fold_posture(canonical)?;
        self.fold_posture = canonical;
        self.sync_shell()
    }

    /// Read the active shell [`FoldPosture`].
    #[must_use]
    pub const fn fold_posture(&self) -> FoldPosture {
        self.fold_posture
    }

    /// Access the shell engine's live accessibility tree (for Web ARIA / native AX sync).
    #[must_use]
    pub fn shell_ax(&self) -> &AccessibilityTree {
        self.shell_engine.ax()
    }

    /// Return the currently focused node in the shell engine, if any.
    #[must_use]
    pub fn shell_focus(&self) -> Option<NodeId> {
        self.shell_engine.focus()
    }

    /// Return the shell engine's latest IME cursor rect (world logical dp).
    #[must_use]
    pub fn shell_ime_cursor_rect(&self) -> Option<forma_runtime::ImeCursorRect> {
        self.shell_engine.ime_cursor_rect()
    }

    /// Return the world-space center `(cx, cy)` of the first mounted `Role::TextInput` node.
    #[must_use]
    pub fn text_input_center(&self) -> Option<(f32, f32)> {
        self.shell_engine
            .ax()
            .entries()
            .find(|(_, entry)| entry.role == Role::TextInput)
            .and_then(|(node, _)| {
                let rect = self.shell_engine.world_rect(node)?;
                (rect.width > 0.0 && rect.height > 0.0)
                    .then_some((rect.x + rect.width * 0.5, rect.y + rect.height * 0.5))
            })
    }

    /// Return the world-space center `(cx, cy)` of a mounted shell action node by name.
    #[must_use]
    pub fn action_center(&self, action_name: &str) -> Option<(f32, f32)> {
        let act = self
            .shell_mounted
            .actions
            .iter()
            .find(|a| a.name == action_name)?;
        let rect = self.shell_engine.world_rect(act.node)?;
        Some((rect.x + rect.width * 0.5, rect.y + rect.height * 0.5))
    }

    /// Synthesize a real `PointerDown` + `PointerUp` click at `(x, y)` through the shell engine.
    ///
    /// # Errors
    /// Returns [`FormaError`] if ticking or executing the triggered action fails.
    pub fn click_shell(&mut self, x: f32, y: f32) -> Result<(), FormaError> {
        let down = EngineInput {
            event_type: forma_kernel::EventType::PointerDown,
            source: forma_kernel::InputSource::Human,
            at: Point { x, y },
            delta: 0.0,
            key: None,
            shift: false,
        };
        let up = EngineInput {
            event_type: forma_kernel::EventType::PointerUp,
            ..down
        };
        self.dispatch_shell_inputs(&[down, up])
    }

    /// Handle a keyboard event in the shell (`Escape` closes Command Palette; others forwarded).
    ///
    /// # Errors
    /// Returns [`FormaError`] if ticking or forwarding fails.
    pub fn handle_key(&mut self, key: Key, shift: bool) -> Result<(), FormaError> {
        if key == Key::Escape && self.command_palette_open {
            self.command_palette_open = false;
            return self.sync_shell();
        }
        let input = EngineInput {
            event_type: forma_kernel::EventType::KeyDown,
            source: forma_kernel::InputSource::Human,
            at: Point { x: 0.0, y: 0.0 },
            delta: 0.0,
            key: Some(key),
            shift,
        };
        self.dispatch_shell_inputs(&[input])
    }

    /// Resize the outer workbench shell without destroying the preview instance.
    ///
    /// # Errors
    /// Returns [`FormaError`] if viewport update or shell sync fails.
    pub fn resize(&mut self, width: u32, height: u32) -> Result<(), FormaError> {
        let w = width.max(320);
        let h = height.max(320);
        if w == self.width && h == self.height {
            return Ok(());
        }
        self.width = w;
        self.height = h;
        self.physical_size = physical_dims(w, h, self.scale_factor);
        self.shell_engine.set_viewport(Size {
            width: w as f32,
            height: h as f32,
        })?;
        self.shell_engine
            .set_backend(Box::new(ScaledCpuBackend::new(w, h, self.scale_factor)));
        self.sync_shell()
    }

    /// Switch the active story by ID.
    ///
    /// # Errors
    /// Returns [`FormaError`] if the story ID is unknown or mounting fails.
    pub fn select_case(&mut self, case_id: &str) -> Result<(), FormaError> {
        let entry =
            self.catalog
                .find(case_id)
                .cloned()
                .ok_or_else(|| FormaError::InvalidOperation {
                    reason: format!("unknown story `{case_id}`"),
                })?;
        self.preview.load_case(entry)?;
        let next = self.router_state().to_hash();
        let _ = self.router.push(&next)?;
        self.sync_shell()
    }

    /// Update a knob on the active story without destroying the preview engine.
    ///
    /// # Errors
    /// Returns [`FormaError`] if updating or syncing fails.
    pub fn set_knob(&mut self, name: &str, value: KnobValue) -> Result<(), FormaError> {
        self.preview.set_knob(name, value)?;
        self.sync_shell()
    }

    /// Reset all knobs on the active story to their declared defaults.
    ///
    /// # Errors
    /// Returns [`FormaError`] if resetting or syncing fails.
    pub fn reset_knobs(&mut self) -> Result<(), FormaError> {
        let active_id = self.preview.active_case().id.clone();
        if let Some(entry) = self.catalog.find(&active_id).cloned() {
            self.preview.load_case(entry)?;
            self.sync_shell()?;
        }
        Ok(())
    }

    /// Switch target platform DLP (`PlatformDlpAddon`).
    ///
    /// # Errors
    /// Returns [`FormaError`] if applying addons fails.
    pub fn set_platform(&mut self, platform: Platform) -> Result<(), FormaError> {
        let mut addons = self.preview.addons();
        addons.platform = platform;
        self.preview.apply_addons(addons)?;
        self.sync_shell()
    }

    /// Switch theme mode (`Light` / `Dark` / `HighContrast`).
    ///
    /// # Errors
    /// Returns [`FormaError`] if applying addons fails.
    pub fn set_theme(&mut self, theme: ThemeMode) -> Result<(), FormaError> {
        let mut addons = self.preview.addons();
        addons.theme = theme;
        self.preview.apply_addons(addons)?;
        self.sync_shell()
    }

    /// Override OS dynamic accent RGBA (e.g. Android Material You) and re-render shell/preview.
    ///
    /// # Errors
    /// Returns [`FormaError`] if applying addons fails.
    pub fn set_dynamic_accent(&mut self, accent: Option<[u8; 4]>) -> Result<(), FormaError> {
        let mut addons = self.preview.addons();
        addons.dynamic_accent = accent;
        self.preview.apply_addons(addons)?;
        self.sync_shell()
    }

    /// Forward OS reduced-motion preference (`EI-05`) into both preview and shell engines.
    ///
    /// # Errors
    /// Returns [`FormaError`] if applying addons fails.
    pub fn set_reduced_motion(&mut self, reduced_motion: bool) -> Result<(), FormaError> {
        let mut addons = self.preview.addons();
        addons.reduced_motion = reduced_motion;
        self.preview.apply_addons(addons)?;
        self.sync_shell()
    }

    /// Forward OS glass-opacity preference (`0.0..=1.0`) into both preview and shell engines.
    ///
    /// # Errors
    /// Returns [`FormaError::InvalidOperation`] if `opacity` is non-finite or outside `0.0..=1.0`.
    pub fn set_glass_opacity(&mut self, opacity: f32) -> Result<(), FormaError> {
        if !opacity.is_finite() || !(0.0..=1.0).contains(&opacity) {
            return Err(FormaError::InvalidOperation {
                reason: String::from("glass_opacity must be finite and within 0.0..=1.0"),
            });
        }
        let mut addons = self.preview.addons();
        addons.glass_opacity = Some(opacity);
        self.preview.apply_addons(addons)?;
        self.sync_shell()
    }

    /// Apply theme mode, reduced-motion, and dynamic accent together in one rebuild/sync pass.
    ///
    /// # Errors
    /// Returns [`FormaError`] if applying addons fails.
    pub fn apply_os_appearance(
        &mut self,
        theme: ThemeMode,
        reduced_motion: bool,
        dynamic_accent: Option<[u8; 4]>,
    ) -> Result<(), FormaError> {
        let mut addons = self.preview.addons();
        addons.theme = theme;
        addons.reduced_motion = reduced_motion;
        addons.dynamic_accent = dynamic_accent;
        self.preview.apply_addons(addons)?;
        self.sync_shell()
    }

    /// Switch brand strategy (`NativeFirst` / `BrandAdaptive` / `DtcgJson` / `CustomStyle`).
    ///
    /// # Errors
    /// Returns [`FormaError`] if applying addons fails.
    pub fn set_brand(&mut self, brand: BrandMode) -> Result<(), FormaError> {
        let mut addons = self.preview.addons();
        addons.brand = brand;
        self.preview.apply_addons(addons)?;
        self.sync_shell()
    }

    /// Switch preview device frame preset.
    ///
    /// # Errors
    /// Returns [`FormaError`] if applying addons fails.
    pub fn set_device(&mut self, device: DevicePreset) -> Result<(), FormaError> {
        let mut addons = self.preview.addons();
        addons.device = device;
        self.preview.apply_addons(addons)?;
        self.sync_shell()
    }

    /// Set continuous text scale (`0.8..=3.0`).
    ///
    /// # Errors
    /// Returns [`FormaError`] if applying addons fails.
    pub fn set_text_scale(&mut self, scale: f32) -> Result<(), FormaError> {
        let mut addons = self.preview.addons();
        addons.text_scale = scale.clamp(0.8, 3.0);
        self.preview.apply_addons(addons)?;
        self.sync_shell()
    }

    /// Set active locale (`zh-CN` / `en-US` / `ar` RTL). Never alters platform DLP!
    ///
    /// # Errors
    /// Returns [`FormaError`] if applying addons fails.
    pub fn set_locale(&mut self, locale: LocaleOption) -> Result<(), FormaError> {
        let mut addons = self.preview.addons();
        addons.locale = locale;
        self.preview.apply_addons(addons)?;
        self.sync_shell()
    }

    /// Toggle inspector overlay & guide flags.
    ///
    /// # Errors
    /// Returns [`FormaError`] if applying addons fails.
    pub fn set_overlay(&mut self, overlay: InspectorFlags) -> Result<(), FormaError> {
        let mut addons = self.preview.addons();
        addons.overlay = overlay;
        self.preview.apply_addons(addons)?;
        self.sync_shell()
    }

    /// Set stage preview alignment (`TopLeft` / `Center` / `Stretch`).
    ///
    /// # Errors
    /// Returns [`FormaError`] if applying addons fails.
    pub fn set_alignment(&mut self, alignment: AlignmentOption) -> Result<(), FormaError> {
        let mut addons = self.preview.addons();
        addons.alignment = alignment;
        self.preview.apply_addons(addons)?;
        self.sync_shell()
    }

    /// Set zoom multiplier (`0.5..=2.0`) and pan offset.
    ///
    /// # Errors
    /// Returns [`FormaError`] if applying addons fails.
    pub fn set_zoom_pan(&mut self, zoom: f32, pan: (f32, f32)) -> Result<(), FormaError> {
        let mut addons = self.preview.addons();
        addons.zoom = zoom.clamp(0.5, 2.0);
        addons.pan = pan;
        self.preview.apply_addons(addons)?;
        self.sync_shell()
    }

    /// Select the active right-hand inspector tab (`0=Knobs, 1=Addons, 2=Tokens, 3=Log, 4=Attach`).
    ///
    /// # Errors
    /// Returns [`FormaError`] if shell sync fails.
    pub fn set_inspector_tab(&mut self, index: usize) -> Result<(), FormaError> {
        self.inspector_tab = index.min(INSPECTOR_TAB_COUNT - 1);
        self.sync_shell()
    }

    /// Update the loopback-only `Attach` inspector endpoint.
    ///
    /// Rejects non-loopback hosts without attempting any network I/O.
    ///
    /// # Errors
    /// Returns [`FormaError::CapabilityDenied`] if `endpoint` is not a loopback address.
    #[cfg(not(target_arch = "wasm32"))]
    pub fn set_attach_endpoint(&mut self, endpoint: &str) -> Result<(), FormaError> {
        let normalized = validate_loopback_endpoint(endpoint)?;
        self.attach_endpoint = normalized;
        self.attach_status = String::from("Ready (loopback verified)");
        self.sync_shell()
    }

    /// Snapshot `(endpoint, status, last_snapshot)` owned values for the `Attach` inspector tab.
    #[cfg(not(target_arch = "wasm32"))]
    #[must_use]
    pub fn attach_state(&self) -> (String, String, String) {
        (
            self.attach_endpoint.clone(),
            self.attach_status.clone(),
            self.attach_last_snapshot.clone(),
        )
    }

    /// Send a single NDJSON MCP JSON-RPC 2.0 `tools/call` (`forma/inspect_tree`) request to the
    /// configured loopback endpoint.
    ///
    /// # Errors
    /// Returns [`FormaError::CapabilityDenied`] if the endpoint is non-loopback or
    /// [`FormaError::InvalidOperation`] if the local endpoint is unreachable or returns invalid data.
    #[cfg(all(not(target_arch = "wasm32"), feature = "json-export"))]
    pub fn attach_snapshot(&mut self) -> Result<String, FormaError> {
        use std::io::{BufReader, Write};
        use std::net::{TcpStream, ToSocketAddrs};
        use std::time::Duration;

        let addr_str = validate_loopback_endpoint(&self.attach_endpoint)?;
        let addrs: Vec<_> = addr_str
            .to_socket_addrs()
            .map_err(|e| {
                self.attach_status = format!("Error: resolve failed ({e})");
                FormaError::InvalidOperation {
                    reason: format!("resolve loopback endpoint `{addr_str}`: {e}"),
                }
            })?
            .collect();
        if addrs.is_empty() || addrs.iter().any(|a| !a.ip().is_loopback()) {
            self.attach_status = String::from("Rejected: non-loopback address");
            return Err(FormaError::CapabilityDenied {
                extension: String::from("forma-workbench.attach"),
                reason: format!("non-loopback endpoint rejected: `{addr_str}`"),
            });
        }
        let target = addrs[0];
        let mut stream =
            TcpStream::connect_timeout(&target, Duration::from_millis(250)).map_err(|e| {
                self.attach_status = format!("Disconnected: {e}");
                FormaError::InvalidOperation {
                    reason: format!("connect `{target}`: {e}"),
                }
            })?;
        stream
            .set_read_timeout(Some(Duration::from_millis(500)))
            .map_err(|e| {
                self.attach_status = format!("Timeout setup error: {e}");
                FormaError::InvalidOperation {
                    reason: format!("set read timeout: {e}"),
                }
            })?;
        stream
            .set_write_timeout(Some(Duration::from_millis(500)))
            .map_err(|e| {
                self.attach_status = format!("Timeout setup error: {e}");
                FormaError::InvalidOperation {
                    reason: format!("set write timeout: {e}"),
                }
            })?;
        let request = serde_json::json!({
            "jsonrpc": ATTACH_JSONRPC_VERSION,
            "id": 1,
            "method": "tools/call",
            "params": {
                "name": forma_ax::TOOL_INSPECT_TREE,
                "arguments": {}
            }
        });
        let mut wire = serde_json::to_vec(&request).map_err(|e| {
            self.attach_status = format!("Encode error: {e}");
            FormaError::InvalidOperation {
                reason: format!("encode MCP JSON-RPC request: {e}"),
            }
        })?;
        wire.push(b'\n');
        stream
            .write_all(&wire)
            .and_then(|()| stream.flush())
            .map_err(|e| {
                self.attach_status = format!("Write error: {e}");
                FormaError::InvalidOperation {
                    reason: format!("write MCP JSON-RPC request: {e}"),
                }
            })?;
        let mut reader = BufReader::new(&stream);
        let line = read_bounded_attach_line(&mut reader).inspect_err(|e| {
            self.attach_status = format!("Read error: {e}");
        })?;
        let trimmed = decode_attach_reply(&line, 1).inspect_err(|e| {
            self.attach_status = format!("Protocol error: {e}");
        })?;
        self.attach_status = format!("Connected ({addr_str})");
        self.attach_last_snapshot = trimmed.chars().take(240).collect();
        self.sync_shell()?;
        Ok(trimmed)
    }

    /// Update the left catalog search filter.
    ///
    /// # Errors
    /// Returns [`FormaError`] if shell sync fails.
    pub fn set_search_query(&mut self, query: &str) -> Result<(), FormaError> {
        self.search_query = query.to_owned();
        self.sync_shell()
    }

    /// Click directly inside the preview viewport (in preview-local dp).
    ///
    /// # Errors
    /// Returns [`FormaError`] if forwarding or re-rendering fails.
    pub fn click_preview(&mut self, x: f32, y: f32) -> Result<(), FormaError> {
        self.preview.click(x, y)?;
        self.sync_shell()
    }

    /// Forward a key event directly into the preview viewport.
    ///
    /// # Errors
    /// Returns [`FormaError`] if forwarding or re-rendering fails.
    pub fn dispatch_preview_key(&mut self, key: Key, shift: bool) -> Result<(), FormaError> {
        self.preview.key_down(key, shift)?;
        self.sync_shell()
    }

    /// Forward a shell-level input event (from native macOS/Windows/Linux event pumps).
    ///
    /// # Errors
    /// Returns [`FormaError`] if ticking or forwarding fails.
    pub fn dispatch_shell_input(&mut self, input: EngineInput) -> Result<(), FormaError> {
        self.dispatch_shell_inputs(&[input])
    }

    /// Forward a batch of shell-level input events into the self-hosted workbench.
    ///
    /// # Errors
    /// Returns [`FormaError`] if ticking fails.
    pub fn dispatch_shell_inputs(&mut self, inputs: &[EngineInput]) -> Result<(), FormaError> {
        self.dispatch_shell_frame_inputs(inputs, &[])
    }

    /// Forward legacy and non-legacy extended inputs into the workbench in a single P0–P7 tick.
    ///
    /// Callers bridging Web queues should strip `EventType::Wheel` from `inputs` via
    /// `forma_platform::web::filter_frame_inputs` so `ExtendedEngineInput::Scroll` never scrolls twice.
    ///
    /// # Errors
    /// Returns [`FormaError`] if ticking or preview forwarding fails.
    pub fn dispatch_shell_frame_inputs(
        &mut self,
        inputs: &[EngineInput],
        extended: &[ExtendedEngineInput],
    ) -> Result<(), FormaError> {
        if inputs.is_empty() && extended.is_empty() {
            return Ok(());
        }
        self.pending_actions.borrow_mut().clear();
        let preview_rect = self.preview_frame_world_rect();
        let _ = self.shell_engine.tick_with_extended_inputs(
            &self.shell_graph,
            self.shell_mounted.root,
            inputs,
            extended,
        )?;
        let fired: Vec<String> = self.pending_actions.borrow_mut().drain(..).collect();

        let mut needs_sync = false;
        if !fired.is_empty() || self.command_palette_open {
            // Drop any pending press state if shell chrome or command palette consumed the gesture.
            if self.command_palette_open
                || inputs
                    .iter()
                    .any(|i| i.event_type == forma_kernel::EventType::PointerUp)
                || extended.iter().any(|e| match e {
                    ExtendedEngineInput::PointerEvent {
                        event_type: forma_kernel::EventType::PointerUp,
                        sample,
                        ..
                    } => {
                        sample.pointer_id == 0
                            && sample.button == Some(forma_kernel::MouseButton::Primary)
                    }
                    ExtendedEngineInput::CancelPointer { pointer_id: 0 } => true,
                    _ => false,
                })
            {
                self.preview_primary_press = None;
            }
            for action in fired {
                if self.execute_action(&action)? {
                    needs_sync = true;
                }
            }
        } else {
            let legacy_consumed = self.shell_engine.last_legacy_wheel_consumed();
            let extended_consumed = self.shell_engine.last_extended_scroll_consumed();
            let mut wheel_idx = 0usize;
            // Forward primary taps (within click slop) and unconsumed wheel events inside Preview Frame.
            for input in inputs {
                match input.event_type {
                    forma_kernel::EventType::PointerDown => {
                        self.preview_primary_press =
                            if preview_rect.is_some_and(|r| point_in_rect(input.at, r)) {
                                Some((input.at.x, input.at.y))
                            } else {
                                None
                            };
                    }
                    forma_kernel::EventType::PointerMove => {
                        if let Some((px, py)) = self.preview_primary_press
                            && (input.at.x - px).hypot(input.at.y - py) > PREVIEW_CLICK_SLOP_DP
                        {
                            self.preview_primary_press = None;
                        }
                    }
                    forma_kernel::EventType::PointerUp => {
                        let press = self.preview_primary_press.take();
                        if let Some((px, py)) = press
                            && (input.at.x - px).hypot(input.at.y - py) <= PREVIEW_CLICK_SLOP_DP
                            && let Some(rect) = preview_rect
                            && point_in_rect(input.at, rect)
                            && rect.width > 1.0
                            && rect.height > 1.0
                        {
                            let (pw, ph) = self.preview.dimensions();
                            let local_x = ((input.at.x - rect.x) / rect.width) * pw as f32;
                            let local_y = ((input.at.y - rect.y) / rect.height) * ph as f32;
                            self.preview.click(local_x, local_y)?;
                            needs_sync = true;
                        }
                    }
                    forma_kernel::EventType::Wheel => {
                        let consumed = legacy_consumed.get(wheel_idx).copied().unwrap_or(false);
                        wheel_idx += 1;
                        if !consumed
                            && input.delta != 0.0
                            && let Some(rect) = preview_rect
                            && point_in_rect(input.at, rect)
                        {
                            self.preview.wheel(input.delta)?;
                            needs_sync = true;
                        }
                    }
                    _ => {}
                }
            }
            let mut scroll_idx = 0usize;
            for item in extended {
                match item {
                    ExtendedEngineInput::PointerEvent {
                        event_type: forma_kernel::EventType::PointerDown,
                        sample,
                        ..
                    } => {
                        if sample.pointer_id == 0
                            && sample.button == Some(forma_kernel::MouseButton::Primary)
                        {
                            let at = Point {
                                x: sample.x,
                                y: sample.y,
                            };
                            self.preview_primary_press =
                                if preview_rect.is_some_and(|r| point_in_rect(at, r)) {
                                    Some((sample.x, sample.y))
                                } else {
                                    None
                                };
                        }
                    }
                    ExtendedEngineInput::PointerEvent {
                        event_type: forma_kernel::EventType::PointerMove,
                        sample,
                        ..
                    } => {
                        if sample.pointer_id == 0
                            && let Some((px, py)) = self.preview_primary_press
                            && (sample.x - px).hypot(sample.y - py) > PREVIEW_CLICK_SLOP_DP
                        {
                            self.preview_primary_press = None;
                        }
                    }
                    ExtendedEngineInput::PointerEvent {
                        event_type: forma_kernel::EventType::PointerUp,
                        sample,
                        ..
                    } => {
                        if sample.pointer_id == 0
                            && sample.button == Some(forma_kernel::MouseButton::Primary)
                        {
                            let press = self.preview_primary_press.take();
                            let at = Point {
                                x: sample.x,
                                y: sample.y,
                            };
                            if let Some((px, py)) = press
                                && (sample.x - px).hypot(sample.y - py) <= PREVIEW_CLICK_SLOP_DP
                                && let Some(rect) = preview_rect
                                && point_in_rect(at, rect)
                                && rect.width > 1.0
                                && rect.height > 1.0
                            {
                                let (pw, ph) = self.preview.dimensions();
                                let local_x = ((sample.x - rect.x) / rect.width) * pw as f32;
                                let local_y = ((sample.y - rect.y) / rect.height) * ph as f32;
                                self.preview.click(local_x, local_y)?;
                                needs_sync = true;
                            }
                        }
                    }
                    ExtendedEngineInput::CancelPointer { pointer_id: 0 } => {
                        self.preview_primary_press = None;
                    }
                    ExtendedEngineInput::Scroll { at, delta, .. } => {
                        let consumed = extended_consumed.get(scroll_idx).copied().unwrap_or(false);
                        scroll_idx += 1;
                        if !consumed
                            && delta.dy != 0.0
                            && let Some(rect) = preview_rect
                            && point_in_rect(*at, rect)
                        {
                            self.preview.wheel(delta.dy)?;
                            needs_sync = true;
                        }
                    }
                    _ => {}
                }
            }
        }

        if needs_sync {
            self.sync_shell()?;
        }
        Ok(())
    }

    /// Render the complete self-hosted workbench shell frame (`width × height`).
    ///
    /// # Errors
    /// Returns [`FormaError`] if ticking or rasterization fails.
    pub fn render_frame(&mut self) -> Result<PixelBuffer, FormaError> {
        let _ = self
            .shell_engine
            .tick(&self.shell_graph, self.shell_mounted.root)?;
        self.shell_engine.capture_rgba()
    }

    /// Synchronize and export the shell [`RecordedSceneFrame`] without CPU pixel readback.
    ///
    /// # Errors
    /// Returns [`FormaError`] if ticking or scene recording fails.
    pub fn render_scene_frame(&mut self) -> Result<Arc<RecordedSceneFrame>, FormaError> {
        let _ = self
            .shell_engine
            .tick(&self.shell_graph, self.shell_mounted.root)?;
        if let Some(scene) = self.shell_engine.last_recorded_scene() {
            return Ok(scene);
        }
        Ok(Arc::new(
            self.shell_engine.record_scene(self.shell_mounted.root)?,
        ))
    }

    /// Register shell fonts referenced by the recorded scene onto a `PresentTarget`.
    ///
    /// # Errors
    /// Returns [`FormaError`] if the target rejects any font bytes.
    pub fn sync_shell_fonts_to_target(
        &self,
        target: &mut dyn forma_runtime::PresentTarget,
    ) -> Result<(), FormaError> {
        self.shell_engine.sync_fonts_to_target(target)
    }

    /// Export combined AX JSON containing both the self-hosted shell and the live preview.
    #[cfg(feature = "json-export")]
    #[must_use]
    pub fn export_ax_json(&self) -> Value {
        let mut shell_nodes = Vec::new();
        for (id, entry) in self.shell_engine.ax().entries() {
            let rect = self.shell_engine.world_rect(id).or(entry.rect).map(|r| {
                json!([
                    r.x.round() as i32,
                    r.y.round() as i32,
                    r.width.round() as i32,
                    r.height.round() as i32
                ])
            });
            shell_nodes.push(json!({
                "role": format!("{:?}", entry.role),
                "name": entry.name,
                "states": format!("{:?}", entry.states),
                "rect": rect,
            }));
        }
        shell_nodes.sort_by_key(|a| a.to_string());
        json!({
            "router_hash": self.router_hash(),
            "layout_mode": format!("{:?}", ShellLayoutMode::from_width(self.width)),
            "mobile_tab": self.mobile_tab,
            "command_palette_open": self.command_palette_open,
            "shell": {
                "width": self.width,
                "height": self.height,
                "node_count": shell_nodes.len(),
                "nodes": shell_nodes,
            },
            "preview": self.preview.ax_snapshot_json(),
        })
    }

    /// Export the recorded interactive action log as structured JSON.
    #[cfg(feature = "json-export")]
    #[must_use]
    pub fn export_interaction_log(&self) -> Value {
        json!({
            "instance_id": self.preview.instance_id(),
            "active_case": self.preview.active_case().id,
            "router_hash": self.router_hash(),
            "interactive_clicks": self.preview.interactive_clicks(),
            "ts_clicks": self.preview.ts_clicks(),
            "events": self.preview.action_log(),
        })
    }

    fn preview_frame_world_rect(&self) -> Option<Rect> {
        for (id, entry) in self.shell_engine.ax().entries() {
            if entry.name.starts_with("Preview Frame ") {
                return self.shell_engine.world_rect(id).or(entry.rect);
            }
        }
        None
    }

    fn execute_action(&mut self, action: &str) -> Result<bool, FormaError> {
        let mut addons = self.preview.addons();
        match action {
            "wb:theme" => {
                addons.theme = addons.theme.next();
                self.preview.apply_addons(addons)?;
                return Ok(true);
            }
            "wb:brand" => {
                addons.brand = addons.brand.next();
                self.preview.apply_addons(addons)?;
                return Ok(true);
            }
            "wb:platform" => {
                let idx = ALL_PLATFORMS
                    .iter()
                    .position(|p| *p == addons.platform)
                    .unwrap_or(0);
                addons.platform = ALL_PLATFORMS[(idx + 1) % ALL_PLATFORMS.len()];
                self.preview.apply_addons(addons)?;
                return Ok(true);
            }
            #[cfg(any(not(target_arch = "wasm32"), feature = "full-showcase"))]
            "wb:locale" => {
                addons.locale = match addons.locale {
                    LocaleOption::ZhCn => LocaleOption::EnUs,
                    LocaleOption::EnUs => LocaleOption::Ar,
                    LocaleOption::Ar => LocaleOption::ZhCn,
                };
                self.preview.apply_addons(addons)?;
                return Ok(true);
            }
            #[cfg(any(not(target_arch = "wasm32"), feature = "full-showcase"))]
            "wb:device" => {
                addons.device = match addons.device {
                    DevicePreset::Compact => DevicePreset::Medium,
                    DevicePreset::Medium => DevicePreset::Expanded,
                    DevicePreset::Expanded => DevicePreset::Foldable,
                    DevicePreset::Foldable => DevicePreset::Landscape,
                    DevicePreset::Landscape => DevicePreset::Compact,
                };
                self.preview.apply_addons(addons)?;
                return Ok(true);
            }
            "wb:zoom:in" => {
                addons.zoom = (addons.zoom + 0.1).clamp(0.5, 2.0);
                self.preview.apply_addons(addons)?;
                return Ok(true);
            }
            "wb:zoom:out" => {
                addons.zoom = (addons.zoom - 0.1).clamp(0.5, 2.0);
                self.preview.apply_addons(addons)?;
                return Ok(true);
            }
            "wb:zoom:reset" => {
                addons.zoom = 1.0;
                addons.pan = (0.0, 0.0);
                self.preview.apply_addons(addons)?;
                return Ok(true);
            }
            #[cfg(any(not(target_arch = "wasm32"), feature = "full-showcase"))]
            "wb:scale:inc" => {
                addons.text_scale = (addons.text_scale + 0.15).clamp(0.8, 3.0);
                self.preview.apply_addons(addons)?;
                return Ok(true);
            }
            #[cfg(any(not(target_arch = "wasm32"), feature = "full-showcase"))]
            "wb:scale:dec" => {
                addons.text_scale = (addons.text_scale - 0.15).clamp(0.8, 3.0);
                self.preview.apply_addons(addons)?;
                return Ok(true);
            }
            #[cfg(any(not(target_arch = "wasm32"), feature = "full-showcase"))]
            "wb:scale:300" => {
                addons.text_scale = 3.0;
                self.preview.apply_addons(addons)?;
                return Ok(true);
            }
            #[cfg(any(not(target_arch = "wasm32"), feature = "full-showcase"))]
            "wb:overlay:bounds" => {
                addons.overlay.bounds = !addons.overlay.bounds;
                self.preview.apply_addons(addons)?;
                return Ok(true);
            }
            #[cfg(any(not(target_arch = "wasm32"), feature = "full-showcase"))]
            "wb:overlay:hit" => {
                addons.overlay.hit_rects = !addons.overlay.hit_rects;
                self.preview.apply_addons(addons)?;
                return Ok(true);
            }
            #[cfg(any(not(target_arch = "wasm32"), feature = "full-showcase"))]
            "wb:overlay:focus" => {
                addons.overlay.focus_order = !addons.overlay.focus_order;
                self.preview.apply_addons(addons)?;
                return Ok(true);
            }
            #[cfg(any(not(target_arch = "wasm32"), feature = "full-showcase"))]
            "wb:overlay:grid" => {
                addons.overlay.grid = !addons.overlay.grid;
                self.preview.apply_addons(addons)?;
                return Ok(true);
            }
            #[cfg(any(not(target_arch = "wasm32"), feature = "full-showcase"))]
            "wb:overlay:safe" => {
                addons.overlay.safe_area = !addons.overlay.safe_area;
                self.preview.apply_addons(addons)?;
                return Ok(true);
            }
            #[cfg(any(not(target_arch = "wasm32"), feature = "full-showcase"))]
            "wb:overlay:voronoi" => {
                addons.overlay.voronoi = !addons.overlay.voronoi;
                self.preview.apply_addons(addons)?;
                return Ok(true);
            }
            #[cfg(any(not(target_arch = "wasm32"), feature = "full-showcase"))]
            "wb:overlay:apca" => {
                addons.overlay.apca = !addons.overlay.apca;
                self.preview.apply_addons(addons)?;
                return Ok(true);
            }
            #[cfg(any(not(target_arch = "wasm32"), feature = "full-showcase"))]
            "wb:overlay:ax_tags" => {
                addons.overlay.ax_tags = !addons.overlay.ax_tags;
                self.preview.apply_addons(addons)?;
                return Ok(true);
            }
            #[cfg(all(not(target_arch = "wasm32"), feature = "json-export"))]
            "wb:attach:snapshot" => {
                let _ = self.attach_snapshot();
                return Ok(true);
            }
            "wb:palette" => {
                self.command_palette_open = !self.command_palette_open;
                return Ok(true);
            }
            "wb:palette:close" => {
                self.command_palette_open = false;
                return Ok(true);
            }
            "wb:reset_knobs" => {
                let id = self.preview.active_case().id.clone();
                if let Some(entry) = self.catalog.find(&id).cloned() {
                    self.preview.load_case(entry)?;
                    return Ok(true);
                }
                return Ok(false);
            }
            #[cfg(any(not(target_arch = "wasm32"), feature = "full-showcase"))]
            "tablet:view:0" => {
                self.tablet_show_inspector = false;
                return Ok(true);
            }
            #[cfg(any(not(target_arch = "wasm32"), feature = "full-showcase"))]
            "tablet:view:1" => {
                self.tablet_show_inspector = true;
                return Ok(true);
            }
            _ => {}
        }

        #[cfg(any(not(target_arch = "wasm32"), feature = "full-showcase"))]
        if let Some(slug) = action.strip_prefix("theme:") {
            if let Some(theme) = ThemeMode::parse(slug) {
                addons.theme = theme;
                self.preview.apply_addons(addons)?;
                return Ok(true);
            }
        } else if let Some(slug) = action.strip_prefix("brand:") {
            if let Some(brand) = BrandMode::parse(slug) {
                addons.brand = brand;
                self.preview.apply_addons(addons)?;
                return Ok(true);
            }
        } else if let Some(slug) = action.strip_prefix("plat:") {
            if let Some(platform) = crate::addons::parse_platform(slug) {
                addons.platform = platform;
                self.preview.apply_addons(addons)?;
                return Ok(true);
            }
        } else if let Some(tag) = action.strip_prefix("locale:") {
            if let Some(locale) = LocaleOption::parse(tag) {
                addons.locale = locale;
                self.preview.apply_addons(addons)?;
                return Ok(true);
            }
        } else if let Some(slug) = action.strip_prefix("device:") {
            if let Some(device) = DevicePreset::parse(slug) {
                addons.device = device;
                self.preview.apply_addons(addons)?;
                return Ok(true);
            }
        } else if let Some(slug) = action.strip_prefix("align:") {
            if let Some(align) = AlignmentOption::parse(slug) {
                addons.alignment = align;
                self.preview.apply_addons(addons)?;
                return Ok(true);
            }
        } else if let Some(slug) = action.strip_prefix("wb:align:")
            && let Some(align) = AlignmentOption::parse(slug)
        {
            addons.alignment = align;
            self.preview.apply_addons(addons)?;
            return Ok(true);
        }
        if let Some(case_id) = action.strip_prefix("case:") {
            if let Some(entry) = self.catalog.find(case_id).cloned() {
                self.preview.load_case(entry)?;
                self.command_palette_open = false;
                if ShellLayoutMode::from_width(self.width) == ShellLayoutMode::Mobile {
                    self.mobile_tab = 0;
                }
                return Ok(true);
            }
        } else if let Some(tab_raw) = action.strip_prefix("tab:") {
            if let Ok(idx) = tab_raw.parse::<usize>() {
                self.inspector_tab = idx.min(INSPECTOR_TAB_COUNT - 1);
                return Ok(true);
            }
        } else if let Some(endpoint) = action.strip_prefix("wb:attach:endpoint:") {
            #[cfg(not(target_arch = "wasm32"))]
            {
                if let Ok(normalized) = validate_loopback_endpoint(endpoint) {
                    self.attach_endpoint = normalized;
                    self.attach_status = String::from("Ready (loopback verified)");
                    return Ok(true);
                }
                self.attach_status = String::from("Rejected: non-loopback endpoint");
                return Ok(true);
            }
            #[cfg(target_arch = "wasm32")]
            {
                let _ = endpoint;
                return Ok(false);
            }
        } else if let Some(group_id) = action.strip_prefix("tree:toggle:") {
            if !self.expanded_groups.remove(group_id) {
                self.expanded_groups.insert(group_id.to_owned());
            }
            return Ok(true);
        } else if let Some(knob_cmd) = action.strip_prefix("knob:") {
            return self.execute_knob_action(knob_cmd);
        }
        #[cfg(any(not(target_arch = "wasm32"), feature = "full-showcase"))]
        if let Some(mob_raw) = action.strip_prefix("mobile:")
            && let Ok(idx) = mob_raw.parse::<usize>()
        {
            self.mobile_tab = idx.min(3);
            return Ok(true);
        }
        Ok(false)
    }

    fn execute_knob_action(&mut self, knob_cmd: &str) -> Result<bool, FormaError> {
        if let Some(name) = knob_cmd.strip_prefix("bool:") {
            let cur = self.preview.knobs().bool_or(name, false);
            self.preview.set_knob(name, KnobValue::Bool(!cur))?;
            return Ok(true);
        }
        if let Some(rest) = knob_cmd.strip_prefix("enum:")
            && let Some((name, idx_str)) = rest.rsplit_once(':')
            && let Ok(idx) = idx_str.parse::<usize>()
            && let Some(KnobValue::Enum { options, .. }) = self.preview.knobs().get(name).cloned()
        {
            let clamped = idx.min(options.len().saturating_sub(1));
            self.preview.set_knob(
                name,
                KnobValue::Enum {
                    index: clamped,
                    options,
                },
            )?;
            return Ok(true);
        }
        if let Some(rest) = knob_cmd.strip_prefix("slider:")
            && let Some((name, dir)) = rest.rsplit_once(':')
            && let Some(KnobValue::Slider {
                value,
                min,
                max,
                step,
            }) = self.preview.knobs().get(name).cloned()
        {
            let delta = if dir == "inc" { step } else { -step };
            let next = (value + delta).clamp(min, max);
            self.preview.set_knob(
                name,
                KnobValue::Slider {
                    value: next,
                    min,
                    max,
                    step,
                },
            )?;
            return Ok(true);
        }
        if let Some(rest) = knob_cmd.strip_prefix("int:")
            && let Some((name, dir)) = rest.rsplit_once(':')
        {
            let cur = self.preview.knobs().int_or(name, 0);
            let next = if dir == "inc" { cur + 1 } else { cur - 1 };
            self.preview.set_knob(name, KnobValue::Int(next))?;
            return Ok(true);
        }
        if let Some(rest) = knob_cmd.strip_prefix("color:")
            && let Some((name, idx_str)) = rest.rsplit_once(':')
            && let Ok(idx) = idx_str.parse::<usize>()
            && let Some(swatch) = CURATED_SWATCHES.get(idx % CURATED_SWATCHES.len())
        {
            self.preview.set_knob(name, KnobValue::Color(*swatch))?;
            return Ok(true);
        }
        Ok(false)
    }

    fn clear_shell_listeners(&mut self) {
        for id in self.shell_listeners.drain(..) {
            let _ = self.shell_engine.remove_listener(id);
        }
    }

    fn rebind_shell_actions(&mut self) {
        self.clear_shell_listeners();
        for action in &self.shell_mounted.actions {
            let queue = Rc::clone(&self.pending_actions);
            let name = action.name.clone();
            if let Ok(lid) = bind(&mut self.shell_engine, action, move || {
                queue.borrow_mut().push(name.clone());
            }) {
                self.shell_listeners.push(lid);
            }
        }
    }

    pub(crate) fn sync_shell(&mut self) -> Result<(), FormaError> {
        // Clear stale listeners before updating nodes.
        self.clear_shell_listeners();
        let palette = ShellPalette::from_preview(&self.preview);
        apply_shell_theme(&mut self.shell_engine, &self.preview, &palette);

        let ctx = ShellRenderCtx {
            catalog: &self.catalog,
            preview: &self.preview,
            search_query: &self.search_query,
            inspector_tab: self.inspector_tab,
            #[cfg(any(not(target_arch = "wasm32"), feature = "full-showcase"))]
            mobile_tab: self.mobile_tab,
            #[cfg(any(not(target_arch = "wasm32"), feature = "full-showcase"))]
            tablet_show_inspector: self.tablet_show_inspector,
            command_palette_open: self.command_palette_open,
            expanded_groups: &self.expanded_groups,
            safe_area: self.safe_area,
            fold_posture: self.fold_posture,
            #[cfg(not(target_arch = "wasm32"))]
            attach_endpoint: &self.attach_endpoint,
            #[cfg(not(target_arch = "wasm32"))]
            attach_status: &self.attach_status,
            #[cfg(not(target_arch = "wasm32"))]
            attach_last_snapshot: &self.attach_last_snapshot,
            width: self.width,
            height: self.height,
        };
        let view = build_shell_view(&ctx, &palette);
        if update(&mut self.shell_engine, &mut self.shell_mounted, &view).is_err() {
            let old = std::mem::replace(
                &mut self.shell_mounted,
                mount(&mut self.shell_engine, None, &view)?,
            );
            let _ = unmount(&mut self.shell_engine, old);
        }
        sync_semantics(&mut self.shell_engine, &self.shell_mounted.semantics)?;
        let _ = self
            .shell_engine
            .tick(&self.shell_graph, self.shell_mounted.root)?;
        let next_route = self.router_state().to_hash();
        if next_route != self.router.current_route() {
            let _ = self.router.replace(&next_route)?;
        }
        self.rebind_shell_actions();
        Ok(())
    }
}

fn canonical_router_hash(hash: &str) -> Result<String, FormaError> {
    if hash.chars().any(char::is_control) {
        return Err(FormaError::InvalidOperation {
            reason: String::from("route contains control characters"),
        });
    }
    let trimmed = hash.trim();
    if trimmed.is_empty() || trimmed == "#" {
        return normalize_route(trimmed);
    }
    let candidate = if trimmed.starts_with('#') {
        trimmed.to_owned()
    } else {
        format!("#{}", trimmed.trim_start_matches('?'))
    };
    normalize_route(&candidate)
}

struct ShellRenderCtx<'a> {
    catalog: &'a DefaultCatalog,
    preview: &'a PreviewViewport,
    search_query: &'a str,
    inspector_tab: usize,
    #[cfg(any(not(target_arch = "wasm32"), feature = "full-showcase"))]
    mobile_tab: usize,
    #[cfg(any(not(target_arch = "wasm32"), feature = "full-showcase"))]
    tablet_show_inspector: bool,
    command_palette_open: bool,
    expanded_groups: &'a BTreeSet<String>,
    safe_area: SafeAreaInsets,
    fold_posture: FoldPosture,
    #[cfg(not(target_arch = "wasm32"))]
    attach_endpoint: &'a str,
    #[cfg(not(target_arch = "wasm32"))]
    attach_status: &'a str,
    #[cfg(not(target_arch = "wasm32"))]
    attach_last_snapshot: &'a str,
    width: u32,
    height: u32,
}

#[cfg(all(not(target_arch = "wasm32"), feature = "json-export"))]
const ATTACH_JSONRPC_VERSION: &str = "2.0";
#[cfg(all(not(target_arch = "wasm32"), feature = "json-export"))]
const MAX_ATTACH_LINE_BYTES: usize = forma_ax::http::MAX_BODY_BYTES;

#[cfg(all(not(target_arch = "wasm32"), feature = "json-export"))]
fn read_bounded_attach_line<R: std::io::BufRead>(reader: &mut R) -> Result<String, FormaError> {
    use std::io::{BufRead as _, Read as _};

    let mut buf = Vec::new();
    let limit = (MAX_ATTACH_LINE_BYTES + 1) as u64;
    let read = reader
        .take(limit)
        .read_until(b'\n', &mut buf)
        .map_err(|e| FormaError::InvalidOperation {
            reason: format!("read MCP JSON-RPC reply: {e}"),
        })?;
    if read == 0 {
        return Err(FormaError::InvalidOperation {
            reason: String::from("MCP JSON-RPC EOF before reply"),
        });
    }
    if buf.len() > MAX_ATTACH_LINE_BYTES {
        return Err(FormaError::InvalidOperation {
            reason: format!("MCP JSON-RPC reply exceeds {MAX_ATTACH_LINE_BYTES} byte limit"),
        });
    }
    String::from_utf8(buf).map_err(|e| FormaError::InvalidOperation {
        reason: format!("MCP JSON-RPC reply not UTF-8: {e}"),
    })
}

#[cfg(all(not(target_arch = "wasm32"), feature = "json-export"))]
fn decode_attach_reply(line: &str, expected_id: u64) -> Result<String, FormaError> {
    let trimmed = line.trim();
    let reply: Value = serde_json::from_str(trimmed).map_err(|e| FormaError::InvalidOperation {
        reason: format!("malformed MCP JSON-RPC reply: {e}"),
    })?;
    let version = reply.get("jsonrpc").and_then(Value::as_str);
    if version != Some(ATTACH_JSONRPC_VERSION) {
        return Err(FormaError::InvalidOperation {
            reason: format!("unsupported JSON-RPC version {version:?}"),
        });
    }
    if reply.get("id").and_then(Value::as_u64) != Some(expected_id) {
        return Err(FormaError::InvalidOperation {
            reason: format!(
                "MCP JSON-RPC reply missing or mismatched id: expected {expected_id}, got {:?}",
                reply.get("id")
            ),
        });
    }
    if let Some(error) = reply.get("error") {
        let err_msg = error
            .get("message")
            .and_then(Value::as_str)
            .map(str::to_owned)
            .unwrap_or_else(|| error.to_string());
        return Err(FormaError::InvalidOperation { reason: err_msg });
    }
    if reply.get("result").is_none() {
        return Err(FormaError::InvalidOperation {
            reason: String::from("MCP JSON-RPC reply missing result"),
        });
    }
    Ok(trimmed.to_owned())
}

#[cfg(not(target_arch = "wasm32"))]
fn validate_loopback_endpoint(raw: &str) -> Result<String, FormaError> {
    let deny = |msg: String| FormaError::CapabilityDenied {
        extension: String::from("forma-workbench.attach"),
        reason: msg,
    };
    let trimmed = raw.trim();
    if trimmed.is_empty() || trimmed.contains('@') || trimmed.chars().any(char::is_whitespace) {
        return Err(deny(format!("invalid attach endpoint `{raw}`")));
    }
    let host_port = if let Some(rest) = trimmed.strip_prefix("tcp://") {
        rest
    } else if trimmed.contains("://") {
        return Err(deny(format!("unsupported attach scheme in `{raw}`")));
    } else {
        trimmed
    };
    if host_port.contains('/') || host_port.contains('?') || host_port.contains('#') {
        return Err(deny(format!(
            "attach endpoint must not include path, query, or fragment: `{raw}`"
        )));
    }
    if let Ok(sock) = host_port.parse::<std::net::SocketAddr>() {
        if !sock.ip().is_loopback() {
            return Err(deny(format!("non-loopback endpoint rejected: `{raw}`")));
        }
        if sock.port() == 0 {
            return Err(deny(format!("zero port rejected: `{raw}`")));
        }
        return Ok(sock.to_string());
    }
    if let Some(port_str) = host_port.strip_prefix("localhost:")
        && let Ok(port) = port_str.parse::<u16>()
        && port > 0
    {
        return Ok(format!("localhost:{port}"));
    }
    Err(deny(format!(
        "endpoint must be loopback host:port (127.0.0.1 / [::1] / localhost): `{raw}`"
    )))
}

fn point_in_rect(p: Point<f32>, r: Rect) -> bool {
    p.x >= r.x && p.x <= r.x + r.width && p.y >= r.y && p.y <= r.y + r.height
}

fn apply_shell_theme(engine: &mut FrameEngine, preview: &PreviewViewport, _palette: &ShellPalette) {
    let _ = engine.set_adaptive_environment(preview.env());
    engine.set_theme(preview.theme_arc());
}

fn build_shell_view(ctx: &ShellRenderCtx<'_>, pal: &ShellPalette) -> View {
    #[cfg(any(not(target_arch = "wasm32"), feature = "full-showcase"))]
    let base = match ShellLayoutMode::from_width(ctx.width) {
        ShellLayoutMode::Desktop => build_desktop_shell(ctx, pal),
        ShellLayoutMode::Tablet => build_tablet_shell(ctx, pal),
        ShellLayoutMode::Mobile => build_mobile_shell(ctx, pal),
    };
    #[cfg(all(target_arch = "wasm32", not(feature = "full-showcase")))]
    let base = build_desktop_shell(ctx, pal);
    if ctx.command_palette_open {
        let palette_card = build_command_palette(ctx, pal);
        // Wrap base + modal scrim/card in a single root column overlay fallback using fixed height
        // inside a clipped container. FrameEngine lays children sequentially unless positioned,
        // so on desktop/tablet/mobile we show the Command Palette card prominently at the top.
        let mut root = Element::column(0.0)
            .width(ctx.width as f32)
            .height(ctx.height as f32)
            .fill(pal.stage_bg)
            .push(palette_card)
            .push(base);
        root = root.clip();
        root.into()
    } else {
        base
    }
}

#[cfg(all(target_arch = "wasm32", not(feature = "full-showcase")))]
fn build_command_palette(ctx: &ShellRenderCtx<'_>, pal: &ShellPalette) -> View {
    Element::new(Role::Dialog, "Command Palette Scrim")
        .direction(Direction::Column)
        .align(Align::Center)
        .justify(Justify::Start)
        .width(ctx.width as f32)
        .padding(12.0)
        .fill(pal.chrome_bg)
        .border(Stroke {
            width: pal.border_w,
            color: pal.accent,
        })
        .push(Text::title("Command Palette").color(pal.ink))
        .push(
            Element::row(6.0)
                .push(Button::new("Close").action("wb:palette:close"))
                .push(Button::new("Toggle Dark").action("wb:theme"))
                .push(Button::new("Reset Knobs").action("wb:reset_knobs")),
        )
        .into()
}

#[cfg(any(not(target_arch = "wasm32"), feature = "full-showcase"))]
fn build_command_palette(ctx: &ShellRenderCtx<'_>, pal: &ShellPalette) -> View {
    let w = (ctx.width as f32 - 24.0).clamp(280.0, 560.0);
    let mut card = Card::new("Command Palette")
        .radii([pal.radius_md; 4])
        .border(Stroke {
            width: pal.border_w + 0.5,
            color: pal.accent,
        })
        .push(
            Element::row(8.0)
                .align(Align::Center)
                .justify(Justify::SpaceBetween)
                .push(Text::title("Command Palette").color(pal.ink))
                .push(
                    Button::new("Close")
                        .variant(TriggerIntent::Secondary)
                        .action("wb:palette:close"),
                ),
        )
        .push(
            Element::row(6.0)
                .flex_wrap(true)
                .push(Chip::new("Toggle Dark").action("wb:theme"))
                .push(Chip::new("Switch Platform").action("wb:platform"))
                .push(Chip::new("Cycle Brand").action("wb:brand"))
                .push(Chip::new("Toggle Grid").action("wb:overlay:grid"))
                .push(Chip::new("Safe Area").action("wb:overlay:safe"))
                .push(Chip::new("Reset Knobs").action("wb:reset_knobs")),
        )
        .push(Divider::horizontal());

    let mut stories_row = Element::row(6.0).flex_wrap(true);
    for entry in ctx.catalog.entries() {
        let selected = entry.id == ctx.preview.active_case().id;
        stories_row = stories_row.push(
            Chip::new(format!("{} [{}]", entry.case_name, entry.frontend.badge()))
                .selected(selected)
                .tone(if entry.frontend == FrontendKind::TypeScript {
                    BadgeTone::Warning
                } else {
                    BadgeTone::Accent
                })
                .action(format!("case:{}", entry.id)),
        );
    }
    card = card.push(stories_row);

    Element::new(Role::Dialog, "Command Palette Scrim")
        .direction(Direction::Column)
        .align(Align::Center)
        .justify(Justify::Start)
        .width(ctx.width as f32)
        .padding(12.0)
        .fill(pal.chrome_bg)
        .border(Stroke {
            width: pal.border_w,
            color: pal.accent,
        })
        .push(Element::column(0.0).width(w).max_width(w).push(card))
        .into()
}

fn build_desktop_shell(ctx: &ShellRenderCtx<'_>, pal: &ShellPalette) -> View {
    let addons = ctx.preview.addons();
    let eff = resolve_effective_root_insets(
        ctx.safe_area,
        ctx.fold_posture,
        Size {
            width: ctx.width as f32,
            height: ctx.height as f32,
        },
    );
    let usable_w = (ctx.width as f32 - eff.left - eff.right).max(0.0);
    let usable_h = (ctx.height as f32 - eff.top - eff.bottom).max(0.0);
    let compact_desk = ctx.width < 1080;
    let top_h = 46.0_f32;
    let body_h = (usable_h - top_h).max(0.0);
    let base_left_w: f32 = if compact_desk { 212.0 } else { 244.0 };
    let base_right_w: f32 = if compact_desk { 268.0 } else { 300.0 };
    let left_w = base_left_w.min(usable_w);
    let right_w = base_right_w.min((usable_w - left_w).max(0.0));
    let center_w = (usable_w - left_w - right_w).max(0.0);

    let pad_left = if pal.window_decoration == WindowDecoration::TrafficLeading {
        14.0
    } else {
        10.0
    };
    let pad_right = if pal.window_decoration == WindowDecoration::NativeTrailing {
        16.0
    } else {
        10.0
    };

    let top_bar = Element::new(Role::Navigation, "Workbench Top Bar")
        .direction(Direction::Row)
        .align(Align::Center)
        .justify(Justify::SpaceBetween)
        .with_gap(8.0)
        .width(usable_w)
        .height(top_h)
        .padding_insets(forma_rust_dsl::view::EdgeInsets {
            top: 6.0,
            right: pad_right,
            bottom: 6.0,
            left: pad_left,
        })
        .fill(pal.chrome_bg)
        .border(Stroke {
            width: pal.border_w,
            color: pal.border,
        })
        .push(
            Element::row(8.0)
                .align(Align::Center)
                .push(Text::title("FormaUI Workbench").color(pal.ink))
                .push(
                    Badge::new(format!(
                        "{} · {}",
                        platform_slug(addons.platform),
                        addons.platform_dlp_id()
                    ))
                    .tone(BadgeTone::Accent),
                ),
        )
        .push(
            Element::row(6.0)
                .align(Align::Center)
                .push(Button::new(addons.theme.label()).action("wb:theme"))
                .push(Button::new(addons.brand.label()).action("wb:brand"))
                .push(Button::new("Platform").action("wb:platform"))
                .push(Button::new("Palette").action("wb:palette")),
        );

    let sidebar = build_catalog_sidebar(ctx, pal, left_w, body_h);
    let center_stage = build_preview_stage(ctx, pal, center_w, body_h);
    let inspector = build_inspector_panel(ctx, pal, right_w, body_h);

    let main_row = Element::row(0.0)
        .width(usable_w)
        .height(body_h)
        .push(sidebar)
        .push(center_stage)
        .push(inspector);

    Element::column(0.0)
        .width(ctx.width as f32)
        .height(ctx.height as f32)
        .fill(pal.chrome_bg)
        .push(top_bar)
        .push(main_row)
        .into()
}

#[cfg(any(not(target_arch = "wasm32"), feature = "full-showcase"))]
fn build_tablet_shell(ctx: &ShellRenderCtx<'_>, pal: &ShellPalette) -> View {
    let addons = ctx.preview.addons();
    let eff = resolve_effective_root_insets(
        ctx.safe_area,
        ctx.fold_posture,
        Size {
            width: ctx.width as f32,
            height: ctx.height as f32,
        },
    );
    let usable_w = (ctx.width as f32 - eff.left - eff.right).max(0.0);
    let usable_h = (ctx.height as f32 - eff.top - eff.bottom).max(0.0);
    let top_h = 46.0_f32;
    let body_h = (usable_h - top_h).max(0.0);
    let left_w = 200.0_f32.min(usable_w * 0.45);
    let right_w = (usable_w - left_w).max(0.0);

    let top_bar = Element::new(Role::Navigation, "Workbench Tablet Bar")
        .direction(Direction::Row)
        .align(Align::Center)
        .justify(Justify::SpaceBetween)
        .with_gap(6.0)
        .width(usable_w)
        .height(top_h)
        .padding_xy(10.0, 6.0)
        .fill(pal.chrome_bg)
        .border(Stroke {
            width: pal.border_w,
            color: pal.border,
        })
        .push(
            Element::row(8.0)
                .align(Align::Center)
                .push(Text::title("FormaUI").color(pal.ink))
                .push(Badge::new(platform_slug(addons.platform)).tone(BadgeTone::Accent)),
        )
        .push(
            Element::row(6.0)
                .align(Align::Center)
                .push(
                    Chip::new("Stage")
                        .selected(!ctx.tablet_show_inspector)
                        .action("tablet:view:0"),
                )
                .push(
                    Chip::new("Inspector")
                        .selected(ctx.tablet_show_inspector)
                        .action("tablet:view:1"),
                )
                .push(Button::new(addons.theme.label()).action("wb:theme"))
                .push(Button::new("⌘K").action("wb:palette")),
        );

    let sidebar = build_catalog_sidebar(ctx, pal, left_w, body_h);
    let right_pane = if ctx.tablet_show_inspector {
        build_inspector_panel(ctx, pal, right_w, body_h)
    } else {
        build_preview_stage(ctx, pal, right_w, body_h)
    };

    let main_row = Element::row(0.0)
        .width(usable_w)
        .height(body_h)
        .push(sidebar)
        .push(right_pane);

    Element::column(0.0)
        .width(ctx.width as f32)
        .height(ctx.height as f32)
        .fill(pal.chrome_bg)
        .push(top_bar)
        .push(main_row)
        .into()
}

#[cfg(any(not(target_arch = "wasm32"), feature = "full-showcase"))]
fn build_mobile_shell(ctx: &ShellRenderCtx<'_>, pal: &ShellPalette) -> View {
    let addons = ctx.preview.addons();
    let active = ctx.preview.active_case();
    let eff = resolve_effective_root_insets(
        ctx.safe_area,
        ctx.fold_posture,
        Size {
            width: ctx.width as f32,
            height: ctx.height as f32,
        },
    );
    let header_h = 46.0_f32;
    let nav_h = 54.0_f32;
    let content_w = (ctx.width as f32 - eff.left - eff.right).max(0.0);
    let body_h = (ctx.height as f32 - eff.top - eff.bottom - header_h - nav_h).max(0.0);

    let header = Element::new(Role::Navigation, "Mobile Header")
        .direction(Direction::Row)
        .align(Align::Center)
        .justify(Justify::SpaceBetween)
        .width(content_w)
        .height(header_h)
        .padding_xy(10.0, 6.0)
        .fill(pal.chrome_bg)
        .border(Stroke {
            width: pal.border_w,
            color: pal.border,
        })
        .push(
            Element::row(6.0)
                .align(Align::Center)
                .push(Text::title(&active.case_name).color(pal.ink))
                .push(Badge::new(platform_slug(addons.platform)).tone(BadgeTone::Accent)),
        )
        .push(
            Element::row(4.0)
                .align(Align::Center)
                .push(Button::new("Theme").action("wb:theme"))
                .push(Button::new("Menu").action("wb:palette")),
        );

    let body: View = match ctx.mobile_tab.min(3) {
        0 => build_mobile_preview_body(ctx, pal, content_w, body_h),
        1 => build_mobile_catalog_body(ctx, pal, content_w, body_h),
        2 => build_mobile_knobs_body(ctx, pal, content_w, body_h),
        _ => build_mobile_addons_body(ctx, pal, content_w, body_h),
    };

    let tab_labels = ["Preview", "Catalog", "Knobs", "Addons"];
    let mut bottom_nav = Element::new(Role::Navigation, "Mobile Bottom Navigation")
        .direction(Direction::Row)
        .align(Align::Center)
        .justify(Justify::SpaceAround)
        .width(content_w)
        .height(nav_h)
        .padding_xy(4.0, 4.0)
        .fill(pal.chrome_bg)
        .border(Stroke {
            width: pal.border_w,
            color: pal.border,
        });
    for (idx, label) in tab_labels.iter().enumerate() {
        let selected = ctx.mobile_tab.min(3) == idx;
        let btn = Element::new(Role::Tab, *label)
            .key(format!("mob-tab-{idx}"))
            .direction(Direction::Column)
            .align(Align::Center)
            .justify(Justify::Center)
            .flex_grow(1.0)
            .height(44.0)
            .radii([pal.radius_sm; 4])
            .fill(if selected { pal.accent } else { pal.panel_bg })
            .border(Stroke {
                width: 1.0,
                color: if selected { pal.accent } else { pal.border },
            })
            .states(if selected {
                forma_kernel::AxStates::SELECTED
            } else {
                forma_kernel::AxStates::default()
            })
            .action(format!("mobile:{idx}"))
            .push(Text::caption(*label).color(if selected { pal.on_accent } else { pal.ink }));
        bottom_nav = bottom_nav.push(btn);
    }

    Element::column(0.0)
        .width(ctx.width as f32)
        .height(ctx.height as f32)
        .fill(pal.chrome_bg)
        .push(header)
        .push(body)
        .push(bottom_nav)
        .into()
}

#[cfg(any(not(target_arch = "wasm32"), feature = "full-showcase"))]
fn build_mobile_preview_body(ctx: &ShellRenderCtx<'_>, pal: &ShellPalette, w: f32, h: f32) -> View {
    let strip_h = 44.0_f32;
    let stage_h = (h - strip_h).max(0.0);
    let stage = build_preview_canvas(ctx, pal, w, stage_h);
    let addons = ctx.preview.addons();
    let strip = Element::new(Role::Generic, "Mobile Quick Strip")
        .direction(Direction::Row)
        .align(Align::Center)
        .justify(Justify::SpaceBetween)
        .width(w)
        .height(strip_h)
        .padding_xy(10.0, 4.0)
        .fill(pal.panel_bg)
        .border(Stroke {
            width: pal.border_w,
            color: pal.border,
        })
        .push(
            Text::caption(format!(
                "#{} · {}R/{}TS · {}",
                ctx.preview.instance_id(),
                ctx.preview.interactive_clicks(),
                ctx.preview.ts_clicks(),
                addons.platform_dlp_id()
            ))
            .color(pal.muted),
        )
        .push(
            Element::row(6.0)
                .align(Align::Center)
                .push(Chip::new(addons.brand.label()).action("wb:brand"))
                .push(Chip::new(addons.theme.label()).action("wb:theme")),
        );
    Element::column(0.0)
        .width(w)
        .height(h)
        .push(stage)
        .push(strip)
        .into()
}

#[cfg(any(not(target_arch = "wasm32"), feature = "full-showcase"))]
fn build_mobile_catalog_body(ctx: &ShellRenderCtx<'_>, pal: &ShellPalette, w: f32, h: f32) -> View {
    let query_lc = ctx.search_query.to_ascii_lowercase();
    let mut list = Element::column(4.0)
        .width(w)
        .height(h)
        .padding(8.0)
        .fill(pal.stage_bg)
        .clip()
        .push(SearchInput::new("Catalog Search", ctx.search_query).placeholder("Search stories..."))
        .push(Text::caption(format!("{} STORIES", ctx.catalog.entries().len())).color(pal.muted));
    for entry in ctx.catalog.entries() {
        let matches = query_lc.is_empty()
            || entry.case_name.to_ascii_lowercase().contains(&query_lc)
            || entry.id.to_ascii_lowercase().contains(&query_lc)
            || entry
                .tags
                .iter()
                .any(|t| t.to_ascii_lowercase().contains(&query_lc));
        if !matches {
            continue;
        }
        let selected = entry.id == ctx.preview.active_case().id;
        let row = Element::new(Role::Button, entry.case_name.clone())
            .direction(Direction::Row)
            .align(Align::Center)
            .justify(Justify::SpaceBetween)
            .height(36.0)
            .padding_xy(10.0, 4.0)
            .radii([pal.radius_sm; 4])
            .fill(if selected {
                pal.chrome_bg
            } else {
                pal.panel_bg
            })
            .border(Stroke {
                width: if selected { 1.5 } else { 1.0 },
                color: if selected { pal.accent } else { pal.border },
            })
            .action(format!("case:{}", entry.id))
            .push(Text::new(&entry.case_name).color(pal.ink))
            .push(Badge::new(entry.frontend.badge()).tone(
                if entry.frontend == FrontendKind::TypeScript {
                    BadgeTone::Warning
                } else {
                    BadgeTone::Accent
                },
            ));
        list = list.push(row);
    }
    list.into()
}

#[cfg(any(not(target_arch = "wasm32"), feature = "full-showcase"))]
fn build_mobile_knobs_body(ctx: &ShellRenderCtx<'_>, pal: &ShellPalette, w: f32, h: f32) -> View {
    Element::column(8.0)
        .width(w)
        .height(h)
        .padding(10.0)
        .fill(pal.stage_bg)
        .clip()
        .push(build_knobs_controls(ctx, pal, true))
        .into()
}

#[cfg(any(not(target_arch = "wasm32"), feature = "full-showcase"))]
fn build_mobile_addons_body(ctx: &ShellRenderCtx<'_>, pal: &ShellPalette, w: f32, h: f32) -> View {
    Element::column(8.0)
        .width(w)
        .height(h)
        .padding(10.0)
        .fill(pal.stage_bg)
        .clip()
        .push(build_addons_controls(ctx, pal, true))
        .push(Divider::horizontal())
        .push(build_wcag_badges(ctx, pal))
        .into()
}

fn build_catalog_sidebar(ctx: &ShellRenderCtx<'_>, pal: &ShellPalette, w: f32, h: f32) -> View {
    let query_lc = ctx.search_query.to_ascii_lowercase();
    let mut rust_group = TreeNode::new("group-rust", "Forma-Rust");
    #[cfg(feature = "ts")]
    let mut ts_group = TreeNode::new("group-ts", "Forma-TS");
    #[cfg(not(feature = "ts"))]
    let mut ts_group = TreeNode::new("group-ts", "Forma-TS (disabled)");
    for entry in ctx.catalog.entries() {
        let matches = query_lc.is_empty()
            || entry.case_name.to_ascii_lowercase().contains(&query_lc)
            || entry.id.to_ascii_lowercase().contains(&query_lc)
            || entry
                .tags
                .iter()
                .any(|t| t.to_ascii_lowercase().contains(&query_lc));
        if !matches {
            continue;
        }
        let node = TreeNode::new(
            entry.id.clone(),
            format!("{} [{}]", entry.case_name, entry.frontend.badge()),
        );
        match entry.frontend {
            FrontendKind::Rust => rust_group = rust_group.push(node),
            FrontendKind::TypeScript => ts_group = ts_group.push(node),
        }
    }
    let mut tree = TreeView::new("Story Catalog", vec![rust_group, ts_group])
        .select_action_prefix("case")
        .toggle_action_prefix("tree:toggle");
    tree.expanded = ctx.expanded_groups.clone();
    tree.selected = Some(ctx.preview.active_case().id.clone());

    let scroll_h = (h - 92.0).max(160.0);
    let scroll_props =
        forma_design::ScrollViewProps::new(forma_design::ScrollOrientation::Vertical)
            .with_name("Catalog Stories Scroll");
    let tree_scroll = forma_rust_dsl::view::ScrollView::new(scroll_props, scroll_h).push(tree);

    Element::new(Role::Navigation, "Catalog Sidebar")
        .direction(Direction::Column)
        .with_gap(8.0)
        .padding(10.0)
        .width(w)
        .height(h)
        .fill(pal.panel_bg)
        .border(Stroke {
            width: pal.border_w,
            color: pal.border,
        })
        .clip()
        .push(Text::caption(format!("CATALOG ({})", ctx.catalog.entries().len())).color(pal.muted))
        .push(SearchInput::new("Catalog Search", ctx.search_query).placeholder("Search..."))
        .push(tree_scroll)
        .into()
}

fn build_preview_stage(ctx: &ShellRenderCtx<'_>, pal: &ShellPalette, w: f32, h: f32) -> View {
    let footer_h = 44.0_f32;
    let stage_h = (h - footer_h).max(120.0);
    let stage_canvas = build_preview_canvas(ctx, pal, w, stage_h);
    let (pw, ph) = ctx.preview.dimensions();
    let addons = ctx.preview.addons();

    let zoom_btn = |symbol: &str, name: &str, action: &str| {
        Element::new(Role::Button, name)
            .width(28.0)
            .height(26.0)
            .align(Align::Center)
            .justify(Justify::Center)
            .radii([pal.radius_sm; 4])
            .fill(pal.accent)
            .border(Stroke {
                width: 1.0,
                color: pal.accent,
            })
            .action(action)
            .push(Text::caption(symbol).color(pal.on_accent))
    };

    let stage_footer = Element::new(Role::Generic, "Stage Status")
        .direction(Direction::Row)
        .align(Align::Center)
        .justify(Justify::SpaceBetween)
        .with_gap(8.0)
        .width(w)
        .height(footer_h)
        .padding_xy(10.0, 6.0)
        .fill(pal.chrome_bg)
        .border(Stroke {
            width: pal.border_w,
            color: pal.border,
        })
        .push(
            Text::caption(format!(
                "#{} · {} · {}×{} · {:.0}%",
                ctx.preview.instance_id(),
                ctx.preview.active_case().id,
                pw,
                ph,
                addons.zoom * 100.0
            ))
            .color(pal.muted),
        )
        .push(
            Element::row(6.0)
                .align(Align::Center)
                .push(zoom_btn("-", "Zoom Out", "wb:zoom:out"))
                .push(zoom_btn("+", "Zoom In", "wb:zoom:in"))
                .push(
                    Text::caption(format!(
                        "{}R/{}TS",
                        ctx.preview.interactive_clicks(),
                        ctx.preview.ts_clicks()
                    ))
                    .color(pal.ink),
                ),
        );

    Element::column(0.0)
        .width(w)
        .height(h)
        .push(stage_canvas)
        .push(stage_footer)
        .into()
}

fn build_preview_canvas(ctx: &ShellRenderCtx<'_>, pal: &ShellPalette, w: f32, h: f32) -> View {
    let addons = ctx.preview.addons();
    let active = ctx.preview.active_case();
    let stage_pad = 12.0_f32;
    let max_stage_w = (w - stage_pad * 2.0).max(160.0);
    let max_stage_h = (h - stage_pad * 2.0).max(120.0);
    let (pw, ph) = ctx.preview.dimensions();
    let (draw_w, draw_h, align, justify) = match addons.alignment {
        AlignmentOption::Stretch => (max_stage_w, max_stage_h, Align::Stretch, Justify::Start),
        AlignmentOption::TopLeft => {
            let fit = (max_stage_w / pw as f32)
                .min(max_stage_h / ph as f32)
                .min(1.0);
            (
                (pw as f32 * fit * addons.zoom.clamp(0.5, 2.0))
                    .round()
                    .clamp(120.0, max_stage_w),
                (ph as f32 * fit * addons.zoom.clamp(0.5, 2.0))
                    .round()
                    .clamp(90.0, max_stage_h),
                Align::Start,
                Justify::Start,
            )
        }
        AlignmentOption::Center => {
            let fit = (max_stage_w / pw as f32)
                .min(max_stage_h / ph as f32)
                .min(1.0);
            (
                (pw as f32 * fit * addons.zoom.clamp(0.5, 2.0))
                    .round()
                    .clamp(120.0, max_stage_w),
                (ph as f32 * fit * addons.zoom.clamp(0.5, 2.0))
                    .round()
                    .clamp(90.0, max_stage_h),
                Align::Center,
                Justify::Center,
            )
        }
    };

    let preview_px = ctx.preview.pixel_buffer();
    #[cfg_attr(
        all(target_arch = "wasm32", not(feature = "full-showcase")),
        allow(unused_mut)
    )]
    let mut paint_items = vec![SceneItem::Image {
        rect: Rect {
            x: 0.0,
            y: 0.0,
            width: draw_w,
            height: draw_h,
        },
        image: ImageBuffer::new(preview_px.width, preview_px.height, preview_px.rgba.clone()),
        fit: ImageFit::Contain,
        radii: [pal.radius_sm; 4],
        clip: None,
    }];

    #[cfg(any(not(target_arch = "wasm32"), feature = "full-showcase"))]
    {
        // Crisp 8dp baseline grid overlay (`LayoutGuidesAddon`).
        if addons.overlay.grid {
            let mut gx = 8.0_f32;
            while gx < draw_w {
                paint_items.push(SceneItem::Rect {
                    rect: Rect {
                        x: gx,
                        y: 0.0,
                        width: 1.0,
                        height: draw_h,
                    },
                    rgba: [14, 165, 233, 45],
                    clip: None,
                });
                gx += 8.0;
            }
            let mut gy = 8.0_f32;
            while gy < draw_h {
                paint_items.push(SceneItem::Rect {
                    rect: Rect {
                        x: 0.0,
                        y: gy,
                        width: draw_w,
                        height: 1.0,
                    },
                    rgba: [14, 165, 233, 45],
                    clip: None,
                });
                gy += 8.0;
            }
        }

        // Translucent safe-area guide overlays (`LayoutGuidesAddon`).
        if addons.overlay.safe_area {
            let top_h = (ctx.safe_area.top.max(24.0)).min(draw_h * 0.25);
            let bot_h = (ctx.safe_area.bottom.max(20.0)).min(draw_h * 0.2);
            paint_items.push(SceneItem::Rect {
                rect: Rect {
                    x: 0.0,
                    y: 0.0,
                    width: draw_w,
                    height: top_h,
                },
                rgba: [244, 63, 94, 52],
                clip: None,
            });
            paint_items.push(SceneItem::Rect {
                rect: Rect {
                    x: 0.0,
                    y: draw_h - bot_h,
                    width: draw_w,
                    height: bot_h,
                },
                rgba: [244, 63, 94, 52],
                clip: None,
            });
        }

        // Layout bounds / hit-rects / focus indicators from live preview engine.
        if addons.overlay.bounds || addons.overlay.hit_rects || addons.overlay.focus_order {
            let sx = draw_w / pw as f32;
            let sy = draw_h / ph as f32;
            for entry in ctx.preview.overlay_entries() {
                if !entry.interactive && !addons.overlay.bounds {
                    continue;
                }
                let r = Rect {
                    x: entry.rect.x * sx,
                    y: entry.rect.y * sy,
                    width: (entry.rect.width * sx).max(2.0),
                    height: (entry.rect.height * sy).max(2.0),
                };
                let color = if entry.focused {
                    [250, 204, 21, 230]
                } else if entry.interactive && addons.overlay.hit_rects {
                    [239, 68, 68, 200]
                } else {
                    [56, 189, 248, 160]
                };
                paint_items.push(SceneItem::RoundedRect {
                    rect: r,
                    radii: [2.0; 4],
                    fill: Paint::Solid([0, 0, 0, 0]),
                    border: Some(Stroke { width: 1.0, color }),
                    clip: None,
                });
            }
        }

        if addons.device == DevicePreset::Foldable {
            paint_items.push(SceneItem::Rect {
                rect: Rect {
                    x: (draw_w * 0.5) - 1.5,
                    y: 0.0,
                    width: 3.0,
                    height: draw_h,
                },
                rgba: [245, 158, 11, 200],
                clip: None,
            });
        }
    }

    Element::new(Role::Generic, "Live Preview Stage")
        .direction(Direction::Column)
        .align(align)
        .justify(justify)
        .padding(stage_pad)
        .width(w)
        .height(h)
        .fill(pal.stage_bg)
        .push(
            Element::new(Role::Generic, format!("Preview Frame {}", active.id))
                .width(draw_w)
                .height(draw_h)
                .radii([pal.radius_sm; 4])
                .border(Stroke {
                    width: pal.border_w,
                    color: pal.border,
                })
                .custom_paint(CustomPaint::Static(paint_items)),
        )
        .into()
}

fn build_inspector_panel(ctx: &ShellRenderCtx<'_>, pal: &ShellPalette, w: f32, h: f32) -> View {
    let mut tabs_state = TabsState::new(INSPECTOR_TAB_COUNT);
    let current_tab = ctx.inspector_tab.min(INSPECTOR_TAB_COUNT - 1);
    let _ = tabs_state.select(current_tab);
    #[cfg(any(not(target_arch = "wasm32"), feature = "full-showcase"))]
    let inspector_body: View = {
        let active = ctx.preview.active_case();
        match current_tab {
            0 => build_knobs_controls(ctx, pal, false),
            1 => build_addons_controls(ctx, pal, false),
            2 => {
                let mut col = Element::column(6.0)
                    .push(Text::caption("RESOLVED TOKENS & WCAG").color(pal.muted))
                    .push(build_wcag_badges(ctx, pal));
                for line in ctx.preview.token_summary_lines() {
                    col = col.push(Text::caption(line).color(pal.ink));
                }
                col.into()
            }
            3 => {
                let mut col = Element::column(6.0)
                    .push(Text::caption("SOURCE SNIPPET").color(pal.muted))
                    .push(CodeView::new("Story Source", &active.source_snippet))
                    .push(Text::caption("ACTION LOG").color(pal.muted));
                for line in ctx.preview.action_log().iter().rev().take(8) {
                    col = col.push(Text::caption(line.clone()).color(pal.muted));
                }
                col.into()
            }
            _ => build_attach_panel(ctx, pal),
        }
    };
    #[cfg(all(target_arch = "wasm32", not(feature = "full-showcase")))]
    let inspector_body: View = match current_tab {
        0 => build_knobs_controls(ctx, pal, false),
        1 => Element::column(6.0)
            .push(Button::new("Platform").action("wb:platform"))
            .push(Button::new("Theme").action("wb:theme"))
            .push(Button::new("Brand").action("wb:brand"))
            .into(),
        2 => Text::caption(ctx.preview.addons().platform_dlp_id())
            .color(pal.ink)
            .into(),
        3 => {
            let mut col = Element::column(6.0);
            for line in ctx.preview.action_log().iter().rev().take(8) {
                col = col.push(Text::caption(line.clone()).color(pal.muted));
            }
            col.into()
        }
        _ => build_attach_panel(ctx, pal),
    };

    #[cfg(not(target_arch = "wasm32"))]
    let tabs_view = Tabs::new(
        "Inspector Tabs",
        ["Knobs", "Addons", "Tokens", "Log", "Attach"],
        &tabs_state,
    )
    .action_prefix("tab");
    #[cfg(target_arch = "wasm32")]
    let tabs_view = Tabs::new(
        "Inspector Tabs",
        ["Knobs", "Addons", "Tokens", "Log"],
        &tabs_state,
    )
    .action_prefix("tab");

    Element::new(Role::Generic, "Inspector Panel")
        .direction(Direction::Column)
        .with_gap(8.0)
        .padding(10.0)
        .width(w)
        .height(h)
        .fill(pal.panel_bg)
        .border(Stroke {
            width: pal.border_w,
            color: pal.border,
        })
        .clip()
        .push(tabs_view)
        .push(inspector_body)
        .into()
}

#[cfg(not(target_arch = "wasm32"))]
fn build_attach_panel(ctx: &ShellRenderCtx<'_>, pal: &ShellPalette) -> View {
    Element::column(6.0)
        .push(Text::caption("ATTACH PROTOCOL (LOOPBACK ONLY)").color(pal.muted))
        .push(Text::caption(format!("Endpoint: {}", ctx.attach_endpoint)).color(pal.ink))
        .push(
            Element::row(4.0)
                .flex_wrap(true)
                .push(
                    Chip::new("127.0.0.1:7777")
                        .selected(ctx.attach_endpoint == "127.0.0.1:7777")
                        .action("wb:attach:endpoint:127.0.0.1:7777"),
                )
                .push(
                    Chip::new("[::1]:7777")
                        .selected(ctx.attach_endpoint == "[::1]:7777")
                        .action("wb:attach:endpoint:[::1]:7777"),
                ),
        )
        .push(Button::new("Snapshot").action("wb:attach:snapshot"))
        .push(Text::caption(format!("Status: {}", ctx.attach_status)).color(pal.ink))
        .push(Text::caption("LAST SNAPSHOT").color(pal.muted))
        .push(Text::caption(ctx.attach_last_snapshot).color(pal.muted))
        .into()
}

#[cfg(target_arch = "wasm32")]
fn build_attach_panel(_ctx: &ShellRenderCtx<'_>, pal: &ShellPalette) -> View {
    Element::column(6.0)
        .push(Text::caption("Attach unavailable on wasm32").color(pal.muted))
        .into()
}

fn build_knobs_controls(ctx: &ShellRenderCtx<'_>, pal: &ShellPalette, touch: bool) -> View {
    let active = ctx.preview.active_case();
    let row_gap = if touch { 10.0 } else { 6.0 };
    let mut col = Element::column(row_gap).push(
        Element::row(8.0)
            .align(Align::Center)
            .justify(Justify::SpaceBetween)
            .push(Text::caption("LIVE KNOBS").color(pal.muted))
            .push(Button::new("Reset").action("wb:reset_knobs")),
    );

    for spec in &active.knobs {
        let value = ctx
            .preview
            .knobs()
            .get(&spec.name)
            .cloned()
            .unwrap_or_else(|| spec.default.clone());
        match value {
            KnobValue::Bool(b) => {
                col = col.push(
                    Element::row(8.0)
                        .align(Align::Center)
                        .justify(Justify::SpaceBetween)
                        .push(Text::caption(&spec.label).color(pal.ink))
                        .push(
                            Chip::new(if b { "ON" } else { "OFF" })
                                .selected(b)
                                .action(format!("knob:bool:{}", spec.name)),
                        ),
                );
            }
            KnobValue::Enum { index, options } => {
                let mut opts = Element::row(4.0).flex_wrap(true);
                for (i, opt) in options.iter().enumerate() {
                    opts = opts.push(
                        Chip::new(opt.clone())
                            .selected(i == index)
                            .action(format!("knob:enum:{}:{i}", spec.name)),
                    );
                }
                col = col.push(
                    Element::column(4.0)
                        .push(Text::caption(&spec.label).color(pal.ink))
                        .push(opts),
                );
            }
            KnobValue::Slider { value: v, .. } => {
                col = col.push(
                    Element::row(6.0)
                        .align(Align::Center)
                        .justify(Justify::SpaceBetween)
                        .push(Text::caption(format!("{}: {:.2}", spec.label, v)).color(pal.ink))
                        .push(
                            Element::row(4.0)
                                .push(
                                    Button::new("-")
                                        .action(format!("knob:slider:{}:dec", spec.name)),
                                )
                                .push(
                                    Button::new("+")
                                        .action(format!("knob:slider:{}:inc", spec.name)),
                                ),
                        ),
                );
            }
            KnobValue::Int(i) => {
                col = col.push(
                    Element::row(6.0)
                        .align(Align::Center)
                        .justify(Justify::SpaceBetween)
                        .push(Text::caption(format!("{}: {i}", spec.label)).color(pal.ink))
                        .push(
                            Element::row(4.0)
                                .push(
                                    Button::new("-").action(format!("knob:int:{}:dec", spec.name)),
                                )
                                .push(
                                    Button::new("+").action(format!("knob:int:{}:inc", spec.name)),
                                ),
                        ),
                );
            }
            KnobValue::Color(rgba) => {
                let mut swatches = Element::row(4.0).flex_wrap(true);
                for (idx, c) in CURATED_SWATCHES.iter().enumerate() {
                    let active_sw = *c == rgba;
                    swatches = swatches.push(
                        Element::new(Role::Button, format!("Swatch {idx}"))
                            .width(if touch { 30.0 } else { 22.0 })
                            .height(if touch { 26.0 } else { 20.0 })
                            .radii([4.0; 4])
                            .fill(*c)
                            .border(Stroke {
                                width: if active_sw { 2.0 } else { 1.0 },
                                color: if active_sw { pal.ink } else { pal.border },
                            })
                            .action(format!("knob:color:{}:{idx}", spec.name)),
                    );
                }
                col = col.push(
                    Element::column(4.0)
                        .push(Text::caption(&spec.label).color(pal.ink))
                        .push(swatches),
                );
            }
            KnobValue::String(s) => {
                let display = if s.is_empty() { "(empty)" } else { s.as_str() };
                let color = if s.is_empty() { pal.muted } else { pal.ink };
                col = col.push(
                    Element::column(4.0)
                        .push(Text::caption(&spec.label).color(pal.ink))
                        .push(
                            Element::new(Role::TextInput, spec.label.clone())
                                .direction(Direction::Row)
                                .align(Align::Center)
                                .padding_xy(8.0, 5.0)
                                .radii([pal.radius_sm; 4])
                                .fill(pal.stage_bg)
                                .border(Stroke {
                                    width: 1.0,
                                    color: pal.border,
                                })
                                .push(Text::caption(display).color(color)),
                        ),
                );
            }
            other => {
                col = col.push(
                    Element::row(8.0)
                        .justify(Justify::SpaceBetween)
                        .push(Text::caption(&spec.label).color(pal.ink))
                        .push(Text::caption(other.display_value()).color(pal.accent)),
                );
            }
        }
    }
    let _ = pal.danger;
    let _ = pal.button_order;
    col.into()
}

#[cfg(any(not(target_arch = "wasm32"), feature = "full-showcase"))]
fn build_addons_controls(ctx: &ShellRenderCtx<'_>, pal: &ShellPalette, _touch: bool) -> View {
    let addons = ctx.preview.addons();
    let mut plat_chips = Element::row(4.0).flex_wrap(true);
    for p in ALL_PLATFORMS {
        plat_chips = plat_chips.push(
            Chip::new(platform_slug(p))
                .selected(addons.platform == p)
                .action(format!("plat:{}", platform_slug(p))),
        );
    }

    Element::column(8.0)
        .push(Text::caption("10 BUILT-IN ADDONS").color(pal.muted))
        .push(Text::caption("1. Platform DLP").color(pal.ink))
        .push(plat_chips)
        .push(Text::caption("2. Theme Mode").color(pal.ink))
        .push(
            Element::row(4.0)
                .flex_wrap(true)
                .push(
                    Chip::new("Light")
                        .selected(addons.theme == ThemeMode::Light)
                        .action("theme:light"),
                )
                .push(
                    Chip::new("Dark")
                        .selected(addons.theme == ThemeMode::Dark)
                        .action("theme:dark"),
                )
                .push(
                    Chip::new("HC")
                        .selected(addons.theme == ThemeMode::HighContrast)
                        .action("theme:high-contrast"),
                ),
        )
        .push(Text::caption("3. Brand / DTCG JSON").color(pal.ink))
        .push(
            Element::row(4.0)
                .flex_wrap(true)
                .push(
                    Chip::new("Native")
                        .selected(addons.brand == BrandMode::NativeFirst)
                        .action("brand:native"),
                )
                .push(
                    Chip::new("Brand")
                        .selected(addons.brand == BrandMode::BrandAdaptive)
                        .action("brand:brand"),
                )
                .push(
                    Chip::new("DTCG")
                        .selected(addons.brand == BrandMode::DtcgJson)
                        .action("brand:dtcg"),
                )
                .push(
                    Chip::new("Custom")
                        .selected(addons.brand == BrandMode::CustomStyle)
                        .action("brand:custom"),
                ),
        )
        .push(
            Element::row(6.0)
                .align(Align::Center)
                .justify(Justify::SpaceBetween)
                .push(
                    Text::caption(format!("5. Text Scale: {:.0}%", addons.text_scale * 100.0))
                        .color(pal.ink),
                )
                .push(
                    Element::row(4.0)
                        .push(Button::new("-").action("wb:scale:dec"))
                        .push(Button::new("+").action("wb:scale:inc"))
                        .push(
                            Chip::new("300%")
                                .selected((addons.text_scale - 3.0).abs() < 0.01)
                                .action("wb:scale:300"),
                        ),
                ),
        )
        .push(Text::caption("6. Locale & Direction").color(pal.ink))
        .push(
            Element::row(4.0)
                .flex_wrap(true)
                .push(
                    Chip::new("zh-CN")
                        .selected(addons.locale == LocaleOption::ZhCn)
                        .action("locale:zh-CN"),
                )
                .push(
                    Chip::new("en-US")
                        .selected(addons.locale == LocaleOption::EnUs)
                        .action("locale:en-US"),
                )
                .push(
                    Chip::new("ar (RTL)")
                        .selected(addons.locale == LocaleOption::Ar)
                        .action("locale:ar"),
                ),
        )
        .push(Text::caption("9. Alignment").color(pal.ink))
        .push(
            Element::row(4.0)
                .flex_wrap(true)
                .push(
                    Chip::new("Top-Left")
                        .selected(addons.alignment == AlignmentOption::TopLeft)
                        .action("wb:align:top-left"),
                )
                .push(
                    Chip::new("Center")
                        .selected(addons.alignment == AlignmentOption::Center)
                        .action("wb:align:center"),
                )
                .push(
                    Chip::new("Stretch")
                        .selected(addons.alignment == AlignmentOption::Stretch)
                        .action("wb:align:stretch"),
                ),
        )
        .push(Text::caption("7/10. Overlays & Guides").color(pal.ink))
        .push(
            Element::row(4.0)
                .flex_wrap(true)
                .push(
                    Chip::new("Bounds")
                        .selected(addons.overlay.bounds)
                        .action("wb:overlay:bounds"),
                )
                .push(
                    Chip::new("Hits")
                        .selected(addons.overlay.hit_rects)
                        .action("wb:overlay:hit"),
                )
                .push(
                    Chip::new("Focus")
                        .selected(addons.overlay.focus_order)
                        .action("wb:overlay:focus"),
                )
                .push(
                    Chip::new("8dp Grid")
                        .selected(addons.overlay.grid)
                        .action("wb:overlay:grid"),
                )
                .push(
                    Chip::new("Safe Area")
                        .selected(addons.overlay.safe_area)
                        .action("wb:overlay:safe"),
                )
                .push(
                    Chip::new("Voronoi")
                        .selected(addons.overlay.voronoi)
                        .action("wb:overlay:voronoi"),
                )
                .push(
                    Chip::new("APCA")
                        .selected(addons.overlay.apca)
                        .action("wb:overlay:apca"),
                )
                .push(
                    Chip::new("@eN")
                        .selected(addons.overlay.ax_tags)
                        .action("wb:overlay:ax_tags"),
                ),
        )
        .push(
            Element::row(4.0)
                .flex_wrap(true)
                .push(Button::new("Device").action("wb:device"))
                .push(Button::new("Reset Zoom").action("wb:zoom:reset")),
        )
        .into()
}

#[cfg(any(not(target_arch = "wasm32"), feature = "full-showcase"))]
fn build_wcag_badges(ctx: &ShellRenderCtx<'_>, _pal: &ShellPalette) -> View {
    let tokens = ctx.preview.resolved_tokens();
    let pairs = [
        (
            "Txt/Bg",
            tokens.get(ColorRole::Text),
            tokens.get(ColorRole::Background),
        ),
        (
            "Acc/On",
            tokens.get(ColorRole::Accent),
            tokens.get(ColorRole::OnAccent),
        ),
        (
            "Mut/Srf",
            tokens.get(ColorRole::TextMuted),
            tokens.get(ColorRole::Surface),
        ),
    ];
    let mut row = Element::row(4.0).flex_wrap(true);
    for (label, fg, bg) in pairs {
        let ratio = contrast_ratio(fg, bg);
        let grade = if ratio >= 7.0 {
            "AAA"
        } else if ratio >= 4.5 {
            "AA"
        } else {
            "Low"
        };
        let tone = if ratio >= 7.0 {
            BadgeTone::Success
        } else if ratio >= 4.5 {
            BadgeTone::Accent
        } else {
            BadgeTone::Warning
        };
        row = row.push(Badge::new(format!("{label} {ratio:.1} {grade}")).tone(tone));
    }
    row.into()
}

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used, clippy::expect_used)]

    use super::*;

    #[test]
    fn render_scene_frame_returns_non_empty_scene() {
        let mut app = WorkbenchApp::new(WORKBENCH_WIDTH, WORKBENCH_HEIGHT).unwrap();
        let scene = app.render_scene_frame().unwrap();
        assert!(!scene.items.is_empty());
    }

    #[test]
    fn set_scale_factor_rejects_invalid_and_accepts_positive_scale() {
        let mut app = WorkbenchApp::new(WORKBENCH_WIDTH, WORKBENCH_HEIGHT).unwrap();
        assert!((app.scale_factor() - 1.0).abs() <= f32::EPSILON);

        for invalid in [f32::NAN, f32::INFINITY, f32::NEG_INFINITY, 0.0, -1.0] {
            let err = app.set_scale_factor(invalid).unwrap_err();
            assert!(
                matches!(err, FormaError::InvalidOperation { .. }),
                "expected InvalidOperation for scale {invalid}, got {err:?}"
            );
            assert!((app.scale_factor() - 1.0).abs() <= f32::EPSILON);
        }

        app.set_scale_factor(2.0).unwrap();
        assert!((app.scale_factor() - 2.0).abs() <= f32::EPSILON);
    }

    #[test]
    fn set_surface_scale_preserves_mobile_layout_at_native_dpr() {
        let mut app =
            WorkbenchApp::new_for_platform(Platform::Android, 411, 914, SafeAreaInsets::zero())
                .unwrap();
        app.set_surface_scale(1080, 2400, 2.625).unwrap();
        assert_eq!(app.dimensions(), (411, 914));
        assert!(app.action_center("mobile:0").is_some());
        assert!(app.action_center("mobile:3").is_some());

        let frame = app.render_frame().unwrap();
        assert_eq!((frame.width, frame.height), (1080, 2400));

        // Repeated identical call is idempotent.
        app.set_surface_scale(1080, 2400, 2.625).unwrap();
        assert_eq!(app.dimensions(), (411, 914));
        assert!((app.scale_factor() - 2.625).abs() <= f32::EPSILON);

        for (pw, ph, scale) in [
            (1080, 2400, 0.0),
            (1080, 2400, f32::NAN),
            (1080, 2400, f32::INFINITY),
            (1080, 2400, -1.0),
            (0, 2400, 2.625),
            (1080, 0, 2.625),
        ] {
            let err = app.set_surface_scale(pw, ph, scale).unwrap_err();
            assert!(
                matches!(err, FormaError::InvalidOperation { .. }),
                "expected InvalidOperation for ({pw}, {ph}, {scale}), got {err:?}"
            );
            assert_eq!(app.dimensions(), (411, 914));
            assert!((app.scale_factor() - 2.625).abs() <= f32::EPSILON);
        }
    }

    #[test]
    fn extended_pointer_click_ignores_secondary_finger_non_primary_and_drag() {
        use forma_kernel::{
            EventType, InputSource, Modifiers, MouseButton, PointerKind, PointerSample,
        };

        let make_ev = |event_type: EventType,
                       pointer_id: u32,
                       button: Option<MouseButton>,
                       x: f32,
                       y: f32| ExtendedEngineInput::PointerEvent {
            event_type,
            sample: PointerSample {
                pointer_id,
                kind: PointerKind::Touch,
                button,
                buttons_mask: if event_type == EventType::PointerUp {
                    0
                } else {
                    1
                },
                x,
                y,
                pressure: 0.5,
                tilt_x: 0.0,
                tilt_y: 0.0,
                twist: 0.0,
            },
            modifiers: Modifiers::NONE,
            source: InputSource::Human,
        };

        let mut app = WorkbenchApp::new(WORKBENCH_WIDTH, WORKBENCH_HEIGHT).unwrap();
        let rect = app.preview_frame_world_rect().unwrap();
        let (pw, ph) = app.preview().dimensions();
        let (ax, ay) = app
            .preview()
            .action_center("btn:primary")
            .or_else(|| {
                app.preview()
                    .overlay_entries()
                    .into_iter()
                    .find(|e| e.interactive)
                    .map(|e| {
                        (
                            e.rect.x + e.rect.width * 0.5,
                            e.rect.y + e.rect.height * 0.5,
                        )
                    })
            })
            .unwrap();
        let sx = rect.x + (ax / pw as f32) * rect.width;
        let sy = rect.y + (ay / ph as f32) * rect.height;

        // Secondary finger lift and non-primary button release must not trigger preview.click.
        app.dispatch_shell_frame_inputs(
            &[],
            &[
                make_ev(
                    EventType::PointerDown,
                    0,
                    Some(MouseButton::Primary),
                    sx,
                    sy,
                ),
                make_ev(EventType::PointerDown, 1, None, sx, sy),
                make_ev(EventType::PointerUp, 1, None, sx, sy),
                make_ev(
                    EventType::PointerUp,
                    0,
                    Some(MouseButton::Secondary),
                    sx,
                    sy,
                ),
            ],
        )
        .unwrap();
        assert_eq!(app.preview().interactive_clicks(), 0);

        // Dragging past click slop cancels the pending primary tap.
        app.dispatch_shell_frame_inputs(
            &[],
            &[
                make_ev(EventType::PointerMove, 0, None, sx + 20.0, sy),
                make_ev(
                    EventType::PointerUp,
                    0,
                    Some(MouseButton::Primary),
                    sx + 20.0,
                    sy,
                ),
            ],
        )
        .unwrap();
        assert_eq!(app.preview().interactive_clicks(), 0);

        // Clean primary tap within slop triggers preview.click once.
        app.dispatch_shell_frame_inputs(
            &[],
            &[
                make_ev(
                    EventType::PointerDown,
                    0,
                    Some(MouseButton::Primary),
                    sx,
                    sy,
                ),
                make_ev(
                    EventType::PointerUp,
                    0,
                    Some(MouseButton::Primary),
                    sx + 2.0,
                    sy,
                ),
            ],
        )
        .unwrap();
        assert_eq!(app.preview().interactive_clicks(), 1);
    }
}
