//! NativeActivity E2E host (Stage 6C-2c): real adaptive mobile `forma-workbench` v2
//! running natively on Android 15 (`ANativeWindow` + `android_native_app_glue`).
//!
//! Queries real `ANativeWindow_getWidth`/`getHeight`, computes an aspect-matched logical
//! render buffer (`540 × (540 * dh / dw)`, `1080×2400 → 540×1200`, zero stretch), scales
//! `AMotionEvent` coordinates proportionally into `WorkbenchApp::dispatch_shell_inputs`,
//! and presents `WorkbenchApp::render_frame()` through [`AndroidSurface`].
//!
//! Logs `e2e_*` lines via `__android_log_write` (tag `FORMA_E2E`) so
//! `scripts/check-android-run.sh` can tap live physical screen centers dynamically.

use std::ffi::{CString, c_char, c_int, c_void};
use std::ptr;
use std::sync::Mutex;
use std::sync::atomic::{AtomicBool, AtomicPtr, AtomicU32, Ordering};
use std::time::{Duration, Instant};

use forma_design::{Platform, SafeAreaInsets};
use forma_kernel::FormaError;
use forma_platform::android::keymap::map_android_key;
use forma_platform::android::{
    AndroidSurface, LifecycleAction, POLL_INTERVAL, WindowLifecycleState,
};

/// Local Android NDK declarations needed by the E2E host (`forma-platform::android::ffi` is private).
mod ndk {
    use std::ffi::{c_int, c_void};

    /// Opaque handle: `ANativeWindow`.
    pub type ANativeWindow = c_void;
    /// Opaque handle: `ALooper`.
    pub type ALooper = c_void;
    /// Opaque handle: `AInputQueue`.
    pub type AInputQueue = c_void;
    /// Opaque handle: `AInputEvent`.
    pub type AInputEvent = c_void;

    /// `LOOPER_ID_MAIN` (glue command poll source ident).
    pub const LOOPER_ID_MAIN: c_int = 1;
    /// `LOOPER_ID_INPUT` (glue input poll source ident).
    pub const LOOPER_ID_INPUT: c_int = 2;
    /// `AINPUT_EVENT_TYPE_KEY`.
    pub const AINPUT_EVENT_TYPE_KEY: c_int = 1;
    /// `AINPUT_EVENT_TYPE_MOTION`.
    pub const AINPUT_EVENT_TYPE_MOTION: c_int = 2;
    /// `AMOTION_EVENT_ACTION_MASK`.
    pub const AMOTION_EVENT_ACTION_MASK: c_int = 0xFF;
    /// `AMOTION_EVENT_ACTION_DOWN`.
    pub const AMOTION_EVENT_ACTION_DOWN: c_int = 0;
    /// `AMOTION_EVENT_ACTION_UP`.
    pub const AMOTION_EVENT_ACTION_UP: c_int = 1;
    /// `AMOTION_EVENT_ACTION_MOVE`.
    pub const AMOTION_EVENT_ACTION_MOVE: c_int = 2;
    /// `AMOTION_EVENT_AXIS_X`.
    pub const AMOTION_EVENT_AXIS_X: c_int = 0;
    /// `AMOTION_EVENT_AXIS_Y`.
    pub const AMOTION_EVENT_AXIS_Y: c_int = 1;
    /// `AKEY_EVENT_ACTION_DOWN`.
    pub const AKEY_EVENT_ACTION_DOWN: c_int = 0;

    #[cfg_attr(target_os = "android", link(name = "android"))]
    unsafe extern "C" {
        /// Window pixel width.
        pub fn ANativeWindow_getWidth(window: *const ANativeWindow) -> c_int;
        /// Window pixel height.
        pub fn ANativeWindow_getHeight(window: *const ANativeWindow) -> c_int;
        /// Poll and dispatch all ready looper events.
        pub fn ALooper_pollAll(
            timeout_millis: c_int,
            out_fd: *mut c_int,
            out_events: *mut c_int,
            out_data: *mut *mut c_void,
        ) -> c_int;
        /// Event type (KEY/MOTION).
        pub fn AInputEvent_getType(event: *const AInputEvent) -> c_int;
        /// Key action (DOWN/UP).
        pub fn AKeyEvent_getAction(event: *const AInputEvent) -> c_int;
        /// Key code.
        pub fn AKeyEvent_getKeyCode(event: *const AInputEvent) -> c_int;
        /// Key meta state (`AMETA_SHIFT_ON = 1`).
        pub fn AKeyEvent_getMetaState(event: *const AInputEvent) -> c_int;
        /// Motion action (masked with `AMOTION_EVENT_ACTION_MASK`).
        pub fn AMotionEvent_getAction(event: *const AInputEvent) -> c_int;
        /// Motion axis value (X/Y coordinates).
        pub fn AMotionEvent_getAxisValue(
            event: *const AInputEvent,
            axis: c_int,
            pointer_index: usize,
        ) -> f32;
    }
}
use forma_runtime::native::{NativeEvent, input_event};
use forma_runtime::{EngineInput, PresentFrame, PresentTarget, Surface, WindowId, WindowSpec};
use forma_workbench::{UseCaseCatalog, WorkbenchApp};

/// Logical window id used by the E2E host (matches `surface.open` returning 1).
const E2E_WINDOW_ID: u64 = 1;
/// `APP_CMD_INIT_WINDOW` (NDK glue enum discriminant).
const APP_CMD_INIT_WINDOW: c_int = 1;
/// `APP_CMD_TERM_WINDOW`.
const APP_CMD_TERM_WINDOW: c_int = 2;
/// `APP_CMD_DESTROY`.
const APP_CMD_DESTROY: c_int = 15;
/// Automatic finish timeout (leaves plenty of time for multi-tab adb captures).
const E2E_DURATION: Duration = Duration::from_secs(90);
/// Target logical render width (height is derived from physical display aspect ratio).
const TARGET_RENDER_WIDTH: u32 = 540;
/// Periodic re-present interval so the compositor stays fresh without spinning CPU.
const HEARTBEAT_PRESENT_INTERVAL: Duration = Duration::from_millis(500);
/// Chunk size for single-line logcat JSON dumps (well under Android's ~4 KiB limit).
const AX_CHUNK_BYTES: usize = 1200;

/// Key interactive actions whose live physical screen centers are emitted on screen changes.
const TRACKED_ACTIONS: &[&str] = &[
    "mobile:0",
    "mobile:1",
    "mobile:2",
    "mobile:3",
    "case:buttons-variants",
    "case:ergonomic-form-card",
    "knob:bool:cloud_sync",
    "knob:enum:section:0",
    "knob:enum:section:1",
    "knob:enum:section:2",
    "theme:light",
    "theme:dark",
    "theme:high-contrast",
    "brand:native",
    "brand:brand",
    "brand:dtcg",
    "brand:custom",
    "wb:theme",
    "wb:brand",
    "wb:palette",
    "wb:reset_knobs",
];

/// `ARect` (glue `contentRect` field type).
#[repr(C)]
struct ARect {
    /// Left.
    left: c_int,
    /// Top.
    top: c_int,
    /// Right.
    right: c_int,
    /// Bottom.
    bottom: c_int,
}

/// `android_app` prefix layout (NDK glue 27.2:109-160).
#[repr(C)]
struct AndroidApp {
    /// User data pointer (unused).
    user_data: *mut c_void,
    /// Lifecycle command callback.
    on_app_cmd: Option<unsafe extern "C" fn(*mut AndroidApp, c_int)>,
    /// Input event callback (returns 1 if handled).
    on_input_event: Option<unsafe extern "C" fn(*mut AndroidApp, *const ndk::AInputEvent) -> c_int>,
    /// `ANativeActivity*` (used for finish).
    activity: *mut c_void,
    /// `AConfiguration*` (unused).
    config: *mut c_void,
    /// Saved state (unused).
    saved_state: *mut c_void,
    /// Saved state size.
    saved_state_size: usize,
    /// Glue thread looper.
    looper: *mut ndk::ALooper,
    /// Input queue managed by glue.
    input_queue: *mut ndk::AInputQueue,
    /// Current `ANativeWindow*`.
    window: *mut ndk::ANativeWindow,
    /// Content rect.
    content_rect: ARect,
    /// Activity state.
    activity_state: c_int,
    /// Non-zero when glue requests destruction.
    destroy_requested: c_int,
}

/// `android_poll_source` layout (glue command/input source).
#[repr(C)]
struct AndroidPollSource {
    /// Source ident (`LOOPER_ID_MAIN` / `LOOPER_ID_INPUT`).
    id: c_int,
    /// Owning `android_app`.
    app: *mut AndroidApp,
    /// Dispatch function provided by glue.
    process: Option<unsafe extern "C" fn(*mut AndroidApp, *mut AndroidPollSource)>,
}

unsafe extern "C" {
    /// Write to logcat (`liblog`).
    fn __android_log_write(priority: c_int, tag: *const c_char, text: *const c_char) -> c_int;
    /// Request activity termination (`libandroid`).
    fn ANativeActivity_finish(activity: *mut c_void);
    /// Glue-side NativeActivity entry renamed via `-D` in `build.rs`.
    fn forma_glue_activity_on_create(
        activity: *mut c_void,
        saved_state: *mut c_void,
        saved_state_size: usize,
    );
}

/// Current window handle (set on `INIT_WINDOW`, cleared on `TERM_WINDOW`).
static HOST_WINDOW: AtomicPtr<ndk::ANativeWindow> = AtomicPtr::new(ptr::null_mut());
/// `ANativeActivity*` pointer for graceful finish.
static HOST_ACTIVITY: AtomicPtr<c_void> = AtomicPtr::new(ptr::null_mut());
/// Exit flag set on `APP_CMD_DESTROY`.
static HOST_FINISH: AtomicBool = AtomicBool::new(false);
/// Physical display width in pixels.
static DISPLAY_WIDTH: AtomicU32 = AtomicU32::new(1080);
/// Physical display height in pixels.
static DISPLAY_HEIGHT: AtomicU32 = AtomicU32::new(2400);
/// Logical render width in pixels.
static RENDER_WIDTH: AtomicU32 = AtomicU32::new(TARGET_RENDER_WIDTH);
/// Logical render height in pixels.
static RENDER_HEIGHT: AtomicU32 = AtomicU32::new(1200);
/// Callback-to-loop native event queue.
static HOST_EVENTS: Mutex<Vec<NativeEvent>> = Mutex::new(Vec::new());

/// Physical display and logical framebuffer dimensions.
#[derive(Clone, Copy, Debug)]
struct ViewportMetrics {
    display_width: u32,
    display_height: u32,
    render_width: u32,
    render_height: u32,
}

impl ViewportMetrics {
    /// Compute an aspect-ratio-matched logical buffer size (zero stretch).
    fn from_display(display_width: u32, display_height: u32) -> Self {
        let dw = display_width.max(1);
        let dh = display_height.max(1);
        let rw = TARGET_RENDER_WIDTH.min(dw).max(1);
        let rh = ((u64::from(rw) * u64::from(dh)) / u64::from(dw)).max(1) as u32;
        Self {
            display_width: dw,
            display_height: dh,
            render_width: rw,
            render_height: rh,
        }
    }

    /// Map logical workbench coordinates to physical display pixels.
    fn logical_to_screen(self, lx: f32, ly: f32) -> (i32, i32) {
        let sx = (lx * (self.display_width as f32 / self.render_width as f32)).round() as i32;
        let sy = (ly * (self.display_height as f32 / self.render_height as f32)).round() as i32;
        (sx, sy)
    }
}

/// Snapshot key used to detect state/screen transitions for dynamic log emission.
#[derive(Clone, Debug, Eq, PartialEq)]
struct StateSignature {
    instance_id: u64,
    mobile_tab: usize,
    router_hash: String,
    command_palette_open: bool,
}

impl StateSignature {
    fn from_app(app: &WorkbenchApp) -> Self {
        Self {
            instance_id: app.preview().instance_id(),
            mobile_tab: app.mobile_tab(),
            router_hash: app.router_hash(),
            command_palette_open: app.command_palette_open(),
        }
    }
}

/// Runtime state held by the main loop while an `ANativeWindow` is alive.
struct HostState {
    surface: AndroidSurface,
    window_id: WindowId,
    app: WorkbenchApp,
    metrics: ViewportMetrics,
    last_signature: StateSignature,
    started: Instant,
    last_present: Instant,
}

/// Glue entry point resolved by `android_app_entry`.
///
/// # Safety
/// `app` must be provided by glue's `android_app_entry` with looper TLS ready.
#[unsafe(no_mangle)]
unsafe extern "C" fn android_main(app: *mut AndroidApp) {
    let outcome = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
        let state = unsafe { run_host(app) };
        if let Err(error) = state {
            e2e_log(&format!("e2e_fatal {error:?}"));
        }
    }));
    if outcome.is_err() {
        // SAFETY: static C string literals avoid heap allocation or secondary panics across FFI.
        unsafe {
            __android_log_write(6, c"FORMA_E2E".as_ptr(), c"e2e_panic android_main".as_ptr());
        }
        std::process::abort();
    }
}

// Enforce identical signatures before/after `-D` rename in `build.rs`.
type ActivityCreate = unsafe extern "C" fn(*mut c_void, *mut c_void, usize);
const _: ActivityCreate = forma_glue_activity_on_create;
const _: ActivityCreate = ANativeActivity_onCreate;

/// Dynamic NativeActivity entry exported for `android.app.lib_name`.
///
/// rustc applies a version script to cdylibs that hides C-defined symbols; forwarding
/// from Rust keeps `ANativeActivity_onCreate` globally exported.
///
/// # Safety
/// Invoked only by the Android runtime with a valid `ANativeActivity*`.
#[unsafe(no_mangle)]
unsafe extern "C" fn ANativeActivity_onCreate(
    activity: *mut c_void,
    saved_state: *mut c_void,
    saved_state_size: usize,
) {
    let outcome = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
        // SAFETY: arguments forwarded verbatim to glue's renamed entry.
        unsafe { forma_glue_activity_on_create(activity, saved_state, saved_state_size) }
    }));
    if outcome.is_err() {
        // SAFETY: static C string literals avoid heap allocation or secondary panics across FFI.
        unsafe {
            __android_log_write(
                6,
                c"FORMA_E2E".as_ptr(),
                c"e2e_panic ANativeActivity_onCreate".as_ptr(),
            );
        }
        std::process::abort();
    }
}

/// Host loop: bind callbacks, wait for window, drive `WorkbenchApp`, auto-finish.
///
/// # Safety
/// Same as [`android_main`].
unsafe fn run_host(app: *mut AndroidApp) -> Result<(), FormaError> {
    // Reset process-level statics on Activity recreation (e.g. Android Dynamic Color overlay).
    HOST_FINISH.store(false, Ordering::Release);
    HOST_WINDOW.store(ptr::null_mut(), Ordering::Release);
    let _ = drain_events();
    // SAFETY: `app` is provided non-null by glue; install callbacks before looping.
    unsafe {
        (*app).on_app_cmd = Some(handle_cmd);
        (*app).on_input_event = Some(handle_input);
    }
    e2e_log("e2e_boot pending-window");
    let mut state: Option<HostState> = None;
    let mut lifecycle = WindowLifecycleState::new();
    loop {
        pump_looper();
        if HOST_FINISH.load(Ordering::Acquire) || unsafe { (*app).destroy_requested } != 0 {
            let _ = lifecycle.on_destroy();
            drop(state.take());
            break;
        }
        let raw_window = HOST_WINDOW.load(Ordering::Acquire);
        let handle = unsafe { forma_platform::android::window_handle_from_raw(raw_window.cast()) };
        let action = match handle {
            Some(_) => lifecycle.on_init_window(handle),
            None => lifecycle.on_term_window(),
        };
        match action {
            LifecycleAction::DropWindow => {
                // Immediately release surface references on TERM_WINDOW to avoid UAF on resume.
                drop(state.take());
                e2e_log("e2e_term_window dropped");
                std::thread::sleep(POLL_INTERVAL);
                continue;
            }
            LifecycleAction::BindWindow(_) => {
                drop(state.take());
                match boot(raw_window) {
                    Ok(booted) => {
                        e2e_log("e2e_boot ready");
                        state = Some(booted);
                    }
                    Err(error) => {
                        e2e_log(&format!("e2e_boot_failed {error:?}"));
                        request_finish();
                        break;
                    }
                }
            }
            LifecycleAction::None => {}
        }
        let Some(host) = state.as_mut() else {
            std::thread::sleep(POLL_INTERVAL);
            continue;
        };
        let drained = drain_events();
        let inputs: Vec<EngineInput> = drained.iter().filter_map(input_event).collect();
        let had_inputs = !inputs.is_empty();
        if had_inputs {
            e2e_log(&format!("e2e_input n={} {:?}", inputs.len(), inputs));
            host.app.dispatch_shell_inputs(&inputs)?;
            let sig = StateSignature::from_app(&host.app);
            let changed = sig != host.last_signature;
            let frame = host.app.render_frame()?;
            host.surface.present_frame(
                host.window_id,
                PresentFrame::CpuPixels {
                    pixels: std::sync::Arc::new(frame),
                    damage: Vec::new(),
                },
            )?;
            host.last_present = Instant::now();
            if changed {
                host.last_signature = sig;
                log_state_actions_and_ax(host, true);
            }
        } else if host.last_present.elapsed() >= HEARTBEAT_PRESENT_INTERVAL {
            let frame = host.app.render_frame()?;
            host.surface.present_frame(
                host.window_id,
                PresentFrame::CpuPixels {
                    pixels: std::sync::Arc::new(frame),
                    damage: Vec::new(),
                },
            )?;
            host.last_present = Instant::now();
        }
        if host.started.elapsed() > E2E_DURATION {
            e2e_log("e2e_timeout");
            request_finish();
            break;
        }
        std::thread::sleep(POLL_INTERVAL);
    }
    HOST_WINDOW.store(ptr::null_mut(), Ordering::Release);
    e2e_log("e2e_exit");
    Ok(())
}

/// Open `AndroidSurface`, construct mobile `WorkbenchApp`, present first frame, log coords.
fn boot(window: *mut ndk::ANativeWindow) -> Result<HostState, FormaError> {
    let display_width = unsafe { ndk::ANativeWindow_getWidth(window) }.max(1) as u32;
    let display_height = unsafe { ndk::ANativeWindow_getHeight(window) }.max(1) as u32;
    let metrics = ViewportMetrics::from_display(display_width, display_height);
    DISPLAY_WIDTH.store(metrics.display_width, Ordering::Release);
    DISPLAY_HEIGHT.store(metrics.display_height, Ordering::Release);
    RENDER_WIDTH.store(metrics.render_width, Ordering::Release);
    RENDER_HEIGHT.store(metrics.render_height, Ordering::Release);
    e2e_log(&format!(
        "e2e_display {}x{} render {}x{}",
        metrics.display_width, metrics.display_height, metrics.render_width, metrics.render_height
    ));

    let mut surface = AndroidSurface::new();
    let handle = unsafe { forma_platform::android::window_handle_from_raw(window.cast()) }
        .ok_or_else(|| FormaError::InvalidOperation {
            reason: String::from("ANativeWindow handle is null"),
        })?;
    surface.attach_window(handle)?;
    let window_id = surface.open(&WindowSpec::new(
        "FormaUI Workbench v2",
        metrics.render_width,
        metrics.render_height,
    ))?;

    let safe_area = SafeAreaInsets::for_platform(Platform::Android);
    let mut app = WorkbenchApp::new_for_platform(
        Platform::Android,
        metrics.render_width,
        metrics.render_height,
        safe_area,
    )?;
    let frame = app.render_frame()?;
    surface.present_frame(
        window_id,
        PresentFrame::CpuPixels {
            pixels: std::sync::Arc::new(frame),
            damage: Vec::new(),
        },
    )?;

    let last_signature = StateSignature::from_app(&app);
    let now = Instant::now();
    let host = HostState {
        surface,
        window_id,
        app,
        metrics,
        last_signature,
        started: now,
        last_present: now,
    };
    log_state_actions_and_ax(&host, true);
    Ok(host)
}

/// Emit `e2e_state`, live physical centers for active actions, and shell AX summary/JSON.
fn log_state_actions_and_ax(host: &HostState, include_ax_json: bool) {
    let preview = host.app.preview();
    let addons = preview.addons();
    let instance_id = preview.instance_id();
    let tab = host.app.mobile_tab();
    let case_id = &preview.active_case().id;
    let theme = addons.theme.slug();
    let brand = addons.brand.slug();
    let router_hash = host.app.router_hash();
    e2e_log(&format!(
        "e2e_state instance={instance_id} tab={tab} case={case_id} theme={theme} brand={brand} stories={} hash={router_hash}",
        host.app.catalog().entries().len()
    ));

    let shell_ax_count = host.app.shell_ax().len();
    e2e_log(&format!(
        "e2e_ax count={shell_ax_count} tab={tab} case={case_id} theme={theme} brand={brand}"
    ));

    for action in TRACKED_ACTIONS {
        if let Some((lx, ly)) = host.app.action_center(action) {
            let (sx, sy) = host.metrics.logical_to_screen(lx, ly);
            e2e_log(&format!(
                "e2e_action name={action} sx={sx} sy={sy} lx={lx:.1} ly={ly:.1}"
            ));
        }
    }

    if include_ax_json {
        let json = host.app.export_ax_json().to_string();
        let mut chunks = Vec::new();
        let mut start = 0;
        while start < json.len() {
            let mut end = (start + AX_CHUNK_BYTES).min(json.len());
            while end < json.len() && !json.is_char_boundary(end) {
                end -= 1;
            }
            if end == start {
                end = json.len();
            }
            chunks.push(&json[start..end]);
            start = end;
        }
        let total = chunks.len();
        for (idx, slice) in chunks.iter().enumerate() {
            e2e_log(&format!("e2e_ax_json i={idx} n={total} data={slice}"));
        }
    }
}

/// Non-blocking drain of glue's looper sources.
fn pump_looper() {
    loop {
        let mut fd: c_int = 0;
        let mut events: c_int = 0;
        let mut data: *mut c_void = ptr::null_mut();
        // SAFETY: out pointers are local stack slots; timeout 0 is non-blocking.
        let ident = unsafe { ndk::ALooper_pollAll(0, &mut fd, &mut events, &mut data) };
        if ident < 0 {
            break;
        }
        // Both MAIN and INPUT share the `AndroidPollSource` layout and must be pumped.
        if (ident == ndk::LOOPER_ID_MAIN || ident == ndk::LOOPER_ID_INPUT) && !data.is_null() {
            let source = data.cast::<AndroidPollSource>();
            // SAFETY: `source` is allocated by glue and lives for the duration of `android_main`.
            unsafe {
                if let Some(process) = (*source).process {
                    process((*source).app, source);
                }
            }
        }
    }
}

/// Glue lifecycle callback.
///
/// # Safety
/// Called by glue's `process_cmd` with a valid `app`.
unsafe extern "C" fn handle_cmd(app: *mut AndroidApp, cmd: c_int) {
    let outcome = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
        // SAFETY: `app` is provided non-null by glue on the glue thread.
        unsafe {
            match cmd {
                APP_CMD_INIT_WINDOW => {
                    HOST_WINDOW.store((*app).window, Ordering::Release);
                    HOST_ACTIVITY.store((*app).activity, Ordering::Release);
                }
                APP_CMD_TERM_WINDOW => {
                    HOST_WINDOW.store(ptr::null_mut(), Ordering::Release);
                }
                APP_CMD_DESTROY => {
                    HOST_FINISH.store(true, Ordering::Release);
                }
                _ => {}
            }
        }
    }));
    if outcome.is_err() {
        // SAFETY: static C string literals avoid heap allocation or secondary panics across FFI.
        unsafe {
            __android_log_write(6, c"FORMA_E2E".as_ptr(), c"e2e_panic handle_cmd".as_ptr());
        }
    }
}

/// Glue input callback: scale touch coordinates from physical pixels to logical workbench units.
///
/// # Safety
/// Called by glue's `process_input` with `event` valid for the call duration.
unsafe extern "C" fn handle_input(_app: *mut AndroidApp, event: *const ndk::AInputEvent) -> c_int {
    let outcome = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
        if event.is_null() {
            return 0;
        }
        // SAFETY: `event` is non-null and read-only getters do not retain it.
        unsafe {
            let event_type = ndk::AInputEvent_getType(event);
            let native = if event_type == ndk::AINPUT_EVENT_TYPE_KEY {
                if ndk::AKeyEvent_getAction(event) == ndk::AKEY_EVENT_ACTION_DOWN {
                    map_android_key(ndk::AKeyEvent_getKeyCode(event)).map(|key| {
                        NativeEvent::KeyPressed {
                            id: WindowId(E2E_WINDOW_ID),
                            key,
                            shift: ndk::AKeyEvent_getMetaState(event) & 1 != 0,
                        }
                    })
                } else {
                    None
                }
            } else if event_type == ndk::AINPUT_EVENT_TYPE_MOTION {
                let action = ndk::AMotionEvent_getAction(event) & ndk::AMOTION_EVENT_ACTION_MASK;
                let raw_x = ndk::AMotionEvent_getAxisValue(event, ndk::AMOTION_EVENT_AXIS_X, 0);
                let raw_y = ndk::AMotionEvent_getAxisValue(event, ndk::AMOTION_EVENT_AXIS_Y, 0);
                let dw = DISPLAY_WIDTH.load(Ordering::Acquire).max(1) as f32;
                let dh = DISPLAY_HEIGHT.load(Ordering::Acquire).max(1) as f32;
                let rw = RENDER_WIDTH.load(Ordering::Acquire).max(1) as f32;
                let rh = RENDER_HEIGHT.load(Ordering::Acquire).max(1) as f32;
                let x = raw_x * (rw / dw);
                let y = raw_y * (rh / dh);
                match action {
                    ndk::AMOTION_EVENT_ACTION_DOWN => {
                        e2e_log(&format!(
                            "e2e_motion down raw=({raw_x:.1},{raw_y:.1}) scaled=({x:.1},{y:.1})"
                        ));
                        Some(NativeEvent::PointerPressed {
                            id: WindowId(E2E_WINDOW_ID),
                            x,
                            y,
                        })
                    }
                    ndk::AMOTION_EVENT_ACTION_MOVE => Some(NativeEvent::PointerMoved {
                        id: WindowId(E2E_WINDOW_ID),
                        x,
                        y,
                    }),
                    ndk::AMOTION_EVENT_ACTION_UP => {
                        e2e_log(&format!(
                            "e2e_motion up raw=({raw_x:.1},{raw_y:.1}) scaled=({x:.1},{y:.1})"
                        ));
                        Some(NativeEvent::PointerReleased {
                            id: WindowId(E2E_WINDOW_ID),
                            x,
                            y,
                        })
                    }
                    _ => None,
                }
            } else {
                None
            };
            if let Some(native) = native {
                if let Ok(mut queue) = HOST_EVENTS.lock() {
                    queue.push(native);
                }
                return 1;
            }
        }
        0
    }));
    match outcome {
        Ok(handled) => handled,
        Err(_) => {
            // SAFETY: static C string literals avoid heap allocation or secondary panics across FFI.
            unsafe {
                __android_log_write(6, c"FORMA_E2E".as_ptr(), c"e2e_panic handle_input".as_ptr());
            }
            0
        }
    }
}

/// Drain the callback event queue once per loop tick.
fn drain_events() -> Vec<NativeEvent> {
    HOST_EVENTS
        .lock()
        .map(|mut queue| std::mem::take(&mut *queue))
        .unwrap_or_default()
}

/// Request graceful Activity finish on fatal error or timeout.
fn request_finish() {
    let activity = HOST_ACTIVITY.load(Ordering::Acquire);
    if !activity.is_null() {
        // SAFETY: `activity` came from glue's `android_app` while process is live.
        unsafe { ANativeActivity_finish(activity) };
    }
}

/// Emit a single `FORMA_E2E` INFO line to logcat.
fn e2e_log(line: &str) {
    let Ok(text) = CString::new(line) else {
        return;
    };
    // SAFETY: both pointers are valid NUL-terminated strings.
    unsafe {
        __android_log_write(4, c"FORMA_E2E".as_ptr(), text.as_ptr());
    }
}
