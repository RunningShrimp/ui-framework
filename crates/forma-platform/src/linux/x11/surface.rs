//! Pure-Rust Linux X11 11.0 window surface implementing [`Surface`] and [`PresentTarget`].

use std::collections::{BTreeMap, VecDeque};
use std::sync::{Arc, Mutex};
use std::time::Duration;
#[cfg(all(target_os = "linux", not(target_env = "ohos")))]
use std::time::Instant;

use forma_kernel::{
    ClipboardPayload, CursorIcon, DragDropEvent, EventType, FormaError, Modifiers, NodeId,
    PointerKind, PointerSample, Rect, ScrollDelta, ScrollPhase,
};
use forma_runtime::native::NativeEvent;
use forma_runtime::{
    AxAction, ImeCursorRect, PlatformCapabilities, PresentFrame, PresentOutcome, PresentTarget,
    ShellEvent, Size, Surface, WindowId, WindowSpec, capability_denied,
};

use crate::common::blit::{checked_packed_rgba_frame, clamp_damage_rect};
use crate::common::surface_core::SurfaceCore;

use super::clipboard::{CLIPBOARD_REPLY_TIMEOUT, ClipboardAtoms, X11ClipboardState};
use super::dnd::{XdndAtoms, XdndSourceState, XdndState};
use super::input::{
    DecodedXi2Event, Xi2Tracker, XimPreeditUpdate, XimState, decode_x11_button, decode_x11_key,
    decode_x11_modifiers,
};
#[cfg(all(target_os = "linux", not(target_env = "ohos")))]
use super::wire::IO_TIMEOUT;
use super::wire::{
    ATOM_ATOM, ATOM_CARDINAL, ATOM_WINDOW, ATOM_WM_TRANSIENT_FOR, EV_BUTTON_PRESS,
    EV_BUTTON_RELEASE, EV_CLIENT_MESSAGE, EV_CONFIGURE_NOTIFY, EV_EXPOSE, EV_FOCUS_IN,
    EV_FOCUS_OUT, EV_KEY_PRESS, EV_KEY_RELEASE, EV_MOTION_NOTIFY, EV_PROPERTY_NOTIFY,
    EV_SELECTION_CLEAR, EV_SELECTION_NOTIFY, EV_SELECTION_REQUEST, EXT, QueuedX11Event,
    RR_NOTIFY_SUB_OUTPUT_CHANGE, RR_OUTPUT_CHANGE_NOTIFY_MASK, RR_SCREEN_CHANGE_NOTIFY_MASK,
    RandrMonitor, X11Connection, invalid_op, parse_display_target, select_randr_monitor_for_center,
};
use super::{X11DisplayConfig, X11DropEvent, X11PresentMode, X11VsyncDriver, X11WmState};

/// Default polling interval for X11 socket event draining.
pub const POLL_INTERVAL: Duration = Duration::from_millis(8);

const MAX_CONFIGURE_GPU_RETRIES: u8 = 3;

/// Retryable GPU probe state preventing permanent CPU lock on transient attach errors.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct GpuProbePolicy {
    pub(crate) probe_available: bool,
    pub(crate) consecutive_failures: u8,
    pub(crate) fallback_cpu: bool,
    pub(crate) retry_on_next_configure: bool,
    pub(crate) configure_retries_used: u8,
    pub(crate) max_configure_retries: u8,
}

impl GpuProbePolicy {
    pub(crate) const fn new(probe_available: bool) -> Self {
        Self {
            probe_available,
            consecutive_failures: 0,
            fallback_cpu: false,
            retry_on_next_configure: false,
            configure_retries_used: 0,
            max_configure_retries: MAX_CONFIGURE_GPU_RETRIES,
        }
    }

    #[cfg_attr(
        not(any(
            all(target_os = "linux", not(target_env = "ohos"), feature = "gpu"),
            test
        )),
        allow(dead_code)
    )]
    pub(crate) const fn can_attempt_scene_direct(&self, has_windows: bool) -> bool {
        has_windows && !self.fallback_cpu && self.probe_available
    }

    #[cfg_attr(
        not(any(
            all(target_os = "linux", not(target_env = "ohos"), feature = "gpu"),
            test
        )),
        allow(dead_code)
    )]
    pub(crate) fn on_attach_failure(&mut self, permanent: bool) {
        if permanent {
            self.probe_available = false;
            self.fallback_cpu = true;
            self.retry_on_next_configure = false;
            return;
        }
        self.record_transient_failure(false);
    }

    #[cfg_attr(
        not(any(
            all(target_os = "linux", not(target_env = "ohos"), feature = "gpu"),
            test
        )),
        allow(dead_code)
    )]
    pub(crate) fn on_present_failure(&mut self, exhausted: bool) {
        self.record_transient_failure(exhausted);
    }

    #[cfg_attr(
        not(any(
            all(target_os = "linux", not(target_env = "ohos"), feature = "gpu"),
            test
        )),
        allow(dead_code)
    )]
    fn record_transient_failure(&mut self, backend_exhausted: bool) {
        #[cfg(feature = "gpu")]
        crate::common::record_gpu_surface_failure(
            &mut self.consecutive_failures,
            &mut self.fallback_cpu,
            backend_exhausted,
        );
        #[cfg(not(feature = "gpu"))]
        {
            self.consecutive_failures = self.consecutive_failures.saturating_add(1);
            if backend_exhausted || self.consecutive_failures >= 2 {
                self.fallback_cpu = true;
            }
        }
        if self.fallback_cpu {
            self.retry_on_next_configure = self.configure_retries_used < self.max_configure_retries;
        }
    }

    pub(crate) fn on_configure_resize(&mut self) -> bool {
        if self.fallback_cpu
            && self.probe_available
            && self.retry_on_next_configure
            && self.configure_retries_used < self.max_configure_retries
        {
            self.configure_retries_used = self.configure_retries_used.saturating_add(1);
            self.fallback_cpu = false;
            self.consecutive_failures = 0;
            self.retry_on_next_configure = false;
            return true;
        }
        false
    }

    #[cfg_attr(
        not(any(
            all(target_os = "linux", not(target_env = "ohos"), feature = "gpu"),
            test
        )),
        allow(dead_code)
    )]
    pub(crate) fn on_present_success(&mut self) {
        self.consecutive_failures = 0;
        self.configure_retries_used = 0;
        self.retry_on_next_configure = false;
    }
}

/// Resolves target physical `(width, height, effective_scale)` for `PresentFrame::SceneDirect`.
#[cfg_attr(
    not(any(
        all(target_os = "linux", not(target_env = "ohos"), feature = "gpu"),
        test
    )),
    allow(dead_code)
)]
pub(crate) fn resolve_scene_direct_dims(
    viewport: Size<f32>,
    scale_factor: f32,
    fallback_logical_w: u32,
    fallback_logical_h: u32,
    fallback_scale: f32,
) -> Result<(u16, u16, f32), FormaError> {
    let lw = if viewport.width.is_finite() && viewport.width > 0.0 {
        viewport.width.round().clamp(1.0, u32::MAX as f32) as u32
    } else {
        fallback_logical_w.max(1)
    };
    let lh = if viewport.height.is_finite() && viewport.height > 0.0 {
        viewport.height.round().clamp(1.0, u32::MAX as f32) as u32
    } else {
        fallback_logical_h.max(1)
    };
    let eff_scale = if scale_factor.is_finite() && scale_factor > 0.0 {
        scale_factor.clamp(0.5, 4.0)
    } else {
        fallback_scale.clamp(0.5, 4.0)
    };
    let pw = (lw as f32 * eff_scale)
        .round()
        .clamp(0.0, f32::from(u16::MAX)) as u16;
    let ph = (lh as f32 * eff_scale)
        .round()
        .clamp(0.0, f32::from(u16::MAX)) as u16;
    if pw == 0 || ph == 0 {
        return Err(capability_denied(
            EXT,
            "SceneDirect resolved to zero physical dimensions",
        ));
    }
    Ok((pw, ph, eff_scale))
}

/// Replays cached SFNT/TTC fonts into a freshly attached GPU backend, evicting any failing font ID
/// so subsequent frames cannot loop attach -> fail -> drop.
#[cfg_attr(
    not(any(
        all(target_os = "linux", not(target_env = "ohos"), feature = "gpu"),
        test
    )),
    allow(dead_code)
)]
pub(crate) fn replay_registered_fonts(
    registered_fonts: &mut BTreeMap<u64, Arc<[u8]>>,
    mut register: impl FnMut(u64, Arc<[u8]>) -> Result<(), FormaError>,
) -> Result<(), FormaError> {
    let mut failing_id = None;
    let mut first_err = None;
    for (&font_id, bytes) in registered_fonts.iter() {
        if let Err(err) = register(font_id, Arc::clone(bytes)) {
            failing_id = Some(font_id);
            first_err = Some(err);
            break;
        }
    }
    if let Some(bad_id) = failing_id {
        registered_fonts.remove(&bad_id);
    }
    if let Some(err) = first_err {
        return Err(err);
    }
    Ok(())
}

#[derive(Clone, Copy, Debug)]
struct WmAtoms {
    wm_protocols: u32,
    wm_delete_window: u32,
    net_wm_name: u32,
    utf8_string: u32,
    motif_wm_hints: u32,
    net_wm_state: u32,
    net_wm_state_max_v: u32,
    net_wm_state_max_h: u32,
    net_wm_state_fullscreen: u32,
    net_wm_moveresize: u32,
}

impl WmAtoms {
    fn intern(conn: &mut X11Connection, utf8_string: u32) -> Result<Self, FormaError> {
        Ok(Self {
            wm_protocols: conn.intern_atom("WM_PROTOCOLS")?,
            wm_delete_window: conn.intern_atom("WM_DELETE_WINDOW")?,
            net_wm_name: conn.intern_atom("_NET_WM_NAME")?,
            utf8_string,
            motif_wm_hints: conn.intern_atom("_MOTIF_WM_HINTS")?,
            net_wm_state: conn.intern_atom("_NET_WM_STATE")?,
            net_wm_state_max_v: conn.intern_atom("_NET_WM_STATE_MAXIMIZED_VERT")?,
            net_wm_state_max_h: conn.intern_atom("_NET_WM_STATE_MAXIMIZED_HORZ")?,
            net_wm_state_fullscreen: conn.intern_atom("_NET_WM_STATE_FULLSCREEN")?,
            net_wm_moveresize: conn.intern_atom("_NET_WM_MOVERESIZE")?,
        })
    }
}

#[cfg(all(target_os = "linux", not(target_env = "ohos")))]
struct ShmState {
    shmseg: u32,
    segment: super::ffi::ShmSegment,
    width: u32,
    height: u32,
    in_flight_events: usize,
}

struct X11WindowEntry {
    window_id: u32,
    gc_id: u32,
    root_origin: (i32, i32),
    phys_width: u32,
    phys_height: u32,
    scale_factor: f32,
    last_pointer: (f32, f32),
    last_root_pointer: (i16, i16),
    is_popup: bool,
    popup_parent: Option<WindowId>,
    has_focus: bool,
    #[cfg(all(target_os = "linux", not(target_env = "ohos")))]
    shm: Option<ShmState>,
    #[cfg(all(target_os = "linux", not(target_env = "ohos")))]
    shm_failed: bool,
    #[cfg(all(target_os = "linux", not(target_env = "ohos"), feature = "gpu"))]
    gpu_bridge: Option<super::ffi::X11GpuBridge>,
    #[cfg(all(target_os = "linux", not(target_env = "ohos"), feature = "gpu"))]
    gpu_dims: (u16, u16),
}

/// Pure-Rust Linux X11 11.0 backend implementing [`Surface`] and [`PresentTarget`].
pub struct X11Surface {
    core: SurfaceCore<u32>,
    windows: BTreeMap<WindowId, X11WindowEntry>,
    popup_children: BTreeMap<WindowId, Vec<WindowId>>,
    active_pointer_grab: Option<WindowId>,
    conn: X11Connection,
    display_str: String,
    scale_factor: f32,
    monitors: Vec<RandrMonitor>,
    pending_dpi_refresh: bool,
    client_side_decorations: bool,
    wm_atoms: WmAtoms,
    clip_atoms: ClipboardAtoms,
    xdnd_atoms: XdndAtoms,
    keyboard_map: BTreeMap<u8, u32>,
    cursor_font: Option<u32>,
    cursor_cache: BTreeMap<CursorIcon, u32>,
    clipboard: X11ClipboardState,
    xdnd: XdndState,
    xdnd_source: XdndSourceState,
    last_server_time: u32,
    xi2: Xi2Tracker,
    // Declared strictly after `windows` so `XIC`s / `XIM` outlive per-window resources on drop.
    xim: XimState,
    drop_events: Vec<X11DropEvent>,
    drag_trackers: BTreeMap<WindowId, crate::common::drag_drop::DragDropTracker>,
    chrome_specs: BTreeMap<WindowId, (forma_kernel::WindowChromeSpec, Vec<Rect>)>,
    registered_fonts: BTreeMap<u64, Arc<[u8]>>,
    vsync: X11VsyncDriver,
    #[cfg(feature = "linux-atspi")]
    atspi_bridge: Option<crate::linux::atspi_dbus::AtSpiDbusBridge>,
    #[cfg(feature = "linux-atspi")]
    atspi_tree: crate::linux::atspi_dbus::AtSpiTreeState,
    pending_ax_actions: Vec<(NodeId, AxAction)>,
    present_mode: X11PresentMode,
    gpu_policy: GpuProbePolicy,
    appearance: crate::linux::LinuxAppearanceState,
    #[cfg(all(
        target_os = "linux",
        not(target_env = "ohos"),
        feature = "linux-portal"
    ))]
    appearance_listener: Option<crate::linux::portal::PortalAppearanceListener>,
    #[cfg(all(
        target_os = "linux",
        not(target_env = "ohos"),
        feature = "linux-portal"
    ))]
    tray_items: BTreeMap<u64, crate::linux::tray::StatusNotifierClient>,
    #[cfg(all(
        target_os = "linux",
        not(target_env = "ohos"),
        feature = "linux-portal"
    ))]
    pending_tray_events: VecDeque<crate::linux::tray::LinuxTrayEvent>,
    #[cfg(all(
        target_os = "linux",
        not(target_env = "ohos"),
        feature = "linux-portal"
    ))]
    sni_watcher_available: bool,
    pending_tray_removals: Arc<Mutex<Vec<u64>>>,
    hotkey_items: BTreeMap<u64, (u8, u16)>,
    pending_hotkey_removals: Arc<Mutex<Vec<u64>>>,
    pending_hotkey_triggers: VecDeque<u64>,
    pending_shell_events: VecDeque<crate::shell::ShellEvent>,
    next_shell_id: u64,
}

impl X11Surface {
    /// Connects to the X11 server specified by `DISPLAY` (or `config.display`).
    ///
    /// # Errors
    /// Returns [`FormaError::CapabilityDenied`] for missing `DISPLAY`, TCP-only `DISPLAY`,
    /// unreachable socket, or auth rejection.
    /// Returns [`FormaError::InvalidOperation`] for malformed display or reply frames.
    pub fn connect(config: X11DisplayConfig) -> Result<Self, FormaError> {
        Self::connect_inner(config, true)
    }

    #[cfg(test)]
    pub(crate) fn connect_without_portal(config: X11DisplayConfig) -> Result<Self, FormaError> {
        Self::connect_inner(config, false)
    }

    fn connect_inner(config: X11DisplayConfig, init_portal: bool) -> Result<Self, FormaError> {
        crate::install_system_locale_provider();
        let display_str = match config.display {
            Some(d) => d,
            None => std::env::var("DISPLAY")
                .map_err(|_| capability_denied(EXT, "DISPLAY environment variable is not set"))?,
        };
        let target = parse_display_target(&display_str)?;
        let mut conn = X11Connection::connect(&target, config.xauthority_path.as_deref())?;
        let randr_state = conn.query_randr_state();
        let scale_factor = randr_state
            .scale_factor
            .unwrap_or_else(|| conn.fallback_screen_scale_factor());
        let vsync = X11VsyncDriver::from_refresh_hz(randr_state.refresh_hz);
        let _ = conn.randr_select_input(
            conn.setup.root_window,
            RR_SCREEN_CHANGE_NOTIFY_MASK | RR_OUTPUT_CHANGE_NOTIFY_MASK,
        );
        let xi2 = conn
            .init_xinput2()
            .map(|(_, caps)| Xi2Tracker::new(caps))
            .unwrap_or_default();
        let clip_atoms = ClipboardAtoms::intern(&mut conn)?;
        let wm_atoms = WmAtoms::intern(&mut conn, clip_atoms.utf8_string)?;
        let xdnd_atoms = XdndAtoms::intern(&mut conn, clip_atoms.incr)?;
        let keyboard_map = conn.get_keyboard_mapping().unwrap_or_default();
        let cursor_font = if let Ok(fid) = conn.alloc_xid()
            && let Ok(seq) = conn.open_font(fid, "cursor")
            && conn.sync_input_focus().is_ok()
            && conn.take_error_for_seq(seq).is_none()
        {
            Some(fid)
        } else {
            None
        };
        let xim = XimState::open(Some(&display_str));

        #[cfg(all(target_os = "linux", not(target_env = "ohos"), feature = "gpu"))]
        let vulkan_xcb_probe = super::ffi::probe_vulkan_xcb_available(Some(&display_str));
        #[cfg(not(all(target_os = "linux", not(target_env = "ohos"), feature = "gpu")))]
        let vulkan_xcb_probe = false;

        let surface = Self {
            core: SurfaceCore::new(),
            windows: BTreeMap::new(),
            popup_children: BTreeMap::new(),
            active_pointer_grab: None,
            conn,
            display_str,
            scale_factor,
            monitors: randr_state.monitors,
            pending_dpi_refresh: false,
            client_side_decorations: config.client_side_decorations,
            wm_atoms,
            clip_atoms,
            xdnd_atoms,
            keyboard_map,
            cursor_font,
            cursor_cache: BTreeMap::new(),
            clipboard: X11ClipboardState::new(),
            xdnd: XdndState::new(),
            xdnd_source: XdndSourceState::new(),
            last_server_time: 0,
            xi2,
            xim,
            drop_events: Vec::new(),
            drag_trackers: BTreeMap::new(),
            chrome_specs: BTreeMap::new(),
            registered_fonts: BTreeMap::new(),
            vsync,
            #[cfg(feature = "linux-atspi")]
            atspi_bridge: None,
            #[cfg(feature = "linux-atspi")]
            atspi_tree: crate::linux::atspi_dbus::AtSpiTreeState::new(
                crate::linux::atspi_dbus::DEFAULT_ATSPI_APP_NAME,
            ),
            pending_ax_actions: Vec::new(),
            present_mode: X11PresentMode::PutImage,
            gpu_policy: GpuProbePolicy::new(vulkan_xcb_probe),
            appearance: crate::linux::LinuxAppearanceState::new(),
            #[cfg(all(
                target_os = "linux",
                not(target_env = "ohos"),
                feature = "linux-portal"
            ))]
            appearance_listener: None,
            #[cfg(all(
                target_os = "linux",
                not(target_env = "ohos"),
                feature = "linux-portal"
            ))]
            tray_items: BTreeMap::new(),
            #[cfg(all(
                target_os = "linux",
                not(target_env = "ohos"),
                feature = "linux-portal"
            ))]
            pending_tray_events: VecDeque::new(),
            #[cfg(all(
                target_os = "linux",
                not(target_env = "ohos"),
                feature = "linux-portal"
            ))]
            sni_watcher_available: false,
            pending_tray_removals: Arc::new(Mutex::new(Vec::new())),
            hotkey_items: BTreeMap::new(),
            pending_hotkey_removals: Arc::new(Mutex::new(Vec::new())),
            pending_hotkey_triggers: VecDeque::new(),
            pending_shell_events: VecDeque::new(),
            next_shell_id: 1,
        };
        #[cfg(all(
            target_os = "linux",
            not(target_env = "ohos"),
            feature = "linux-portal"
        ))]
        let mut surface = surface;
        #[cfg(all(
            target_os = "linux",
            not(target_env = "ohos"),
            feature = "linux-portal"
        ))]
        if init_portal {
            surface.init_appearance_portal();
            surface.sni_watcher_available =
                crate::linux::tray::StatusNotifierClient::probe_watcher_available();
        }
        #[cfg(not(all(
            target_os = "linux",
            not(target_env = "ohos"),
            feature = "linux-portal"
        )))]
        let _ = init_portal;
        Ok(surface)
    }

    #[cfg(all(
        target_os = "linux",
        not(target_env = "ohos"),
        feature = "linux-portal"
    ))]
    fn init_appearance_portal(&mut self) {
        if !crate::linux::portal::is_session_bus_reachable() {
            return;
        }
        let deadline = crate::linux::portal::appearance_deadline();
        let Ok(snapshot) = crate::linux::portal::read_appearance_settings_until(deadline) else {
            return;
        };
        self.appearance.record_snapshot(snapshot);
        if let Ok(listener) =
            crate::linux::portal::PortalAppearanceListener::connect_from_env_until(deadline)
        {
            self.appearance_listener = Some(listener);
        }
    }

    #[cfg(all(
        target_os = "linux",
        not(target_env = "ohos"),
        feature = "linux-portal"
    ))]
    fn pump_appearance_events(&mut self) {
        let Some(listener) = self.appearance_listener.as_mut() else {
            return;
        };
        for msg in listener.poll_messages() {
            if let Some(ev) = crate::linux::portal::parse_setting_changed_signal(&msg) {
                self.appearance.record_portal_event(ev);
            }
        }
        if !listener.is_connected() {
            self.appearance_listener = None;
        }
    }

    /// Reads `org.freedesktop.appearance` from XDG Desktop Portal and caches any updates.
    pub fn sync_appearance_settings(
        &mut self,
    ) -> (
        Option<forma_kernel::ColorScheme>,
        Option<forma_kernel::ContrastMode>,
    ) {
        #[cfg(all(
            target_os = "linux",
            not(target_env = "ohos"),
            feature = "linux-portal"
        ))]
        {
            if crate::linux::portal::is_session_bus_reachable()
                && let Ok(snapshot) = crate::linux::portal::read_appearance_settings()
            {
                self.appearance.record_snapshot(snapshot);
            }
        }
        self.appearance.current()
    }

    /// Returns the latest cached `(color_scheme, contrast)` from `org.freedesktop.appearance`.
    #[must_use]
    pub fn current_appearance(
        &self,
    ) -> (
        Option<forma_kernel::ColorScheme>,
        Option<forma_kernel::ContrastMode>,
    ) {
        self.appearance.current()
    }

    /// Drains deduplicated Linux appearance preference events queued since the last call.
    #[must_use]
    pub fn take_appearance_events(&mut self) -> Vec<crate::linux::LinuxAppearanceEvent> {
        self.appearance.take_events()
    }

    #[cfg(all(
        test,
        target_os = "linux",
        not(target_env = "ohos"),
        feature = "linux-portal"
    ))]
    pub(crate) fn connect_appearance_listener_with(
        &mut self,
        addr: &str,
    ) -> Result<(), FormaError> {
        self.appearance_listener =
            Some(crate::linux::portal::PortalAppearanceListener::connect_address(addr)?);
        Ok(())
    }

    /// Returns the shared X11 VSync driver seeded from RandR refresh rate.
    #[must_use]
    pub const fn vsync_driver(&self) -> &X11VsyncDriver {
        &self.vsync
    }

    /// Returns a mutable reference to the shared X11 VSync driver.
    pub fn vsync_driver_mut(&mut self) -> &mut X11VsyncDriver {
        &mut self.vsync
    }

    /// Convenience connector using an explicit display string or socket path.
    ///
    /// # Errors
    /// Same as [`Self::connect`].
    pub fn connect_display(display: &str) -> Result<Self, FormaError> {
        Self::connect(X11DisplayConfig {
            display: Some(display.to_owned()),
            ..Default::default()
        })
    }

    /// Returns the active frame-presentation transport.
    #[must_use]
    pub fn present_mode(&self) -> X11PresentMode {
        self.present_mode
    }

    /// Returns the current negotiated DPI scale factor (`>= 0.5`).
    #[must_use]
    pub fn display_scale_factor(&self) -> f32 {
        self.scale_factor
    }

    /// Connects the AT-SPI2 D-Bus bridge from `AT_SPI_BUS_ADDRESS` or `DBUS_SESSION_BUS_ADDRESS`.
    ///
    /// # Errors
    /// Returns [`FormaError::CapabilityDenied`] when `linux-atspi` is disabled or bus unavailable.
    pub fn connect_atspi(&mut self) -> Result<(), FormaError> {
        #[cfg(feature = "linux-atspi")]
        {
            let bridge = crate::linux::atspi_dbus::AtSpiDbusBridge::connect_from_env(
                crate::linux::atspi_dbus::AtSpiBridgeConfig::new(),
            )?;
            bridge.seed_elements_from(&self.atspi_tree);
            self.atspi_bridge = Some(bridge);
            Ok(())
        }
        #[cfg(not(feature = "linux-atspi"))]
        {
            Err(capability_denied(
                "a11y.atspi_dbus",
                "AT-SPI2 bridge requires feature linux-atspi",
            ))
        }
    }

    /// Connects the AT-SPI2 D-Bus bridge to an explicit bus address (e.g. `unix:path=...`).
    ///
    /// # Errors
    /// Returns [`FormaError::CapabilityDenied`] when `linux-atspi` is disabled or handshake fails.
    pub fn connect_atspi_with(&mut self, address: &str) -> Result<(), FormaError> {
        #[cfg(feature = "linux-atspi")]
        {
            let bridge = crate::linux::atspi_dbus::AtSpiDbusBridge::connect_address(
                address,
                crate::linux::atspi_dbus::AtSpiBridgeConfig::new(),
            )?;
            bridge.seed_elements_from(&self.atspi_tree);
            self.atspi_bridge = Some(bridge);
            Ok(())
        }
        #[cfg(not(feature = "linux-atspi"))]
        {
            let _ = address;
            Err(capability_denied(
                "a11y.atspi_dbus",
                "AT-SPI2 bridge requires feature linux-atspi",
            ))
        }
    }

    /// Decodes and incrementally merges an AccessKit v4 semantic tree update for AT-SPI2.
    ///
    /// # Errors
    /// Returns [`FormaError::CapabilityDenied`] without `linux-atspi`;
    /// [`FormaError::InvalidOperation`] for invalid payloads.
    pub fn apply_accesskit(&mut self, bytes: &[u8]) -> Result<(), FormaError> {
        #[cfg(feature = "linux-atspi")]
        {
            self.atspi_tree.apply_accesskit(bytes)?;
            if let Some(bridge) = self.atspi_bridge.as_ref() {
                bridge.apply_accesskit(bytes)?;
            }
            Ok(())
        }
        #[cfg(not(feature = "linux-atspi"))]
        {
            let _ = bytes;
            Err(capability_denied(
                "a11y.atspi_dbus",
                "AT-SPI2 bridge requires feature linux-atspi",
            ))
        }
    }

    /// Returns owned snapshots of live AT-SPI2 accessibility elements.
    #[cfg(feature = "linux-atspi")]
    #[must_use]
    pub fn accessibility_elements(&self) -> Vec<crate::linux::atspi_dbus::AtSpiAxElement> {
        self.atspi_tree.elements()
    }

    /// Returns the currently focused packed node ID in AT-SPI2 state, if any.
    #[must_use]
    pub const fn accessibility_focus(&self) -> Option<u64> {
        #[cfg(feature = "linux-atspi")]
        {
            self.atspi_tree.focus()
        }
        #[cfg(not(feature = "linux-atspi"))]
        {
            None
        }
    }

    /// Validates and queues an AT-SPI2 `Action::DoAction` callback against `live_nodes`.
    pub fn handle_atspi_action(
        &mut self,
        node_id: u64,
        action_index: i32,
        live_nodes: &[u64],
    ) -> bool {
        let Some(action) = crate::linux::keymap::map_atspi_action(action_index) else {
            return false;
        };
        let Some(resolved) = crate::resolve_a11y_reverse_action(node_id, live_nodes, action) else {
            return false;
        };
        self.pending_ax_actions.push(resolved);
        true
    }

    /// Drains validated AT-SPI2 reverse semantic actions.
    #[must_use]
    pub fn take_semantic_actions(&mut self) -> Vec<(NodeId, AxAction)> {
        #[cfg(feature = "linux-atspi")]
        if let Some(bridge) = self.atspi_bridge.as_ref() {
            self.pending_ax_actions
                .extend(bridge.take_semantic_actions());
        }
        core::mem::take(&mut self.pending_ax_actions)
    }

    /// Updates `_MOTIF_WM_HINTS` server-side/client-side decoration mode.
    ///
    /// # Errors
    /// Returns [`FormaError::InvalidOperation`] if `id` is unknown/closed or socket write fails.
    pub fn set_decorations(&mut self, id: WindowId, decorated: bool) -> Result<(), FormaError> {
        let wid = self.live_window_xid(id)?;
        let hints: [u32; 5] = [2, 0, u32::from(decorated), 0, 0]; // MWM_HINTS_DECORATIONS
        let mut bytes = [0u8; 20];
        for (i, v) in hints.iter().enumerate() {
            bytes[i * 4..i * 4 + 4].copy_from_slice(&v.to_le_bytes());
        }
        self.conn.change_property(
            wid,
            self.wm_atoms.motif_wm_hints,
            self.wm_atoms.motif_wm_hints,
            32,
            &bytes,
        )
    }

    /// Sends `_NET_WM_STATE` toggle request for `state` on `id`.
    ///
    /// # Errors
    /// Returns [`FormaError::InvalidOperation`] if `id` is unknown/closed or socket write fails.
    pub fn set_wm_state(
        &mut self,
        id: WindowId,
        state: X11WmState,
        enabled: bool,
    ) -> Result<(), FormaError> {
        let wid = self.live_window_xid(id)?;
        let action: u32 = u32::from(enabled);
        let (a1, a2) = match state {
            X11WmState::Maximized => (
                self.wm_atoms.net_wm_state_max_v,
                self.wm_atoms.net_wm_state_max_h,
            ),
            X11WmState::Fullscreen => (self.wm_atoms.net_wm_state_fullscreen, 0),
        };
        let mut ev = [0u8; 32];
        ev[0] = EV_CLIENT_MESSAGE;
        ev[1] = 32;
        ev[4..8].copy_from_slice(&wid.to_le_bytes());
        ev[8..12].copy_from_slice(&self.wm_atoms.net_wm_state.to_le_bytes());
        ev[12..16].copy_from_slice(&action.to_le_bytes());
        ev[16..20].copy_from_slice(&a1.to_le_bytes());
        ev[20..24].copy_from_slice(&a2.to_le_bytes());
        ev[24..28].copy_from_slice(&1u32.to_le_bytes()); // source indication: app
        let root = self.conn.setup.root_window;
        // SubstructureRedirect | SubstructureNotify
        self.conn.send_event(root, (1 << 19) | (1 << 20), &ev)
    }

    /// Triggers EWMH `_NET_WM_MOVERESIZE` interactive move guarded by `resolve_chrome_hit_zone`.
    ///
    /// # Errors
    /// Returns [`FormaError::InvalidOperation`] if `id` is closed, pointer is outside a drag
    /// region, or socket write fails.
    pub fn begin_interactive_move(&mut self, id: WindowId) -> Result<(), FormaError> {
        self.begin_wm_moveresize(id, 8, None) // _NET_WM_MOVERESIZE_MOVE
    }

    /// Triggers EWMH `_NET_WM_MOVERESIZE` interactive resize on `edge`, guarded by
    /// `resolve_chrome_hit_zone` when custom chrome specs are registered for `id`.
    ///
    /// # Errors
    /// Returns [`FormaError::InvalidOperation`] if `id` is closed, pointer is outside the
    /// requested resize edge when chrome specs are active, or socket write fails.
    pub fn begin_interactive_resize(
        &mut self,
        id: WindowId,
        edge: forma_kernel::ResizeEdge,
    ) -> Result<(), FormaError> {
        self.begin_wm_moveresize(id, resize_edge_to_ewmh(edge), Some(edge))
    }

    fn begin_wm_moveresize(
        &mut self,
        id: WindowId,
        direction: u32,
        expected_edge: Option<forma_kernel::ResizeEdge>,
    ) -> Result<(), FormaError> {
        let wid = self.live_window_xid(id)?;
        let Some(entry) = self.windows.get(&id) else {
            return Err(invalid_op("X11 window not found"));
        };
        let (root_x, root_y) = entry.last_root_pointer;
        let pointer = entry.last_pointer;
        let scale = entry.scale_factor.max(0.5);
        let size = forma_kernel::Size {
            width: entry.phys_width as f32 / scale,
            height: entry.phys_height as f32 / scale,
        };
        if let Some((spec, interactive)) = self.chrome_specs.get(&id) {
            let zone = forma_kernel::resolve_chrome_hit_zone(spec, size, pointer, interactive);
            let allowed = match expected_edge {
                None => zone == forma_kernel::ChromeHitZone::Drag,
                Some(edge) => zone == forma_kernel::ChromeHitZone::Resize(edge),
            };
            if !allowed {
                return Err(invalid_op(
                    "X11 interactive move/resize denied outside matching chrome hit zone",
                ));
            }
        }
        let mut ev = [0u8; 32];
        ev[0] = EV_CLIENT_MESSAGE;
        ev[1] = 32;
        ev[4..8].copy_from_slice(&wid.to_le_bytes());
        ev[8..12].copy_from_slice(&self.wm_atoms.net_wm_moveresize.to_le_bytes());
        ev[12..16].copy_from_slice(&i32::from(root_x).to_le_bytes());
        ev[16..20].copy_from_slice(&i32::from(root_y).to_le_bytes());
        ev[20..24].copy_from_slice(&direction.to_le_bytes());
        ev[24..28].copy_from_slice(&1u32.to_le_bytes()); // button 1
        ev[28..32].copy_from_slice(&1u32.to_le_bytes()); // source indication: app
        let root = self.conn.setup.root_window;
        self.conn.send_event(root, (1 << 19) | (1 << 20), &ev)
    }

    /// Requests programmatic window resize (`ConfigureWindow`) in logical px (scaled to physical).
    ///
    /// # Errors
    /// Returns [`FormaError::InvalidOperation`] if dimensions are zero or window is closed.
    pub fn resize_window(
        &mut self,
        id: WindowId,
        width: u32,
        height: u32,
    ) -> Result<(), FormaError> {
        if width == 0 || height == 0 {
            return Err(invalid_op("resize dimensions must be non-zero"));
        }
        let (wid, scale) = {
            let entry = self
                .windows
                .get(&id)
                .ok_or_else(|| invalid_op(format!("unknown X11 window {id:?}")))?;
            (entry.window_id, entry.scale_factor)
        };
        let phys_w = (width as f32 * scale)
            .round()
            .clamp(1.0, f32::from(u16::MAX)) as u32;
        let phys_h = (height as f32 * scale)
            .round()
            .clamp(1.0, f32::from(u16::MAX)) as u32;
        self.conn.configure_window_size(wid, phys_w, phys_h)?;
        self.apply_window_resize(id, phys_w, phys_h);
        Ok(())
    }

    /// Claims `CLIPBOARD` selection ownership via `SetSelectionOwner` (guarded by `guard_clipboard_write`).
    ///
    /// # Errors
    /// Returns [`FormaError::CapabilityDenied`] when unauthorized or disconnected;
    /// [`FormaError::InvalidOperation`] if `text` exceeds `MAX_CLIPBOARD_BYTES` or no window is open.
    pub fn set_clipboard_text(&mut self, authorized: bool, text: &str) -> Result<(), FormaError> {
        // Check authorization first so unauthorized calls return CapabilityDenied even with no open window.
        crate::guard_clipboard_write(authorized, text)?;
        let owner_wid = self
            .first_window_xid()
            .ok_or_else(|| invalid_op("cannot claim X11 CLIPBOARD without an open window"))?;
        self.clipboard
            .set_owner_text(&mut self.conn, self.clip_atoms, owner_wid, authorized, text)
    }

    /// Requests current `CLIPBOARD` contents via `ConvertSelection` and bounded `SelectionNotify` /
    /// inbound `INCR` assembly.
    ///
    /// # Errors
    /// Returns [`FormaError::CapabilityDenied`] when disconnected;
    /// [`FormaError::InvalidOperation`] if no window is open, UTF-8 is invalid, transfer times out,
    /// or payload exceeds `MAX_CLIPBOARD_BYTES`.
    pub fn request_clipboard_text(&mut self) -> Result<Option<String>, FormaError> {
        let wid = self
            .first_window_xid()
            .ok_or_else(|| invalid_op("cannot read X11 CLIPBOARD without an open window"))?;
        self.clipboard.request_text(
            &mut self.conn,
            self.clip_atoms,
            wid,
            CLIPBOARD_REPLY_TIMEOUT,
        )
    }

    /// Claims `CLIPBOARD` ownership for a rich [`ClipboardPayload`] (atomic: validates/encodes before `SetSelectionOwner`).
    ///
    /// # Errors
    /// Returns [`FormaError::CapabilityDenied`] when unauthorized;
    /// [`FormaError::InvalidOperation`] if payload is invalid or no window is open.
    pub fn set_clipboard_payload(
        &mut self,
        authorized: bool,
        payload: &ClipboardPayload,
    ) -> Result<(), FormaError> {
        crate::guard_clipboard_payload_write(authorized, payload)?;
        let owner_wid = self
            .first_window_xid()
            .ok_or_else(|| invalid_op("cannot claim X11 CLIPBOARD without an open window"))?;
        self.clipboard.set_owner_payload(
            &mut self.conn,
            self.clip_atoms,
            owner_wid,
            authorized,
            payload,
        )
    }

    /// Requests current rich `CLIPBOARD` contents via `TARGETS` + per-target bounded `ConvertSelection`
    /// (including bounded inbound `INCR` transfers).
    ///
    /// # Errors
    /// Returns [`FormaError::CapabilityDenied`] when disconnected;
    /// [`FormaError::InvalidOperation`] on invalid UTF-8/image/bounds or `INCR` timeout.
    pub fn request_clipboard_payload(&mut self) -> Result<Option<ClipboardPayload>, FormaError> {
        let wid = self
            .first_window_xid()
            .ok_or_else(|| invalid_op("cannot read X11 CLIPBOARD without an open window"))?;
        self.clipboard.request_payload(
            &mut self.conn,
            self.clip_atoms,
            wid,
            CLIPBOARD_REPLY_TIMEOUT,
        )
    }

    /// Drains unified [`DragDropEvent`]s for the specified window.
    pub fn drain_drag_drop_events(&mut self, id: WindowId) -> Vec<DragDropEvent> {
        self.drag_trackers
            .get_mut(&id)
            .map(crate::common::drag_drop::DragDropTracker::drain)
            .unwrap_or_default()
    }

    /// Updates IME preedit cursor rectangle for XIM candidate positioning.
    pub fn update_ime_caret_rect(&mut self, rect: ImeCursorRect) {
        self.xim.update_caret_rect(rect);
    }

    /// Drains decoded [`NativeEvent`]s produced since the last call.
    pub fn drain_native_events(&mut self) -> Vec<NativeEvent> {
        self.core.drain_native()
    }

    /// Drains decoded `XdndDrop` file-drop events since the last call.
    pub fn drain_drop_events(&mut self) -> Vec<X11DropEvent> {
        std::mem::take(&mut self.drop_events)
    }

    #[cfg(test)]
    pub(super) fn conn_mut(&mut self) -> &mut X11Connection {
        &mut self.conn
    }

    #[cfg(test)]
    pub(super) fn window_xid(&self, id: WindowId) -> Option<u32> {
        self.windows.get(&id).map(|e| e.window_id)
    }

    #[cfg(test)]
    pub(super) fn last_pointer_state(&self, id: WindowId) -> Option<((f32, f32), (i16, i16))> {
        self.windows
            .get(&id)
            .map(|e| (e.last_pointer, e.last_root_pointer))
    }

    fn live_window_xid(&self, id: WindowId) -> Result<u32, FormaError> {
        self.windows
            .get(&id)
            .map(|e| e.window_id)
            .ok_or_else(|| invalid_op(format!("X11 window {id:?} is not open")))
    }

    fn first_window_xid(&self) -> Option<u32> {
        self.windows.values().next().map(|e| e.window_id)
    }

    fn find_window_by_xid(&self, wid: u32) -> Option<WindowId> {
        self.windows
            .iter()
            .find(|(_, e)| e.window_id == wid)
            .map(|(id, _)| *id)
    }

    fn apply_window_resize(&mut self, id: WindowId, phys_w: u32, phys_h: u32) {
        let Some(entry) = self.windows.get_mut(&id) else {
            return;
        };
        if entry.phys_width == phys_w && entry.phys_height == phys_h {
            return;
        }
        entry.phys_width = phys_w;
        entry.phys_height = phys_h;
        let scale = entry.scale_factor;
        let logical_w = (phys_w as f32 / scale).round().max(1.0) as u32;
        let logical_h = (phys_h as f32 / scale).round().max(1.0) as u32;
        if let Some(win) = self.core.get_mut(id) {
            win.width = logical_w;
            win.height = logical_h;
        }
        #[cfg(all(target_os = "linux", not(target_env = "ohos")))]
        if let Some(old_shm) = entry.shm.take() {
            // Gracefully detach even if the server already closed the socket.
            let _ = self.conn.send_shm_detach(old_shm.shmseg);
            let _ = self.conn.sync_input_focus();
            drop(old_shm);
        }
        #[cfg(all(target_os = "linux", not(target_env = "ohos"), feature = "gpu"))]
        if let Some(bridge) = entry.gpu_bridge.as_mut() {
            let new_w = phys_w.clamp(1, u32::from(u16::MAX)) as u16;
            let new_h = phys_h.clamp(1, u32::from(u16::MAX)) as u16;
            bridge.backend.resize(new_w, new_h);
            entry.gpu_dims = (new_w, new_h);
        }
        let _ = self.gpu_policy.on_configure_resize();
        self.core.push_event(ShellEvent::Resized {
            id,
            width: logical_w,
            height: logical_h,
            scale_factor: scale,
        });
    }

    fn emit_preedit_updates(&mut self, updates: Vec<(u32, XimPreeditUpdate)>) {
        for (wid, update) in updates {
            let Some(id) = self.find_window_by_xid(wid) else {
                continue;
            };
            match update {
                XimPreeditUpdate::Started => {
                    self.core.push_event(ShellEvent::CompositionBegan { id });
                }
                XimPreeditUpdate::Updated(text) => {
                    self.core
                        .push_event(ShellEvent::CompositionUpdated { id, text });
                }
                XimPreeditUpdate::Done => {
                    self.core
                        .push_event(ShellEvent::CompositionCancelled { id });
                }
            }
        }
    }

    fn refresh_window_monitor_dpi(&mut self, id: WindowId) {
        if self.monitors.is_empty() {
            return;
        }
        let Some((cx, cy, current_scale)) = self.windows.get(&id).map(|e| {
            let half_w = i32::try_from(e.phys_width / 2).unwrap_or(0);
            let half_h = i32::try_from(e.phys_height / 2).unwrap_or(0);
            (
                e.root_origin.0.saturating_add(half_w),
                e.root_origin.1.saturating_add(half_h),
                e.scale_factor,
            )
        }) else {
            return;
        };
        let Some(mon) = select_randr_monitor_for_center(&self.monitors, cx, cy).copied() else {
            return;
        };
        if let Some(hz) = mon.refresh_hz {
            self.vsync.set_refresh_hz(hz);
        }
        let new_scale = mon.scale_factor.clamp(0.5, 4.0);
        if (new_scale - current_scale).abs() <= 0.01 {
            return;
        }
        if let Some(entry) = self.windows.get_mut(&id) {
            entry.scale_factor = new_scale;
            let logical_w = (entry.phys_width as f32 / new_scale).round().max(1.0) as u32;
            let logical_h = (entry.phys_height as f32 / new_scale).round().max(1.0) as u32;
            if let Some(win) = self.core.get_mut(id) {
                win.scale_factor = new_scale;
                win.width = logical_w;
                win.height = logical_h;
            }
            self.core.push_event(ShellEvent::ScaleChanged {
                id,
                scale_factor: new_scale,
            });
            self.core.push_event(ShellEvent::Resized {
                id,
                width: logical_w,
                height: logical_h,
                scale_factor: new_scale,
            });
        }
    }

    fn process_generic_event(&mut self, pkt: &[u8]) {
        let Some(xi_ext) = self.conn.xi2_ext else {
            return;
        };
        let Some(decoded) = self.xi2.decode_packet(pkt, xi_ext.major_opcode) else {
            return;
        };
        match decoded {
            DecodedXi2Event::DeviceChanged => {}
            DecodedXi2Event::PointerMotion {
                window_xid,
                x_phys,
                y_phys,
                root_x_phys,
                root_y_phys,
            } => {
                let Some(id) = self.find_window_by_xid(window_xid) else {
                    return;
                };
                if let Some(entry) = self.windows.get_mut(&id) {
                    let scale = entry.scale_factor.max(0.5);
                    let x = x_phys / scale;
                    let y = y_phys / scale;
                    entry.last_pointer = (x, y);
                    entry.last_root_pointer =
                        (clamp_root_coord(root_x_phys), clamp_root_coord(root_y_phys));
                    self.core
                        .push_native(NativeEvent::PointerMoved { id, x, y });
                }
            }
            DecodedXi2Event::SmoothScroll {
                window_xid,
                x_phys,
                y_phys,
                root_x_phys,
                root_y_phys,
                dx,
                dy,
                modifiers,
            } => {
                let Some(id) = self.find_window_by_xid(window_xid) else {
                    return;
                };
                let (x, y, moved) = if let Some(entry) = self.windows.get_mut(&id) {
                    let scale = entry.scale_factor.max(0.5);
                    let x = x_phys / scale;
                    let y = y_phys / scale;
                    let moved = (entry.last_pointer.0 - x).abs() > f32::EPSILON
                        || (entry.last_pointer.1 - y).abs() > f32::EPSILON;
                    entry.last_pointer = (x, y);
                    entry.last_root_pointer =
                        (clamp_root_coord(root_x_phys), clamp_root_coord(root_y_phys));
                    (x, y, moved)
                } else {
                    return;
                };
                if moved {
                    self.core
                        .push_native(NativeEvent::PointerMoved { id, x, y });
                }
                self.core.push_native(NativeEvent::Scroll {
                    id,
                    x,
                    y,
                    delta: ScrollDelta {
                        dx,
                        dy,
                        phase: ScrollPhase::Update,
                    },
                    modifiers: Modifiers::from_key_modifiers(modifiers),
                });
            }
            DecodedXi2Event::Touch {
                window_xid,
                pointer_id,
                event_type,
                x_phys,
                y_phys,
                modifiers,
            } => {
                let Some(id) = self.find_window_by_xid(window_xid) else {
                    return;
                };
                let scale = self
                    .windows
                    .get(&id)
                    .map_or(self.scale_factor, |e| e.scale_factor)
                    .max(0.5);
                let sample = PointerSample {
                    pointer_id,
                    kind: PointerKind::Touch,
                    button: None,
                    buttons_mask: 0,
                    x: x_phys / scale,
                    y: y_phys / scale,
                    pressure: if matches!(event_type, EventType::PointerUp) {
                        0.0
                    } else {
                        1.0
                    },
                    tilt_x: 0.0,
                    tilt_y: 0.0,
                    twist: 0.0,
                };
                self.core.push_native(NativeEvent::Pointer {
                    id,
                    event_type,
                    sample,
                    modifiers: Modifiers::from_key_modifiers(modifiers),
                });
            }
        }
    }

    fn cancel_window_touches(&mut self, id: WindowId, window_xid: u32) {
        for pointer_id in self.xi2.cancel_window_touches(window_xid) {
            self.core
                .push_native(NativeEvent::PointerCancel { id, pointer_id });
        }
    }

    fn process_event_packet(&mut self, pkt: [u8; 32]) {
        let code = pkt[0] & 0x7F;
        match code {
            EV_KEY_PRESS | EV_KEY_RELEASE => {
                let keycode = pkt[1];
                let wid = u32::from_le_bytes([pkt[12], pkt[13], pkt[14], pkt[15]]);
                let state = u16::from_le_bytes([pkt[28], pkt[29]]);
                if code == EV_KEY_PRESS && wid == self.conn.setup.root_window {
                    let clean_state =
                        state & !(super::wire::X11_LOCK_MASK | super::wire::X11_MOD2_MASK);
                    if let Some((&hk_id, _)) = self
                        .hotkey_items
                        .iter()
                        .find(|(_, (kc, mods))| *kc == keycode && *mods == clean_state)
                    {
                        crate::shell::push_shell_event_bounded(
                            &mut self.pending_shell_events,
                            crate::shell::ShellEvent::GlobalHotkeyTriggered { hotkey_id: hk_id },
                        );
                        if self.pending_hotkey_triggers.len()
                            >= crate::linux::MAX_APPEARANCE_EVENT_QUEUE
                        {
                            let _ = self.pending_hotkey_triggers.pop_front();
                        }
                        self.pending_hotkey_triggers.push_back(hk_id);
                        return;
                    }
                }
                let Some(id) = self.find_window_by_xid(wid) else {
                    return;
                };
                let root_wid = self.conn.setup.root_window;
                let filtered =
                    self.xim.has_ic(wid) && self.xim.filter_key_event(wid, root_wid, &pkt);
                // Drain callbacks synchronously after XFilterEvent so `Done` clears preedit
                // before any committed `TextInput` from `Xutf8LookupString`.
                let preedit_updates = self.xim.drain_preedit_events(wid);
                self.emit_preedit_updates(preedit_updates);
                if filtered {
                    return;
                }
                let xim_lookup = if code == EV_KEY_PRESS && self.xim.has_ic(wid) {
                    self.xim.lookup_utf8(wid, root_wid, &pkt)
                } else {
                    None
                };
                let fallback_ks = self.keyboard_map.get(&keycode).copied().unwrap_or(0);
                let (keysym, text_override, use_xim_result) = match xim_lookup {
                    Some((opt_ks, opt_text)) => (opt_ks.unwrap_or(fallback_ks), opt_text, true),
                    None => (fallback_ks, None, false),
                };
                let decoded = decode_x11_key(keysym, state);
                let shift = (state & super::input::X11_SHIFT_MASK) != 0;
                if let Some(key) = decoded.key {
                    if code == EV_KEY_PRESS {
                        self.core
                            .push_native(NativeEvent::KeyPressed { id, key, shift });
                    } else {
                        self.core
                            .push_native(NativeEvent::KeyReleased { id, key, shift });
                    }
                }
                if code == EV_KEY_PRESS {
                    let text = if use_xim_result {
                        text_override.filter(|t| !t.is_empty())
                    } else {
                        decoded.text
                    };
                    if let Some(text) = text {
                        self.core.push_event(ShellEvent::TextInput { id, text });
                    }
                }
            }
            EV_BUTTON_PRESS | EV_BUTTON_RELEASE => {
                let detail = pkt[1];
                let event_time = u32::from_le_bytes([pkt[4], pkt[5], pkt[6], pkt[7]]);
                if event_time != 0 {
                    self.last_server_time = event_time;
                }
                if code == EV_BUTTON_RELEASE && self.xdnd_source.is_active() {
                    let _ = self.xdnd_source.on_button_release(
                        &mut self.conn,
                        self.xdnd_atoms,
                        self.last_server_time,
                    );
                }
                let wid = u32::from_le_bytes([pkt[12], pkt[13], pkt[14], pkt[15]]);
                let rx = i16::from_le_bytes([pkt[20], pkt[21]]);
                let ry = i16::from_le_bytes([pkt[22], pkt[23]]);
                let ex = i16::from_le_bytes([pkt[24], pkt[25]]);
                let ey = i16::from_le_bytes([pkt[26], pkt[27]]);
                let state = u16::from_le_bytes([pkt[28], pkt[29]]);
                let Some(id) = self.find_window_by_xid(wid) else {
                    return;
                };
                let decoded = decode_x11_button(detail);
                if code == EV_BUTTON_RELEASE && decoded.ignore_release {
                    return;
                }
                if (decoded.scroll_delta_x.is_some() || decoded.scroll_delta_y.is_some())
                    && self.xi2.should_suppress_legacy_wheel(event_time)
                {
                    return;
                }
                let Some(entry) = self.windows.get_mut(&id) else {
                    return;
                };
                let x = f32::from(ex) / entry.scale_factor;
                let y = f32::from(ey) / entry.scale_factor;
                entry.last_pointer = (x, y);
                entry.last_root_pointer = (rx, ry);
                if decoded.scroll_delta_x.is_some() || decoded.scroll_delta_y.is_some() {
                    let delta = ScrollDelta {
                        dx: decoded.scroll_delta_x.unwrap_or(0.0),
                        dy: decoded.scroll_delta_y.unwrap_or(0.0),
                        phase: ScrollPhase::Update,
                    };
                    self.core.push_native(NativeEvent::Scroll {
                        id,
                        x,
                        y,
                        delta,
                        modifiers: Modifiers::from_key_modifiers(decode_x11_modifiers(state)),
                    });
                } else if decoded.button.is_some() {
                    if code == EV_BUTTON_PRESS {
                        self.core
                            .push_native(NativeEvent::PointerPressed { id, x, y });
                    } else {
                        self.core
                            .push_native(NativeEvent::PointerReleased { id, x, y });
                    }
                }
            }
            EV_MOTION_NOTIFY => {
                let event_time = u32::from_le_bytes([pkt[4], pkt[5], pkt[6], pkt[7]]);
                if event_time != 0 {
                    self.last_server_time = event_time;
                }
                let wid = u32::from_le_bytes([pkt[12], pkt[13], pkt[14], pkt[15]]);
                let rx = i16::from_le_bytes([pkt[20], pkt[21]]);
                let ry = i16::from_le_bytes([pkt[22], pkt[23]]);
                let ex = i16::from_le_bytes([pkt[24], pkt[25]]);
                let ey = i16::from_le_bytes([pkt[26], pkt[27]]);
                if self.xdnd_source.is_active() && !self.xdnd_source.is_drop_sent() {
                    let root = self.conn.setup.root_window;
                    let _ = self.xdnd_source.on_motion_notify(
                        &mut self.conn,
                        self.xdnd_atoms,
                        root,
                        rx,
                        ry,
                        self.last_server_time,
                    );
                }
                let Some(id) = self.find_window_by_xid(wid) else {
                    return;
                };
                if let Some(entry) = self.windows.get_mut(&id) {
                    let x = f32::from(ex) / entry.scale_factor;
                    let y = f32::from(ey) / entry.scale_factor;
                    entry.last_pointer = (x, y);
                    entry.last_root_pointer = (rx, ry);
                    self.core
                        .push_native(NativeEvent::PointerMoved { id, x, y });
                }
            }
            EV_FOCUS_IN | EV_FOCUS_OUT => {
                let wid = u32::from_le_bytes([pkt[4], pkt[5], pkt[6], pkt[7]]);
                let focused = code == EV_FOCUS_IN;
                self.xim.set_focus(wid, focused);
                if let Some(id) = self.find_window_by_xid(wid) {
                    if let Some(entry) = self.windows.get_mut(&id) {
                        entry.has_focus = focused;
                    }
                    self.core.set_focus(id, focused);
                    if !focused {
                        self.cancel_window_touches(id, wid);
                    }
                }
            }
            EV_EXPOSE => {
                let wid = u32::from_le_bytes([pkt[4], pkt[5], pkt[6], pkt[7]]);
                let count = u16::from_le_bytes([pkt[16], pkt[17]]);
                if count == 0
                    && let Some(id) = self.find_window_by_xid(wid)
                {
                    self.core.push_event(ShellEvent::RedrawRequested { id });
                }
            }
            EV_CONFIGURE_NOTIFY => {
                self.xdnd.on_configure_notify(&pkt);
                let synthetic = (pkt[0] & 0x80) != 0;
                let wid = u32::from_le_bytes([pkt[8], pkt[9], pkt[10], pkt[11]]);
                let ev_x = i16::from_le_bytes([pkt[16], pkt[17]]);
                let ev_y = i16::from_le_bytes([pkt[18], pkt[19]]);
                let w = u32::from(u16::from_le_bytes([pkt[20], pkt[21]])).max(1);
                let h = u32::from(u16::from_le_bytes([pkt[22], pkt[23]])).max(1);
                if let Some(id) = self.find_window_by_xid(wid) {
                    let origin = if !synthetic && self.monitors.len() > 1 {
                        let root = self.conn.setup.root_window;
                        self.conn
                            .translate_coordinates(wid, root, 0, 0)
                            .map_or((i32::from(ev_x), i32::from(ev_y)), |(_, rx, ry)| {
                                (i32::from(rx), i32::from(ry))
                            })
                    } else {
                        (i32::from(ev_x), i32::from(ev_y))
                    };
                    if let Some(entry) = self.windows.get_mut(&id) {
                        entry.root_origin = origin;
                    }
                    self.apply_window_resize(id, w, h);
                    self.refresh_window_monitor_dpi(id);
                }
            }
            EV_SELECTION_CLEAR => {
                let sel = u32::from_le_bytes([pkt[12], pkt[13], pkt[14], pkt[15]]);
                self.clipboard.on_selection_clear(sel, self.clip_atoms);
                let _ = self.xdnd_source.on_selection_clear(sel, self.xdnd_atoms);
            }
            EV_PROPERTY_NOTIFY => {
                // Drives outbound Xdnd INCR chunks when requestor deletes the target property.
                let _ = self.xdnd_source.on_property_delete(&mut self.conn, &pkt);
            }
            EV_SELECTION_REQUEST => {
                if !self
                    .xdnd_source
                    .handle_selection_request(&mut self.conn, self.xdnd_atoms, &pkt)
                    .unwrap_or(false)
                {
                    let _ = self.clipboard.handle_selection_request(
                        &mut self.conn,
                        self.clip_atoms,
                        &pkt,
                    );
                }
            }
            EV_SELECTION_NOTIFY => {
                let lookup_map: Vec<(u32, WindowId)> = self
                    .windows
                    .iter()
                    .map(|(id, e)| (e.window_id, *id))
                    .collect();
                let (legacy, unified) = self.xdnd.handle_selection_notify(
                    &mut self.conn,
                    self.xdnd_atoms,
                    &pkt,
                    |wid| {
                        lookup_map
                            .iter()
                            .find(|(x, _)| *x == wid)
                            .map(|(_, id)| *id)
                    },
                );
                if let Some(drop_ev) = legacy {
                    self.drop_events.push(drop_ev);
                }
                if let Some((wid, ev)) = unified
                    && let Some(id) = self.find_window_by_xid(wid)
                {
                    let _ = self.drag_trackers.entry(id).or_default().push(ev);
                }
            }
            EV_CLIENT_MESSAGE => {
                let wid = u32::from_le_bytes([pkt[4], pkt[5], pkt[6], pkt[7]]);
                let msg_type = u32::from_le_bytes([pkt[8], pkt[9], pkt[10], pkt[11]]);
                let d0 = u32::from_le_bytes([pkt[12], pkt[13], pkt[14], pkt[15]]);
                if msg_type == self.wm_atoms.wm_protocols && d0 == self.wm_atoms.wm_delete_window {
                    if let Some(id) = self.find_window_by_xid(wid) {
                        self.core.push_event(ShellEvent::CloseRequested { id });
                    }
                } else if self.xdnd_source.on_xdnd_status(self.xdnd_atoms, &pkt)
                    || self.xdnd_source.on_xdnd_finished(self.xdnd_atoms, &pkt)
                {
                } else if let Some((target_wid, ev)) =
                    self.xdnd
                        .handle_client_message(&mut self.conn, self.xdnd_atoms, &pkt)
                    && let Some(id) = self.find_window_by_xid(target_wid)
                {
                    let _ = self.drag_trackers.entry(id).or_default().push(ev);
                }
            }
            _ => {
                let is_randr = self.conn.randr_ext.is_some_and(|randr| {
                    code == randr.first_event
                        || (code == randr.first_event.wrapping_add(1)
                            && pkt[1] == RR_NOTIFY_SUB_OUTPUT_CHANGE)
                });
                if is_randr {
                    self.pending_dpi_refresh = true;
                } else {
                    #[cfg(all(target_os = "linux", not(target_env = "ohos")))]
                    if let Some(shm) = self.conn.shm_ext
                        && code == shm.first_event
                    {
                        let seg = u32::from_le_bytes([pkt[12], pkt[13], pkt[14], pkt[15]]);
                        for entry in self.windows.values_mut() {
                            if let Some(s) = entry.shm.as_mut()
                                && s.shmseg == seg
                            {
                                s.in_flight_events = s.in_flight_events.saturating_sub(1);
                            }
                        }
                    }
                }
            }
        }
    }

    #[cfg(all(target_os = "linux", not(target_env = "ohos")))]
    fn release_shm_graceful(&mut self, shm: ShmState) {
        // Ignore ShmDetach/sync errors when the X server already closed the socket;
        // `ShmSegment::drop` always cleans up `shmdt` and `IPC_RMID`.
        let _ = self.conn.send_shm_detach(shm.shmseg);
        let _ = self.conn.sync_input_focus();
        drop(shm);
    }

    #[cfg(all(target_os = "linux", not(target_env = "ohos")))]
    fn ensure_shm_state(
        &mut self,
        id: WindowId,
        width: u32,
        height: u32,
    ) -> Result<bool, FormaError> {
        if self.conn.shm_ext.is_none() {
            return Ok(false);
        }
        let need_create = match self.windows.get(&id) {
            Some(entry) if entry.shm_failed => return Ok(false),
            Some(entry) => match entry.shm.as_ref() {
                Some(s) => s.width != width || s.height != height,
                None => true,
            },
            None => return Err(invalid_op(format!("unknown X11 window {id:?}"))),
        };
        if !need_create {
            return Ok(true);
        }
        if let Some(old) = self.windows.get_mut(&id).and_then(|e| e.shm.take()) {
            self.release_shm_graceful(old);
        }
        let byte_len = (width as usize)
            .checked_mul(height as usize)
            .and_then(|px| px.checked_mul(4))
            .ok_or_else(|| invalid_op("MIT-SHM frame size overflow"))?;
        let mut segment = match super::ffi::ShmSegment::create(byte_len) {
            Ok(seg) => seg,
            Err(_) => {
                if let Some(e) = self.windows.get_mut(&id) {
                    e.shm_failed = true;
                }
                return Ok(false);
            }
        };
        let shmid = segment.shmid_u32()?;
        let shmseg = self.conn.alloc_xid()?;
        let attach_seq = self.conn.send_shm_attach(shmseg, shmid)?;
        let sync_ok = self.conn.sync_input_focus().is_ok();
        let attach_err = self.conn.take_error_for_seq(attach_seq);
        if !sync_ok || attach_err.is_some() {
            // Segment Drop performs shmdt + IPC_RMID automatically.
            drop(segment);
            if let Some(e) = self.windows.get_mut(&id) {
                e.shm_failed = true;
            }
            return Ok(false);
        }
        // Schedule kernel reclamation immediately after server attached.
        segment.mark_rmid();
        if let Some(entry) = self.windows.get_mut(&id) {
            entry.shm = Some(ShmState {
                shmseg,
                segment,
                width,
                height,
                in_flight_events: 0,
            });
        }
        Ok(true)
    }

    #[cfg(all(target_os = "linux", not(target_env = "ohos")))]
    #[allow(clippy::too_many_arguments)]
    fn try_present_shm_rect(
        &mut self,
        id: WindowId,
        wid: u32,
        gc: u32,
        rgba: &[u8],
        frame_w: usize,
        frame_h: usize,
        rects: &[(usize, usize, usize, usize)],
    ) -> Result<bool, FormaError> {
        if !self.ensure_shm_state(id, frame_w as u32, frame_h as u32)? {
            return Ok(false);
        }
        let (shmseg, in_flight_events) = match self.windows.get(&id).and_then(|e| e.shm.as_ref()) {
            Some(s) => (s.shmseg, s.in_flight_events),
            None => return Ok(false),
        };
        if in_flight_events > 0 {
            let remaining = self.conn.wait_shm_completion(
                shmseg,
                in_flight_events,
                Instant::now() + IO_TIMEOUT,
            );
            let cleared = if remaining == 0 {
                true
            } else if self.conn.sync_input_focus().is_ok() {
                // Strip any late prior-frame completions before resetting in_flight_events
                // so they cannot prematurely satisfy the next frame's wait counter.
                self.conn.drain_shm_completions(shmseg);
                true
            } else {
                false
            };
            if let Some(s) = self.windows.get_mut(&id).and_then(|e| e.shm.as_mut()) {
                // Only clear to 0 once all completions arrived or the sync barrier succeeded.
                s.in_flight_events = if cleared { 0 } else { remaining };
            }
            if !cleared {
                return Err(capability_denied(EXT, "MIT-SHM sync barrier failed"));
            }
        }
        // Pack all clamped damage rectangles into the SHM segment before issuing ShmPutImage.
        let mut temp_row = vec![0u8; frame_w.saturating_mul(4)];
        for &(x0, y0, x1, y1) in rects {
            let rw = x1.saturating_sub(x0);
            for y in y0..y1 {
                self.conn
                    .pack_row_into_slice(rgba, frame_w, x0, y, rw, &mut temp_row[..rw * 4])?;
                if let Some(s) = self.windows.get_mut(&id).and_then(|e| e.shm.as_mut()) {
                    let row_start = y
                        .checked_mul(frame_w)
                        .and_then(|p| p.checked_add(x0))
                        .and_then(|p| p.checked_mul(4))
                        .ok_or_else(|| invalid_op("SHM row offset overflow"))?;
                    let slice = s.segment.as_mut_slice();
                    let row_end = row_start
                        .checked_add(rw * 4)
                        .ok_or_else(|| invalid_op("SHM row end overflow"))?;
                    if row_end > slice.len() {
                        return Err(invalid_op("SHM write out of bounds"));
                    }
                    slice[row_start..row_end].copy_from_slice(&temp_row[..rw * 4]);
                }
            }
        }
        let tw = u16::try_from(frame_w).map_err(|_| invalid_op("SHM width exceeds u16"))?;
        let th = u16::try_from(frame_h).map_err(|_| invalid_op("SHM height exceeds u16"))?;
        let mut sent_events = 0usize;
        let send_res =
            super::wire::send_shm_rects_counted(rects, &mut sent_events, |(x0, y0, x1, y1)| {
                let rw = x1.saturating_sub(x0);
                let rh = y1.saturating_sub(y0);
                self.conn.send_shm_put_image(
                    wid,
                    gc,
                    tw,
                    th,
                    u16::try_from(x0).map_err(|_| invalid_op("SHM src_x exceeds u16"))?,
                    u16::try_from(y0).map_err(|_| invalid_op("SHM src_y exceeds u16"))?,
                    u16::try_from(rw).map_err(|_| invalid_op("SHM src_w exceeds u16"))?,
                    u16::try_from(rh).map_err(|_| invalid_op("SHM src_h exceeds u16"))?,
                    i16::try_from(x0).map_err(|_| invalid_op("SHM dst_x exceeds i16"))?,
                    i16::try_from(y0).map_err(|_| invalid_op("SHM dst_y exceeds i16"))?,
                    shmseg,
                )
            });
        if sent_events > 0
            && let Some(s) = self.windows.get_mut(&id).and_then(|e| e.shm.as_mut())
        {
            s.in_flight_events = s.in_flight_events.saturating_add(sent_events);
        }
        send_res?;
        self.present_mode = X11PresentMode::MitShm;
        Ok(true)
    }
}

impl Surface for X11Surface {
    fn open(&mut self, spec: &WindowSpec) -> Result<WindowId, FormaError> {
        let explicit_scale = spec.scale_factor.is_finite()
            && spec.scale_factor > 0.0
            && (spec.scale_factor - 1.0).abs() > f32::EPSILON;
        let scale = if explicit_scale {
            spec.scale_factor.clamp(0.5, 4.0)
        } else {
            self.scale_factor
        };
        let logical_w = spec.width.max(1);
        let logical_h = spec.height.max(1);
        let phys_w = (logical_w as f32 * scale)
            .round()
            .clamp(1.0, f32::from(u16::MAX)) as u32;
        let phys_h = (logical_h as f32 * scale)
            .round()
            .clamp(1.0, f32::from(u16::MAX)) as u32;

        let wid = self.conn.alloc_xid()?;
        let gc_id = self.conn.alloc_xid()?;
        self.conn.create_window(wid, phys_w, phys_h)?;
        self.conn.create_gc(gc_id, wid)?;
        self.conn.change_property(
            wid,
            self.wm_atoms.wm_protocols,
            ATOM_ATOM,
            32,
            &self.wm_atoms.wm_delete_window.to_le_bytes(),
        )?;
        self.conn.change_property(
            wid,
            self.wm_atoms.net_wm_name,
            self.wm_atoms.utf8_string,
            8,
            spec.title.as_bytes(),
        )?;
        let decorated = !self.client_side_decorations;
        let hints: [u32; 5] = [2, 0, u32::from(decorated), 0, 0];
        let mut hint_bytes = [0u8; 20];
        for (i, v) in hints.iter().enumerate() {
            hint_bytes[i * 4..i * 4 + 4].copy_from_slice(&v.to_le_bytes());
        }
        self.conn.change_property(
            wid,
            self.wm_atoms.motif_wm_hints,
            self.wm_atoms.motif_wm_hints,
            32,
            &hint_bytes,
        )?;
        self.xdnd
            .advertise_aware(&mut self.conn, self.xdnd_atoms, wid)?;
        if let Ok(pid_atom) = self.conn.intern_atom("_NET_WM_PID") {
            let _ = self.conn.change_property(
                wid,
                pid_atom,
                ATOM_CARDINAL,
                32,
                &std::process::id().to_le_bytes(),
            );
        }
        self.conn.map_window(wid)?;
        self.conn.sync_input_focus()?;
        // Create XIC strictly after the server has realized the mapped window via sync barrier.
        let _ = self.xim.create_ic(wid);
        if let Some(xi_ext) = self.conn.xi2_ext {
            let mut mask_bits = 0u32;
            if !self.xi2.caps().scroll_axes.is_empty() {
                mask_bits |= (1 << 6) | (1 << 1); // XI_Motion | XI_DeviceChanged
            }
            if self.xi2.caps().has_touch && self.xi2.caps().version >= (2, 2) {
                mask_bits |= (1 << 18) | (1 << 19) | (1 << 20); // TouchBegin | Update | End
            }
            if mask_bits != 0 {
                let _ = self
                    .conn
                    .xi_select_events(xi_ext.major_opcode, wid, mask_bits);
            }
        }

        let mut logical_spec = spec.clone();
        logical_spec.width = logical_w;
        logical_spec.height = logical_h;
        logical_spec.scale_factor = scale;
        let root_origin = self
            .conn
            .translate_coordinates(wid, self.conn.setup.root_window, 0, 0)
            .map_or((0, 0), |(_, rx, ry)| (i32::from(rx), i32::from(ry)));
        let id = self.core.insert_window(wid, &logical_spec, true);
        self.windows.insert(
            id,
            X11WindowEntry {
                window_id: wid,
                gc_id,
                root_origin,
                phys_width: phys_w,
                phys_height: phys_h,
                scale_factor: scale,
                last_pointer: (0.0, 0.0),
                last_root_pointer: (0, 0),
                is_popup: false,
                popup_parent: None,
                has_focus: false,
                #[cfg(all(target_os = "linux", not(target_env = "ohos")))]
                shm: None,
                #[cfg(all(target_os = "linux", not(target_env = "ohos")))]
                shm_failed: false,
                #[cfg(all(target_os = "linux", not(target_env = "ohos"), feature = "gpu"))]
                gpu_bridge: None,
                #[cfg(all(target_os = "linux", not(target_env = "ohos"), feature = "gpu"))]
                gpu_dims: (0, 0),
            },
        );
        if !explicit_scale {
            self.refresh_window_monitor_dpi(id);
        }
        Ok(id)
    }

    fn poll(&mut self) -> Vec<ShellEvent> {
        let _ = self.conn.drain_available_nonblocking();
        while let Some(ev) = self.conn.pop_queued_event() {
            match ev {
                QueuedX11Event::Core(pkt) => self.process_event_packet(pkt),
                QueuedX11Event::Generic(gpkt) => self.process_generic_event(&gpkt),
            }
        }
        let preedit_updates = self.xim.drain_all_preedit_events();
        self.emit_preedit_updates(preedit_updates);
        if self.pending_dpi_refresh {
            self.pending_dpi_refresh = false;
            let state = self.conn.query_randr_state();
            self.monitors = state.monitors;
            if let Some(hz) = state.refresh_hz {
                self.vsync.set_refresh_hz(hz);
            }
            if let Some(raw_scale) = state.scale_factor {
                self.scale_factor = raw_scale.clamp(0.5, 4.0);
            }
            let open_ids: Vec<WindowId> = self.windows.keys().copied().collect();
            for id in open_ids {
                self.refresh_window_monitor_dpi(id);
            }
        }
        let lookup_map: Vec<(u32, WindowId)> = self
            .windows
            .iter()
            .map(|(id, e)| (e.window_id, *id))
            .collect();
        let (legacy, unified) = self
            .xdnd
            .poll_timeout(&mut self.conn, self.xdnd_atoms, |wid| {
                lookup_map
                    .iter()
                    .find(|(x, _)| *x == wid)
                    .map(|(_, id)| *id)
            });
        if let Some(drop_ev) = legacy {
            self.drop_events.push(drop_ev);
        }
        if let Some((wid, ev)) = unified
            && let Some(id) = self.find_window_by_xid(wid)
        {
            let _ = self.drag_trackers.entry(id).or_default().push(ev);
        }
        #[cfg(all(
            target_os = "linux",
            not(target_env = "ohos"),
            feature = "linux-portal"
        ))]
        self.pump_appearance_events();
        self.drain_shell_removals();
        #[cfg(all(
            target_os = "linux",
            not(target_env = "ohos"),
            feature = "linux-portal"
        ))]
        self.pump_tray_events();
        self.core.drain_events()
    }

    fn close(&mut self, id: WindowId) -> Result<(), FormaError> {
        // Cascade-close child popups in LIFO order before destroying their parent.
        if let Some(children) = self.popup_children.remove(&id) {
            for child in children.into_iter().rev() {
                let _ = self.close(child);
            }
        }
        let Some(_) = self.core.close_window_checked(id, "X11")? else {
            return Ok(());
        };
        if let Some(entry) = self.windows.remove(&id) {
            #[cfg(all(target_os = "linux", not(target_env = "ohos")))]
            let mut entry = entry;
            if let Some(parent_id) = entry.popup_parent {
                if let Some(siblings) = self.popup_children.get_mut(&parent_id) {
                    siblings.retain(|&c| c != id);
                }
                if entry.has_focus
                    && let Some(parent_wid) = self.windows.get(&parent_id).map(|e| e.window_id)
                {
                    let _ = self.conn.set_input_focus(parent_wid, self.last_server_time);
                }
            }
            if self.active_pointer_grab == Some(id) {
                self.active_pointer_grab = None;
                let _ = self.conn.ungrab_pointer(0);
            }
            self.cancel_window_touches(id, entry.window_id);
            // 1. Destroy XIC strictly before DestroyWindow.
            self.xim.destroy_ic(entry.window_id);
            // 2. Drop Vulkan XCB GPU bridge strictly before Destroying the X11 Window XID.
            #[cfg(all(target_os = "linux", not(target_env = "ohos"), feature = "gpu"))]
            drop(entry.gpu_bridge.take());
            // 3. Detach MIT-SHM gracefully even if socket is already closed, then drop ShmSegment.
            #[cfg(all(target_os = "linux", not(target_env = "ohos")))]
            if let Some(shm) = entry.shm.take() {
                self.release_shm_graceful(shm);
            }
            // 4. Free GC and DestroyWindow.
            self.xdnd.remove_window(entry.window_id);
            self.drag_trackers.remove(&id);
            self.chrome_specs.remove(&id);
            let _ = self.conn.free_gc(entry.gc_id);
            let _ = self.conn.destroy_window(entry.window_id);
        }
        Ok(())
    }

    fn set_title(&mut self, id: WindowId, title: &str) -> Result<(), FormaError> {
        self.core.set_title_checked(id, title, "X11")?;
        let wid = self.live_window_xid(id)?;
        self.conn.change_property(
            wid,
            self.wm_atoms.net_wm_name,
            self.wm_atoms.utf8_string,
            8,
            title.as_bytes(),
        )
    }

    fn request_redraw(&mut self, id: WindowId) -> Result<(), FormaError> {
        self.core.request_redraw_checked(id, "X11")
    }

    fn size(&self, id: WindowId) -> Option<Size<f32>> {
        self.core.size(id)
    }

    fn scale_factor(&self, id: WindowId) -> Option<f32> {
        self.core.scale_factor(id)
    }

    fn is_open(&self, id: WindowId) -> bool {
        self.core.is_open(id)
    }

    fn capabilities(&self) -> PlatformCapabilities {
        let base = PlatformCapabilities::PRESENT_PIXELS
            .union(PlatformCapabilities::MULTI_WINDOW)
            .union(PlatformCapabilities::CLIPBOARD)
            .union(PlatformCapabilities::WINDOW_CHROME)
            .union(PlatformCapabilities::NATIVE_POPUP)
            .union(PlatformCapabilities::GLOBAL_HOTKEY)
            .union(crate::linux::portal_shell_caps());
        #[cfg(all(
            target_os = "linux",
            not(target_env = "ohos"),
            feature = "linux-portal"
        ))]
        let base = if self.sni_watcher_available {
            base.union(PlatformCapabilities::SYSTEM_TRAY)
        } else {
            base
        };
        if self.cursor_font.is_some() {
            base.union(PlatformCapabilities::CURSOR)
        } else {
            base
        }
    }

    fn set_cursor(&mut self, id: WindowId, cursor: CursorIcon) -> Result<(), FormaError> {
        let wid = self.live_window_xid(id)?;
        let Some(font_id) = self.cursor_font else {
            return Err(capability_denied(
                "cursor",
                "X11 cursor font could not be opened",
            ));
        };
        let cid = if let Some(&cached) = self.cursor_cache.get(&cursor) {
            cached
        } else {
            let new_cid = self.conn.alloc_xid()?;
            self.conn
                .create_glyph_cursor(new_cid, font_id, x11_cursor_glyph(cursor))?;
            self.cursor_cache.insert(cursor, new_cid);
            new_cid
        };
        self.conn.set_window_cursor_xid(wid, cid)
    }
}

impl crate::shell::OsShell for X11Surface {
    fn apply_window_chrome(
        &mut self,
        window: WindowId,
        spec: &forma_kernel::WindowChromeSpec,
    ) -> Result<(), FormaError> {
        self.set_title(window, &spec.title)?;
        self.set_decorations(window, spec.decorations)?;
        self.client_side_decorations = !spec.decorations;
        let entry = self
            .chrome_specs
            .entry(window)
            .or_insert_with(|| (spec.clone(), Vec::new()));
        entry.0 = spec.clone();
        Ok(())
    }

    fn set_chrome_interactive_rects(
        &mut self,
        window: WindowId,
        rects: &[Rect],
    ) -> Result<(), FormaError> {
        let _ = self.live_window_xid(window)?;
        let entry = self
            .chrome_specs
            .entry(window)
            .or_insert_with(|| (forma_kernel::WindowChromeSpec::default(), Vec::new()));
        entry.1 = rects.to_vec();
        Ok(())
    }

    fn open_popup(
        &mut self,
        parent: WindowId,
        spec: &crate::shell::NativePopupSpec,
    ) -> Result<crate::shell::NativePopupHandle, FormaError> {
        if spec.width == 0 || spec.height == 0 {
            return Err(invalid_op("popup dimensions must be non-zero"));
        }
        if !spec.anchor.x.is_finite()
            || !spec.anchor.y.is_finite()
            || !spec.anchor.width.is_finite()
            || !spec.anchor.height.is_finite()
        {
            return Err(invalid_op("popup anchor coordinates must be finite"));
        }
        let (parent_wid, parent_scale, parent_origin) = self
            .windows
            .get(&parent)
            .map(|e| (e.window_id, e.scale_factor.max(0.5), e.root_origin))
            .ok_or_else(|| invalid_op(format!("popup parent {parent:?} is not open")))?;
        let base_origin = self
            .conn
            .translate_coordinates(parent_wid, self.conn.setup.root_window, 0, 0)
            .map_or(parent_origin, |(_, rx, ry)| (i32::from(rx), i32::from(ry)));
        let anchor_x_px = base_origin.0 as f32 + spec.anchor.x * parent_scale;
        let anchor_y_px =
            base_origin.1 as f32 + (spec.anchor.y + spec.anchor.height) * parent_scale;
        let root_x = clamp_root_coord(anchor_x_px);
        let root_y = clamp_root_coord(anchor_y_px);
        let phys_w = (spec.width as f32 * parent_scale)
            .round()
            .clamp(1.0, f32::from(u16::MAX)) as u32;
        let phys_h = (spec.height as f32 * parent_scale)
            .round()
            .clamp(1.0, f32::from(u16::MAX)) as u32;

        let popup_wid = self.conn.alloc_xid()?;
        let gc_id = self.conn.alloc_xid()?;
        self.conn
            .create_popup_window(popup_wid, root_x, root_y, phys_w, phys_h)?;
        if let Err(err) = (|| -> Result<(), FormaError> {
            self.conn.create_gc(gc_id, popup_wid)?;
            self.conn.change_property(
                popup_wid,
                ATOM_WM_TRANSIENT_FOR,
                ATOM_WINDOW,
                32,
                &parent_wid.to_le_bytes(),
            )?;
            self.conn.map_window(popup_wid)?;
            self.conn.sync_input_focus()?;
            if spec.grab {
                // ButtonPress | ButtonRelease | PointerMotion mask (u16 in GrabPointer).
                let grab_mask = (1u16 << 2) | (1u16 << 3) | (1u16 << 6);
                self.conn.grab_pointer(popup_wid, grab_mask, 0)?;
            }
            Ok(())
        })() {
            let _ = self.conn.free_gc(gc_id);
            let _ = self.conn.destroy_window(popup_wid);
            return Err(err);
        }

        let mut win_spec = WindowSpec::new("", spec.width, spec.height);
        win_spec.scale_factor = parent_scale;
        let id = self.core.insert_window(popup_wid, &win_spec, true);
        self.windows.insert(
            id,
            X11WindowEntry {
                window_id: popup_wid,
                gc_id,
                root_origin: (i32::from(root_x), i32::from(root_y)),
                phys_width: phys_w,
                phys_height: phys_h,
                scale_factor: parent_scale,
                last_pointer: (0.0, 0.0),
                last_root_pointer: (root_x, root_y),
                is_popup: true,
                popup_parent: Some(parent),
                has_focus: false,
                #[cfg(all(target_os = "linux", not(target_env = "ohos")))]
                shm: None,
                #[cfg(all(target_os = "linux", not(target_env = "ohos")))]
                shm_failed: false,
                #[cfg(all(target_os = "linux", not(target_env = "ohos"), feature = "gpu"))]
                gpu_bridge: None,
                #[cfg(all(target_os = "linux", not(target_env = "ohos"), feature = "gpu"))]
                gpu_dims: (0, 0),
            },
        );
        if spec.grab {
            self.active_pointer_grab = Some(id);
        }
        self.popup_children.entry(parent).or_default().push(id);
        Ok(crate::shell::NativePopupHandle { window: id, parent })
    }

    fn save_file_dialog(
        &mut self,
        authorized: bool,
        spec: &crate::shell::SaveFileDialogSpec,
    ) -> Result<Option<String>, FormaError> {
        if !authorized {
            return Err(capability_denied(
                "file_dialog",
                "save file dialog denied for unauthorized context",
            ));
        }
        spec.validate()?;
        #[cfg(all(
            target_os = "linux",
            not(target_env = "ohos"),
            feature = "linux-portal"
        ))]
        {
            if crate::linux::portal::is_session_bus_reachable() {
                return crate::linux::portal::save_file_chooser(spec);
            }
        }
        Err(capability_denied(
            "file_dialog",
            "XDG desktop portal unavailable (requires linux-portal feature and session bus)",
        ))
    }

    fn send_notification(
        &mut self,
        spec: &crate::shell::NotificationSpec,
    ) -> Result<(), FormaError> {
        spec.validate()?;
        #[cfg(all(
            target_os = "linux",
            not(target_env = "ohos"),
            feature = "linux-portal"
        ))]
        {
            if crate::linux::portal::is_session_bus_reachable() {
                return crate::linux::portal::add_notification(spec);
            }
        }
        Err(capability_denied(
            "notifications",
            "XDG desktop portal unavailable (requires linux-portal feature and session bus)",
        ))
    }

    fn create_tray(
        &mut self,
        spec: &crate::shell::TraySpec,
    ) -> Result<crate::shell::TrayHandle, FormaError> {
        #[cfg(all(
            target_os = "linux",
            not(target_env = "ohos"),
            feature = "linux-portal"
        ))]
        {
            let client = crate::linux::tray::StatusNotifierClient::connect_env(spec, Vec::new())?;
            let id = self.next_shell_id;
            self.next_shell_id = self.next_shell_id.saturating_add(1);
            self.tray_items.insert(id, client);
            self.sni_watcher_available = true;
            return Ok(crate::shell::TrayHandle::new(
                id,
                Some(Arc::clone(&self.pending_tray_removals)),
            ));
        }
        #[cfg(not(all(
            target_os = "linux",
            not(target_env = "ohos"),
            feature = "linux-portal"
        )))]
        {
            let _ = spec;
            Err(capability_denied(
                "system_tray",
                "Linux StatusNotifierItem requires target_os=linux (non-OHOS) and feature linux-portal",
            ))
        }
    }

    fn remove_tray(&mut self, mut handle: crate::shell::TrayHandle) -> Result<(), FormaError> {
        let id = handle.id();
        #[cfg(all(
            target_os = "linux",
            not(target_env = "ohos"),
            feature = "linux-portal"
        ))]
        {
            let removed = self.tray_items.remove(&id).is_some();
            if !removed && !self.sni_watcher_available {
                return Err(capability_denied(
                    "system_tray",
                    "StatusNotifierWatcher unavailable",
                ));
            }
            handle.mark_removed();
            return Ok(());
        }
        #[cfg(not(all(
            target_os = "linux",
            not(target_env = "ohos"),
            feature = "linux-portal"
        )))]
        {
            let _ = (&mut handle, id);
            Err(capability_denied(
                "system_tray",
                "Linux StatusNotifierItem requires target_os=linux (non-OHOS) and feature linux-portal",
            ))
        }
    }

    fn register_global_hotkey(
        &mut self,
        spec: &crate::shell::GlobalHotkeySpec,
    ) -> Result<crate::shell::GlobalHotkeyHandle, FormaError> {
        spec.validate()?;
        let Some((mods, target_ks)) = super::input::parse_x11_hotkey(&spec.shortcut) else {
            return Err(invalid_op(format!(
                "unsupported X11 global hotkey `{}`",
                spec.shortcut
            )));
        };
        let Some(&keycode) = self
            .keyboard_map
            .iter()
            .find(|(_, ks)| ks.to_ascii_lowercase_keysym() == target_ks)
            .map(|(kc, _)| kc)
        else {
            return Err(invalid_op(format!(
                "no X11 keycode mapped for hotkey `{}`",
                spec.shortcut
            )));
        };
        self.conn
            .grab_key(self.conn.setup.root_window, keycode, mods)?;
        let id = self.next_shell_id;
        self.next_shell_id = self.next_shell_id.saturating_add(1);
        self.hotkey_items.insert(id, (keycode, mods));
        Ok(crate::shell::GlobalHotkeyHandle::new(
            id,
            spec.shortcut.clone(),
            Some(Arc::clone(&self.pending_hotkey_removals)),
        ))
    }

    fn unregister_global_hotkey(
        &mut self,
        mut handle: crate::shell::GlobalHotkeyHandle,
    ) -> Result<(), FormaError> {
        let id = handle.id();
        if let Some((keycode, mods)) = self.hotkey_items.remove(&id) {
            self.conn
                .ungrab_key(self.conn.setup.root_window, keycode, mods)?;
        }
        handle.mark_removed();
        Ok(())
    }

    fn start_drag(
        &mut self,
        window: WindowId,
        payload: &ClipboardPayload,
    ) -> Result<(), FormaError> {
        crate::common::drag_drop::validate_outbound_drag_payload(payload)?;
        let time = self.last_server_time;
        if time == 0 {
            return Err(capability_denied(
                "drag_drop",
                "X11 start_drag requires a non-CurrentTime server timestamp from input",
            ));
        }
        let source_wid = self.live_window_xid(window)?;
        let root_xy = self
            .windows
            .get(&window)
            .map_or((0, 0), |e| e.last_root_pointer);
        let root_win = self.conn.setup.root_window;
        let target = XdndSourceState::discover_target_window(
            &mut self.conn,
            self.xdnd_atoms,
            root_win,
            source_wid,
            root_xy.0,
            root_xy.1,
        )?;
        self.xdnd_source.begin_drag(
            &mut self.conn,
            self.xdnd_atoms,
            source_wid,
            target,
            payload,
            root_xy,
            time,
        )
    }

    fn query_permission(
        &self,
        kind: crate::shell::PermissionKind,
    ) -> Result<crate::shell::PermissionStatus, FormaError> {
        crate::linux::query_linux_permission("X11", kind)
    }

    fn request_permission(
        &mut self,
        kind: crate::shell::PermissionKind,
    ) -> Result<crate::shell::PermissionStatus, FormaError> {
        self.query_permission(kind)
    }

    /// Forwarded from desktop URI handler / argv activation.
    fn dispatch_deep_link(&mut self, uri: &str) -> Result<(), FormaError> {
        crate::shell::enqueue_deep_link(&mut self.pending_shell_events, uri)
    }

    fn drain_shell_events(&mut self) -> Vec<crate::shell::ShellEvent> {
        self.pending_shell_events.drain(..).collect()
    }
}

trait KeysymAsciiExt {
    fn to_ascii_lowercase_keysym(self) -> u32;
}

impl KeysymAsciiExt for u32 {
    fn to_ascii_lowercase_keysym(self) -> u32 {
        if (u32::from(b'A')..=u32::from(b'Z')).contains(&self) {
            self + 32
        } else {
            self
        }
    }
}

impl X11Surface {
    fn drain_shell_removals(&mut self) {
        let tray_ids: Vec<u64> = self
            .pending_tray_removals
            .lock()
            .map(|mut q| std::mem::take(&mut *q))
            .unwrap_or_default();
        #[cfg(all(
            target_os = "linux",
            not(target_env = "ohos"),
            feature = "linux-portal"
        ))]
        for id in tray_ids {
            self.tray_items.remove(&id);
        }
        #[cfg(not(all(
            target_os = "linux",
            not(target_env = "ohos"),
            feature = "linux-portal"
        )))]
        let _ = tray_ids;

        let hk_ids: Vec<u64> = self
            .pending_hotkey_removals
            .lock()
            .map(|mut q| std::mem::take(&mut *q))
            .unwrap_or_default();
        for id in hk_ids {
            if let Some((kc, mods)) = self.hotkey_items.remove(&id) {
                let _ = self.conn.ungrab_key(self.conn.setup.root_window, kc, mods);
            }
        }
    }

    #[cfg(all(
        target_os = "linux",
        not(target_env = "ohos"),
        feature = "linux-portal"
    ))]
    fn pump_tray_events(&mut self) {
        for (&tray_id, client) in &self.tray_items {
            for ev in client.take_events() {
                if let Some(shell_ev) = crate::linux::tray_event_to_shell_event(tray_id, &ev) {
                    crate::shell::push_shell_event_bounded(
                        &mut self.pending_shell_events,
                        shell_ev,
                    );
                }
                if self.pending_tray_events.len() >= crate::linux::tray::MAX_TRAY_EVENTS {
                    let _ = self.pending_tray_events.pop_front();
                }
                self.pending_tray_events.push_back(ev);
            }
        }
    }

    /// Update exported `com.canonical.dbusmenu` items for an active tray item.
    ///
    /// # Errors
    /// Returns [`FormaError::CapabilityDenied`] if `linux-portal` is disabled, or
    /// [`FormaError::InvalidOperation`] if `handle_id` is unknown.
    #[cfg(any(
        all(
            target_os = "linux",
            not(target_env = "ohos"),
            feature = "linux-portal"
        ),
        test
    ))]
    pub fn set_tray_menu(
        &mut self,
        handle_id: u64,
        items: Vec<crate::linux::tray::LinuxTrayMenuItem>,
    ) -> Result<(), FormaError> {
        #[cfg(all(
            target_os = "linux",
            not(target_env = "ohos"),
            feature = "linux-portal"
        ))]
        {
            let client = self
                .tray_items
                .get(&handle_id)
                .ok_or_else(|| invalid_op(format!("unknown X11 tray handle {handle_id}")))?;
            return client.set_menu(items);
        }
        #[cfg(not(all(
            target_os = "linux",
            not(target_env = "ohos"),
            feature = "linux-portal"
        )))]
        {
            let _ = (handle_id, items);
            Err(capability_denied(
                "system_tray",
                "Linux StatusNotifierItem requires target_os=linux (non-OHOS) and feature linux-portal",
            ))
        }
    }

    /// Take queued `StatusNotifierItem` / `dbusmenu` events drained since the last call.
    #[cfg(any(
        all(
            target_os = "linux",
            not(target_env = "ohos"),
            feature = "linux-portal"
        ),
        test
    ))]
    pub fn take_tray_events(&mut self) -> Vec<crate::linux::tray::LinuxTrayEvent> {
        #[cfg(all(
            target_os = "linux",
            not(target_env = "ohos"),
            feature = "linux-portal"
        ))]
        {
            return self.pending_tray_events.drain(..).collect();
        }
        #[cfg(not(all(
            target_os = "linux",
            not(target_env = "ohos"),
            feature = "linux-portal"
        )))]
        Vec::new()
    }

    /// Take queued global hotkey trigger IDs drained since the last poll (bounded FIFO).
    pub fn take_hotkey_triggers(&mut self) -> Vec<u64> {
        self.pending_hotkey_triggers.drain(..).collect()
    }

    #[cfg(test)]
    pub(crate) fn keyboard_map_for_test(&self) -> &BTreeMap<u8, u32> {
        &self.keyboard_map
    }

    #[cfg(test)]
    pub(crate) fn root_window_for_test(&self) -> u32 {
        self.conn.setup.root_window
    }
}

const fn x11_cursor_glyph(cursor: CursorIcon) -> u16 {
    match cursor {
        CursorIcon::Default => 68,
        CursorIcon::Pointer => 60,
        CursorIcon::Text => 152,
        CursorIcon::Move => 52,
        CursorIcon::Grab | CursorIcon::Grabbing => 58,
        CursorIcon::NotAllowed => 0,
        CursorIcon::ResizeHorizontal => 108,
        CursorIcon::ResizeVertical => 116,
    }
}

impl PresentTarget for X11Surface {
    fn size(&self, window: WindowId) -> Option<Size<f32>> {
        let entry = self.windows.get(&window)?;
        Some(Size {
            width: entry.phys_width as f32,
            height: entry.phys_height as f32,
        })
    }

    fn supports_scene_direct(&self) -> bool {
        #[cfg(all(target_os = "linux", not(target_env = "ohos"), feature = "gpu"))]
        {
            self.gpu_policy
                .can_attempt_scene_direct(!self.windows.is_empty())
                && crate::common::scene_direct_supported(true, false)
        }
        #[cfg(not(all(target_os = "linux", not(target_env = "ohos"), feature = "gpu")))]
        {
            let _ = (&self.display_str, &self.gpu_policy);
            false
        }
    }

    fn register_font_bytes(&mut self, font_id: u64, bytes: Arc<[u8]>) -> Result<(), FormaError> {
        if font_id == 0 {
            return Err(invalid_op("font_id must be non-zero"));
        }
        if bytes.is_empty() {
            return Err(invalid_op("font bytes must not be empty"));
        }
        #[cfg(all(target_os = "linux", not(target_env = "ohos"), feature = "gpu"))]
        for entry in self.windows.values_mut() {
            if let Some(bridge) = entry.gpu_bridge.as_mut() {
                bridge
                    .backend
                    .register_font_bytes(font_id, Arc::clone(&bytes))?;
            }
        }
        self.registered_fonts.insert(font_id, bytes);
        Ok(())
    }

    fn present_frame(
        &mut self,
        window: WindowId,
        frame: PresentFrame,
    ) -> Result<PresentOutcome, FormaError> {
        let (wid, gc, phys_w, phys_h, entry_scale) = {
            let entry = self
                .windows
                .get(&window)
                .ok_or_else(|| invalid_op(format!("X11 window {window:?} is not open")))?;
            (
                entry.window_id,
                entry.gc_id,
                entry.phys_width,
                entry.phys_height,
                entry.scale_factor,
            )
        };

        match frame {
            PresentFrame::SceneDirect {
                scene,
                damage,
                viewport,
                scale_factor,
            } => {
                #[cfg(all(target_os = "linux", not(target_env = "ohos"), feature = "gpu"))]
                {
                    if !self.supports_scene_direct() {
                        return Err(capability_denied(
                            EXT,
                            "Vulkan XCB SceneDirect unavailable; falling back to CpuPixels",
                        ));
                    }
                    let fallback_lw =
                        (phys_w as f32 / entry_scale.max(0.5)).round().max(1.0) as u32;
                    let fallback_lh =
                        (phys_h as f32 / entry_scale.max(0.5)).round().max(1.0) as u32;
                    let (pw, ph, _eff_scale) = resolve_scene_direct_dims(
                        viewport,
                        scale_factor,
                        fallback_lw,
                        fallback_lh,
                        entry_scale,
                    )?;
                    let need_attach = self
                        .windows
                        .get(&window)
                        .is_some_and(|e| e.gpu_bridge.is_none());
                    if need_attach {
                        let _ = self.conn.sync_input_focus();
                        let visual_id = self.conn.setup.visual.root_visual;
                        match super::ffi::X11GpuBridge::attach(
                            Some(&self.display_str),
                            wid,
                            visual_id,
                            pw,
                            ph,
                        ) {
                            Ok(mut bridge) => {
                                // Replay fonts before committing bridge; corrupt font evicts itself
                                // without penalizing `gpu_policy`.
                                replay_registered_fonts(
                                    &mut self.registered_fonts,
                                    |fid, bytes| bridge.backend.register_font_bytes(fid, bytes),
                                )?;
                                if let Some(entry) = self.windows.get_mut(&window) {
                                    entry.gpu_bridge = Some(bridge);
                                    entry.gpu_dims = (pw, ph);
                                }
                                self.present_mode = X11PresentMode::VulkanXcb;
                            }
                            Err(attach_err) => {
                                let (err, permanent) = attach_err.into_parts();
                                self.gpu_policy.on_attach_failure(permanent);
                                if self.present_mode == X11PresentMode::VulkanXcb {
                                    self.present_mode = X11PresentMode::PutImage;
                                }
                                return Err(err);
                            }
                        }
                    }
                    let (res, exhausted) = if let Some(entry) = self.windows.get_mut(&window)
                        && let Some(bridge) = entry.gpu_bridge.as_mut()
                    {
                        if entry.gpu_dims != (pw, ph) {
                            bridge.backend.resize(pw, ph);
                            entry.gpu_dims = (pw, ph);
                        }
                        let skipped_before = bridge.backend.skipped_present_count();
                        let submit = if damage.is_empty() {
                            bridge.backend.present_frame(&scene).map(|_| ())
                        } else {
                            bridge
                                .backend
                                .present_frame_damaged(&scene, &damage)
                                .map(|_| ())
                        };
                        let exhausted = bridge.backend.device_recovery_state()
                            == forma_render::DeviceRecoveryState::FailedFallbackCpu;
                        let outcome = submit.map(|()| {
                            if bridge.backend.skipped_present_count() > skipped_before {
                                PresentOutcome::SkippedStatic
                            } else if damage.is_empty() {
                                PresentOutcome::PresentedFull
                            } else {
                                PresentOutcome::PresentedPartial {
                                    rects: u32::try_from(damage.len()).unwrap_or(u32::MAX),
                                }
                            }
                        });
                        (outcome, exhausted)
                    } else {
                        return Err(invalid_op("missing X11 GPU bridge"));
                    };
                    match res {
                        Ok(outcome) => {
                            self.gpu_policy.on_present_success();
                            Ok(outcome)
                        }
                        Err(err) => {
                            if let Some(entry) = self.windows.get_mut(&window) {
                                drop(entry.gpu_bridge.take());
                                entry.gpu_dims = (0, 0);
                            }
                            self.gpu_policy.on_present_failure(exhausted);
                            if self.gpu_policy.fallback_cpu
                                || self.present_mode == X11PresentMode::VulkanXcb
                            {
                                self.present_mode = X11PresentMode::PutImage;
                            }
                            Err(err)
                        }
                    }
                }
                #[cfg(not(all(target_os = "linux", not(target_env = "ohos"), feature = "gpu")))]
                {
                    let _ = (scene, damage, viewport, scale_factor, entry_scale);
                    Err(capability_denied(
                        EXT,
                        "Vulkan XCB SceneDirect requires Linux and gpu feature",
                    ))
                }
            }
            PresentFrame::CpuPixels { pixels, damage } => {
                if pixels.width != phys_w || pixels.height != phys_h {
                    return Err(capability_denied(
                        EXT,
                        format!(
                            "CpuPixels size {}x{} does not match X11 target {}x{}",
                            pixels.width, pixels.height, phys_w, phys_h
                        ),
                    ));
                }
                let _ = checked_packed_rgba_frame(
                    "X11",
                    pixels.width,
                    pixels.height,
                    pixels.rgba.len(),
                )?;
                let rects = resolve_damage_rects(&damage, phys_w, phys_h);
                if rects.is_empty() {
                    return Ok(PresentOutcome::SkippedStatic);
                }

                #[cfg(all(target_os = "linux", not(target_env = "ohos")))]
                if self.try_present_shm_rect(
                    window,
                    wid,
                    gc,
                    &pixels.rgba,
                    phys_w as usize,
                    phys_h as usize,
                    &rects,
                )? {
                    return Ok(if damage.is_empty() {
                        PresentOutcome::PresentedFull
                    } else {
                        PresentOutcome::PresentedPartial {
                            rects: u32::try_from(rects.len()).unwrap_or(u32::MAX),
                        }
                    });
                }

                for &(x0, y0, x1, y1) in &rects {
                    self.conn.put_image_rect(
                        wid,
                        gc,
                        &pixels.rgba,
                        phys_w as usize,
                        x0,
                        y0,
                        x1,
                        y1,
                    )?;
                }
                self.present_mode = X11PresentMode::PutImage;
                Ok(if damage.is_empty() {
                    PresentOutcome::PresentedFull
                } else {
                    PresentOutcome::PresentedPartial {
                        rects: u32::try_from(rects.len()).unwrap_or(u32::MAX),
                    }
                })
            }
        }
    }
}

impl Drop for X11Surface {
    fn drop(&mut self) {
        self.drain_shell_removals();
        let root = self.conn.setup.root_window;
        for (_, (keycode, mods)) in std::mem::take(&mut self.hotkey_items) {
            let _ = self.conn.ungrab_key(root, keycode, mods);
        }
        let entries: Vec<X11WindowEntry> =
            std::mem::take(&mut self.windows).into_values().collect();
        self.popup_children.clear();
        self.drag_trackers.clear();
        if self.active_pointer_grab.take().is_some() {
            let _ = self.conn.ungrab_pointer(0);
        }
        // Destroy popup windows before non-popup parents so transient hierarchy unwinds cleanly.
        let (popups, parents): (Vec<_>, Vec<_>) = entries.into_iter().partition(|e| e.is_popup);
        for entry in popups.into_iter().chain(parents) {
            #[cfg(all(target_os = "linux", not(target_env = "ohos")))]
            let mut entry = entry;
            self.xim.destroy_ic(entry.window_id);
            #[cfg(all(target_os = "linux", not(target_env = "ohos"), feature = "gpu"))]
            drop(entry.gpu_bridge.take());
            #[cfg(all(target_os = "linux", not(target_env = "ohos")))]
            if let Some(shm) = entry.shm.take() {
                self.release_shm_graceful(shm);
            }
            self.xdnd.remove_window(entry.window_id);
            let _ = self.conn.free_gc(entry.gc_id);
            let _ = self.conn.destroy_window(entry.window_id);
        }
        for (_, cid) in std::mem::take(&mut self.cursor_cache) {
            let _ = self.conn.free_cursor(cid);
        }
        if let Some(fid) = self.cursor_font.take() {
            let _ = self.conn.close_font(fid);
        }
    }
}

const fn resize_edge_to_ewmh(edge: forma_kernel::ResizeEdge) -> u32 {
    match edge {
        forma_kernel::ResizeEdge::TopLeft => 0,
        forma_kernel::ResizeEdge::Top => 1,
        forma_kernel::ResizeEdge::TopRight => 2,
        forma_kernel::ResizeEdge::Right => 3,
        forma_kernel::ResizeEdge::BottomRight => 4,
        forma_kernel::ResizeEdge::Bottom => 5,
        forma_kernel::ResizeEdge::BottomLeft => 6,
        forma_kernel::ResizeEdge::Left => 7,
    }
}

fn clamp_root_coord(px: f32) -> i16 {
    if px.is_finite() {
        px.round().clamp(f32::from(i16::MIN), f32::from(i16::MAX)) as i16
    } else {
        0
    }
}

fn resolve_damage_rects(
    damage: &[Rect],
    width: u32,
    height: u32,
) -> Vec<(usize, usize, usize, usize)> {
    if damage.is_empty() {
        return clamp_damage_rect(None, width, height).into_iter().collect();
    }
    let mut out = Vec::with_capacity(damage.len());
    for rect in damage {
        if let Some(clamped) = clamp_damage_rect(Some(*rect), width, height) {
            out.push(clamped);
        }
    }
    out
}
