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
        voronoi: false,
        apca: false,
        ax_tags: false,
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
        hash.contains("overlay=110111000"),
        "hash missing 9-bit overlay: {hash}"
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
    let mut alpha_diffs = 0usize;
    let mut non_edge_diffs = 0usize;
    for (i, (a, b)) in px1
        .rgba
        .as_chunks::<4>()
        .0
        .iter()
        .zip(px2.rgba.as_chunks::<4>().0.iter())
        .enumerate()
    {
        let d = (0..4).map(|c| a[c].abs_diff(b[c])).max().unwrap_or(0);
        if d > 0 {
            diff_pixels += 1;
            max_delta = max_delta.max(d);
            if a[3] != b[3] {
                alpha_diffs += 1;
            }
            let x = i as u32 % px1.width;
            let y = i as u32 / px1.width;
            let mut has_contrast_neighbor = false;
            for dy in -1i32..=1 {
                for dx in -1i32..=1 {
                    let nx = x as i32 + dx;
                    let ny = y as i32 + dy;
                    if nx >= 0 && ny >= 0 && nx < px1.width as i32 && ny < px1.height as i32 {
                        let ni = (ny as u32 * px1.width + nx as u32) as usize * 4;
                        let nd = (0..3)
                            .map(|c| px1.rgba[ni + c].abs_diff(a[c]))
                            .max()
                            .unwrap_or(0);
                        if nd >= 20 {
                            has_contrast_neighbor = true;
                        }
                    }
                }
            }
            if !has_contrast_neighbor {
                non_edge_diffs += 1;
            }
        }
    }
    // `glifo` 0.6.0's `render_outline_to_atlas` packs glyphs at history-dependent
    // `(atlas_slot.x, atlas_slot.y)` offsets in the 4096x4096 atlas page; `vello_common` 0.5.0
    // then flattens translated paths with `f32` precision, yielding deterministic ±1-LSB AA
    // rounding on glyph edges between `app1`'s warmed atlas (prior text_scale=1.0/En/Center
    // frames) and `app2`'s fresh atlas (verified 0 diffs with `atlas_cache(false)` or when
    // `app1` recreates its backend last). Measured: 584 edge-only pixels (0.25% of 360x640),
    // delta==1, 0 alpha diffs, 0 non-edge diffs.
    assert!(
        max_delta <= 1 && alpha_diffs == 0 && non_edge_diffs == 0 && diff_pixels <= 640,
        "restored frame diverged beyond 1-LSB glyph-edge AA rounding: diff_pixels={diff_pixels}, max_delta={max_delta}, alpha_diffs={alpha_diffs}, non_edge_diffs={non_edge_diffs}"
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
    assert_eq!(story_ids.len(), 31, "expected 31 catalog stories");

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
        mac.preview().theme().anatomy.button_order,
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
        win.preview().theme().anatomy.button_order,
        Platform::Windows.profile().anatomy.button_order
    );
    assert_eq!(
        win.preview().theme().focus_style.kind,
        FocusKind::DoubleRing
    );

    // HighContrast DLP binds ButtonOrder::PrimaryLeading, flipping Submit left of Cancel.
    win.set_theme(ThemeMode::HighContrast).expect("hc theme");
    assert_eq!(
        win.preview().theme().anatomy.button_order,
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
        let is_historical_snapshot = status == "historical-stage6c-snapshot";
        // ios/manifest.json records a descriptive Preview qualifier string.
        let is_preview = status == "Preview" || status.starts_with("Preview (");
        assert!(
            is_ga || is_historical_snapshot || is_preview,
            "unexpected status {status:?} in {}",
            manifest_path.display()
        );
        if let Some(superseded_by) = manifest.get("superseded_by") {
            let rel_path = superseded_by.as_str().unwrap_or_else(|| {
                panic!(
                    "superseded_by must be a string in {}",
                    manifest_path.display()
                )
            });
            assert!(
                !rel_path.trim().is_empty() && !Path::new(rel_path).is_absolute(),
                "invalid superseded_by {rel_path:?} in {}",
                manifest_path.display()
            );
            let target = Path::new(env!("CARGO_MANIFEST_DIR"))
                .join("..")
                .join("..")
                .join(rel_path);
            assert!(
                target.is_file(),
                "superseded_by target missing: {} (from {})",
                target.display(),
                manifest_path.display()
            );
        }
        let check_artifacts = is_ga || is_historical_snapshot;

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
                if check_artifacts {
                    let disk_meta = std::fs::metadata(&file_path).unwrap_or_else(|e| {
                        panic!("missing artifact {}: {e}", file_path.display())
                    });
                    assert!(
                        disk_meta.len() > 0,
                        "empty artifact {}",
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
        } else if check_artifacts {
            panic!("manifest {} missing files map", manifest_path.display());
        }

        let perf_path = dir.join(manifest["perf_file"].as_str().unwrap_or("perf-runs.json"));
        if check_artifacts && perf_path.exists() {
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

fn parse_ax_bits(raw: &str) -> u16 {
    raw.trim_start_matches("AxStates(")
        .trim_end_matches(')')
        .parse()
        .unwrap_or(0)
}

fn is_non_blank_frame(rgba: &[u8]) -> bool {
    let pixels = rgba.as_chunks::<4>().0;
    pixels
        .first()
        .is_some_and(|first| pixels.iter().any(|p| p != first))
}

const INTERACTIVE_AX_ROLES: &[&str] = &[
    "Button",
    "TextInput",
    "Switch",
    "Checkbox",
    "Radio",
    "Link",
    "Slider",
    "Tab",
    "ComboBox",
    "MenuItem",
];

fn assert_all_stories_mount_with_ax(platform: Platform, width: u32, height: u32) {
    let safe = SafeAreaInsets::for_platform(platform);
    let mut app = WorkbenchApp::new_for_platform(platform, width, height, safe)
        .unwrap_or_else(|e| panic!("init workbench for {platform:?}: {e}"));
    let ids: Vec<String> = app
        .catalog()
        .entries()
        .iter()
        .map(|e| e.id.clone())
        .collect();
    assert_eq!(ids.len(), 31, "expected 31 stories in catalog, got {ids:?}");

    for id in &ids {
        app.select_case(id)
            .unwrap_or_else(|e| panic!("failed to select `{id}` on {platform:?}: {e}"));
        let frame = app
            .render_frame()
            .unwrap_or_else(|e| panic!("failed to render `{id}` on {platform:?}: {e}"));
        assert_eq!(frame.width, width);
        assert_eq!(frame.height, height);
        assert!(
            is_non_blank_frame(&frame.rgba),
            "blank frame rendered for `{id}` on {platform:?}"
        );
        let ax = app.preview().ax_snapshot_json();
        for node in ax["nodes"].as_array().expect("ax nodes array") {
            let role = node["role"].as_str().unwrap_or("");
            if INTERACTIVE_AX_ROLES.contains(&role) {
                let name = node["name"].as_str().unwrap_or("");
                assert!(
                    !name.trim().is_empty(),
                    "empty interactive AX name on `{id}` ({platform:?}) role={role}"
                );
            }
        }
    }
}

#[test]
fn wave8c_all_20_stories_mount_desktop_and_mobile_with_valid_ax() {
    assert_all_stories_mount_with_ax(Platform::MacOS, 1120, 700);
    assert_all_stories_mount_with_ax(Platform::Ios, 402, 874);
}

#[test]
fn wave8b_formfield_ax_bits_and_datatable_virtual_multiselect() {
    use forma_kernel::AxStates;

    let mut app = WorkbenchApp::new(1120, 700).expect("init workbench");

    // 1. FormField REQUIRED & INVALID bits on ecommerce-checkout-form
    app.select_case("ecommerce-checkout-form")
        .expect("select checkout");
    let valid_ax = app.preview().ax_snapshot_json();
    let valid_field = valid_ax["nodes"]
        .as_array()
        .expect("nodes")
        .iter()
        .find(|n| n["name"] == "Billing Email" && n["role"] == "Generic")
        .expect("Billing Email FormField");
    let valid_bits = parse_ax_bits(valid_field["states"].as_str().unwrap_or(""));
    assert_ne!(valid_bits & AxStates::REQUIRED.bits(), 0);
    assert_eq!(valid_bits & AxStates::INVALID.bits(), 0);

    app.set_knob("invalid_email", KnobValue::Bool(true))
        .expect("flip invalid_email");
    let invalid_ax = app.preview().ax_snapshot_json();
    let invalid_field = invalid_ax["nodes"]
        .as_array()
        .expect("nodes")
        .iter()
        .find(|n| n["name"] == "Billing Email" && n["role"] == "Generic")
        .expect("Billing Email FormField");
    let invalid_bits = parse_ax_bits(invalid_field["states"].as_str().unwrap_or(""));
    assert_ne!(invalid_bits & AxStates::REQUIRED.bits(), 0);
    assert_ne!(invalid_bits & AxStates::INVALID.bits(), 0);

    // 2. Virtualized multi-select DataTable on enterprise-bi-dashboard
    app.select_case("enterprise-bi-dashboard")
        .expect("select bi dashboard");
    let bi_ax = app.preview().ax_snapshot_json();
    let nodes = bi_ax["nodes"].as_array().expect("nodes");
    let grid = nodes
        .iter()
        .find(|n| n["role"] == "Grid")
        .expect("DataTable Grid");
    let grid_bits = parse_ax_bits(grid["states"].as_str().unwrap_or(""));
    assert_ne!(grid_bits & AxStates::MULTISELECTABLE.bits(), 0);
    let rendered_rows = nodes.iter().filter(|n| n["role"] == "ListItem").count();
    assert!(
        rendered_rows > 0 && rendered_rows < 20,
        "expected virtualized row slice, got {rendered_rows}"
    );
    let checked_boxes = nodes
        .iter()
        .filter(|n| {
            n["role"] == "Checkbox"
                && (parse_ax_bits(n["states"].as_str().unwrap_or("")) & AxStates::CHECKED.bits())
                    != 0
        })
        .count();
    assert!(checked_boxes >= 1, "expected pre-selected table rows");

    // 3. Toggle EmptyState & Skeleton modes cleanly
    app.set_knob(
        "view_mode",
        KnobValue::Enum {
            index: 1,
            options: vec!["Table".into(), "Empty".into(), "Skeleton".into()],
        },
    )
    .expect("empty mode");
    let empty_ax = app.preview().ax_snapshot_json();
    assert!(
        empty_ax["nodes"]
            .to_string()
            .contains("No matching records")
    );

    // 4. Overlays & Toasts live toggles
    app.select_case("overlays-and-toasts")
        .expect("select overlays");
    app.set_knob("show_drawer", KnobValue::Bool(true))
        .expect("open drawer");
    app.set_knob("show_sheet", KnobValue::Bool(true))
        .expect("open sheet");
    let ov_ax = app.preview().ax_snapshot_json();
    let ov_nodes = ov_ax["nodes"].as_array().expect("nodes");
    assert!(ov_nodes.iter().any(|n| n["role"] == "Tooltip"));
    assert!(ov_nodes.iter().any(|n| n["role"] == "Status"));
    let modal_dialogs = ov_nodes
        .iter()
        .filter(|n| {
            n["role"] == "Dialog"
                && (parse_ax_bits(n["states"].as_str().unwrap_or("")) & AxStates::MODAL.bits()) != 0
        })
        .count();
    assert!(
        modal_dialogs >= 2,
        "expected Drawer & BottomSheet modal dialogs"
    );
}

#[test]
fn hitl_approval_card_blocks_agent_allows_human() {
    use std::cell::RefCell;
    use std::rc::Rc;

    use forma_kernel::{ActionIntent, EventType, FormaError, InputSource, ReactiveGraph, RiskTier};
    use forma_layout::{Point, Size};
    use forma_runtime::{EngineInput, FrameEngine, HitlLedger};
    use forma_rust_dsl::View;
    use forma_rust_dsl::mount::{bind, mount, sync_semantics};
    use forma_workbench::kits::HitlApprovalCard;

    let mut ledger = HitlLedger::new();
    let req_id = ledger.request_approval("apply_schema_migration").unwrap();
    let card = HitlApprovalCard::new(
        req_id,
        "apply_schema_migration",
        RiskTier::Destructive,
        "Applies irreversible token schema migration.",
    )
    .diff_preview("- rgb(22, 163, 74)\n+ ColorRole::Success");

    let mut engine = FrameEngine::new(Size {
        width: 720.0,
        height: 480.0,
    });
    let graph = ReactiveGraph::new();
    let _owner = graph.owner();
    let mounted = mount(&mut engine, None, &View::from(card.clone())).unwrap();
    sync_semantics(&mut engine, &mounted.semantics).unwrap();

    let approve_ref = mounted
        .actions
        .iter()
        .find(|a| a.name == card.approve_action)
        .expect("approve action mounted");
    assert_eq!(
        engine.action_intent(approve_ref.node),
        Some(ActionIntent::Destructive)
    );
    assert!(card.arm_shield(&mut engine, &mounted));
    assert!(engine.is_protected(approve_ref.node));

    let fires = Rc::new(RefCell::new(0u32));
    let sink = Rc::clone(&fires);
    bind(&mut engine, approve_ref, move || {
        *sink.borrow_mut() += 1;
    })
    .unwrap();

    engine.tick(&graph, mounted.root).unwrap();
    let rect = engine.world_rect(approve_ref.node).expect("approve rect");
    let cx = rect.x + rect.width * 0.5;
    let cy = rect.y + rect.height * 0.5;

    let agent_down = EngineInput {
        event_type: EventType::PointerDown,
        source: InputSource::Agent,
        at: Point { x: cx, y: cy },
        delta: 0.0,
        key: None,
        shift: false,
    };
    let agent_up = EngineInput {
        event_type: EventType::PointerUp,
        ..agent_down
    };
    let agent_err = engine
        .tick_with_inputs(&graph, mounted.root, &[agent_down, agent_up])
        .unwrap_err();
    assert!(
        matches!(agent_err, FormaError::SyntheticInputBlocked { node } if node == approve_ref.node),
        "expected SyntheticInputBlocked on approve button, got {agent_err:?}"
    );
    assert_eq!(*fires.borrow(), 0, "Agent synthetic click must be blocked");
    let err = card.confirm(&mut ledger, InputSource::Agent).unwrap_err();
    assert!(matches!(err, FormaError::HitlApprovalRequired { .. }));
    assert_eq!(ledger.pending_len(), 1);

    let human_down = EngineInput {
        event_type: EventType::PointerDown,
        source: InputSource::Human,
        at: Point { x: cx, y: cy },
        delta: 0.0,
        key: None,
        shift: false,
    };
    let human_up = EngineInput {
        event_type: EventType::PointerUp,
        ..human_down
    };
    engine
        .tick_with_inputs(&graph, mounted.root, &[human_down, human_up])
        .unwrap();
    assert_eq!(*fires.borrow(), 1, "Human click must pass HITL shield");
    let proof = card.confirm(&mut ledger, InputSource::Human).unwrap();
    ledger.redeem(&proof).unwrap();
    assert!(ledger.redeem(&proof).is_err(), "proof must be one-time");
}

#[test]
fn wave8c_ide_kanban_markdown_and_agent_stories_are_interactive() {
    use forma_kernel::AxStates;

    let mut app = WorkbenchApp::new(1120, 700).expect("init workbench");

    // 1. AI Agent Workspace exposes HITL card, tool call, thinking, citations.
    app.select_case("ai-agent-workspace")
        .expect("select ai-agent-workspace");
    let agent_ax = app.preview().ax_snapshot_json().to_string();
    assert!(agent_ax.contains("HITL Approval"));
    assert!(agent_ax.contains("apply_schema_migration"));
    assert!(agent_ax.contains("forma_arch_lint"));

    // 2. IDE DevTools Studio toggles CommandPalette modal dialog.
    app.select_case("ide-devtools-studio")
        .expect("select ide-devtools-studio");
    app.set_knob("show_palette", KnobValue::Bool(true))
        .expect("open command palette");
    let ide_ax = app.preview().ax_snapshot_json();
    let ide_nodes = ide_ax["nodes"].as_array().expect("ide nodes");
    assert!(ide_nodes.iter().any(|n| n["role"] == "Status"));
    assert!(ide_nodes.iter().any(|n| n["role"] == "MenuItem"));
    assert!(ide_nodes.iter().any(|n| {
        n["role"] == "Dialog"
            && (parse_ax_bits(n["states"].as_str().unwrap_or("")) & AxStates::MODAL.bits()) != 0
    }));

    // 3. Kanban Project Board live move updates columns.
    app.select_case("kanban-project-board")
        .expect("select kanban-project-board");
    let (mx, my) = app
        .preview()
        .action_center("kb:move:right:0:0")
        .expect("kanban move button");
    app.click_preview(mx, my).expect("click move right");
    assert_eq!(app.preview().knobs().number_or("moved_tasks", 0.0), 1.0);

    // 4. Markdown Collab Doc toggles inline editor & renders CalendarView grid.
    app.select_case("markdown-collab-doc")
        .expect("select markdown-collab-doc");
    let doc_ax = app.preview().ax_snapshot_json();
    let doc_nodes = doc_ax["nodes"].as_array().expect("doc nodes");
    assert!(doc_nodes.iter().any(|n| n["role"] == "Heading"));
    assert!(doc_nodes.iter().any(|n| n["role"] == "Alert"));
    assert!(doc_nodes.iter().any(|n| n["role"] == "Grid"));
    app.set_knob("editing_title", KnobValue::Bool(true))
        .expect("enter edit mode");
    let edit_ax = app.preview().ax_snapshot_json();
    assert!(
        edit_ax["nodes"]
            .as_array()
            .expect("edit nodes")
            .iter()
            .any(|n| n["role"] == "TextInput")
    );
}

#[test]
fn wave8d_all_25_stories_mount_non_blank_desktop_and_mobile_with_ax_names() {
    {
        let app = WorkbenchApp::new(1120, 700).expect("init workbench");
        assert_eq!(app.catalog().entries().len(), 31, "expected 31 stories");
        let rust_count = app
            .catalog()
            .entries()
            .iter()
            .filter(|e| e.frontend == forma_workbench::FrontendKind::Rust)
            .count();
        let ts_count = app
            .catalog()
            .entries()
            .iter()
            .filter(|e| e.frontend == forma_workbench::FrontendKind::TypeScript)
            .count();
        assert_eq!(rust_count, 28, "expected 28 Rust stories");
        assert_eq!(ts_count, 3, "expected 3 Forma-TS stories");
    }

    assert_all_stories_mount_with_ax(Platform::MacOS, 1120, 700);
    assert_all_stories_mount_with_ax(Platform::Ios, 402, 874);

    // Spot-check Wave 8D interactive semantics & knobs.
    let mut app = WorkbenchApp::new(1120, 700).expect("init desktop");
    app.select_case("iot-scada-telemetry").expect("iot story");
    app.set_knob(
        "log_level",
        KnobValue::Enum {
            index: 3,
            options: vec!["TRACE".into(), "INFO".into(), "WARN".into(), "ERROR".into()],
        },
    )
    .expect("filter ERROR logs");
    let iot_ax = app.preview().ax_snapshot_json().to_string();
    assert!(iot_ax.contains("ALM-402"));
    assert!(iot_ax.contains(">= ERROR"));
    assert!(iot_ax.contains("pressure spike"));
}

#[test]
fn inspector_flags_roundtrip_legacy_and_v2_overlays() {
    let legacy4 = InspectorFlags::decode("1010");
    assert!(legacy4.bounds);
    assert!(!legacy4.hit_rects);
    assert!(legacy4.focus_order);
    assert!(!legacy4.ax_roles);
    assert!(!legacy4.grid);
    assert!(!legacy4.safe_area);
    assert!(!legacy4.voronoi);
    assert!(!legacy4.apca);
    assert!(!legacy4.ax_tags);

    let legacy6 = InspectorFlags::decode("101011");
    assert!(legacy6.bounds && !legacy6.hit_rects && legacy6.focus_order && !legacy6.ax_roles);
    assert!(legacy6.grid && legacy6.safe_area);
    assert!(!legacy6.voronoi && !legacy6.apca && !legacy6.ax_tags);

    let full = InspectorFlags::decode("111111111");
    assert!(full.bounds && full.hit_rects && full.focus_order && full.ax_roles);
    assert!(full.grid && full.safe_area);
    assert!(full.voronoi && full.apca && full.ax_tags);
    assert_eq!(full.encode(), "111111111");
    assert_eq!(InspectorFlags::decode(&full.encode()), full);
}

#[test]
fn catalog_derives_core_widget_stories_from_component_meta() {
    use forma_rust_dsl::widgets::CORE_WIDGET_META;
    use forma_workbench::DefaultCatalog;

    let catalog = DefaultCatalog::new();
    for meta in CORE_WIDGET_META {
        let entry = catalog
            .find(meta.id)
            .unwrap_or_else(|| panic!("missing catalog story for CORE_WIDGET_META `{}`", meta.id));
        assert_eq!(
            entry.source_snippet, meta.snippet,
            "source_snippet mismatch for `{}`",
            meta.id
        );
        for prop in meta.props {
            assert!(
                entry.knobs.iter().any(|k| k.name == prop.name),
                "story `{}` missing knob `{}` from CORE_WIDGET_META",
                meta.id,
                prop.name
            );
        }
    }
}

#[test]
fn export_llms_cache_writes_api_and_per_component_skills() {
    use forma_rust_dsl::widgets::CORE_WIDGET_META;
    use forma_workbench::export_llms_cache;

    let temp_dir =
        std::env::temp_dir().join(format!("forma-workbench-llms-test-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&temp_dir);

    let count = export_llms_cache(&temp_dir).expect("export_llms_cache");
    assert_eq!(count, CORE_WIDGET_META.len());
    assert_eq!(count, 7);

    let api_md = std::fs::read_to_string(temp_dir.join("llms-api.md")).expect("read llms-api.md");
    for meta in CORE_WIDGET_META {
        assert!(
            api_md.contains(meta.id),
            "llms-api.md missing component id `{}`",
            meta.id
        );
        let role_str = format!("{:?}", meta.role);
        assert!(
            api_md.contains(&role_str),
            "llms-api.md missing role `{role_str}` for `{}`",
            meta.id
        );
        let skill_path = temp_dir.join("components").join(meta.id).join("SKILL.md");
        let skill_md = std::fs::read_to_string(&skill_path)
            .unwrap_or_else(|e| panic!("missing {}: {e}", skill_path.display()));
        assert!(
            skill_md.contains(meta.snippet),
            "SKILL.md for `{}` missing snippet",
            meta.id
        );
    }

    let _ = std::fs::remove_dir_all(&temp_dir);
}

#[cfg(not(target_arch = "wasm32"))]
#[test]
fn ei_overlays_paint_non_mutating_copy() {
    let mut app = WorkbenchApp::new(WORKBENCH_WIDTH, WORKBENCH_HEIGHT).expect("init workbench");
    app.select_case("buttons-variants")
        .expect("select buttons-variants");
    let baseline_raw = app.preview().raw_pixel_buffer().rgba.clone();
    let baseline_display = app.preview().pixel_buffer().rgba.clone();
    assert_eq!(baseline_raw, baseline_display);

    app.set_overlay(InspectorFlags {
        voronoi: true,
        apca: true,
        ax_tags: true,
        focus_order: true,
        ..InspectorFlags::default()
    })
    .expect("enable EI overlays");

    assert_eq!(
        app.preview().raw_pixel_buffer().rgba,
        baseline_raw,
        "EI overlays must never mutate the underlying scene frame"
    );
    assert_ne!(
        app.preview().pixel_buffer().rgba,
        baseline_display,
        "EI overlays must render visibly onto the readback PixelBuffer copy"
    );
}

#[cfg(not(target_arch = "wasm32"))]
#[test]
fn attach_tab_rejects_non_loopback_endpoints() {
    let mut app = WorkbenchApp::new(WORKBENCH_WIDTH, WORKBENCH_HEIGHT).expect("init workbench");
    app.set_inspector_tab(4).expect("open Attach tab");
    for ok_ep in [
        "127.0.0.1:7777",
        "[::1]:7777",
        "localhost:8080",
        "tcp://127.0.0.1:9000",
    ] {
        app.set_attach_endpoint(ok_ep)
            .unwrap_or_else(|e| panic!("expected loopback `{ok_ep}` to be allowed: {e}"));
    }
    for bad_ep in [
        "0.0.0.0:7777",
        "192.168.1.10:7777",
        "example.com:7777",
        "http://127.0.0.1:9001/mcp",
        "https://127.0.0.1:7777",
        "tcp://127.0.0.1:9000/mcp",
        "127.0.0.1:9000?foo=bar",
        "user@127.0.0.1:7777",
        "127.0.0.1:0",
    ] {
        let err = app
            .set_attach_endpoint(bad_ep)
            .expect_err(&format!("expected `{bad_ep}` to be rejected"));
        assert!(
            matches!(err, forma_kernel::FormaError::CapabilityDenied { .. }),
            "expected CapabilityDenied for `{bad_ep}`, got {err:?}"
        );
    }
}

#[cfg(not(target_arch = "wasm32"))]
#[test]
fn attach_snapshot_enforces_bounded_line_and_protocol_envelope() {
    use std::io::{BufRead, BufReader, Write};
    use std::net::TcpListener;
    use std::thread;

    let run_mock = |reply: Vec<u8>| -> (String, Result<String, forma_kernel::FormaError>) {
        let listener = TcpListener::bind("127.0.0.1:0").expect("bind loopback");
        let addr = listener.local_addr().expect("local addr");
        let handle = thread::spawn(move || {
            let (mut stream, _) = listener.accept().expect("accept");
            let mut req_line = String::new();
            let _ = BufReader::new(&stream).read_line(&mut req_line);
            let _ = stream.write_all(&reply);
            let _ = stream.flush();
            req_line
        });
        let mut app = WorkbenchApp::new(WORKBENCH_WIDTH, WORKBENCH_HEIGHT).expect("init workbench");
        app.set_attach_endpoint(&addr.to_string())
            .expect("set loopback");
        let res = app.attach_snapshot();
        let req = handle.join().expect("mock thread");
        (req, res)
    };

    // Valid MCP JSON-RPC 2.0 reply; verify request envelope uses `tools/call` + `forma/inspect_tree`.
    let (req, ok_res) = run_mock(
        b"{\"jsonrpc\":\"2.0\",\"id\":1,\"result\":{\"content\":[{\"type\":\"text\",\"text\":\"ok\"}],\"isError\":false}}\n"
            .to_vec(),
    );
    let req_json: serde_json::Value = serde_json::from_str(req.trim()).expect("valid request json");
    assert_eq!(req_json["jsonrpc"], "2.0");
    assert_eq!(req_json["id"], 1);
    assert_eq!(req_json["method"], "tools/call");
    assert_eq!(req_json["params"]["name"], forma_ax::TOOL_INSPECT_TREE);
    assert_eq!(req_json["params"]["arguments"], serde_json::json!({}));
    assert!(
        ok_res.is_ok(),
        "expected valid envelope to succeed: {ok_res:?}"
    );

    // Oversized reply exceeding MAX_BODY_BYTES must fail cleanly.
    let oversized = vec![b'a'; forma_ax::http::MAX_BODY_BYTES + 16];
    let (_, big_res) = run_mock(oversized);
    let big_err = big_res.expect_err("expected oversized reply to fail");
    assert!(
        big_err.to_string().contains("byte limit"),
        "expected byte limit error, got {big_err}"
    );

    // Invalid envelopes: wrong jsonrpc version, wrong id, error object, missing result, malformed JSON.
    for bad_reply in [
        &b"{\"jsonrpc\":\"1.0\",\"id\":1,\"result\":{}}\n"[..],
        &b"{\"jsonrpc\":\"2.0\",\"id\":99,\"result\":{}}\n"[..],
        &b"{\"jsonrpc\":\"2.0\",\"id\":1,\"error\":{\"code\":-32000,\"message\":\"denied\"}}\n"[..],
        &b"{\"jsonrpc\":\"2.0\",\"id\":1}\n"[..],
        &b"not-json\n"[..],
    ] {
        let (_, res) = run_mock(bad_reply.to_vec());
        assert!(
            res.is_err(),
            "expected bad reply {:?} to be rejected",
            String::from_utf8_lossy(bad_reply)
        );
    }
}

#[test]
fn mobile_shell_preserves_full_ime_keyboard_inset_without_clamping() {
    let app = WorkbenchApp::new_for_platform(
        Platform::Android,
        360,
        740,
        SafeAreaInsets {
            top: 80.0,
            right: 8.0,
            bottom: 300.0,
            left: 12.0,
        },
    )
    .expect("mobile workbench");
    let ax = app.export_ax_json();
    let nodes = ax["shell"]["nodes"].as_array().expect("shell nodes");
    let bottom_nav = nodes
        .iter()
        .find(|n| n["name"] == "Mobile Bottom Navigation")
        .expect("Mobile Bottom Navigation");
    let rect = bottom_nav["rect"].as_array().expect("nav rect array");
    let nav_x = rect[0].as_f64().expect("nav x");
    let nav_y = rect[1].as_f64().expect("nav y");
    let nav_w = rect[2].as_f64().expect("nav w");
    let nav_h = rect[3].as_f64().expect("nav h");
    assert!(
        nav_x >= 11.0,
        "bottom nav x={nav_x} must honor left inset 12"
    );
    // Must stay above full 300dp keyboard inset (not clamped to 48dp!).
    assert!(
        nav_y + nav_h <= 740.0 - 300.0 + 1.0,
        "bottom nav overflowed keyboard inset: y={nav_y} h={nav_h} limit=440"
    );
    assert!(
        (nav_w - (360.0 - 12.0 - 8.0)).abs() <= 1.0,
        "bottom nav width {nav_w} must match inset width 340"
    );

    // No dummy Safe Area Top / Bottom spacer nodes.
    assert!(!nodes.iter().any(|n| n["name"] == "Safe Area Top"));
    assert!(!nodes.iter().any(|n| n["name"] == "Safe Area Bottom"));
}

#[test]
fn tablet_shell_respects_live_safe_area_and_fold_hinge() {
    let mut app =
        WorkbenchApp::new_for_platform(Platform::Android, 800, 800, SafeAreaInsets::zero())
            .expect("tablet workbench");
    app.set_fold_posture(forma_kernel::FoldPosture {
        is_foldable: true,
        state: forma_kernel::FoldState::HalfOpened,
        hinge_rect: Some(forma_kernel::Rect {
            x: 390.0,
            y: 0.0,
            width: 20.0,
            height: 800.0,
        }),
    })
    .expect("set fold posture");
    let ax = app.export_ax_json();
    let nodes = ax["shell"]["nodes"].as_array().expect("shell nodes");
    let top_bar = nodes
        .iter()
        .find(|n| n["name"] == "Workbench Tablet Bar")
        .expect("Workbench Tablet Bar");
    let top_rect = top_bar["rect"].as_array().expect("top bar rect array");
    let top_x = top_rect[0].as_f64().expect("top bar x");
    let top_w = top_rect[2].as_f64().expect("top bar width");
    assert!(
        top_x + top_w <= 390.0 + 1.0,
        "tablet top bar x={top_x} width={top_w} overflowed 390dp vertical hinge pane"
    );
    // Every semantic panel inside the inset root must remain strictly inside the 390dp pane.
    let mut checked_sidebar_or_stage = 0usize;
    for n in nodes {
        let name = n["name"].as_str().unwrap_or("");
        if matches!(
            name,
            "Workbench Tablet Bar" | "Catalog Sidebar" | "Preview Stage" | "Inspector Panel"
        ) && let Some(r) = n["rect"].as_array()
        {
            let x = r[0].as_f64().unwrap_or(0.0);
            let w = r[2].as_f64().unwrap_or(0.0);
            assert!(
                x + w <= 390.0 + 1.0,
                "node {name} overflowed hinge pane: x={x} w={w}"
            );
            checked_sidebar_or_stage += 1;
        }
    }
    assert!(checked_sidebar_or_stage >= 1);
}

#[test]
fn workbench_router_tracks_history_back_and_rejects_control_chars() {
    let mut app = WorkbenchApp::new(WORKBENCH_WIDTH, WORKBENCH_HEIGHT).expect("init workbench");
    let initial_hash = app.router_hash();
    assert_eq!(app.router().depth(), 1);
    assert_eq!(app.router().current_route(), initial_hash);

    app.select_case("selection-controls")
        .expect("select selection-controls");
    assert_eq!(app.router().depth(), 2);
    assert!(app.router_hash().contains("case=selection-controls"));

    app.set_theme(ThemeMode::Dark).expect("set dark theme");
    assert_eq!(app.router().depth(), 2, "theme update must replace top");
    assert!(app.router_hash().contains("theme=dark"));
    assert_eq!(app.router().current_route(), app.router_hash());

    let before_invalid = app.router_hash();
    let err = app.navigate_hash("#case=x\0y");
    assert!(err.is_err(), "control char hash must be rejected");
    assert_eq!(app.router_hash(), before_invalid);
    assert_eq!(app.router().depth(), 2);

    assert!(app.navigate_back().expect("navigate back"));
    assert_eq!(app.router().depth(), 1);
    assert_eq!(app.router_hash(), initial_hash);
    assert_eq!(app.router().current_route(), initial_hash);

    assert!(!app.navigate_back().expect("second back at root"));
    assert_eq!(app.router().depth(), 1);

    // Reject unknown story without mutating the router stack or active hash.
    let unknown_err = app.navigate_hash("#case=does-not-exist-story");
    assert!(unknown_err.is_err());
    assert_eq!(app.router().depth(), 1);
    assert_eq!(app.router_hash(), initial_hash);
}

#[test]
fn workbench_dispatch_shell_frame_inputs_scrolls_once_without_double_dispatch() {
    use forma_kernel::{EventType, InputSource, Modifiers, ScrollDelta, ScrollPhase};
    use forma_runtime::{ExtendedEngineInput, Point};

    let mut app = WorkbenchApp::new(WORKBENCH_WIDTH, WORKBENCH_HEIGHT).expect("init workbench");
    app.select_case("collection-view-10k")
        .expect("select collection-view-10k");
    let _ = app.render_frame().expect("render baseline");

    let ax = app.export_ax_json();
    let stage = ax["shell"]["nodes"]
        .as_array()
        .expect("shell nodes")
        .iter()
        .find(|n| {
            n["name"]
                .as_str()
                .is_some_and(|name| name.starts_with("Preview Frame "))
        })
        .expect("Preview Frame");
    let rect = stage["rect"].as_array().expect("stage rect");
    let stage_center = Point {
        x: (rect[0].as_f64().expect("x") + rect[2].as_f64().expect("w") * 0.5) as f32,
        y: (rect[1].as_f64().expect("y") + rect[3].as_f64().expect("h") * 0.5) as f32,
    };

    // 1. Unconsumed ExtendedEngineInput::Scroll inside Preview Stage forwards exactly 1x dy.
    assert_eq!(app.preview().knobs().number_or("scroll_px", 0.0), 0.0);
    app.dispatch_shell_frame_inputs(
        &[],
        &[ExtendedEngineInput::Scroll {
            at: stage_center,
            delta: ScrollDelta {
                dx: 12.0,
                dy: 80.0,
                phase: ScrollPhase::Update,
            },
            modifiers: Modifiers::default(),
            source: InputSource::Human,
        }],
    )
    .expect("dispatch unified preview scroll");
    assert!(
        (app.preview().knobs().number_or("scroll_px", 0.0) - 80.0).abs() <= f64::EPSILON,
        "expected preview scroll_px == 80.0 (1x delta, neither 0x nor 2x), got {}",
        app.preview().knobs().number_or("scroll_px", 0.0)
    );

    // 2. Legacy EventType::Wheel via dispatch_shell_inputs also scrolls exactly 1x (no double-scroll).
    app.dispatch_shell_inputs(&[forma_runtime::EngineInput {
        event_type: EventType::Wheel,
        source: InputSource::Human,
        at: stage_center,
        delta: 40.0,
        key: None,
        shift: false,
    }])
    .expect("dispatch legacy preview wheel");
    assert!(
        (app.preview().knobs().number_or("scroll_px", 0.0) - 120.0).abs() <= f64::EPSILON,
        "expected preview scroll_px == 120.0 (80 + 40), got {}",
        app.preview().knobs().number_or("scroll_px", 0.0)
    );

    // 3. Dispatching ExtendedEngineInput::Scroll outside preview (no sync_shell) runs exactly 1 tick.
    let before_frame = app.shell_last_frame().expect("shell frame before");
    let before_hash = app.router_hash();
    let before_depth = app.router().depth();
    app.dispatch_shell_frame_inputs(
        &[],
        &[ExtendedEngineInput::Scroll {
            at: Point { x: 100.0, y: 240.0 },
            delta: ScrollDelta {
                dx: 12.0,
                dy: 60.0,
                phase: ScrollPhase::Update,
            },
            modifiers: Modifiers::default(),
            source: InputSource::Human,
        }],
    )
    .expect("dispatch shell scroll");
    assert_eq!(
        app.shell_last_frame(),
        Some(before_frame + 1),
        "unified drain dispatch must run exactly one P0-P7 shell tick"
    );
    assert_eq!(app.router_hash(), before_hash);
    assert_eq!(app.router().depth(), before_depth);
}
