//! Acceptance tests for `SPEC-04-AC5` through `SPEC-04-AC8` (`examples/forma-workbench`).
#![allow(clippy::unwrap_used, clippy::expect_used)]

use std::path::Path;

use forma_design::{Platform, SafeAreaInsets};
use forma_render::encode_png;
use forma_workbench::{
    AlignmentOption, BrandMode, DevicePreset, InspectorFlags, KnobValue, LocaleOption, ThemeMode,
    UseCaseCatalog, WORKBENCH_HEIGHT, WORKBENCH_WIDTH, WorkbenchApp,
};

#[test]
fn workbench_is_self_hosted_zero_html_shell() {
    let manifest_dir = Path::new(env!("CARGO_MANIFEST_DIR"));
    let src_dir = manifest_dir.join("src");
    let mut rs_count = 0usize;
    for entry in std::fs::read_dir(&src_dir).expect("read src dir") {
        let path = entry.expect("dir entry").path();
        let ext = path.extension().and_then(|s| s.to_str()).unwrap_or("");
        assert!(
            !matches!(ext, "html" | "htm" | "css" | "js" | "mjs" | "ts"),
            "workbench shell must be 100% self-hosted Rust, found {}",
            path.display()
        );
        if ext == "rs" {
            rs_count += 1;
            let body = std::fs::read_to_string(&path).expect("read source");
            assert!(
                !body.contains("<html") && !body.contains("<!DOCTYPE"),
                "embedded HTML forbidden in {}",
                path.display()
            );
        }
    }
    assert!(rs_count >= 6, "expected modular Rust workbench sources");

    let mut app = WorkbenchApp::new(WORKBENCH_WIDTH, WORKBENCH_HEIGHT).expect("init workbench");
    assert!(
        app.catalog().entries().len() >= 8,
        "catalog must expose 8+ stories"
    );
    let before = app.render_frame().expect("render initial shell");
    let before_ax = app.export_ax_json();
    let shell_nodes = before_ax["shell"]["node_count"].as_u64().unwrap_or(0);
    assert!(
        shell_nodes >= 10,
        "self-hosted shell must expose rich semantic tree, got {shell_nodes}"
    );

    // Interactive actions inside the live preview update state, AX, and rendered pixels.
    app.select_case("selection-controls")
        .expect("select selection-controls");
    app.set_knob("checked", KnobValue::Bool(false))
        .expect("flip checked knob");
    app.click_preview(120.0, 120.0).expect("click preview");
    let after = app.render_frame().expect("render updated shell");
    let after_ax = app.export_ax_json();
    assert_ne!(before.rgba, after.rgba, "shell frame must repaint live");
    assert_ne!(before_ax["preview"], after_ax["preview"]);
    assert!(app.preview().interactive_clicks() >= 1);
}

#[test]
fn workbench_knobs_and_addons_live_update() {
    let mut app = WorkbenchApp::new(WORKBENCH_WIDTH, WORKBENCH_HEIGHT).expect("init workbench");
    app.select_case("selection-controls")
        .expect("select selection-controls");
    let initial_id = app.preview().instance_id();

    let base_px = app.preview().pixel_buffer().rgba.clone();
    let base_ax = app.preview().ax_snapshot_json();

    // 1. BrandStrategy: NativeFirst -> BrandAdaptive -> CustomStyle
    app.set_brand(BrandMode::BrandAdaptive)
        .expect("brand adaptive");
    assert_eq!(app.preview().instance_id(), initial_id);
    let brand_px = app.preview().pixel_buffer().rgba.clone();
    assert_ne!(
        base_px, brand_px,
        "BrandAdaptive must update preview pixels"
    );

    app.set_brand(BrandMode::DtcgJson).expect("dtcg json brand");
    assert_eq!(app.preview().instance_id(), initial_id);
    let dtcg_px = app.preview().pixel_buffer().rgba.clone();
    assert_ne!(
        brand_px, dtcg_px,
        "DtcgJson must parse embedded W3C DTCG JSON and update preview pixels"
    );

    app.set_brand(BrandMode::CustomStyle).expect("custom style");
    assert_eq!(app.preview().instance_id(), initial_id);
    let custom_px = app.preview().pixel_buffer().rgba.clone();
    assert_ne!(dtcg_px, custom_px, "CustomStyle must update preview pixels");
    assert_ne!(base_ax, app.preview().ax_snapshot_json());

    // 2. ThemeMode: Light -> Dark -> HighContrast
    app.set_theme(ThemeMode::Dark).expect("dark theme");
    assert_eq!(app.preview().instance_id(), initial_id);
    let dark_px = app.preview().pixel_buffer().rgba.clone();
    assert_ne!(custom_px, dark_px, "Dark theme must update preview pixels");

    app.set_theme(ThemeMode::HighContrast)
        .expect("high contrast");
    assert_eq!(app.preview().instance_id(), initial_id);
    let hc_px = app.preview().pixel_buffer().rgba.clone();
    assert_ne!(dark_px, hc_px, "HighContrast must update preview pixels");

    // 3. TextScale 300%
    app.set_theme(ThemeMode::Light).expect("reset light");
    app.set_brand(BrandMode::NativeFirst).expect("reset native");
    let scale_1x_px = app.preview().pixel_buffer().rgba.clone();
    let scale_1x_ax = app.preview().ax_snapshot_json();
    app.set_text_scale(3.0).expect("text scale 300%");
    assert_eq!(app.preview().instance_id(), initial_id);
    assert_ne!(
        scale_1x_px,
        app.preview().pixel_buffer().rgba,
        "TextScale 300% must update preview pixels"
    );
    assert_ne!(
        scale_1x_ax,
        app.preview().ax_snapshot_json(),
        "TextScale 300% must update preview AX"
    );

    // 4. Locale RTL must NOT overwrite platform DLP!
    app.set_platform(Platform::Windows).expect("set windows");
    app.set_locale(LocaleOption::Ar).expect("set arabic RTL");
    assert_eq!(app.preview().instance_id(), initial_id);
    assert_eq!(
        app.preview().addons().platform,
        Platform::Windows,
        "switching locale must never overwrite platform DLP"
    );
    assert!(app.preview().addons().locale.is_rtl());
    assert_eq!(app.preview().ax_snapshot_json()["rtl"], true);
}

#[test]
fn workbench_loads_both_rust_and_ts_cases() {
    let mut app = WorkbenchApp::new(WORKBENCH_WIDTH, WORKBENCH_HEIGHT).expect("init workbench");
    let initial_id = app.preview().instance_id();

    // Load and interact with Forma-Rust story.
    app.select_case("buttons-variants").expect("rust story");
    assert_eq!(app.preview().instance_id(), initial_id);
    let rust_before_ax = app.preview().ax_snapshot_json();
    let rust_before_px = app.preview().pixel_buffer().rgba.clone();
    app.click_preview(100.0, 90.0).expect("click rust story");
    assert_ne!(rust_before_ax, app.preview().ax_snapshot_json());
    assert_ne!(rust_before_px, app.preview().pixel_buffer().rgba);

    // Load and interact with Forma-TS story.
    app.select_case("ts-counter").expect("ts counter story");
    assert_eq!(app.preview().instance_id(), initial_id);
    let ts_before_ax = app.preview().ax_snapshot_json();
    assert_eq!(ts_before_ax["frontend"], "TS");
    #[cfg(feature = "ts")]
    {
        let ts_before_px = app.preview().pixel_buffer().rgba.clone();
        app.click_preview(120.0, 140.0).expect("click ts counter");
        let ts_after_ax = app.preview().ax_snapshot_json();
        let ts_after_px = app.preview().pixel_buffer().rgba.clone();
        assert_ne!(ts_before_ax, ts_after_ax, "TS click must update AX");
        assert_ne!(ts_before_px, ts_after_px, "TS click must repaint pixels");
        assert!(app.preview().interactive_clicks() >= 1);
        assert!(app.preview().ts_clicks() >= 1);
    }
    #[cfg(not(feature = "ts"))]
    {
        app.click_preview(120.0, 140.0)
            .expect("click ts counter placeholder");
        assert_eq!(app.preview().ts_clicks(), 0);
        assert!(
            ts_before_ax["nodes"].to_string().contains("disabled"),
            "placeholder AX must explain TS feature is disabled"
        );
    }
}

#[test]
fn router_state_roundtrip_reproduces_view() {
    let mut app1 = WorkbenchApp::new(WORKBENCH_WIDTH, WORKBENCH_HEIGHT).expect("init app1");
    app1.select_case("selection-controls")
        .expect("select story");
    app1.set_platform(Platform::LinuxGnome)
        .expect("set platform");
    app1.set_theme(ThemeMode::Dark).expect("set theme");
    app1.set_brand(BrandMode::DtcgJson).expect("set dtcg brand");
    app1.set_device(DevicePreset::Compact).expect("set device");
    app1.set_text_scale(1.5).expect("set scale");
    app1.set_locale(LocaleOption::Ar).expect("set locale");
    app1.set_alignment(AlignmentOption::TopLeft)
        .expect("set alignment");
    app1.set_overlay(InspectorFlags {
        bounds: true,
        hit_rects: true,
        focus_order: false,
        ax_roles: true,
        grid: true,
        safe_area: true,
    })
    .expect("set overlay");
    app1.set_knob("checked", KnobValue::Bool(false))
        .expect("set knob");

    let hash = app1.router_hash();
    assert!(
        hash.contains("brand=dtcg"),
        "hash missing brand=dtcg: {hash}"
    );
    assert!(
        hash.contains("align=top-left"),
        "hash missing align: {hash}"
    );
    assert!(
        hash.contains("overlay=110111"),
        "hash missing 6-bit overlay: {hash}"
    );
    // Backwards compatibility: legacy 4-bit overlay decodes grid=false, safe_area=false.
    let legacy = InspectorFlags::decode("1010");
    assert!(legacy.bounds && !legacy.hit_rects && legacy.focus_order && !legacy.ax_roles);
    assert!(!legacy.grid && !legacy.safe_area);
    let mut ax1 = app1.preview().ax_snapshot_json();
    let png1 = encode_png(app1.preview().pixel_buffer()).expect("encode png1");

    // Restore into a completely fresh WorkbenchApp from serialized router hash.
    let app2 =
        WorkbenchApp::from_router_hash(&hash, WORKBENCH_WIDTH, WORKBENCH_HEIGHT).expect("restore");
    let mut ax2 = app2.preview().ax_snapshot_json();
    let png2 = encode_png(app2.preview().pixel_buffer()).expect("encode png2");

    // Compare semantic AX trees ignoring monotonic instance_id.
    ax1["instance_id"] = serde_json::Value::Null;
    ax2["instance_id"] = serde_json::Value::Null;
    assert_eq!(ax1, ax2, "restored AX snapshot must match original");
    let px1 = app1.preview().pixel_buffer();
    let px2 = app2.preview().pixel_buffer();
    assert_eq!(
        (px1.width, px1.height),
        (px2.width, px2.height),
        "restored frame dimensions must match"
    );
    let mut diff_pixels = 0usize;
    let mut max_delta = 0u8;
    for (a, b) in px1
        .rgba
        .as_chunks::<4>()
        .0
        .iter()
        .zip(px2.rgba.as_chunks::<4>().0.iter())
    {
        let d = (0..4).map(|c| a[c].abs_diff(b[c])).max().unwrap_or(0);
        if d > 0 {
            diff_pixels += 1;
            max_delta = max_delta.max(d);
        }
    }
    assert!(
        max_delta <= 1 && diff_pixels <= 8,
        "restored frame diverged beyond 1-LSB AA rounding: diff_pixels={diff_pixels}, max_delta={max_delta}"
    );
    let _ = (png1, png2);
    assert_eq!(app2.router_hash(), hash, "router hash roundtrip must match");
}

#[test]
fn all_twelve_stories_render_across_desktop_tablet_and_mobile() {
    let viewports = [
        (Platform::MacOS, 1120, 700),
        (Platform::Windows, 980, 640),
        (Platform::LinuxGnome, 800, 640),
        (Platform::Ios, 402, 874),
        (Platform::HarmonyMobile, 540, 1096),
    ];
    let story_ids: Vec<String> = WorkbenchApp::new(WORKBENCH_WIDTH, WORKBENCH_HEIGHT)
        .expect("init")
        .catalog()
        .entries()
        .iter()
        .map(|e| e.id.clone())
        .collect();
    assert_eq!(story_ids.len(), 12, "expected 12 catalog stories");

    for (platform, w, h) in viewports {
        let mut app =
            WorkbenchApp::new_for_platform(platform, w, h, SafeAreaInsets::for_platform(platform))
                .expect("init viewport app");
        let initial_id = app.preview().instance_id();
        for id in &story_ids {
            app.select_case(id).expect("select story");
            assert_eq!(
                app.preview().instance_id(),
                initial_id,
                "instance_id must remain stable on {w}x{h} for {id}"
            );
            let frame = app.render_frame().expect("render frame");
            assert_eq!((frame.width, frame.height), (w, h));
            let non_zero = frame.rgba.as_chunks::<4>().0.iter().any(|px| px[3] > 0);
            assert!(non_zero, "blank frame for {id} at {w}x{h}");
        }
    }
}

#[test]
fn real_shell_clicks_drive_theme_brand_stories_knobs_palette_and_mobile_tabs() {
    let mut app = WorkbenchApp::new(WORKBENCH_WIDTH, WORKBENCH_HEIGHT).expect("init desktop");
    let initial_id = app.preview().instance_id();

    // Theme cycle: Light -> Dark -> HighContrast
    let (tx, ty) = app.action_center("wb:theme").expect("wb:theme rect");
    app.click_shell(tx, ty).expect("click theme dark");
    assert_eq!(app.preview().addons().theme, ThemeMode::Dark);
    let (tx, ty) = app.action_center("wb:theme").expect("wb:theme rect 2");
    app.click_shell(tx, ty).expect("click theme hc");
    assert_eq!(app.preview().addons().theme, ThemeMode::HighContrast);
    assert_eq!(app.preview().instance_id(), initial_id);

    // Brand cycle: NativeFirst -> BrandAdaptive -> DtcgJson -> CustomStyle
    let (bx, by) = app.action_center("wb:brand").expect("wb:brand rect");
    app.click_shell(bx, by).expect("brand adaptive");
    assert_eq!(app.preview().addons().brand, BrandMode::BrandAdaptive);
    let before_dtcg = app.preview().pixel_buffer().rgba.clone();
    let (bx, by) = app.action_center("wb:brand").expect("wb:brand rect 2");
    app.click_shell(bx, by).expect("brand dtcg");
    assert_eq!(app.preview().addons().brand, BrandMode::DtcgJson);
    assert_ne!(before_dtcg, app.preview().pixel_buffer().rgba);
    let (bx, by) = app.action_center("wb:brand").expect("wb:brand rect 3");
    app.click_shell(bx, by).expect("brand custom");
    assert_eq!(app.preview().addons().brand, BrandMode::CustomStyle);
    assert_eq!(app.preview().instance_id(), initial_id);

    // Story switch via Catalog TreeView action
    let (cx, cy) = app
        .action_center("case:data-table-sortable")
        .expect("case:data-table-sortable rect");
    app.click_shell(cx, cy).expect("select data table");
    assert_eq!(app.preview().active_case().id, "data-table-sortable");
    assert_eq!(app.preview().instance_id(), initial_id);

    // Toggle compact knob live
    let (kx, ky) = app
        .action_center("knob:bool:compact")
        .expect("knob:bool:compact rect");
    app.click_shell(kx, ky).expect("toggle compact");
    assert!(app.preview().knobs().bool_or("compact", false));
    assert_eq!(app.preview().instance_id(), initial_id);

    // Click DataTable column header directly inside PreviewViewport to sort
    let (hx, hy) = app
        .preview()
        .action_center("table:sort:3")
        .expect("Latency header");
    app.click_preview(hx, hy).expect("click sort header");
    assert_eq!(app.preview().knobs().enum_index_or("sort_col", 0), 3);
    assert!(app.preview().knobs().bool_or("sort_asc", false));
    let (hx, hy) = app
        .preview()
        .action_center("table:sort:3")
        .expect("Latency header 2");
    app.click_preview(hx, hy).expect("toggle sort desc");
    assert!(!app.preview().knobs().bool_or("sort_asc", true));

    // Switch inspector tab to Addons
    let (ix, iy) = app.action_center("tab:1").expect("tab:1 rect");
    app.click_shell(ix, iy).expect("click Addons tab");
    assert!(app.action_center("wb:overlay:grid").is_some());

    // Slider knob mutation on feedback-and-progress
    app.select_case("feedback-and-progress")
        .expect("select feedback");
    let (tx0, ty0) = app.action_center("tab:0").expect("tab:0 rect");
    app.click_shell(tx0, ty0).expect("click Knobs tab");
    let prev_prog = app.preview().knobs().number_or("progress", 0.0);
    let (sx, sy) = app
        .action_center("knob:slider:progress:inc")
        .expect("progress inc rect");
    app.click_shell(sx, sy).expect("inc progress");
    assert!(app.preview().knobs().number_or("progress", 0.0) > prev_prog);
    assert_eq!(app.preview().instance_id(), initial_id);

    // Command Palette open & close
    let (px, py) = app.action_center("wb:palette").expect("wb:palette rect");
    app.click_shell(px, py).expect("open palette");
    assert!(app.command_palette_open());
    let (clx, cly) = app
        .action_center("wb:palette:close")
        .expect("wb:palette:close rect");
    app.click_shell(clx, cly).expect("close palette");
    assert!(!app.command_palette_open());

    // Mobile 4-tab flow
    let mut mob = WorkbenchApp::new_for_platform(
        Platform::Ios,
        402,
        874,
        SafeAreaInsets::for_platform(Platform::Ios),
    )
    .expect("init mobile");
    assert_eq!(mob.mobile_tab(), 0);
    let (m1x, m1y) = mob.action_center("mobile:1").expect("mobile:1");
    mob.click_shell(m1x, m1y).expect("open Catalog tab");
    assert_eq!(mob.mobile_tab(), 1);
    let (stx, sty) = mob
        .action_center("case:ergonomic-form-card")
        .expect("case:ergonomic-form-card");
    mob.click_shell(stx, sty).expect("tap story");
    assert_eq!(mob.preview().active_case().id, "ergonomic-form-card");
    assert_eq!(mob.mobile_tab(), 0, "tapping story must return to Preview");
    let (m2x, m2y) = mob.action_center("mobile:2").expect("mobile:2");
    mob.click_shell(m2x, m2y).expect("open Knobs tab");
    assert_eq!(mob.mobile_tab(), 2);
    let (m3x, m3y) = mob.action_center("mobile:3").expect("mobile:3");
    mob.click_shell(m3x, m3y).expect("open Addons tab");
    assert_eq!(mob.mobile_tab(), 3);
}

#[test]
fn ergonomic_form_card_obeys_platform_button_order() {
    use forma_design::dlp::{ButtonOrder, FocusKind};

    let mut mac =
        WorkbenchApp::new_for_platform(Platform::MacOS, 1120, 700, SafeAreaInsets::zero())
            .expect("mac");
    mac.select_case("ergonomic-form-card").expect("mac story");
    assert_eq!(
        mac.preview().resolved_brand().anatomy.button_order,
        ButtonOrder::PrimaryTrailing
    );
    let (mac_submit_x, _) = mac
        .preview()
        .action_center("form:submit")
        .expect("mac submit");
    let (mac_cancel_x, _) = mac
        .preview()
        .action_center("form:cancel")
        .expect("mac cancel");
    assert!(
        mac_submit_x > mac_cancel_x,
        "macOS PrimaryTrailing must place Submit right of Cancel ({mac_submit_x} vs {mac_cancel_x})"
    );

    let mut win =
        WorkbenchApp::new_for_platform(Platform::Windows, 1120, 700, SafeAreaInsets::zero())
            .expect("win");
    win.select_case("ergonomic-form-card").expect("win story");
    assert_eq!(
        win.preview().resolved_brand().anatomy.button_order,
        Platform::Windows.profile().anatomy.button_order
    );
    assert_eq!(
        win.preview().resolved_brand().focus_style.kind,
        FocusKind::DoubleRing
    );

    // HighContrast DLP binds ButtonOrder::PrimaryLeading, flipping Submit left of Cancel.
    win.set_theme(ThemeMode::HighContrast).expect("hc theme");
    assert_eq!(
        win.preview().resolved_brand().anatomy.button_order,
        ButtonOrder::PrimaryLeading
    );
    let (hc_submit_x, _) = win
        .preview()
        .action_center("form:submit")
        .expect("hc submit");
    let (hc_cancel_x, _) = win
        .preview()
        .action_center("form:cancel")
        .expect("hc cancel");
    assert!(
        hc_submit_x < hc_cancel_x,
        "PrimaryLeading DLP (HighContrast) must place Submit left of Cancel ({hc_submit_x} vs {hc_cancel_x})"
    );
}

#[test]
fn adaptive_design_gallery_exposes_wcag_and_dtcg_summary() {
    let mut app = WorkbenchApp::new(WORKBENCH_WIDTH, WORKBENCH_HEIGHT).expect("init");
    app.select_case("adaptive-design-gallery")
        .expect("select gallery");
    app.set_brand(BrandMode::DtcgJson).expect("dtcg brand");
    let ax = app.preview().ax_snapshot_json().to_string();
    assert!(
        ax.contains("dlp-sunset-dtcg"),
        "expected DTCG pack ID in AX: {ax}"
    );
    assert!(
        ax.contains("AAA") || ax.contains("AA"),
        "expected WCAG grade badge in AX: {ax}"
    );
}

#[test]
fn evidence_manifest_zero_placeholders() {
    const PLATFORMS: [&str; 8] = [
        "macos",
        "linux",
        "windows",
        "android",
        "ios",
        "web",
        "harmonyos-mobile",
        "harmonyos-pc",
    ];
    const PLACEHOLDER: &str = "<待填>";

    let evidence_root = Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("..")
        .join("..")
        .join("docs")
        .join("acceptance")
        .join("evidence");

    let mut expected_commit: Option<String> = None;

    for platform in PLATFORMS {
        let dir = evidence_root.join(platform);
        let manifest_path = dir.join("manifest.json");
        let raw = std::fs::read_to_string(&manifest_path)
            .unwrap_or_else(|e| panic!("missing manifest {}: {e}", manifest_path.display()));
        assert!(
            !raw.contains(PLACEHOLDER),
            "placeholder found in {}",
            manifest_path.display()
        );

        let manifest: serde_json::Value = serde_json::from_str(&raw)
            .unwrap_or_else(|e| panic!("invalid JSON in {}: {e}", manifest_path.display()));

        let commit = manifest["commit"]
            .as_str()
            .unwrap_or_else(|| panic!("missing commit in {}", manifest_path.display()));
        assert!(
            !commit.trim().is_empty(),
            "empty commit in {}",
            manifest_path.display()
        );
        match &expected_commit {
            Some(prev) => assert_eq!(
                commit,
                prev,
                "commit mismatch in {}",
                manifest_path.display()
            ),
            None => expected_commit = Some(commit.to_string()),
        }

        let status = manifest["status"]
            .as_str()
            .unwrap_or_else(|| panic!("missing status in {}", manifest_path.display()));
        let is_ga = status == "GA";
        // ios/manifest.json records a descriptive Preview qualifier string.
        let is_preview = status == "Preview" || status.starts_with("Preview (");
        assert!(
            is_ga || is_preview,
            "unexpected status {status:?} in {}",
            manifest_path.display()
        );

        if let Some(files) = manifest["files"].as_object() {
            for (name, meta) in files {
                let file_path = dir.join(name);
                if name.ends_with(".json") {
                    let body = std::fs::read_to_string(&file_path)
                        .unwrap_or_else(|e| panic!("missing JSON {}: {e}", file_path.display()));
                    assert!(
                        !body.contains(PLACEHOLDER),
                        "placeholder found in {}",
                        file_path.display()
                    );
                    let _: serde_json::Value = serde_json::from_str(&body)
                        .unwrap_or_else(|e| panic!("invalid JSON in {}: {e}", file_path.display()));
                }
                if is_ga {
                    let disk_meta = std::fs::metadata(&file_path).unwrap_or_else(|e| {
                        panic!("missing GA artifact {}: {e}", file_path.display())
                    });
                    assert!(
                        disk_meta.len() > 0,
                        "empty GA artifact {}",
                        file_path.display()
                    );
                    if let Some(expected_bytes) = meta["bytes"].as_u64() {
                        assert_eq!(
                            disk_meta.len(),
                            expected_bytes,
                            "byte count mismatch for {}",
                            file_path.display()
                        );
                    }
                }
            }
        } else if is_ga {
            panic!("GA manifest {} missing files map", manifest_path.display());
        }

        let perf_path = dir.join(manifest["perf_file"].as_str().unwrap_or("perf-runs.json"));
        if is_ga && perf_path.exists() {
            let perf_raw = std::fs::read_to_string(&perf_path)
                .unwrap_or_else(|e| panic!("read {}: {e}", perf_path.display()));
            assert!(
                !perf_raw.contains(PLACEHOLDER),
                "placeholder found in {}",
                perf_path.display()
            );
            let perf: serde_json::Value = serde_json::from_str(&perf_raw)
                .unwrap_or_else(|e| panic!("invalid JSON in {}: {e}", perf_path.display()));
            let runs = perf["runs"]
                .as_array()
                .unwrap_or_else(|| panic!("missing runs array in {}", perf_path.display()));
            assert!(
                runs.len() >= 5,
                "expected >=5 perf runs in {}, got {}",
                perf_path.display(),
                runs.len()
            );
            for key in ["p50_ms", "p95_ms", "p99_ms"] {
                let val = perf[key]
                    .as_f64()
                    .unwrap_or_else(|| panic!("missing {key} in {}", perf_path.display()));
                assert!(
                    val.is_finite() && val >= 0.0,
                    "invalid {key}={val} in {}",
                    perf_path.display()
                );
            }
        }
    }
}
