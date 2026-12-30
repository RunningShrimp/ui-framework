//! Dual-target entry point for `Forma-HMI-Twin` (`--features device` / `--features console`).
//!
//! Runs headless `FrameEngine` mounts, `forma-render-embedded::StripRenderer` budget checks,
//! `--hil-scenario` regression assertions, and the native desktop `--gui` companion console
//! (`MacSurface`, `Win32Surface`, or Linux `WaylandWindowSurface` under `--features linux-wayland`).
//! On-board Raspberry Pi DRM/KMS/`evdev`/`HMI_CJK_16` rendering, `< 100 ms` cold boot measurement,
//! and HarmonyOS `onContinue` runtime delivery remain `pending-hardware` (see `README.md`).

#![deny(unsafe_code)]

use std::process::ExitCode;

use forma_hmi_twin::domain::{CalibrationCoordinator, TwinState};
use forma_hmi_twin::run_hil_scenario;

#[derive(Clone, Debug, PartialEq, Eq)]
enum CliMode {
    Default,
    Hil(String),
    Gui,
}

fn parse_cli_args(args: &[String]) -> Result<CliMode, String> {
    match args {
        [] => Ok(CliMode::Default),
        [flag] if flag == "--gui" => Ok(CliMode::Gui),
        [flag, extra, ..] if flag == "--gui" => {
            Err(format!("unexpected argument `{extra}` after `--gui`"))
        }
        [flag] if flag == "--hil-scenario" => Ok(CliMode::Hil(String::from("all"))),
        [flag, name] if flag == "--hil-scenario" => Ok(CliMode::Hil(name.clone())),
        [flag, _, extra, ..] if flag == "--hil-scenario" => Err(format!(
            "unexpected argument `{extra}` after `--hil-scenario`"
        )),
        [unknown, ..] => Err(format!(
            "unknown CLI argument `{unknown}` (expected no args, `--gui`, or `--hil-scenario [name]`)"
        )),
    }
}

fn main() -> ExitCode {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let mode = match parse_cli_args(&args) {
        Ok(mode) => mode,
        Err(err) => {
            eprintln!("{err}");
            return ExitCode::FAILURE;
        }
    };

    match mode {
        CliMode::Hil(name) => match run_hil_scenario(&name) {
            Ok(report) => {
                println!("{report}");
                ExitCode::SUCCESS
            }
            Err(err) => {
                eprintln!("HIL scenario error: {err}");
                ExitCode::FAILURE
            }
        },
        CliMode::Gui => {
            let twin = TwinState::seeded("edge-01", "Zone-A");
            let coordinator = CalibrationCoordinator::default();
            run_gui(&twin, &coordinator)
        }
        CliMode::Default => {
            let twin = TwinState::seeded("edge-01", "Zone-A");
            let coordinator = CalibrationCoordinator::default();
            run_target(&twin, &coordinator)
        }
    }
}

#[cfg(all(
    feature = "console",
    any(
        test,
        target_os = "macos",
        target_os = "windows",
        all(
            target_os = "linux",
            not(target_env = "ohos"),
            feature = "linux-wayland"
        )
    )
))]
mod console_gui {
    use forma_hmi_twin::domain::{CalibrationCoordinator, TwinState};
    use forma_hmi_twin::ui_console::{ConsoleShellState, mount_console_with_shield};
    use forma_kernel::{FormaError, PixelBuffer, ReactiveGraph};
    use forma_layout::Size;
    use forma_render::CpuBackend;
    use forma_rust_dsl::prelude::{FrameEngine, Mounted};

    fn backend_dims(width: u32, height: u32) -> (u16, u16) {
        let bw = u16::try_from(width.max(1)).unwrap_or(u16::MAX);
        let bh = u16::try_from(height.max(1)).unwrap_or(u16::MAX);
        (bw, bh)
    }

    /// Persistent `FrameEngine` + `CpuBackend` session for interactive console GUI frames.
    pub(super) struct ConsoleGuiSession {
        engine: FrameEngine,
        mounted: Mounted,
        graph: ReactiveGraph,
        #[cfg(any(
            target_os = "macos",
            target_os = "windows",
            all(
                target_os = "linux",
                not(target_env = "ohos"),
                feature = "linux-wayland"
            )
        ))]
        width: u32,
        #[cfg(any(
            target_os = "macos",
            target_os = "windows",
            all(
                target_os = "linux",
                not(target_env = "ohos"),
                feature = "linux-wayland"
            )
        ))]
        height: u32,
    }

    impl ConsoleGuiSession {
        pub(super) fn mount(
            twin: &TwinState,
            coordinator: &CalibrationCoordinator,
            state: &ConsoleShellState,
            width: u32,
            height: u32,
        ) -> Result<Self, FormaError> {
            let width = width.max(1);
            let height = height.max(1);
            let (mut engine, mounted, _armed) =
                mount_console_with_shield(twin, coordinator, state)?;
            let (bw, bh) = backend_dims(width, height);
            engine.set_backend(Box::new(CpuBackend::new(bw, bh)));
            engine.set_viewport(Size {
                width: width as f32,
                height: height as f32,
            })?;
            Ok(Self {
                engine,
                mounted,
                graph: ReactiveGraph::new(),
                #[cfg(any(
                    target_os = "macos",
                    target_os = "windows",
                    all(
                        target_os = "linux",
                        not(target_env = "ohos"),
                        feature = "linux-wayland"
                    )
                ))]
                width,
                #[cfg(any(
                    target_os = "macos",
                    target_os = "windows",
                    all(
                        target_os = "linux",
                        not(target_env = "ohos"),
                        feature = "linux-wayland"
                    )
                ))]
                height,
            })
        }

        pub(super) fn render_frame(&mut self) -> Result<PixelBuffer, FormaError> {
            let _ = self.engine.tick(&self.graph, self.mounted.root)?;
            self.engine.readback_rgba(None)
        }
    }

    #[cfg(test)]
    pub(super) fn render_console_frame(
        twin: &TwinState,
        coordinator: &CalibrationCoordinator,
        state: &ConsoleShellState,
        width: u32,
        height: u32,
    ) -> Result<PixelBuffer, FormaError> {
        let mut session = ConsoleGuiSession::mount(twin, coordinator, state, width, height)?;
        session.render_frame()
    }

    #[cfg(any(
        target_os = "macos",
        target_os = "windows",
        all(
            target_os = "linux",
            not(target_env = "ohos"),
            feature = "linux-wayland"
        )
    ))]
    pub(super) mod native {
        use std::path::PathBuf;
        use std::sync::Arc;
        use std::time::{Duration, Instant};

        use forma_hmi_twin::domain::{CalibrationCoordinator, TwinState};
        use forma_hmi_twin::ui_console::{CONSOLE_HEIGHT_DP, CONSOLE_WIDTH_DP, ConsoleShellState};
        use forma_kernel::{FormaError, PixelBuffer};
        use forma_layout::Size;
        use forma_runtime::native::{NativeEvent, input_event};
        use forma_runtime::{EngineInput, PresentFrame, PresentTarget, ShellEvent, WindowId};

        use super::{ConsoleGuiSession, backend_dims};

        const DEFAULT_SMOKE_SECS: u64 = 30;
        const MIN_WINDOW_DIM: u32 = 320;
        pub(crate) const MAX_WINDOW_DIM: u32 = 16_384;
        const WINDOW_TITLE: &str = "Forma-HMI-Twin Console";

        // Clamp env-supplied window dimensions so extreme values cannot OOM the CPU buffer.
        pub(crate) fn clamp_window_dim(raw: u32) -> u32 {
            raw.clamp(MIN_WINDOW_DIM, MAX_WINDOW_DIM)
        }

        // Ignore zero-sized resizes and cap oversized ones without raising small non-zero windows.
        pub(crate) fn clamp_resize_dims(width: u32, height: u32) -> Option<(u32, u32)> {
            if width == 0 || height == 0 {
                return None;
            }
            Some((width.min(MAX_WINDOW_DIM), height.min(MAX_WINDOW_DIM)))
        }

        impl ConsoleGuiSession {
            pub(crate) fn resize(&mut self, width: u32, height: u32) -> Result<bool, FormaError> {
                let Some((width, height)) = clamp_resize_dims(width, height) else {
                    return Ok(false);
                };
                if width == self.width && height == self.height {
                    return Ok(false);
                }
                self.width = width;
                self.height = height;
                let (bw, bh) = backend_dims(width, height);
                self.engine.on_backend_resize(bw, bh);
                self.engine.set_viewport(Size {
                    width: width as f32,
                    height: height as f32,
                })?;
                Ok(true)
            }

            fn dispatch_inputs(&mut self, inputs: &[EngineInput]) -> Result<(), FormaError> {
                if inputs.is_empty() {
                    return Ok(());
                }
                let _ = self
                    .engine
                    .tick_with_inputs(&self.graph, self.mounted.root, inputs)?;
                Ok(())
            }
        }

        fn resolve_window_size() -> (u32, u32) {
            let w = std::env::var("FORMA_WIDTH")
                .ok()
                .and_then(|v| v.parse::<u32>().ok())
                .map(clamp_window_dim)
                .unwrap_or(CONSOLE_WIDTH_DP as u32);
            let h = std::env::var("FORMA_HEIGHT")
                .ok()
                .and_then(|v| v.parse::<u32>().ok())
                .map(clamp_window_dim)
                .unwrap_or(CONSOLE_HEIGHT_DP as u32);
            (w, h)
        }

        struct GuiLoopState {
            smoke_limit: Duration,
            snapshot_path: Option<PathBuf>,
            snapshot_saved: bool,
            started: Instant,
            dirty: bool,
        }

        impl GuiLoopState {
            fn from_env() -> Self {
                let smoke_secs = std::env::var("FORMA_SMOKE_SECS")
                    .ok()
                    .and_then(|v| v.parse::<u64>().ok())
                    .unwrap_or(DEFAULT_SMOKE_SECS);
                Self {
                    smoke_limit: Duration::from_secs(smoke_secs),
                    snapshot_path: std::env::var_os("FORMA_SNAPSHOT").map(PathBuf::from),
                    snapshot_saved: false,
                    started: Instant::now(),
                    dirty: true,
                }
            }

            fn process_shell_events(
                &mut self,
                session: &mut ConsoleGuiSession,
                events: Vec<ShellEvent>,
            ) -> Result<bool, FormaError> {
                let mut should_close = false;
                for ev in events {
                    match ev {
                        ShellEvent::CloseRequested { .. } => should_close = true,
                        ShellEvent::Resized { width, height, .. } => {
                            if session.resize(width, height)? {
                                self.dirty = true;
                            }
                        }
                        ShellEvent::RedrawRequested { .. } => self.dirty = true,
                        _ => {}
                    }
                }
                Ok(should_close)
            }

            fn process_native_inputs(
                &mut self,
                session: &mut ConsoleGuiSession,
                native: &[NativeEvent],
            ) -> Result<(), FormaError> {
                let inputs: Vec<EngineInput> = native.iter().filter_map(input_event).collect();
                if !inputs.is_empty() {
                    session.dispatch_inputs(&inputs)?;
                    self.dirty = true;
                }
                Ok(())
            }

            fn maybe_save_snapshot(&mut self, frame: &PixelBuffer) -> Result<(), FormaError> {
                if self.snapshot_saved {
                    return Ok(());
                }
                let Some(path) = self.snapshot_path.as_deref() else {
                    return Ok(());
                };
                if let Some(parent) = path.parent()
                    && !parent.as_os_str().is_empty()
                {
                    std::fs::create_dir_all(parent).map_err(|e| FormaError::InvalidOperation {
                        reason: format!("failed to create snapshot dir: {e}"),
                    })?;
                }
                let png = forma_render::encode_png(frame)?;
                std::fs::write(path, &png).map_err(|e| FormaError::InvalidOperation {
                    reason: format!("failed to write snapshot {}: {e}", path.display()),
                })?;
                self.snapshot_saved = true;
                Ok(())
            }

            fn render_and_present<T: PresentTarget>(
                &mut self,
                surface: &mut T,
                win: WindowId,
                session: &mut ConsoleGuiSession,
            ) -> Result<(), FormaError> {
                let frame = session.render_frame()?;
                self.maybe_save_snapshot(&frame)?;
                surface
                    .present_frame(
                        win,
                        PresentFrame::CpuPixels {
                            pixels: Arc::new(frame),
                            damage: Vec::new(),
                        },
                    )
                    .map(|_| ())
            }

            fn is_smoke_expired(&self) -> bool {
                self.started.elapsed() >= self.smoke_limit
            }
        }

        #[cfg(target_os = "macos")]
        pub(crate) fn run_native(
            twin: &TwinState,
            coordinator: &CalibrationCoordinator,
        ) -> Result<(), FormaError> {
            use forma_platform::macos::{MacSurface, MainThreadMarker, POLL_INTERVAL};
            use forma_runtime::{Surface, WindowSpec};

            let (width, height) = resolve_window_size();
            let mut session = ConsoleGuiSession::mount(
                twin,
                coordinator,
                &ConsoleShellState::default(),
                width,
                height,
            )?;
            let mtm = MainThreadMarker::new().ok_or_else(|| FormaError::InvalidOperation {
                reason: String::from("macOS GUI must run on the main thread"),
            })?;
            let mut surface = MacSurface::new(mtm);
            let win = surface.open(&WindowSpec::new(WINDOW_TITLE, width, height))?;
            let mut loop_state = GuiLoopState::from_env();

            loop {
                if loop_state.process_shell_events(&mut session, surface.poll())? {
                    break;
                }
                let native = surface.take_native();
                loop_state.process_native_inputs(&mut session, &native)?;
                if !surface.is_open(win) {
                    break;
                }
                if loop_state.dirty {
                    loop_state.render_and_present(&mut surface, win, &mut session)?;
                    loop_state.dirty = false;
                }
                if loop_state.is_smoke_expired() {
                    break;
                }
                std::thread::sleep(POLL_INTERVAL);
            }
            Ok(())
        }

        #[cfg(target_os = "windows")]
        pub(crate) fn run_native(
            twin: &TwinState,
            coordinator: &CalibrationCoordinator,
        ) -> Result<(), FormaError> {
            use forma_platform::win32::{POLL_INTERVAL, Win32Surface};
            use forma_runtime::{Surface, WindowSpec};

            let (width, height) = resolve_window_size();
            let mut session = ConsoleGuiSession::mount(
                twin,
                coordinator,
                &ConsoleShellState::default(),
                width,
                height,
            )?;
            let mut surface = Win32Surface::new()?;
            let win = surface.open(&WindowSpec::new(WINDOW_TITLE, width, height))?;
            let mut loop_state = GuiLoopState::from_env();

            loop {
                if loop_state.process_shell_events(&mut session, surface.poll())? {
                    break;
                }
                let native = surface.take_native();
                loop_state.process_native_inputs(&mut session, &native)?;
                if !surface.is_open(win) {
                    break;
                }
                if loop_state.dirty {
                    loop_state.render_and_present(&mut surface, win, &mut session)?;
                    loop_state.dirty = false;
                }
                if loop_state.is_smoke_expired() {
                    break;
                }
                std::thread::sleep(POLL_INTERVAL);
            }
            Ok(())
        }

        #[cfg(all(
            target_os = "linux",
            not(target_env = "ohos"),
            feature = "linux-wayland"
        ))]
        pub(crate) fn run_native(
            twin: &TwinState,
            coordinator: &CalibrationCoordinator,
        ) -> Result<(), FormaError> {
            use forma_platform::linux::WaylandWindowSurface;
            use forma_runtime::{Surface, WindowSpec};

            let (width, height) = resolve_window_size();
            let mut session = ConsoleGuiSession::mount(
                twin,
                coordinator,
                &ConsoleShellState::default(),
                width,
                height,
            )?;
            let mut surface = WaylandWindowSurface::connect_display()?;
            let win = surface.open(&WindowSpec::new(WINDOW_TITLE, width, height))?;
            let mut loop_state = GuiLoopState::from_env();
            let poll_interval = Duration::from_millis(8);

            loop {
                if loop_state.process_shell_events(&mut session, surface.poll())? {
                    break;
                }
                let native = surface.take_native_events();
                if !surface.is_compositor_connected() {
                    break;
                }
                loop_state.process_native_inputs(&mut session, &native)?;
                if !surface.is_open(win) {
                    break;
                }
                if loop_state.dirty && surface.is_frame_pacing_ready() {
                    if let Err(err) = loop_state.render_and_present(&mut surface, win, &mut session)
                    {
                        if !surface.is_compositor_connected() {
                            break;
                        }
                        return Err(err);
                    }
                    loop_state.dirty = false;
                }
                if loop_state.is_smoke_expired() {
                    break;
                }
                std::thread::sleep(poll_interval);
            }
            Ok(())
        }
    }

    #[cfg(any(
        target_os = "macos",
        target_os = "windows",
        all(
            target_os = "linux",
            not(target_env = "ohos"),
            feature = "linux-wayland"
        )
    ))]
    pub(super) use native::run_native;

    #[cfg(all(
        test,
        any(
            target_os = "macos",
            target_os = "windows",
            all(
                target_os = "linux",
                not(target_env = "ohos"),
                feature = "linux-wayland"
            )
        )
    ))]
    pub(super) use native::{MAX_WINDOW_DIM, clamp_resize_dims, clamp_window_dim};
}

#[cfg(all(
    feature = "console",
    any(
        target_os = "macos",
        target_os = "windows",
        all(
            target_os = "linux",
            not(target_env = "ohos"),
            feature = "linux-wayland"
        )
    )
))]
fn run_gui(twin: &TwinState, coordinator: &CalibrationCoordinator) -> ExitCode {
    match console_gui::run_native(twin, coordinator) {
        Ok(()) => ExitCode::SUCCESS,
        Err(err) => {
            eprintln!("console GUI error: {err}");
            ExitCode::FAILURE
        }
    }
}

#[cfg(not(all(
    feature = "console",
    any(
        target_os = "macos",
        target_os = "windows",
        all(
            target_os = "linux",
            not(target_env = "ohos"),
            feature = "linux-wayland"
        )
    )
)))]
fn run_gui(_twin: &TwinState, _coordinator: &CalibrationCoordinator) -> ExitCode {
    eprintln!(
        "`--gui` requires `--features console` on macOS, Windows, or Linux with `--features linux-wayland`"
    );
    ExitCode::FAILURE
}

#[cfg(feature = "device")]
fn run_target(twin: &TwinState, coordinator: &CalibrationCoordinator) -> ExitCode {
    use forma_hmi_twin::ui_device::{
        DEVICE_HEIGHT_DP, DEVICE_WIDTH_DP, DeviceShellState, mount_device_with_shield,
        render_strip_budget_report,
    };

    let state = DeviceShellState::default();
    let Ok((_, _, armed)) = mount_device_with_shield(twin, coordinator, &state) else {
        eprintln!("device mount failed");
        return ExitCode::FAILURE;
    };
    let temp = twin.telemetry.latest().map_or(0.0, |s| s.temp_c);
    let Ok(strip) = render_strip_budget_report(temp, twin.mode()) else {
        eprintln!("device strip renderer failed");
        return ExitCode::FAILURE;
    };
    println!(
        "Forma-HMI-Twin [device] mounted {DEVICE_WIDTH_DP:.0}x{DEVICE_HEIGHT_DP:.0}, mode={}, armed_hitl_shields={armed}, mono_strip={}B, rgb565_strip={}B",
        twin.mode().label(),
        strip.mono_128x64_strip_bytes,
        strip.rgb565_320x240_strip_bytes
    );
    ExitCode::SUCCESS
}

#[cfg(all(feature = "console", not(feature = "device")))]
fn run_target(twin: &TwinState, coordinator: &CalibrationCoordinator) -> ExitCode {
    use forma_hmi_twin::ui_console::{
        CONSOLE_HEIGHT_DP, CONSOLE_WIDTH_DP, ConsoleShellState, mount_console_with_shield,
    };

    let state = ConsoleShellState::default();
    match mount_console_with_shield(twin, coordinator, &state) {
        Ok((_, _, armed)) => {
            println!(
                "Forma-HMI-Twin [console] mounted {CONSOLE_WIDTH_DP:.0}x{CONSOLE_HEIGHT_DP:.0}, mode={}, armed_hitl_shields={armed}",
                twin.mode().label()
            );
            ExitCode::SUCCESS
        }
        Err(err) => {
            eprintln!("console mount failed: {err}");
            ExitCode::FAILURE
        }
    }
}

#[cfg(all(not(feature = "device"), not(feature = "console")))]
fn run_target(twin: &TwinState, _coordinator: &CalibrationCoordinator) -> ExitCode {
    println!(
        "Forma-HMI-Twin [domain-only] node={}, mode={}",
        twin.node_id,
        twin.mode().label()
    );
    ExitCode::SUCCESS
}

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used, clippy::expect_used)]

    use super::*;

    fn args(items: &[&str]) -> Vec<String> {
        items.iter().map(|s| (*s).to_owned()).collect()
    }

    #[test]
    fn parse_cli_args_handles_default_gui_hil_and_unknown_flags() {
        assert_eq!(parse_cli_args(&args(&[])), Ok(CliMode::Default));
        assert_eq!(parse_cli_args(&args(&["--gui"])), Ok(CliMode::Gui));
        assert_eq!(
            parse_cli_args(&args(&["--hil-scenario", "fault"])),
            Ok(CliMode::Hil(String::from("fault")))
        );
        assert_eq!(
            parse_cli_args(&args(&["--hil-scenario"])),
            Ok(CliMode::Hil(String::from("all")))
        );
        assert!(parse_cli_args(&args(&["--bogus"])).is_err());
        assert!(parse_cli_args(&args(&["--gui", "extra"])).is_err());
        assert!(parse_cli_args(&args(&["--hil-scenario", "fault", "extra"])).is_err());
    }

    #[cfg(feature = "console")]
    #[test]
    fn console_gui_renders_non_uniform_png_frame() {
        use std::collections::HashSet;

        use forma_hmi_twin::ui_console::ConsoleShellState;

        let twin = TwinState::seeded("edge-01", "Zone-A");
        let coordinator = CalibrationCoordinator::default();
        let state = ConsoleShellState::default();
        let frame =
            console_gui::render_console_frame(&twin, &coordinator, &state, 1280, 800).unwrap();

        assert_eq!(frame.width, 1280);
        assert_eq!(frame.height, 800);
        assert_eq!(frame.rgba.len(), 1280 * 800 * 4);

        let distinct: HashSet<[u8; 4]> = frame.rgba.as_chunks::<4>().0.iter().copied().collect();
        assert!(
            distinct.len() >= 4,
            "expected at least 4 distinct RGBA colors, got {}",
            distinct.len()
        );

        let png = forma_render::encode_png(&frame).unwrap();
        assert!(
            png.starts_with(b"\x89PNG\r\n\x1a\n"),
            "encoded PNG must start with PNG magic header"
        );
    }

    #[cfg(all(
        feature = "console",
        any(
            target_os = "macos",
            target_os = "windows",
            all(
                target_os = "linux",
                not(target_env = "ohos"),
                feature = "linux-wayland"
            )
        )
    ))]
    #[test]
    fn clamp_window_dim_enforces_lower_and_upper_bounds() {
        assert_eq!(console_gui::clamp_window_dim(0), 320);
        assert_eq!(console_gui::clamp_window_dim(100), 320);
        assert_eq!(console_gui::clamp_window_dim(320), 320);
        assert_eq!(console_gui::clamp_window_dim(1280), 1280);
        assert_eq!(console_gui::clamp_window_dim(16_384), 16_384);
        assert_eq!(console_gui::clamp_window_dim(100_000), 16_384);
        assert_eq!(console_gui::clamp_window_dim(u32::MAX), 16_384);
    }

    #[cfg(all(
        feature = "console",
        any(
            target_os = "macos",
            target_os = "windows",
            all(
                target_os = "linux",
                not(target_env = "ohos"),
                feature = "linux-wayland"
            )
        )
    ))]
    #[test]
    fn clamp_resize_dims_ignores_zero_preserves_small_and_caps_oversized() {
        let max = console_gui::MAX_WINDOW_DIM;
        assert_eq!(console_gui::clamp_resize_dims(0, 800), None);
        assert_eq!(console_gui::clamp_resize_dims(1280, 0), None);
        assert_eq!(console_gui::clamp_resize_dims(0, 0), None);
        assert_eq!(console_gui::clamp_resize_dims(1, 1), Some((1, 1)));
        assert_eq!(console_gui::clamp_resize_dims(160, 120), Some((160, 120)));
        assert_eq!(console_gui::clamp_resize_dims(1280, 800), Some((1280, 800)));
        assert_eq!(
            console_gui::clamp_resize_dims(u32::MAX, 20_000),
            Some((max, max))
        );
        assert_eq!(
            console_gui::clamp_resize_dims(20_000, 800),
            Some((max, 800))
        );
    }

    #[cfg(all(
        feature = "console",
        any(
            target_os = "macos",
            target_os = "windows",
            all(
                target_os = "linux",
                not(target_env = "ohos"),
                feature = "linux-wayland"
            )
        )
    ))]
    #[test]
    fn console_gui_session_resize_ignores_zero_and_allows_small_dims() {
        use forma_hmi_twin::ui_console::ConsoleShellState;

        let twin = TwinState::seeded("edge-01", "Zone-A");
        let coordinator = CalibrationCoordinator::default();
        let state = ConsoleShellState::default();
        let mut session =
            console_gui::ConsoleGuiSession::mount(&twin, &coordinator, &state, 160, 120).unwrap();

        assert!(!session.resize(0, 0).unwrap());
        assert!(!session.resize(0, 800).unwrap());
        assert!(!session.resize(1280, 0).unwrap());
        assert!(!session.resize(160, 120).unwrap());
        let frame = session.render_frame().unwrap();
        assert_eq!((frame.width, frame.height), (160, 120));

        assert!(session.resize(200, 100).unwrap());
        let resized = session.render_frame().unwrap();
        assert_eq!((resized.width, resized.height), (200, 100));
    }
}
