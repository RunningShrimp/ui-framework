//! Multi-platform binary entry point for `forma-workbench` (`SPEC-04-R3` v2).
//!
//! Supports:
//! - `--headless-export <out_dir>`: writes `smoke-two-frames.png`, `workbench-walkthrough.png`,
//!   `ax-tree.json`, and `interaction-log.json` and prints SHA-256 digests of the two smoke frames.
//! - Native GUI launch on macOS (`MacSurface` + `MacShellBridge`), Windows 11 (`Win32Surface`),
//!   Linux Wayland (`WaylandWindowSurface` under `--features linux-wayland`), and
//!   Linux GNOME GTK4 (`LinuxSurface` under `--features gtk`).
//! - Environment controls: `FORMA_SMOKE_SECS=<n>`, `FORMA_SNAPSHOT=<path>`,
//!   `FORMA_WIDTH=<px>`, `FORMA_HEIGHT=<px>`, `FORMA_GPU=1`.
//! - Launch overrides: `--platform`, `--case`, `--brand`, `--theme`, `--locale`, `--scale`,
//!   `--hash`, `--mobile-tab <0..3>`, `--safe-area <top,right,bottom,left>`.

#[cfg(not(target_arch = "wasm32"))]
mod host {
    use std::path::{Path, PathBuf};

    use forma_ax::sha256_hex;
    use forma_design::SafeAreaInsets;
    use forma_kernel::{FormaError, PixelBuffer};
    use forma_render::encode_png;
    use forma_workbench::{
        BrandMode, InspectorFlags, KnobValue, LocaleOption, ThemeMode, WORKBENCH_HEIGHT,
        WORKBENCH_WIDTH, WorkbenchApp, default_host_platform, parse_platform,
    };

    #[derive(Default)]
    struct CliArgs {
        headless_export: Option<PathBuf>,
        export_llms: Option<PathBuf>,
        snapshot_shell: Option<PathBuf>,
        platform: Option<String>,
        case_id: Option<String>,
        brand: Option<String>,
        theme: Option<String>,
        locale: Option<String>,
        scale: Option<f32>,
        hash: Option<String>,
        mobile_tab: Option<usize>,
        safe_area: Option<SafeAreaInsets>,
    }

    fn resolve_window_size() -> (u32, u32) {
        let w = std::env::var("FORMA_WIDTH")
            .ok()
            .and_then(|v| v.parse::<u32>().ok())
            .filter(|v| *v >= 320)
            .unwrap_or(WORKBENCH_WIDTH);
        let h = std::env::var("FORMA_HEIGHT")
            .ok()
            .and_then(|v| v.parse::<u32>().ok())
            .filter(|v| *v >= 320)
            .unwrap_or(WORKBENCH_HEIGHT);
        (w, h)
    }

    fn parse_safe_area(raw: &str) -> Result<SafeAreaInsets, FormaError> {
        let err = |msg: String| FormaError::InvalidOperation { reason: msg };
        let parts: Vec<&str> = raw.split(',').collect();
        if parts.len() != 4 {
            return Err(err(format!(
                "invalid --safe-area `{raw}`, expected top,right,bottom,left"
            )));
        }
        let mut vals = [0.0_f32; 4];
        for (slot, part) in vals.iter_mut().zip(parts.iter()) {
            let v = part
                .trim()
                .parse::<f32>()
                .map_err(|e| err(format!("invalid --safe-area value `{part}`: {e}")))?;
            if !v.is_finite() || v < 0.0 {
                return Err(err(format!("invalid --safe-area inset `{part}`")));
            }
            *slot = v;
        }
        Ok(SafeAreaInsets {
            top: vals[0],
            right: vals[1],
            bottom: vals[2],
            left: vals[3],
        })
    }

    fn parse_args() -> Result<CliArgs, FormaError> {
        let mut args = std::env::args().skip(1);
        let mut out = CliArgs::default();
        let err = |msg: String| FormaError::InvalidOperation { reason: msg };
        while let Some(flag) = args.next() {
            let mut need_val = |name: &str| -> Result<String, FormaError> {
                args.next()
                    .ok_or_else(|| err(format!("missing value for `{name}`")))
            };
            match flag.as_str() {
                "--headless-export" => out.headless_export = Some(PathBuf::from(need_val(&flag)?)),
                "--export-llms" => out.export_llms = Some(PathBuf::from(need_val(&flag)?)),
                "--snapshot-shell" => out.snapshot_shell = Some(PathBuf::from(need_val(&flag)?)),
                "--platform" => out.platform = Some(need_val(&flag)?),
                "--case" => out.case_id = Some(need_val(&flag)?),
                "--brand" => out.brand = Some(need_val(&flag)?),
                "--theme" => out.theme = Some(need_val(&flag)?),
                "--locale" => out.locale = Some(need_val(&flag)?),
                "--scale" => {
                    let raw = need_val(&flag)?;
                    out.scale = Some(
                        raw.parse::<f32>()
                            .map_err(|e| err(format!("invalid --scale `{raw}`: {e}")))?,
                    );
                }
                "--hash" => out.hash = Some(need_val(&flag)?),
                "--mobile-tab" => {
                    let raw = need_val(&flag)?;
                    out.mobile_tab = Some(
                        raw.parse::<usize>()
                            .map_err(|e| err(format!("invalid --mobile-tab `{raw}`: {e}")))?,
                    );
                }
                "--safe-area" => {
                    let raw = need_val(&flag)?;
                    out.safe_area = Some(parse_safe_area(&raw)?);
                }
                other => {
                    return Err(err(format!("unknown argument `{other}`")));
                }
            }
        }
        Ok(out)
    }

    fn build_app(args: &CliArgs) -> Result<(WorkbenchApp, u32, u32), FormaError> {
        let (width, height) = resolve_window_size();
        let mut app = if let Some(hash) = args.hash.as_deref() {
            WorkbenchApp::from_router_hash(hash, width, height)?
        } else if let Some(raw_plat) = args.platform.as_deref() {
            let platform =
                parse_platform(raw_plat).ok_or_else(|| FormaError::InvalidOperation {
                    reason: format!("unknown --platform `{raw_plat}`"),
                })?;
            let safe = args
                .safe_area
                .unwrap_or_else(|| SafeAreaInsets::for_platform(platform));
            WorkbenchApp::new_for_platform(platform, width, height, safe)?
        } else {
            let host = default_host_platform();
            let safe = args
                .safe_area
                .unwrap_or_else(|| SafeAreaInsets::for_platform(host));
            WorkbenchApp::new_for_platform(host, width, height, safe)?
        };
        if let Some(safe) = args.safe_area {
            app.set_safe_area(safe)?;
        }
        if let Some(id) = args.case_id.as_deref() {
            app.select_case(id)?;
        }
        if let Some(raw) = args.platform.as_deref() {
            let platform = parse_platform(raw).ok_or_else(|| FormaError::InvalidOperation {
                reason: format!("unknown --platform `{raw}`"),
            })?;
            app.set_platform(platform)?;
        }
        if let Some(raw) = args.theme.as_deref() {
            let theme = ThemeMode::parse(raw).ok_or_else(|| FormaError::InvalidOperation {
                reason: format!("unknown --theme `{raw}`"),
            })?;
            app.set_theme(theme)?;
        }
        if let Some(raw) = args.brand.as_deref() {
            let brand = BrandMode::parse(raw).ok_or_else(|| FormaError::InvalidOperation {
                reason: format!("unknown --brand `{raw}`"),
            })?;
            app.set_brand(brand)?;
        }
        if let Some(raw) = args.locale.as_deref() {
            let locale = LocaleOption::parse(raw).ok_or_else(|| FormaError::InvalidOperation {
                reason: format!("unknown --locale `{raw}`"),
            })?;
            app.set_locale(locale)?;
        }
        if let Some(scale) = args.scale {
            app.set_text_scale(scale)?;
        }
        if let Some(tab) = args.mobile_tab {
            app.set_mobile_tab(tab)?;
        }
        Ok((app, width, height))
    }

    fn side_by_side(a: &PixelBuffer, b: &PixelBuffer) -> PixelBuffer {
        let h = a.height.max(b.height);
        let w = a.width + b.width;
        let mut out = PixelBuffer {
            width: w,
            height: h,
            rgba: vec![0; (w * h * 4) as usize],
        };
        for y in 0..a.height {
            let src = (y * a.width * 4) as usize;
            let dst = (y * w * 4) as usize;
            let len = (a.width * 4) as usize;
            out.rgba[dst..dst + len].copy_from_slice(&a.rgba[src..src + len]);
        }
        for y in 0..b.height {
            let src = (y * b.width * 4) as usize;
            let dst = ((y * w + a.width) * 4) as usize;
            let len = (b.width * 4) as usize;
            out.rgba[dst..dst + len].copy_from_slice(&b.rgba[src..src + len]);
        }
        out
    }

    fn write_bytes(path: &Path, bytes: &[u8]) -> Result<(), FormaError> {
        std::fs::write(path, bytes).map_err(|e| FormaError::InvalidOperation {
            reason: format!("failed to write {}: {e}", path.display()),
        })
    }

    fn export_headless(mut app: WorkbenchApp, out_dir: &Path) -> Result<(), FormaError> {
        std::fs::create_dir_all(out_dir).map_err(|e| FormaError::InvalidOperation {
            reason: format!("failed to create {}: {e}", out_dir.display()),
        })?;

        // Frame 1: initial live preview state.
        let frame1 = app.preview().pixel_buffer().clone();
        let hash1 = sha256_hex(&frame1.rgba);

        // Real interactive sequence exercising Rust & TS stories, knobs, brand, theme, overlay.
        app.select_case("selection-controls")?;
        app.set_knob("checked", KnobValue::Bool(false))?;
        app.set_theme(ThemeMode::Dark)?;
        app.set_brand(BrandMode::DtcgJson)?;
        app.set_overlay(InspectorFlags {
            bounds: true,
            hit_rects: true,
            focus_order: false,
            ax_roles: false,
            grid: true,
            safe_area: false,
            voronoi: false,
            apca: false,
            ax_tags: false,
        })?;
        app.click_preview(120.0, 120.0)?;
        let frame2 = app.preview().pixel_buffer().clone();
        let hash2 = sha256_hex(&frame2.rgba);
        if hash1 == hash2 {
            return Err(FormaError::InvalidOperation {
                reason: String::from("smoke-two-frames produced identical frames"),
            });
        }

        let smoke = side_by_side(&frame1, &frame2);
        let smoke_png = encode_png(&smoke)?;
        write_bytes(&out_dir.join("smoke-two-frames.png"), &smoke_png)?;

        // Also exercise a Forma-TS story and the new DataTable story before capturing walkthrough.
        app.select_case("ts-counter")?;
        app.click_preview(120.0, 140.0)?;
        app.set_inspector_tab(1)?;
        app.select_case("data-table-sortable")?;
        app.set_inspector_tab(0)?;
        let walkthrough = app.render_frame()?;
        let walkthrough_png = encode_png(&walkthrough)?;
        write_bytes(&out_dir.join("workbench-walkthrough.png"), &walkthrough_png)?;

        let ax_json = serde_json::to_vec_pretty(&app.export_ax_json()).map_err(|e| {
            FormaError::InvalidOperation {
                reason: format!("ax json encode failed: {e}"),
            }
        })?;
        write_bytes(&out_dir.join("ax-tree.json"), &ax_json)?;

        let log_json = serde_json::to_vec_pretty(&app.export_interaction_log()).map_err(|e| {
            FormaError::InvalidOperation {
                reason: format!("interaction log encode failed: {e}"),
            }
        })?;
        write_bytes(&out_dir.join("interaction-log.json"), &log_json)?;

        println!("frame1_sha256={hash1}");
        println!("frame2_sha256={hash2}");
        println!("router_hash={}", app.router_hash());
        println!("exported={}", out_dir.display());
        Ok(())
    }

    #[cfg(any(
        target_os = "macos",
        target_os = "windows",
        all(
            target_os = "linux",
            not(target_env = "ohos"),
            any(feature = "linux-wayland", feature = "gtk")
        )
    ))]
    struct HostLoopState {
        smoke_limit: std::time::Duration,
        snapshot_path: Option<PathBuf>,
        snapshot_saved: bool,
        started: std::time::Instant,
        dirty: bool,
        search_query: String,
        #[cfg(feature = "gpu")]
        gpu_fallback_logged: bool,
    }

    #[cfg(any(
        target_os = "macos",
        target_os = "windows",
        all(
            target_os = "linux",
            not(target_env = "ohos"),
            any(feature = "linux-wayland", feature = "gtk")
        )
    ))]
    impl HostLoopState {
        fn from_env() -> Self {
            let smoke_secs = std::env::var("FORMA_SMOKE_SECS")
                .ok()
                .and_then(|v| v.parse::<u64>().ok())
                .unwrap_or(30);
            Self {
                smoke_limit: std::time::Duration::from_secs(smoke_secs),
                snapshot_path: std::env::var_os("FORMA_SNAPSHOT").map(PathBuf::from),
                snapshot_saved: false,
                started: std::time::Instant::now(),
                dirty: true,
                search_query: String::new(),
                #[cfg(feature = "gpu")]
                gpu_fallback_logged: false,
            }
        }

        fn process_shell_events(
            &mut self,
            app: &mut WorkbenchApp,
            events: Vec<forma_runtime::ShellEvent>,
        ) -> Result<bool, FormaError> {
            use forma_runtime::ShellEvent;

            let mut should_close = false;
            for ev in events {
                match ev {
                    ShellEvent::CloseRequested { .. } => {
                        should_close = true;
                    }
                    ShellEvent::Resized { width, height, .. } => {
                        app.resize(width, height)?;
                        self.dirty = true;
                    }
                    ShellEvent::ScaleChanged { .. }
                    | ShellEvent::FocusChanged { .. }
                    | ShellEvent::RedrawRequested { .. }
                    | ShellEvent::CompositionUpdated { .. } => {
                        self.dirty = true;
                    }
                    ShellEvent::TextInput { text, .. }
                    | ShellEvent::CompositionEnded { text, .. } => {
                        let filtered: String = text.chars().filter(|c| !c.is_control()).collect();
                        if !filtered.is_empty() {
                            self.search_query.push_str(&filtered);
                            app.set_search_query(&self.search_query)?;
                            self.dirty = true;
                        }
                    }
                    _ => {}
                }
            }
            Ok(should_close)
        }

        fn process_native_inputs(
            &mut self,
            app: &mut WorkbenchApp,
            native: &[forma_runtime::native::NativeEvent],
        ) -> Result<(), FormaError> {
            use forma_runtime::native::{NativeEvent, NativeKey, input_event};

            let inputs: Vec<_> = native.iter().filter_map(input_event).collect();
            if !inputs.is_empty() {
                app.dispatch_shell_inputs(&inputs)?;
                self.dirty = true;
            }
            // Mirror editing keys into local search_query because WorkbenchApp exposes no getter.
            for ev in native {
                if let NativeEvent::KeyPressed { key, .. } = ev {
                    match key {
                        NativeKey::Backspace if !self.search_query.is_empty() => {
                            self.search_query.pop();
                            app.set_search_query(&self.search_query)?;
                            self.dirty = true;
                        }
                        NativeKey::Escape
                            if !app.command_palette_open() && !self.search_query.is_empty() =>
                        {
                            self.search_query.clear();
                            app.set_search_query(&self.search_query)?;
                            self.dirty = true;
                        }
                        _ => {}
                    }
                }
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
            let png = encode_png(frame)?;
            write_bytes(path, &png)?;
            self.snapshot_saved = true;
            Ok(())
        }

        fn check_gpu_opt_in(&mut self) {
            #[cfg(feature = "gpu")]
            {
                if self.gpu_fallback_logged {
                    return;
                }
                let requested = std::env::var("FORMA_GPU")
                    .map(|v| matches!(v.trim().to_ascii_lowercase().as_str(), "1" | "true"))
                    .unwrap_or(false);
                if requested {
                    // `WorkbenchApp` does not expose a public `RecordedSceneFrame` accessor yet;
                    // fall back cleanly to `PresentFrame::CpuPixels`.
                    eprintln!(
                        "forma-workbench: FORMA_GPU=1 requested, but WorkbenchApp has no public RecordedSceneFrame export yet; falling back to PresentFrame::CpuPixels"
                    );
                    self.gpu_fallback_logged = true;
                }
            }
        }

        fn is_smoke_expired(&self) -> bool {
            self.started.elapsed() >= self.smoke_limit
        }
    }

    #[cfg(any(target_os = "macos", target_os = "windows"))]
    fn resolve_os_theme(dark: bool, high_contrast: bool) -> ThemeMode {
        if high_contrast {
            ThemeMode::HighContrast
        } else if dark {
            ThemeMode::Dark
        } else {
            ThemeMode::Light
        }
    }

    #[cfg(target_os = "macos")]
    fn run_native(
        mut app: WorkbenchApp,
        width: u32,
        height: u32,
        explicit_theme: bool,
    ) -> Result<(), FormaError> {
        use forma_kernel::{ContrastMode, EnvironmentSignal, OsShellBridge};
        use forma_platform::macos::{MacShellBridge, MacSurface, MainThreadMarker, POLL_INTERVAL};
        use forma_runtime::{PresentFrame, PresentTarget, Surface, WindowSpec};

        let mtm = MainThreadMarker::new().ok_or_else(|| FormaError::InvalidOperation {
            reason: String::from("macOS GUI must run on the main thread"),
        })?;
        let mut surface = MacSurface::new(mtm);
        let bridge = MacShellBridge::default();
        bridge.drain_into(&mut surface);
        let mut os_dark = bridge.is_dark_mode();
        let mut os_high_contrast = false;
        for signal in bridge.take_environment_signals() {
            if let EnvironmentSignal::ContrastModeChanged(mode) = signal {
                os_high_contrast = !matches!(mode, ContrastMode::Standard);
            }
        }
        if !explicit_theme {
            let target = resolve_os_theme(os_dark, os_high_contrast);
            if app.preview().addons().theme != target {
                app.set_theme(target)?;
            }
        }
        let win = surface.open(&WindowSpec::new("FormaUI Workbench", width, height))?;
        let mut loop_state = HostLoopState::from_env();

        loop {
            bridge.drain_into(&mut surface);
            let dark_now = bridge.is_dark_mode();
            let mut theme_signal_changed = dark_now != os_dark;
            os_dark = dark_now;
            for signal in bridge.take_environment_signals() {
                if let EnvironmentSignal::ContrastModeChanged(mode) = signal {
                    let hc = !matches!(mode, ContrastMode::Standard);
                    if hc != os_high_contrast {
                        os_high_contrast = hc;
                        theme_signal_changed = true;
                    }
                }
            }
            if !explicit_theme && theme_signal_changed {
                let target = resolve_os_theme(os_dark, os_high_contrast);
                if app.preview().addons().theme != target {
                    app.set_theme(target)?;
                    loop_state.dirty = true;
                }
            }
            if loop_state.process_shell_events(&mut app, surface.poll())? {
                break;
            }
            let native = surface.take_native();
            loop_state.process_native_inputs(&mut app, &native)?;
            if loop_state.dirty {
                let frame = app.render_frame()?;
                loop_state.maybe_save_snapshot(&frame)?;
                loop_state.check_gpu_opt_in();
                let _ = surface.present_frame(
                    win,
                    PresentFrame::CpuPixels {
                        pixels: std::sync::Arc::new(frame),
                        damage: Vec::new(),
                    },
                );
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
    fn run_native(
        mut app: WorkbenchApp,
        width: u32,
        height: u32,
        explicit_theme: bool,
    ) -> Result<(), FormaError> {
        use forma_kernel::{ColorScheme, ContrastMode, EnvironmentSignal};
        use forma_platform::win32::{EnvironmentEvent, POLL_INTERVAL, Win32Surface};
        use forma_runtime::{PresentFrame, PresentTarget, Surface, WindowSpec};

        let mut surface = Win32Surface::new()?;
        let win = surface.open(&WindowSpec::new("FormaUI Workbench", width, height))?;
        let mut os_dark = surface.is_dark_mode();
        let mut os_high_contrast = surface.prefers_high_contrast();
        if !explicit_theme {
            let target = resolve_os_theme(os_dark, os_high_contrast);
            if app.preview().addons().theme != target {
                app.set_theme(target)?;
            }
        }
        let dark = matches!(app.preview().addons().theme, ThemeMode::Dark);
        let _ = surface.set_dark_titlebar(win, dark);
        let _ = surface.set_backdrop(win, forma_kernel::NativeBackdrop::Mica);
        let mut loop_state = HostLoopState::from_env();

        loop {
            surface.pump_os();
            if loop_state.process_shell_events(&mut app, surface.poll())? {
                break;
            }
            let mut theme_signal_changed = false;
            for ev in surface.take_environment_events() {
                match ev {
                    EnvironmentEvent::ColorSchemeChanged(scheme) => {
                        let d = matches!(scheme, ColorScheme::Dark);
                        if d != os_dark {
                            os_dark = d;
                            theme_signal_changed = true;
                        }
                    }
                    EnvironmentEvent::Signal(EnvironmentSignal::ContrastModeChanged(mode)) => {
                        let hc = !matches!(mode, ContrastMode::Standard);
                        if hc != os_high_contrast {
                            os_high_contrast = hc;
                            theme_signal_changed = true;
                        }
                    }
                    EnvironmentEvent::Signal(_) => {}
                }
            }
            if !explicit_theme && theme_signal_changed {
                let target = resolve_os_theme(os_dark, os_high_contrast);
                if app.preview().addons().theme != target {
                    app.set_theme(target)?;
                    let _ = surface.set_dark_titlebar(win, os_dark);
                    loop_state.dirty = true;
                }
            }
            let native = surface.take_native();
            loop_state.process_native_inputs(&mut app, &native)?;
            if loop_state.dirty {
                let frame = app.render_frame()?;
                loop_state.maybe_save_snapshot(&frame)?;
                loop_state.check_gpu_opt_in();
                let _ = surface.present_frame(
                    win,
                    PresentFrame::CpuPixels {
                        pixels: std::sync::Arc::new(frame),
                        damage: Vec::new(),
                    },
                );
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
    fn run_native(
        mut app: WorkbenchApp,
        width: u32,
        height: u32,
        _explicit_theme: bool,
    ) -> Result<(), FormaError> {
        use std::time::Duration;

        use forma_platform::linux::WaylandWindowSurface;
        use forma_runtime::{PresentFrame, PresentTarget, Surface, WindowSpec};

        let mut surface = WaylandWindowSurface::connect_display()?;
        let win = surface.open(&WindowSpec::new("FormaUI Workbench", width, height))?;
        let mut loop_state = HostLoopState::from_env();
        let poll_interval = Duration::from_millis(8);

        loop {
            if loop_state.process_shell_events(&mut app, surface.poll())? {
                break;
            }
            let native = surface.take_native_events();
            loop_state.process_native_inputs(&mut app, &native)?;
            if loop_state.dirty && surface.is_frame_pacing_ready() {
                let frame = app.render_frame()?;
                loop_state.maybe_save_snapshot(&frame)?;
                loop_state.check_gpu_opt_in();
                if let Err(err) = surface.present_frame(
                    win,
                    PresentFrame::CpuPixels {
                        pixels: std::sync::Arc::new(frame),
                        damage: Vec::new(),
                    },
                ) {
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

    #[cfg(all(
        target_os = "linux",
        not(target_env = "ohos"),
        feature = "gtk",
        not(feature = "linux-wayland")
    ))]
    fn run_native(
        mut app: WorkbenchApp,
        width: u32,
        height: u32,
        _explicit_theme: bool,
    ) -> Result<(), FormaError> {
        use forma_platform::linux::{LinuxSurface, POLL_INTERVAL};
        use forma_runtime::{PresentFrame, PresentTarget, Surface, WindowSpec};

        let mut surface = LinuxSurface::new();
        let win = surface.open(&WindowSpec::new("FormaUI Workbench", width, height))?;
        let mut loop_state = HostLoopState::from_env();

        loop {
            if loop_state.process_shell_events(&mut app, surface.poll())? {
                break;
            }
            let native = surface.take_native_events();
            loop_state.process_native_inputs(&mut app, &native)?;
            if loop_state.dirty {
                let frame = app.render_frame()?;
                loop_state.maybe_save_snapshot(&frame)?;
                loop_state.check_gpu_opt_in();
                let _ = surface.present_frame(
                    win,
                    PresentFrame::CpuPixels {
                        pixels: std::sync::Arc::new(frame),
                        damage: Vec::new(),
                    },
                );
                loop_state.dirty = false;
            }
            if loop_state.is_smoke_expired() {
                break;
            }
            std::thread::sleep(POLL_INTERVAL);
        }
        Ok(())
    }

    #[cfg(not(any(
        target_os = "macos",
        target_os = "windows",
        all(
            target_os = "linux",
            not(target_env = "ohos"),
            any(feature = "linux-wayland", feature = "gtk")
        )
    )))]
    fn run_native(
        _app: WorkbenchApp,
        _width: u32,
        _height: u32,
        _explicit_theme: bool,
    ) -> Result<(), FormaError> {
        Err(FormaError::CapabilityDenied {
            extension: String::from("forma-workbench.native"),
            reason: String::from(
                "Native GUI requires macOS, Windows, or Linux with --features linux-wayland or --features gtk; use --headless-export",
            ),
        })
    }

    pub fn entry() -> Result<(), FormaError> {
        let args = parse_args()?;
        if let Some(out_dir) = args.export_llms.as_deref() {
            let count = forma_workbench::export_llms_cache(out_dir)?;
            println!("exported_llms={count}");
            println!("out_dir={}", out_dir.display());
            return Ok(());
        }
        let (mut app, width, height) = build_app(&args)?;
        if let Some(path) = args.snapshot_shell.as_deref() {
            if let Some(parent) = path.parent()
                && !parent.as_os_str().is_empty()
            {
                std::fs::create_dir_all(parent).map_err(|e| FormaError::InvalidOperation {
                    reason: format!("failed to create snapshot dir: {e}"),
                })?;
            }
            let frame = app.render_frame()?;
            let png = encode_png(&frame)?;
            write_bytes(path, &png)?;
            println!("snapshot_shell={}", path.display());
            Ok(())
        } else if let Some(out_dir) = args.headless_export.as_deref() {
            export_headless(app, out_dir)
        } else {
            run_native(app, width, height, args.theme.is_some())
        }
    }

    #[cfg(all(
        test,
        any(
            target_os = "macos",
            target_os = "windows",
            all(
                target_os = "linux",
                not(target_env = "ohos"),
                any(feature = "linux-wayland", feature = "gtk")
            )
        )
    ))]
    mod tests {
        #![allow(clippy::unwrap_used, clippy::expect_used)]

        use forma_runtime::native::{NativeEvent, NativeKey};
        use forma_runtime::{ShellEvent, WindowId};

        use super::*;

        #[test]
        fn host_loop_marks_dirty_on_composition_updated() {
            let (mut app, _, _) = build_app(&CliArgs::default()).unwrap();
            let mut state = HostLoopState::from_env();
            state.dirty = false;

            let close = state
                .process_shell_events(
                    &mut app,
                    vec![ShellEvent::CompositionUpdated {
                        id: WindowId(1),
                        text: "ni".to_owned(),
                    }],
                )
                .unwrap();
            assert!(!close);
            assert!(state.dirty);
        }

        #[test]
        fn host_loop_mirrors_backspace_and_escape_into_search_query() {
            let (mut app, _, _) = build_app(&CliArgs::default()).unwrap();
            let mut state = HostLoopState::from_env();

            let _ = state
                .process_shell_events(
                    &mut app,
                    vec![ShellEvent::TextInput {
                        id: WindowId(1),
                        text: "btn".to_owned(),
                    }],
                )
                .unwrap();
            assert_eq!(state.search_query, "btn");

            state.dirty = false;
            state
                .process_native_inputs(
                    &mut app,
                    &[NativeEvent::KeyPressed {
                        id: WindowId(1),
                        key: NativeKey::Backspace,
                        shift: false,
                    }],
                )
                .unwrap();
            assert_eq!(state.search_query, "bt");
            assert!(state.dirty);

            state.dirty = false;
            state
                .process_native_inputs(
                    &mut app,
                    &[NativeEvent::KeyPressed {
                        id: WindowId(1),
                        key: NativeKey::Escape,
                        shift: false,
                    }],
                )
                .unwrap();
            assert!(state.search_query.is_empty());
            assert!(state.dirty);
        }

        #[cfg(any(target_os = "macos", target_os = "windows"))]
        #[test]
        fn resolve_os_theme_prefers_high_contrast_then_dark_then_light() {
            assert_eq!(resolve_os_theme(false, false), ThemeMode::Light);
            assert_eq!(resolve_os_theme(true, false), ThemeMode::Dark);
            assert_eq!(resolve_os_theme(false, true), ThemeMode::HighContrast);
            assert_eq!(resolve_os_theme(true, true), ThemeMode::HighContrast);
        }
    }
}

#[cfg(not(target_arch = "wasm32"))]
fn main() -> Result<(), forma_kernel::FormaError> {
    host::entry()
}

#[cfg(target_arch = "wasm32")]
fn main() {}
