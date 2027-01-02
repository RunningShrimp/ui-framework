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
        gpu_requested: bool,
        #[cfg(feature = "gpu")]
        gpu_fallback_logged: bool,
        #[cfg(all(
            target_os = "linux",
            not(target_env = "ohos"),
            feature = "linux-wayland",
            not(feature = "gpu")
        ))]
        wayland_fallback_logged: bool,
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
            #[cfg(feature = "gpu")]
            let default_gpu = cfg!(all(
                target_os = "linux",
                not(target_env = "ohos"),
                feature = "linux-wayland"
            ));
            Self {
                smoke_limit: std::time::Duration::from_secs(smoke_secs),
                snapshot_path: std::env::var_os("FORMA_SNAPSHOT").map(PathBuf::from),
                snapshot_saved: false,
                started: std::time::Instant::now(),
                dirty: true,
                search_query: String::new(),
                #[cfg(feature = "gpu")]
                gpu_requested: match std::env::var("FORMA_GPU") {
                    Ok(v) => matches!(v.trim().to_ascii_lowercase().as_str(), "1" | "true"),
                    Err(_) => default_gpu,
                },
                #[cfg(feature = "gpu")]
                gpu_fallback_logged: false,
                #[cfg(all(
                    target_os = "linux",
                    not(target_env = "ohos"),
                    feature = "linux-wayland",
                    not(feature = "gpu")
                ))]
                wayland_fallback_logged: false,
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
                    ShellEvent::ScaleChanged { scale_factor, .. } => {
                        let _ = app.set_scale_factor(scale_factor);
                        self.dirty = true;
                    }
                    ShellEvent::FocusChanged { .. }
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

            let was_palette_open = app.command_palette_open();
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
                        NativeKey::Escape if !was_palette_open && !self.search_query.is_empty() => {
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

        #[cfg(any(
            target_os = "macos",
            target_os = "windows",
            all(
                target_os = "linux",
                not(target_env = "ohos"),
                feature = "linux-wayland"
            )
        ))]
        fn present_workbench_frame<T: forma_runtime::PresentTarget>(
            &mut self,
            surface: &mut T,
            win: forma_runtime::WindowId,
            app: &mut WorkbenchApp,
        ) -> Result<(), FormaError> {
            use forma_runtime::PresentFrame;

            // Capture the initial PNG snapshot before skipping CPU readback on the GPU path.
            let mut cpu_frame = None;
            if !self.snapshot_saved && self.snapshot_path.is_some() {
                let frame = app.render_frame()?;
                self.maybe_save_snapshot(&frame)?;
                cpu_frame = Some(frame);
            }

            #[cfg(feature = "gpu")]
            if self.gpu_requested && !self.gpu_fallback_logged && surface.supports_scene_direct() {
                let scene = app.render_scene_frame()?;
                let (w, h) = app.dimensions();
                let viewport = forma_layout::Size {
                    width: w as f32,
                    height: h as f32,
                };
                let scale_factor = app.scale_factor();
                // `PresentFrame::SceneDirect` carries scene/damage/viewport/scale_factor;
                // background clear color is already baked into the scene root fill item.
                let gpu_result = app.sync_shell_fonts_to_target(surface).and_then(|()| {
                    surface.present_frame(
                        win,
                        PresentFrame::SceneDirect {
                            scene,
                            damage: Vec::new(),
                            viewport,
                            scale_factor,
                        },
                    )
                });
                match gpu_result {
                    Ok(_) => return Ok(()),
                    Err(err) => {
                        eprintln!(
                            "forma-workbench: SceneDirect present failed ({err}); falling back to PresentFrame::CpuPixels"
                        );
                        self.gpu_fallback_logged = true;
                    }
                }
            }

            let frame = if let Some(frame) = cpu_frame {
                frame
            } else {
                app.render_frame()?
            };
            let res = surface.present_frame(
                win,
                PresentFrame::CpuPixels {
                    pixels: std::sync::Arc::new(frame),
                    damage: Vec::new(),
                },
            );
            #[cfg(all(
                target_os = "linux",
                not(target_env = "ohos"),
                feature = "linux-wayland"
            ))]
            {
                res?;
            }
            #[cfg(not(all(
                target_os = "linux",
                not(target_env = "ohos"),
                feature = "linux-wayland"
            )))]
            {
                let _ = res;
            }
            Ok(())
        }

        #[cfg(all(
            target_os = "linux",
            not(target_env = "ohos"),
            feature = "linux-wayland"
        ))]
        fn log_wayland_scene_direct_fallback_once(&mut self, supports_scene_direct: bool) {
            if supports_scene_direct {
                return;
            }
            #[cfg(feature = "gpu")]
            if self.gpu_requested && !self.gpu_fallback_logged {
                eprintln!(
                    "forma-workbench: Wayland SceneDirect unavailable; falling back to PresentFrame::CpuPixels"
                );
                self.gpu_fallback_logged = true;
            }
            #[cfg(not(feature = "gpu"))]
            if !self.wayland_fallback_logged {
                eprintln!(
                    "forma-workbench: Wayland built without gpu feature; falling back to PresentFrame::CpuPixels"
                );
                self.wayland_fallback_logged = true;
            }
        }

        #[cfg(all(
            target_os = "linux",
            not(target_env = "ohos"),
            feature = "gtk",
            not(feature = "linux-wayland")
        ))]
        fn check_gpu_opt_in(&mut self) {
            #[cfg(feature = "gpu")]
            if self.gpu_requested && !self.gpu_fallback_logged {
                eprintln!(
                    "forma-workbench: FORMA_GPU=1 requested, but this surface does not support PresentFrame::SceneDirect; falling back to PresentFrame::CpuPixels"
                );
                self.gpu_fallback_logged = true;
            }
        }

        fn is_smoke_expired(&self) -> bool {
            self.started.elapsed() >= self.smoke_limit
        }
    }

    const TRAY_MENU_COMMAND_PALETTE: u64 = 1;
    const TRAY_MENU_QUIT: u64 = 2;
    const WORKBENCH_HOTKEY: &str = "Ctrl+Alt+K";

    fn default_tray_spec() -> forma_platform::shell::TraySpec {
        use forma_platform::shell::{TrayMenuItem, TraySpec};
        TraySpec {
            tooltip: String::from("FormaUI Workbench"),
            title: Some(String::from("FormaUI")),
            icon: None,
            menu: vec![
                TrayMenuItem {
                    id: TRAY_MENU_COMMAND_PALETTE,
                    label: String::from("Toggle Command Palette"),
                    enabled: true,
                    separator: false,
                    shortcut: Some(String::from(WORKBENCH_HOTKEY)),
                },
                TrayMenuItem {
                    id: TRAY_MENU_QUIT,
                    label: String::from("Quit"),
                    enabled: true,
                    separator: false,
                    shortcut: None,
                },
            ],
        }
    }

    fn decode_fragment_key(input: &str) -> String {
        let bytes = input.as_bytes();
        let mut out = Vec::with_capacity(bytes.len());
        let mut i = 0;
        let hex = |b: u8| match b {
            b'0'..=b'9' => Some(b - b'0'),
            b'a'..=b'f' => Some(b - b'a' + 10),
            b'A'..=b'F' => Some(b - b'A' + 10),
            _ => None,
        };
        while i < bytes.len() {
            if bytes[i] == b'%'
                && i + 2 < bytes.len()
                && let (Some(hi), Some(lo)) = (hex(bytes[i + 1]), hex(bytes[i + 2]))
            {
                out.push((hi << 4) | lo);
                i += 3;
            } else {
                out.push(bytes[i]);
                i += 1;
            }
        }
        String::from_utf8(out).unwrap_or_else(|_| input.to_owned())
    }

    /// Returns `(dirty, set_explicit_theme)`.
    fn apply_deep_link(app: &mut WorkbenchApp, uri: &str) -> Result<(bool, bool), FormaError> {
        let normalized = match forma_platform::parse_deep_link_uri(uri) {
            Ok(parsed) => parsed,
            Err(err) => {
                eprintln!("forma-workbench: rejecting invalid deep link `{uri}`: {err}");
                return Ok((false, false));
            }
        };
        let Some((_, fragment)) = normalized.split_once('#') else {
            eprintln!("forma-workbench: ignoring deep link without router fragment: {normalized}");
            return Ok((false, false));
        };
        let hash = format!("#{fragment}");
        let state = match forma_workbench::RouterState::parse_hash(&hash) {
            Ok(state) => state,
            Err(err) => {
                eprintln!("forma-workbench: ignoring invalid deep link `{normalized}`: {err}");
                return Ok((false, false));
            }
        };
        let has_key = |key: &str| {
            fragment.split('&').any(|seg| {
                seg.split_once('=')
                    .is_some_and(|(k, _)| decode_fragment_key(k) == key)
            })
        };
        let set_explicit_theme = has_key("theme");
        app.select_case(&state.case_id)?;
        if has_key("platform") {
            app.set_platform(state.addons.platform)?;
        }
        if set_explicit_theme {
            app.set_theme(state.addons.theme)?;
        }
        if has_key("brand") {
            app.set_brand(state.addons.brand)?;
        }
        if has_key("locale") {
            app.set_locale(state.addons.locale)?;
        }
        Ok((true, set_explicit_theme))
    }

    /// Native desktop `OsShell` registrations (tray + global hotkey) drained on each tick and
    /// explicitly removed on shutdown (`SPEC-V6-04-R4`, `IC-08`).
    #[cfg_attr(
        not(any(
            target_os = "macos",
            target_os = "windows",
            all(
                target_os = "linux",
                not(target_env = "ohos"),
                any(feature = "linux-wayland", feature = "gtk")
            ),
            test
        )),
        allow(dead_code)
    )]
    struct ShellHandles {
        tray: Option<forma_platform::shell::TrayHandle>,
        hotkeys: Vec<forma_platform::shell::GlobalHotkeyHandle>,
    }

    #[cfg_attr(
        not(any(
            target_os = "macos",
            target_os = "windows",
            all(
                target_os = "linux",
                not(target_env = "ohos"),
                any(feature = "linux-wayland", feature = "gtk")
            ),
            test
        )),
        allow(dead_code)
    )]
    impl ShellHandles {
        fn register<S: forma_platform::shell::OsShell>(shell: &mut S) -> Self {
            use forma_platform::shell::GlobalHotkeySpec;

            let tray = match shell.create_tray(&default_tray_spec()) {
                Ok(handle) => Some(handle),
                Err(FormaError::CapabilityDenied { .. }) => None,
                Err(err) => {
                    eprintln!(
                        "forma-workbench: create_tray failed ({err}); continuing without tray"
                    );
                    None
                }
            };
            let mut hotkeys = Vec::new();
            let hk_spec = GlobalHotkeySpec {
                shortcut: String::from(WORKBENCH_HOTKEY),
            };
            match shell.register_global_hotkey(&hk_spec) {
                Ok(handle) => hotkeys.push(handle),
                Err(FormaError::CapabilityDenied { .. }) => {}
                Err(err) => {
                    eprintln!(
                        "forma-workbench: register_global_hotkey failed ({err}); continuing without global hotkey"
                    );
                }
            }
            Self { tray, hotkeys }
        }

        fn poll_and_route<S: forma_platform::shell::OsShell>(
            &self,
            shell: &mut S,
            app: &mut WorkbenchApp,
            explicit_theme: &mut bool,
        ) -> Result<(bool, bool), FormaError> {
            use forma_platform::shell::ShellEvent as OsShellEvent;

            let mut dirty = false;
            let mut should_quit = false;
            let tray_id_match = |id: u64| self.tray.as_ref().is_some_and(|t| t.id() == id);
            let hotkey_id_match = |id: u64| self.hotkeys.iter().any(|hk| hk.id() == id);

            for ev in shell.drain_shell_events() {
                match ev {
                    OsShellEvent::TrayActivated { tray_id } if tray_id_match(tray_id) => {
                        app.toggle_command_palette()?;
                        dirty = true;
                    }
                    OsShellEvent::MenuItemTriggered { tray_id, item_id }
                        if tray_id_match(tray_id) =>
                    {
                        match item_id {
                            TRAY_MENU_COMMAND_PALETTE => {
                                app.toggle_command_palette()?;
                                dirty = true;
                            }
                            TRAY_MENU_QUIT => {
                                should_quit = true;
                            }
                            _ => {}
                        }
                    }
                    OsShellEvent::GlobalHotkeyTriggered { hotkey_id }
                        if hotkey_id_match(hotkey_id) =>
                    {
                        app.toggle_command_palette()?;
                        dirty = true;
                    }
                    OsShellEvent::DeepLinkOpened { uri } => {
                        let (applied, set_theme) = apply_deep_link(app, &uri)?;
                        dirty |= applied;
                        if set_theme {
                            *explicit_theme = true;
                        }
                    }
                    _ => {}
                }
            }
            Ok((dirty, should_quit))
        }

        fn cleanup<S: forma_platform::shell::OsShell>(&mut self, shell: &mut S) {
            if let Some(tray) = self.tray.take()
                && let Err(err) = shell.remove_tray(tray)
                && !matches!(err, FormaError::CapabilityDenied { .. })
            {
                eprintln!("forma-workbench: remove_tray failed on shutdown: {err}");
            }
            for hotkey in self.hotkeys.drain(..) {
                if let Err(err) = shell.unregister_global_hotkey(hotkey)
                    && !matches!(err, FormaError::CapabilityDenied { .. })
                {
                    eprintln!(
                        "forma-workbench: unregister_global_hotkey failed on shutdown: {err}"
                    );
                }
            }
        }

        /// Register tray/hotkey handles, run `f`, and always execute cleanup even on unwind.
        fn run_with_cleanup<C, S, R, F>(ctx: &mut C, shell_of: impl Fn(&mut C) -> &mut S, f: F) -> R
        where
            S: forma_platform::shell::OsShell,
            F: FnOnce(&mut C, &Self) -> R,
        {
            let mut handles = Self::register(shell_of(ctx));
            let res = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| f(ctx, &handles)));
            handles.cleanup(shell_of(ctx));
            match res {
                Ok(val) => val,
                Err(payload) => std::panic::resume_unwind(payload),
            }
        }
    }

    #[cfg_attr(
        not(any(
            target_os = "macos",
            target_os = "windows",
            all(
                target_os = "linux",
                not(target_env = "ohos"),
                any(feature = "linux-wayland", feature = "gtk")
            ),
            test
        )),
        allow(dead_code)
    )]
    fn resolve_os_theme(dark: bool, high_contrast: bool) -> ThemeMode {
        if high_contrast {
            ThemeMode::HighContrast
        } else if dark {
            ThemeMode::Dark
        } else {
            ThemeMode::Light
        }
    }

    /// Shared OS theme arbitration across macOS, Windows, Wayland, and GTK (`SPEC-V6-04-R4`, `FG-13`).
    ///
    /// When `explicit_theme` is `true`, OS color-scheme/contrast updates never overwrite the
    /// user-selected theme while `reduced_motion` still propagates.
    #[cfg_attr(
        not(any(
            target_os = "macos",
            target_os = "windows",
            all(
                target_os = "linux",
                not(target_env = "ohos"),
                any(feature = "linux-wayland", feature = "gtk")
            ),
            test
        )),
        allow(dead_code)
    )]
    fn apply_os_appearance_if_implicit(
        app: &mut WorkbenchApp,
        explicit_theme: bool,
        os_dark: bool,
        os_high_contrast: bool,
        os_reduced_motion: Option<bool>,
    ) -> Result<bool, FormaError> {
        let current = app.preview().addons();
        let next_theme = if explicit_theme {
            current.theme
        } else {
            resolve_os_theme(os_dark, os_high_contrast)
        };
        let next_reduced_motion = os_reduced_motion.unwrap_or(current.reduced_motion);
        if next_theme != current.theme || next_reduced_motion != current.reduced_motion {
            app.apply_os_appearance(next_theme, next_reduced_motion, current.dynamic_accent)?;
            return Ok(true);
        }
        Ok(false)
    }

    #[cfg(any(target_os = "macos", target_os = "windows"))]
    fn apply_environment_signal(
        app: &mut WorkbenchApp,
        signal: forma_kernel::EnvironmentSignal,
        os_high_contrast: &mut bool,
        os_reduced_motion: &mut Option<bool>,
        appearance_changed: &mut bool,
    ) -> Result<bool, FormaError> {
        use forma_kernel::{ContrastMode, EnvironmentSignal};

        match signal {
            EnvironmentSignal::ContrastModeChanged(mode) => {
                let hc = !matches!(mode, ContrastMode::Standard);
                if hc != *os_high_contrast {
                    *os_high_contrast = hc;
                    *appearance_changed = true;
                }
                Ok(false)
            }
            EnvironmentSignal::ReducedMotionChanged(reduced) => {
                if *os_reduced_motion != Some(reduced) {
                    *os_reduced_motion = Some(reduced);
                    *appearance_changed = true;
                }
                Ok(false)
            }
            EnvironmentSignal::GlassOpacityChanged(opacity) => {
                let effective = app
                    .preview()
                    .addons()
                    .glass_opacity
                    .unwrap_or_else(|| app.preview().env().glass_opacity);
                if opacity.is_finite() && (effective - opacity).abs() <= f32::EPSILON {
                    return Ok(false);
                }
                match app.set_glass_opacity(opacity) {
                    Ok(()) => Ok(true),
                    Err(err) => {
                        eprintln!(
                            "forma-workbench: ignoring invalid GlassOpacityChanged({opacity}): {err}"
                        );
                        Ok(false)
                    }
                }
            }
            _ => Ok(false),
        }
    }

    #[cfg(target_os = "macos")]
    fn run_native(
        mut app: WorkbenchApp,
        width: u32,
        height: u32,
        mut explicit_theme: bool,
    ) -> Result<(), FormaError> {
        use forma_kernel::{OsShellBridge, VirtualClock};
        use forma_platform::macos::{MacShellBridge, MacSurface, MainThreadMarker, POLL_INTERVAL};
        use forma_runtime::{
            CondvarWaiter, HostLoopConfig, ReactorConfig, Surface, UnifiedHostLoop, WindowSpec,
        };

        let mtm = MainThreadMarker::new().ok_or_else(|| FormaError::InvalidOperation {
            reason: String::from("macOS GUI must run on the main thread"),
        })?;
        let mut surface = MacSurface::new(mtm);
        let bridge = MacShellBridge::default();
        bridge.drain_into(&mut surface);
        let mut os_dark = bridge.is_dark_mode();
        let mut os_high_contrast = false;
        let mut os_reduced_motion = None;
        for signal in bridge.take_environment_signals() {
            let _ = apply_environment_signal(
                &mut app,
                signal,
                &mut os_high_contrast,
                &mut os_reduced_motion,
                &mut false,
            )?;
        }
        let _ = apply_os_appearance_if_implicit(
            &mut app,
            explicit_theme,
            os_dark,
            os_high_contrast,
            os_reduced_motion,
        )?;
        let win = surface.open(&WindowSpec::new("FormaUI Workbench", width, height))?;
        let mut loop_state = HostLoopState::from_env();
        let interval_ns = u64::try_from(POLL_INTERVAL.as_nanos()).unwrap_or(u64::MAX);
        let mut host = UnifiedHostLoop::new(
            surface,
            CondvarWaiter::new(),
            HostLoopConfig {
                reactor: ReactorConfig::default(),
                vsync_interval_ns: Some(interval_ns),
            },
            VirtualClock::new(0),
        )?;
        ShellHandles::run_with_cleanup(
            &mut host,
            UnifiedHostLoop::surface_mut,
            |host, shell_handles| {
                loop {
                    bridge.drain_into(host.surface_mut());
                    let report = host.step_with_host_frame(|surface, polled| {
                        let dark_now = bridge.is_dark_mode();
                        let mut appearance_changed = dark_now != os_dark;
                        os_dark = dark_now;
                        for signal in bridge.take_environment_signals() {
                            if apply_environment_signal(
                                &mut app,
                                signal,
                                &mut os_high_contrast,
                                &mut os_reduced_motion,
                                &mut appearance_changed,
                            )? {
                                loop_state.dirty = true;
                            }
                        }
                        if appearance_changed
                            && apply_os_appearance_if_implicit(
                                &mut app,
                                explicit_theme,
                                os_dark,
                                os_high_contrast,
                                os_reduced_motion,
                            )?
                        {
                            loop_state.dirty = true;
                        }
                        let (shell_dirty, should_quit) =
                            shell_handles.poll_and_route(surface, &mut app, &mut explicit_theme)?;
                        if shell_dirty {
                            loop_state.dirty = true;
                        }
                        if should_quit {
                            return Ok((0, true));
                        }
                        if loop_state.process_shell_events(&mut app, polled.to_vec())? {
                            return Ok((0, true));
                        }
                        let native = surface.take_native();
                        loop_state.process_native_inputs(&mut app, &native)?;
                        let mut rendered = false;
                        if loop_state.dirty {
                            loop_state.present_workbench_frame(surface, win, &mut app)?;
                            loop_state.dirty = false;
                            rendered = true;
                        }
                        Ok((usize::from(rendered), loop_state.is_smoke_expired()))
                    })?;
                    if report.exited {
                        break;
                    }
                }
                Ok(())
            },
        )
    }

    #[cfg(target_os = "windows")]
    fn run_native(
        mut app: WorkbenchApp,
        width: u32,
        height: u32,
        mut explicit_theme: bool,
    ) -> Result<(), FormaError> {
        use forma_kernel::{ColorScheme, VirtualClock};
        use forma_platform::win32::{EnvironmentEvent, POLL_INTERVAL, Win32Surface};
        use forma_runtime::{
            CondvarWaiter, HostLoopConfig, ReactorConfig, Surface, UnifiedHostLoop, WindowSpec,
        };

        let mut surface = Win32Surface::new()?;
        let win = surface.open(&WindowSpec::new("FormaUI Workbench", width, height))?;
        let mut os_dark = surface.is_dark_mode();
        let mut os_high_contrast = surface.prefers_high_contrast();
        let mut os_reduced_motion = None;
        let _ = apply_os_appearance_if_implicit(
            &mut app,
            explicit_theme,
            os_dark,
            os_high_contrast,
            os_reduced_motion,
        )?;
        let dark = matches!(app.preview().addons().theme, ThemeMode::Dark);
        let _ = surface.set_dark_titlebar(win, dark);
        let _ = surface.set_backdrop(win, forma_kernel::NativeBackdrop::Mica);
        let mut loop_state = HostLoopState::from_env();
        let interval_ns = u64::try_from(POLL_INTERVAL.as_nanos()).unwrap_or(u64::MAX);
        let mut host = UnifiedHostLoop::new(
            surface,
            CondvarWaiter::new(),
            HostLoopConfig {
                reactor: ReactorConfig::default(),
                vsync_interval_ns: Some(interval_ns),
            },
            VirtualClock::new(0),
        )?;
        ShellHandles::run_with_cleanup(
            &mut host,
            UnifiedHostLoop::surface_mut,
            |host, shell_handles| {
                loop {
                    let report = host.step_with_host_frame(|surface, polled| {
                        let (shell_dirty, should_quit) =
                            shell_handles.poll_and_route(surface, &mut app, &mut explicit_theme)?;
                        if shell_dirty {
                            loop_state.dirty = true;
                        }
                        if should_quit {
                            return Ok((0, true));
                        }
                        if loop_state.process_shell_events(&mut app, polled.to_vec())? {
                            return Ok((0, true));
                        }
                        let mut appearance_changed = false;
                        let mut theme_signal_changed = false;
                        for ev in surface.take_environment_events() {
                            match ev {
                                EnvironmentEvent::ColorSchemeChanged(scheme) => {
                                    let d = matches!(scheme, ColorScheme::Dark);
                                    if d != os_dark {
                                        os_dark = d;
                                        appearance_changed = true;
                                        theme_signal_changed = true;
                                    }
                                }
                                EnvironmentEvent::Signal(signal) => {
                                    let hc_before = os_high_contrast;
                                    if apply_environment_signal(
                                        &mut app,
                                        signal,
                                        &mut os_high_contrast,
                                        &mut os_reduced_motion,
                                        &mut appearance_changed,
                                    )? {
                                        loop_state.dirty = true;
                                    }
                                    if os_high_contrast != hc_before {
                                        theme_signal_changed = true;
                                    }
                                }
                            }
                        }
                        if appearance_changed
                            && apply_os_appearance_if_implicit(
                                &mut app,
                                explicit_theme,
                                os_dark,
                                os_high_contrast,
                                os_reduced_motion,
                            )?
                        {
                            if !explicit_theme && theme_signal_changed {
                                let _ = surface.set_dark_titlebar(win, os_dark);
                            }
                            loop_state.dirty = true;
                        }
                        let native = surface.take_native();
                        loop_state.process_native_inputs(&mut app, &native)?;
                        let mut rendered = false;
                        if loop_state.dirty {
                            loop_state.present_workbench_frame(surface, win, &mut app)?;
                            loop_state.dirty = false;
                            rendered = true;
                        }
                        Ok((usize::from(rendered), loop_state.is_smoke_expired()))
                    })?;
                    if report.exited {
                        break;
                    }
                }
                Ok(())
            },
        )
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
        mut explicit_theme: bool,
    ) -> Result<(), FormaError> {
        use std::time::Duration;

        use forma_kernel::{ColorScheme, ContrastMode, VirtualClock};
        use forma_platform::linux::{LinuxAppearanceEvent, WaylandWindowSurface};
        use forma_runtime::{
            CondvarWaiter, HostLoopConfig, PresentTarget, ReactorConfig, Surface, UnifiedHostLoop,
            WindowSpec,
        };

        let mut surface = WaylandWindowSurface::connect_display()?;
        let (init_scheme, init_contrast) = surface.current_appearance();
        let initial_theme = app.preview().addons().theme;
        let mut os_dark = init_scheme.map_or_else(
            || matches!(initial_theme, ThemeMode::Dark),
            |s| matches!(s, ColorScheme::Dark),
        );
        let mut os_high_contrast = init_contrast.map_or_else(
            || matches!(initial_theme, ThemeMode::HighContrast),
            |c| !matches!(c, ContrastMode::Standard),
        );
        let mut os_reduced_motion = surface.reduced_motion();
        let _ = apply_os_appearance_if_implicit(
            &mut app,
            explicit_theme,
            os_dark,
            os_high_contrast,
            os_reduced_motion,
        )?;
        let win = surface.open(&WindowSpec::new("FormaUI Workbench", width, height))?;
        let mut loop_state = HostLoopState::from_env();
        let poll_interval = Duration::from_millis(8);
        let interval_ns = u64::try_from(poll_interval.as_nanos()).unwrap_or(u64::MAX);
        let mut host = UnifiedHostLoop::new(
            surface,
            CondvarWaiter::new(),
            HostLoopConfig {
                reactor: ReactorConfig::default(),
                vsync_interval_ns: Some(interval_ns),
            },
            VirtualClock::new(0),
        )?;
        ShellHandles::run_with_cleanup(
            &mut host,
            UnifiedHostLoop::surface_mut,
            |host, shell_handles| {
                loop {
                    let report = host.step_with_host_frame(|surface, polled| {
                        let mut appearance_changed = false;
                        for ev in surface.take_appearance_events() {
                            match ev {
                                LinuxAppearanceEvent::ColorSchemeChanged(scheme) => {
                                    let d = matches!(scheme, ColorScheme::Dark);
                                    if d != os_dark {
                                        os_dark = d;
                                        appearance_changed = true;
                                    }
                                }
                                LinuxAppearanceEvent::ContrastModeChanged(mode) => {
                                    let hc = !matches!(mode, ContrastMode::Standard);
                                    if hc != os_high_contrast {
                                        os_high_contrast = hc;
                                        appearance_changed = true;
                                    }
                                }
                                LinuxAppearanceEvent::ReducedMotionChanged(reduced) => {
                                    if os_reduced_motion != Some(reduced) {
                                        os_reduced_motion = Some(reduced);
                                        appearance_changed = true;
                                    }
                                }
                            }
                        }
                        if appearance_changed
                            && apply_os_appearance_if_implicit(
                                &mut app,
                                explicit_theme,
                                os_dark,
                                os_high_contrast,
                                os_reduced_motion,
                            )?
                        {
                            loop_state.dirty = true;
                        }
                        let (shell_dirty, should_quit) =
                            shell_handles.poll_and_route(surface, &mut app, &mut explicit_theme)?;
                        if shell_dirty {
                            loop_state.dirty = true;
                        }
                        if should_quit {
                            return Ok((0, true));
                        }
                        if loop_state.process_shell_events(&mut app, polled.to_vec())? {
                            return Ok((0, true));
                        }
                        let native = surface.take_native_events();
                        loop_state.process_native_inputs(&mut app, &native)?;
                        let mut rendered = false;
                        if loop_state.dirty && surface.is_frame_pacing_ready() {
                            loop_state.log_wayland_scene_direct_fallback_once(
                                surface.supports_scene_direct(),
                            );
                            if let Err(err) =
                                loop_state.present_workbench_frame(surface, win, &mut app)
                            {
                                if !surface.is_compositor_connected() {
                                    return Ok((0, true));
                                }
                                return Err(err);
                            }
                            loop_state.dirty = false;
                            rendered = true;
                        }
                        Ok((usize::from(rendered), loop_state.is_smoke_expired()))
                    })?;
                    if report.exited {
                        break;
                    }
                }
                Ok(())
            },
        )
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
        mut explicit_theme: bool,
    ) -> Result<(), FormaError> {
        use forma_kernel::VirtualClock;
        use forma_platform::linux::{LinuxSurface, POLL_INTERVAL};
        use forma_runtime::{
            CondvarWaiter, HostLoopConfig, PresentFrame, PresentTarget, ReactorConfig, Surface,
            UnifiedHostLoop, WindowSpec,
        };

        let initial_theme = app.preview().addons().theme;
        // `LinuxSurface` (GTK4) does not yet expose live appearance events, so preserve the
        // initial workbench theme while honoring `explicit_theme` through the shared arbiter.
        let _ = apply_os_appearance_if_implicit(
            &mut app,
            explicit_theme,
            matches!(initial_theme, ThemeMode::Dark),
            matches!(initial_theme, ThemeMode::HighContrast),
            None,
        )?;
        let mut surface = LinuxSurface::new();
        let win = surface.open(&WindowSpec::new("FormaUI Workbench", width, height))?;
        let mut loop_state = HostLoopState::from_env();
        let interval_ns = u64::try_from(POLL_INTERVAL.as_nanos()).unwrap_or(u64::MAX);
        let mut host = UnifiedHostLoop::new(
            surface,
            CondvarWaiter::new(),
            HostLoopConfig {
                reactor: ReactorConfig::default(),
                vsync_interval_ns: Some(interval_ns),
            },
            VirtualClock::new(0),
        )?;
        ShellHandles::run_with_cleanup(
            &mut host,
            UnifiedHostLoop::surface_mut,
            |host, shell_handles| {
                loop {
                    let report = host.step_with_host_frame(|surface, polled| {
                        let (shell_dirty, should_quit) =
                            shell_handles.poll_and_route(surface, &mut app, &mut explicit_theme)?;
                        if shell_dirty {
                            loop_state.dirty = true;
                        }
                        if should_quit {
                            return Ok((0, true));
                        }
                        if loop_state.process_shell_events(&mut app, polled.to_vec())? {
                            return Ok((0, true));
                        }
                        let native = surface.take_native_events();
                        loop_state.process_native_inputs(&mut app, &native)?;
                        let mut rendered = false;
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
                            rendered = true;
                        }
                        Ok((usize::from(rendered), loop_state.is_smoke_expired()))
                    })?;
                    if report.exited {
                        break;
                    }
                }
                Ok(())
            },
        )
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

        #[test]
        fn host_loop_applies_scale_changed_and_ignores_invalid_scale() {
            let (mut app, _, _) = build_app(&CliArgs::default()).unwrap();
            let mut state = HostLoopState::from_env();
            state.dirty = false;

            let close = state
                .process_shell_events(
                    &mut app,
                    vec![ShellEvent::ScaleChanged {
                        id: WindowId(1),
                        scale_factor: 2.0,
                    }],
                )
                .unwrap();
            assert!(!close);
            assert!(state.dirty);
            assert!((app.scale_factor() - 2.0).abs() <= f32::EPSILON);

            state.dirty = false;
            let _ = state
                .process_shell_events(
                    &mut app,
                    vec![ShellEvent::ScaleChanged {
                        id: WindowId(1),
                        scale_factor: f32::NAN,
                    }],
                )
                .unwrap();
            assert!(state.dirty);
            assert!((app.scale_factor() - 2.0).abs() <= f32::EPSILON);
        }

        #[test]
        fn host_loop_escape_with_open_palette_preserves_search_query() {
            let (mut app, _, _) = build_app(&CliArgs::default()).unwrap();
            let mut state = HostLoopState::from_env();
            state.search_query = "btn".to_owned();
            app.set_search_query("btn").unwrap();
            app.toggle_command_palette().unwrap();
            assert!(app.command_palette_open());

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
            assert_eq!(state.search_query, "btn");
        }

        #[cfg(all(feature = "gpu", any(target_os = "macos", target_os = "windows")))]
        #[test]
        fn present_workbench_frame_uses_scene_direct_and_falls_back_on_error() {
            use forma_runtime::{PresentFrame, PresentOutcome, PresentTarget};

            struct RecordingTarget {
                supports_scene_direct: bool,
                fail_scene_direct: bool,
                scene_calls: usize,
                cpu_calls: usize,
                last_scale: Option<f32>,
            }

            impl PresentTarget for RecordingTarget {
                fn size(&self, _window: WindowId) -> Option<forma_layout::Size<f32>> {
                    Some(forma_layout::Size {
                        width: WORKBENCH_WIDTH as f32,
                        height: WORKBENCH_HEIGHT as f32,
                    })
                }

                fn supports_scene_direct(&self) -> bool {
                    self.supports_scene_direct
                }

                fn present_frame(
                    &mut self,
                    _window: WindowId,
                    frame: PresentFrame,
                ) -> Result<PresentOutcome, FormaError> {
                    match frame {
                        PresentFrame::SceneDirect {
                            scene,
                            scale_factor,
                            ..
                        } => {
                            self.scene_calls += 1;
                            self.last_scale = Some(scale_factor);
                            assert!(!scene.items.is_empty());
                            if self.fail_scene_direct {
                                Err(FormaError::CapabilityDenied {
                                    extension: String::from("test-gpu"),
                                    reason: String::from("simulated GPU failure"),
                                })
                            } else {
                                Ok(PresentOutcome::PresentedFull)
                            }
                        }
                        PresentFrame::CpuPixels { .. } => {
                            self.cpu_calls += 1;
                            Ok(PresentOutcome::PresentedFull)
                        }
                    }
                }
            }

            let (mut app, _, _) = build_app(&CliArgs::default()).unwrap();
            app.set_scale_factor(2.0).unwrap();

            // SceneDirect success path + snapshot capture on frame 1 only.
            let mut state = HostLoopState::from_env();
            state.gpu_requested = true;
            state.gpu_fallback_logged = false;
            let snap_path =
                std::env::temp_dir().join(format!("forma-wb-gpu-snap-{}.png", std::process::id()));
            state.snapshot_path = Some(snap_path.clone());
            let mut ok_target = RecordingTarget {
                supports_scene_direct: true,
                fail_scene_direct: false,
                scene_calls: 0,
                cpu_calls: 0,
                last_scale: None,
            };
            state
                .present_workbench_frame(&mut ok_target, WindowId(1), &mut app)
                .unwrap();
            assert!(!state.gpu_fallback_logged);
            assert!(state.snapshot_saved);
            assert!(snap_path.exists());
            let _ = std::fs::remove_file(&snap_path);
            assert_eq!(ok_target.scene_calls, 1);
            assert_eq!(ok_target.cpu_calls, 0);
            assert_eq!(ok_target.last_scale, Some(2.0));

            // Surfaces without SceneDirect support skip straight to CpuPixels without latching fallback.
            let mut no_direct_state = HostLoopState::from_env();
            no_direct_state.gpu_requested = true;
            no_direct_state.gpu_fallback_logged = false;
            no_direct_state.snapshot_path = None;
            let mut no_direct_target = RecordingTarget {
                supports_scene_direct: false,
                fail_scene_direct: false,
                scene_calls: 0,
                cpu_calls: 0,
                last_scale: None,
            };
            no_direct_state
                .present_workbench_frame(&mut no_direct_target, WindowId(1), &mut app)
                .unwrap();
            assert!(!no_direct_state.gpu_fallback_logged);
            assert_eq!(no_direct_target.scene_calls, 0);
            assert_eq!(no_direct_target.cpu_calls, 1);

            // SceneDirect failure triggers one-time fallback to CpuPixels.
            let mut fail_state = HostLoopState::from_env();
            fail_state.gpu_requested = true;
            fail_state.gpu_fallback_logged = false;
            fail_state.snapshot_path = None;
            let mut fail_target = RecordingTarget {
                supports_scene_direct: true,
                fail_scene_direct: true,
                scene_calls: 0,
                cpu_calls: 0,
                last_scale: None,
            };
            fail_state
                .present_workbench_frame(&mut fail_target, WindowId(1), &mut app)
                .unwrap();
            assert!(fail_state.gpu_fallback_logged);
            assert_eq!(fail_target.scene_calls, 1);
            assert_eq!(fail_target.cpu_calls, 1);

            fail_state
                .present_workbench_frame(&mut fail_target, WindowId(1), &mut app)
                .unwrap();
            assert_eq!(fail_target.scene_calls, 1);
            assert_eq!(fail_target.cpu_calls, 2);
        }
    }

    #[cfg(test)]
    mod task4_tests {
        #![allow(clippy::unwrap_used, clippy::expect_used)]

        use std::collections::VecDeque;

        use forma_platform::shell::{
            GlobalHotkeyHandle, GlobalHotkeySpec, OsShell, ShellEvent as OsShellEvent, TrayHandle,
            TraySpec,
        };

        use super::*;

        struct RecordingOsShell {
            next_id: u64,
            created_trays: Vec<(u64, TraySpec)>,
            removed_trays: Vec<u64>,
            registered_hotkeys: Vec<(u64, GlobalHotkeySpec)>,
            unregistered_hotkeys: Vec<u64>,
            queued_events: VecDeque<OsShellEvent>,
        }

        impl RecordingOsShell {
            fn new() -> Self {
                Self {
                    next_id: 1,
                    created_trays: Vec::new(),
                    removed_trays: Vec::new(),
                    registered_hotkeys: Vec::new(),
                    unregistered_hotkeys: Vec::new(),
                    queued_events: VecDeque::new(),
                }
            }
        }

        impl OsShell for RecordingOsShell {
            fn create_tray(&mut self, spec: &TraySpec) -> Result<TrayHandle, FormaError> {
                let id = self.next_id;
                self.next_id += 1;
                self.created_trays.push((id, spec.clone()));
                Ok(TrayHandle::new(id, None))
            }

            fn remove_tray(&mut self, mut handle: TrayHandle) -> Result<(), FormaError> {
                self.removed_trays.push(handle.id());
                handle.mark_removed();
                Ok(())
            }

            fn register_global_hotkey(
                &mut self,
                spec: &GlobalHotkeySpec,
            ) -> Result<GlobalHotkeyHandle, FormaError> {
                spec.validate()?;
                let id = self.next_id;
                self.next_id += 1;
                self.registered_hotkeys.push((id, spec.clone()));
                Ok(GlobalHotkeyHandle::new(id, spec.shortcut.clone(), None))
            }

            fn unregister_global_hotkey(
                &mut self,
                mut handle: GlobalHotkeyHandle,
            ) -> Result<(), FormaError> {
                self.unregistered_hotkeys.push(handle.id());
                handle.mark_removed();
                Ok(())
            }

            fn drain_shell_events(&mut self) -> Vec<OsShellEvent> {
                self.queued_events.drain(..).collect()
            }
        }

        struct DeniedOsShell;
        impl OsShell for DeniedOsShell {}

        #[test]
        fn explicit_theme_blocks_os_theme_override() {
            let (mut app, _, _) = build_app(&CliArgs::default()).unwrap();
            app.set_theme(ThemeMode::Dark).unwrap();

            // Explicit theme blocks Light override while still propagating reduced_motion.
            let changed =
                apply_os_appearance_if_implicit(&mut app, true, false, false, Some(true)).unwrap();
            assert!(changed);
            assert_eq!(app.preview().addons().theme, ThemeMode::Dark);
            assert!(app.preview().addons().reduced_motion);
            assert!(app.preview().env().reduced_motion);

            // Implicit theme honors OS Light override and clears reduced_motion.
            let changed =
                apply_os_appearance_if_implicit(&mut app, false, false, false, Some(false))
                    .unwrap();
            assert!(changed);
            assert_eq!(app.preview().addons().theme, ThemeMode::Light);
            assert!(!app.preview().addons().reduced_motion);

            // Explicit theme also blocks HighContrast override.
            let changed =
                apply_os_appearance_if_implicit(&mut app, true, true, true, None).unwrap();
            assert!(!changed);
            assert_eq!(app.preview().addons().theme, ThemeMode::Light);

            // Implicit theme honors HighContrast override.
            let changed =
                apply_os_appearance_if_implicit(&mut app, false, true, true, None).unwrap();
            assert!(changed);
            assert_eq!(app.preview().addons().theme, ThemeMode::HighContrast);

            // GlassOpacityChanged propagates and rejects invalid values.
            app.set_glass_opacity(0.25).unwrap();
            assert!((app.preview().env().glass_opacity - 0.25).abs() <= f32::EPSILON);
            assert!(app.set_glass_opacity(1.5).is_err());
            assert!(app.set_glass_opacity(f32::NAN).is_err());

            #[cfg(any(target_os = "macos", target_os = "windows"))]
            {
                let mut os_hc = false;
                let mut os_rm = None;
                let mut appearance_changed = false;

                // Duplicate default/current opacity skips rebuild and returns Ok(false).
                let (mut fresh_app, _, _) = build_app(&CliArgs::default()).unwrap();
                assert!(
                    !apply_environment_signal(
                        &mut fresh_app,
                        forma_kernel::EnvironmentSignal::GlassOpacityChanged(0.6),
                        &mut os_hc,
                        &mut os_rm,
                        &mut appearance_changed,
                    )
                    .unwrap()
                );

                assert!(
                    !apply_environment_signal(
                        &mut app,
                        forma_kernel::EnvironmentSignal::GlassOpacityChanged(0.25),
                        &mut os_hc,
                        &mut os_rm,
                        &mut appearance_changed,
                    )
                    .unwrap()
                );
                assert!(
                    apply_environment_signal(
                        &mut app,
                        forma_kernel::EnvironmentSignal::GlassOpacityChanged(0.6),
                        &mut os_hc,
                        &mut os_rm,
                        &mut appearance_changed,
                    )
                    .unwrap()
                );
                assert!(
                    !apply_environment_signal(
                        &mut app,
                        forma_kernel::EnvironmentSignal::GlassOpacityChanged(0.6),
                        &mut os_hc,
                        &mut os_rm,
                        &mut appearance_changed,
                    )
                    .unwrap()
                );
                assert!(
                    !apply_environment_signal(
                        &mut app,
                        forma_kernel::EnvironmentSignal::GlassOpacityChanged(f32::NAN),
                        &mut os_hc,
                        &mut os_rm,
                        &mut appearance_changed,
                    )
                    .unwrap()
                );
                assert!(
                    !apply_environment_signal(
                        &mut app,
                        forma_kernel::EnvironmentSignal::GlassOpacityChanged(1.5),
                        &mut os_hc,
                        &mut os_rm,
                        &mut appearance_changed,
                    )
                    .unwrap()
                );
                assert!((app.preview().env().glass_opacity - 0.6).abs() <= f32::EPSILON);
            }
        }

        #[test]
        fn os_shell_lifecycle_registers_and_cleans_up() {
            let (mut app, _, _) = build_app(&CliArgs::default()).unwrap();
            let mut shell = RecordingOsShell::new();
            let mut explicit_theme = false;
            let mut tray_id = 0;
            let mut hotkey_id = 0;

            ShellHandles::run_with_cleanup(
                &mut shell,
                |s| s,
                |shell, handles| {
                    assert_eq!(shell.created_trays.len(), 1);
                    assert_eq!(shell.registered_hotkeys.len(), 1);
                    tray_id = shell.created_trays[0].0;
                    hotkey_id = shell.registered_hotkeys[0].0;

                    // Tray activation toggles command palette open.
                    shell
                        .queued_events
                        .push_back(OsShellEvent::TrayActivated { tray_id });
                    let (dirty, quit) = handles
                        .poll_and_route(shell, &mut app, &mut explicit_theme)
                        .unwrap();
                    assert!(dirty);
                    assert!(!quit);
                    assert!(app.command_palette_open());

                    // Global hotkey toggles command palette closed.
                    shell
                        .queued_events
                        .push_back(OsShellEvent::GlobalHotkeyTriggered { hotkey_id });
                    let (dirty, quit) = handles
                        .poll_and_route(shell, &mut app, &mut explicit_theme)
                        .unwrap();
                    assert!(dirty);
                    assert!(!quit);
                    assert!(!app.command_palette_open());

                    // Tray command-palette menu item toggles command palette open and back closed.
                    shell
                        .queued_events
                        .push_back(OsShellEvent::MenuItemTriggered {
                            tray_id,
                            item_id: TRAY_MENU_COMMAND_PALETTE,
                        });
                    let (dirty, quit) = handles
                        .poll_and_route(shell, &mut app, &mut explicit_theme)
                        .unwrap();
                    assert!(dirty);
                    assert!(!quit);
                    assert!(app.command_palette_open());
                    shell
                        .queued_events
                        .push_back(OsShellEvent::MenuItemTriggered {
                            tray_id,
                            item_id: TRAY_MENU_COMMAND_PALETTE,
                        });
                    let (dirty, quit) = handles
                        .poll_and_route(shell, &mut app, &mut explicit_theme)
                        .unwrap();
                    assert!(dirty);
                    assert!(!quit);
                    assert!(!app.command_palette_open());

                    // Deep link routes case selection safely and locks explicit_theme when theme= is set.
                    assert!(!explicit_theme);
                    shell.queued_events.push_back(OsShellEvent::DeepLinkOpened {
                        uri: "formaui://workbench/#case=ts-counter&theme=dark".to_owned(),
                    });
                    let (dirty, quit) = handles
                        .poll_and_route(shell, &mut app, &mut explicit_theme)
                        .unwrap();
                    assert!(dirty);
                    assert!(!quit);
                    assert!(explicit_theme);
                    assert!(app.router_hash().contains("ts-counter"));
                    assert_eq!(app.preview().addons().theme, ThemeMode::Dark);
                    // Subsequent OS appearance change must not overwrite deep-link-selected theme.
                    assert!(
                        !apply_os_appearance_if_implicit(
                            &mut app,
                            explicit_theme,
                            false,
                            false,
                            None
                        )
                        .unwrap()
                    );
                    assert_eq!(app.preview().addons().theme, ThemeMode::Dark);

                    // Percent-encoded `%74heme=light` key must also set `explicit_theme`.
                    let mut pct_explicit = false;
                    let (pct_dirty, pct_set_theme) = apply_deep_link(
                        &mut app,
                        "formaui://workbench/#case=ts-counter&%74heme=light",
                    )
                    .unwrap();
                    assert!(pct_dirty);
                    assert!(pct_set_theme);
                    pct_explicit |= pct_set_theme;
                    assert!(pct_explicit);
                    assert_eq!(app.preview().addons().theme, ThemeMode::Light);
                    // Restore dark for the subsequent invalid-URI assertions.
                    assert!(
                        apply_deep_link(
                            &mut app,
                            "formaui://workbench/#case=ts-counter&theme=dark"
                        )
                        .unwrap()
                        .0
                    );

                    // Invalid or disallowed deep links are rejected without mutating router state.
                    let hash_before = app.router_hash().to_owned();
                    for bad_uri in [
                        "javascript:alert(1)#case=button",
                        "no-scheme#case=button&theme=light",
                    ] {
                        shell.queued_events.push_back(OsShellEvent::DeepLinkOpened {
                            uri: bad_uri.to_owned(),
                        });
                        let (dirty, quit) = handles
                            .poll_and_route(shell, &mut app, &mut explicit_theme)
                            .unwrap();
                        assert!(!dirty);
                        assert!(!quit);
                        assert_eq!(app.router_hash(), hash_before);
                        assert_eq!(app.preview().addons().theme, ThemeMode::Dark);
                    }

                    // Quit menu item requests clean shutdown.
                    shell
                        .queued_events
                        .push_back(OsShellEvent::MenuItemTriggered {
                            tray_id,
                            item_id: TRAY_MENU_QUIT,
                        });
                    let (_, quit) = handles
                        .poll_and_route(shell, &mut app, &mut explicit_theme)
                        .unwrap();
                    assert!(quit);
                },
            );

            // Cleanup MUST explicitly remove tray and unregister hotkey.
            assert_eq!(shell.removed_trays, vec![tray_id]);
            assert_eq!(shell.unregistered_hotkeys, vec![hotkey_id]);

            // Unsupported shells returning CapabilityDenied degrade cleanly.
            let mut denied = DeniedOsShell;
            ShellHandles::run_with_cleanup(
                &mut denied,
                |s| s,
                |shell, handles| {
                    let (dirty, quit) = handles
                        .poll_and_route(shell, &mut app, &mut explicit_theme)
                        .unwrap();
                    assert!(!dirty);
                    assert!(!quit);
                },
            );
        }
    }
}

#[cfg(not(target_arch = "wasm32"))]
fn main() -> Result<(), forma_kernel::FormaError> {
    host::entry()
}

#[cfg(target_arch = "wasm32")]
fn main() {}
