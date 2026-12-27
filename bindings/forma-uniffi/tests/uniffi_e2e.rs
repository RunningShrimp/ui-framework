//! End-to-end Rust tests for `forma-uniffi` (`ADR-019`).

#![allow(clippy::unwrap_used, clippy::expect_used)]

use std::sync::Arc;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::thread;

use forma_runtime::{
    ColorSpec, CommandNodeId, LayoutDirection, NodeKind, NodePropPatch, UiCommand, encode_batch,
};
use forma_uniffi::{
    FfiAlign, FfiColor, FfiDisplay, FfiEdgeInsets, FfiFlexDirection, FfiFlexWrap, FfiJustify,
    FfiLayoutStyle, FfiOverflow, FfiPlatform, FfiPointerPhase, FfiThemeMode, FfiViewNode,
    FfiViewNodeKind, ForeignTextMeasurer, FormaLayoutEngine, FormaSession, contrast_ratio,
    forma_uniffi_version, safe_area_insets,
};

struct CountingMeasurer {
    calls: Arc<AtomicUsize>,
}

impl ForeignTextMeasurer for CountingMeasurer {
    fn measure_text(
        &self,
        text: String,
        font_size: f32,
        max_width: Option<f32>,
    ) -> forma_uniffi::FfiSize {
        self.calls.fetch_add(1, Ordering::Relaxed);
        let natural_w = (text.chars().count() as f32) * font_size * 0.5;
        let line_h = font_size * 1.4;
        match max_width {
            Some(mw) if natural_w > mw && mw > 0.0 => {
                let lines = (natural_w / mw).ceil();
                forma_uniffi::FfiSize {
                    width: mw,
                    height: lines * line_h,
                }
            }
            _ => forma_uniffi::FfiSize {
                width: natural_w,
                height: line_h,
            },
        }
    }
}

fn default_style() -> FfiLayoutStyle {
    FfiLayoutStyle {
        display: FfiDisplay::Flex,
        flex_direction: FfiFlexDirection::Column,
        flex_wrap: FfiFlexWrap::NoWrap,
        justify_content: FfiJustify::Start,
        align_items: FfiAlign::Stretch,
        overflow: FfiOverflow::Visible,
        width: None,
        height: None,
        min_width: None,
        min_height: None,
        max_width: None,
        max_height: None,
        padding: FfiEdgeInsets::default(),
        margin: FfiEdgeInsets::default(),
        gap: 0.0,
        flex_grow: 0.0,
        flex_shrink: 1.0,
    }
}

fn sample_view_tree() -> FfiViewNode {
    FfiViewNode {
        kind: FfiViewNodeKind::View,
        key: Some("root".into()),
        text: None,
        role: Some("generic".into()),
        accessible_name: String::new(),
        action_name: None,
        style: FfiLayoutStyle {
            width: Some(400.0),
            height: Some(300.0),
            padding: FfiEdgeInsets {
                top: 16.0,
                right: 16.0,
                bottom: 16.0,
                left: 16.0,
            },
            gap: 12.0,
            ..default_style()
        },
        background: Some(FfiColor {
            r: 245,
            g: 247,
            b: 250,
            a: 255,
        }),
        foreground: None,
        disabled: false,
        checked: false,
        selected: false,
        children: vec![
            FfiViewNode {
                kind: FfiViewNodeKind::Text,
                key: Some("title".into()),
                text: Some("FormaUI UniFFI".into()),
                role: Some("heading".into()),
                accessible_name: String::new(),
                action_name: None,
                style: default_style(),
                background: None,
                foreground: Some(FfiColor {
                    r: 17,
                    g: 24,
                    b: 39,
                    a: 255,
                }),
                disabled: false,
                checked: false,
                selected: false,
                children: Vec::new(),
            },
            FfiViewNode {
                kind: FfiViewNodeKind::Button,
                key: Some("submit-btn".into()),
                text: Some("Submit".into()),
                role: Some("button".into()),
                accessible_name: "Submit".into(),
                action_name: Some("submit".into()),
                style: default_style(),
                background: Some(FfiColor {
                    r: 37,
                    g: 99,
                    b: 235,
                    a: 255,
                }),
                foreground: Some(FfiColor {
                    r: 255,
                    g: 255,
                    b: 255,
                    a: 255,
                }),
                disabled: false,
                checked: false,
                selected: false,
                children: Vec::new(),
            },
            FfiViewNode {
                kind: FfiViewNodeKind::Checkbox,
                key: Some("agree".into()),
                text: Some("Accept".into()),
                role: None,
                accessible_name: "Accept".into(),
                action_name: None,
                style: default_style(),
                background: None,
                foreground: None,
                disabled: false,
                checked: true,
                selected: false,
                children: Vec::new(),
            },
        ],
    }
}

#[test]
fn top_level_helpers_report_version_contrast_and_safe_area() {
    let ver = forma_uniffi_version();
    assert!(ver.contains("+fuic-v1"), "unexpected version: {ver}");

    let black = FfiColor {
        r: 0,
        g: 0,
        b: 0,
        a: 255,
    };
    let white = FfiColor {
        r: 255,
        g: 255,
        b: 255,
        a: 255,
    };
    let ratio = contrast_ratio(black, white);
    assert!(ratio >= 20.9, "expected ~21:1 contrast, got {ratio}");

    let ios = safe_area_insets(FfiPlatform::Ios);
    assert_eq!(ios.top, 54.0);
    assert_eq!(ios.bottom, 34.0);
    let mac = safe_area_insets(FfiPlatform::MacOs);
    assert_eq!(mac.top, 0.0);
    assert_eq!(mac.bottom, 0.0);
}

#[test]
fn layout_engine_supports_flexbox_grid_foreign_measurer_and_removal() {
    let engine = FormaLayoutEngine::new();
    let calls = Arc::new(AtomicUsize::new(0));
    engine
        .set_text_measurer(Some(Arc::new(CountingMeasurer {
            calls: Arc::clone(&calls),
        })))
        .unwrap();

    let root = engine
        .create_node(FfiLayoutStyle {
            width: Some(300.0),
            height: Some(200.0),
            padding: FfiEdgeInsets {
                top: 10.0,
                right: 10.0,
                bottom: 10.0,
                left: 10.0,
            },
            gap: 8.0,
            ..default_style()
        })
        .unwrap();
    let text_leaf = engine
        .create_text_leaf("Hello UniFFI".into(), 16.0, default_style())
        .unwrap();
    let grid = engine
        .create_node(FfiLayoutStyle {
            display: FfiDisplay::Grid,
            height: Some(60.0),
            ..default_style()
        })
        .unwrap();
    let grid_child = engine
        .create_node(FfiLayoutStyle {
            height: Some(40.0),
            ..default_style()
        })
        .unwrap();

    engine.insert_child(root, text_leaf, None).unwrap();
    engine.insert_child(root, grid, None).unwrap();
    engine.insert_child(grid, grid_child, None).unwrap();
    assert_eq!(engine.node_count().unwrap(), 4);

    let all = engine.compute_all_layouts(root, 300.0, 200.0).unwrap();
    assert_eq!(all.len(), 4);
    assert!(calls.load(Ordering::Relaxed) >= 1);

    let leaf_layout = all.iter().find(|n| n.node_id == text_leaf).unwrap();
    assert!((leaf_layout.world_rect.x - 10.0).abs() < 0.01);
    assert!((leaf_layout.world_rect.y - 10.0).abs() < 0.01);
    assert!(leaf_layout.rect.height > 20.0);

    let grid_child_layout = all.iter().find(|n| n.node_id == grid_child).unwrap();
    assert!(grid_child_layout.world_rect.y > leaf_layout.world_rect.y);

    let removed = engine.remove_subtree(grid).unwrap();
    assert_eq!(removed, 2);
    assert_eq!(engine.node_count().unwrap(), 2);

    engine
        .set_text(text_leaf, "Updated text leaf".into(), 20.0)
        .unwrap();
    engine.compute_layout(root, 300.0, 200.0).unwrap();
    let updated_box = engine.get_layout(text_leaf).unwrap();
    assert!(updated_box.rect.height >= 28.0);
}

#[test]
fn layout_engine_measures_with_builtin_parley_text() {
    let engine = FormaLayoutEngine::new_with_builtin_text();
    let root = engine
        .create_node(FfiLayoutStyle {
            width: Some(320.0),
            height: Some(120.0),
            ..default_style()
        })
        .unwrap();
    let leaf = engine
        .create_text_leaf("FormaUI Parley Layout".into(), 16.0, default_style())
        .unwrap();
    engine.insert_child(root, leaf, None).unwrap();

    let layouts = engine.compute_all_layouts(root, 320.0, 120.0).unwrap();
    let leaf_layout = layouts.iter().find(|n| n.node_id == leaf).unwrap();
    assert!(leaf_layout.rect.width > 50.0);
    assert!(leaf_layout.rect.height > 10.0);
}

#[test]
fn session_mount_click_dtcg_png_ax_and_multithreaded_access() {
    let session = Arc::new(FormaSession::new(400, 300, FfiPlatform::MacOs).unwrap());

    session.set_theme(FfiThemeMode::Dark).unwrap();
    let dark_tokens = session.resolve_tokens().unwrap();
    assert_eq!(dark_tokens.background.a, 255);

    let dtcg = r##"{
        "id": "dlp-uniffi-custom",
        "name": "UniFFI Custom",
        "color": {
            "background": { "$type": "color", "$value": "#101820" },
            "surface":    { "$type": "color", "$value": "#1C2833" },
            "elevated":   { "$type": "color", "$value": "#273746" },
            "text":       { "$type": "color", "$value": "#F4F6F7" },
            "text_muted": { "$type": "color", "$value": "#AEB6BF" },
            "accent":     { "$type": "color", "$value": "#00A8E8" },
            "on_accent":  { "$type": "color", "$value": "#FFFFFF" },
            "danger":     { "$type": "color", "$value": "#E74C3C" },
            "border":     { "$type": "color", "$value": "#34495E" },
            "focus_ring": { "$type": "color", "$value": "#00A8E8" }
        },
        "dark": {
            "accent": { "$type": "color", "$value": "#00A8E8" }
        }
    }"##;
    let pack_id = session.load_dtcg_theme_json(dtcg.into()).unwrap();
    assert_eq!(pack_id, "dlp-uniffi-custom");
    let custom_tokens = session.resolve_tokens().unwrap();
    assert_eq!(custom_tokens.accent.r, 0x00);
    assert_eq!(custom_tokens.accent.g, 0xA8);
    assert_eq!(custom_tokens.accent.b, 0xE8);

    let root_id = session.mount_view_tree(sample_view_tree()).unwrap();
    let report0 = session.tick().unwrap();
    assert_eq!(report0.frame_index, 0);
    assert!(report0.layout_passes >= 1);

    let center = session
        .action_center("submit".into())
        .unwrap()
        .expect("submit action center");
    let hit = session.hit_test(center.x, center.y).unwrap();
    assert!(hit.is_some());
    assert!(session.node_world_rect(root_id).unwrap().is_some());

    session
        .dispatch_pointer(FfiPointerPhase::Down, center.x, center.y)
        .unwrap();
    session
        .dispatch_pointer(FfiPointerPhase::Up, center.x, center.y)
        .unwrap();
    let report1 = session.tick().unwrap();
    assert_eq!(report1.fired_actions, vec!["submit".to_owned()]);

    let scrolled = session.scroll_by(10.0, 10.0, 24.0).unwrap();
    assert!(!scrolled);

    let rgba = session.render_rgba().unwrap();
    assert_eq!(rgba.width, 400);
    assert_eq!(rgba.height, 300);
    assert_eq!(rgba.rgba.len(), 400 * 300 * 4);

    let png = session.render_png().unwrap();
    assert!(png.len() > 8);
    assert_eq!(&png[..8], b"\x89PNG\r\n\x1a\n");

    let ax_json = session.export_ax_tree_json().unwrap();
    assert!(
        ax_json.contains("\"Submit\""),
        "AX JSON missing Submit: {ax_json}"
    );

    // Exercise Send + Sync across threads.
    let s1 = Arc::clone(&session);
    let s2 = Arc::clone(&session);
    let t1 = thread::spawn(move || s1.resolve_tokens().unwrap());
    let t2 = thread::spawn(move || s2.export_ax_tree_json().unwrap());
    assert_eq!(t1.join().unwrap().accent.b, 0xE8);
    assert!(t2.join().unwrap().contains("nodes"));
}

#[test]
fn session_applies_fuic_v1_binary_command_batch() {
    let session = FormaSession::new(320, 240, FfiPlatform::LinuxGnome).unwrap();
    let cmds = vec![
        UiCommand::CreateNode {
            id: CommandNodeId(1),
            kind: NodeKind::View,
            key: Some("fuic-root".into()),
        },
        UiCommand::UpdateProps {
            id: CommandNodeId(1),
            patch: NodePropPatch {
                width: Some(Some(320.0)),
                height: Some(Some(240.0)),
                direction: Some(LayoutDirection::Column),
                background: Some(Some(ColorSpec::Literal([20, 30, 40, 255]))),
                ..NodePropPatch::default()
            },
        },
        UiCommand::Commit {
            root: CommandNodeId(1),
        },
    ];
    let bytes = encode_batch(&cmds);
    let _root_id = session.apply_command_batch(bytes).unwrap();
    let report = session.tick().unwrap();
    assert_eq!(report.frame_index, 0);
    assert!(report.layout_passes >= 1);
    let rgba = session.render_rgba().unwrap();
    assert_eq!(rgba.rgba[0], 20);
    assert_eq!(rgba.rgba[1], 30);
    assert_eq!(rgba.rgba[2], 40);
    assert_eq!(rgba.rgba[3], 255);
}

#[test]
fn resolved_tokens_expose_success_warning_and_info() {
    let session = FormaSession::new(320, 240, FfiPlatform::MacOs).unwrap();
    let tokens = session.resolve_tokens().unwrap();
    assert_eq!(tokens.success.a, 255);
    assert_eq!(tokens.warning.a, 255);
    assert_eq!(tokens.info.a, 255);
    assert_ne!(tokens.success, tokens.warning);
}

struct RecordingListener {
    events: Arc<std::sync::Mutex<Vec<String>>>,
}

impl forma_uniffi::FfiActionListener for RecordingListener {
    fn on_action(&self, action_name: String) {
        self.events.lock().unwrap().push(action_name);
    }
}

#[test]
fn incremental_mount_preserves_root_dedupes_listeners_and_notifies_foreign_callback() {
    let session = FormaSession::new(400, 300, FfiPlatform::MacOs).unwrap();
    let pushed = Arc::new(std::sync::Mutex::new(Vec::new()));
    session
        .set_action_listener(Some(Arc::new(RecordingListener {
            events: Arc::clone(&pushed),
        })))
        .unwrap();

    let tree_v1 = sample_view_tree();
    let root1 = session.mount_view_tree(tree_v1).unwrap();
    let _ = session.tick().unwrap();

    let mut tree_v2 = sample_view_tree();
    tree_v2.children[0].text = Some("FormaUI UniFFI Updated".into());
    let root2 = session.mount_view_tree(tree_v2).unwrap();
    assert_eq!(root1, root2, "incremental mount must reuse root node");
    let _ = session.tick().unwrap();

    let center = session
        .action_center("submit".into())
        .unwrap()
        .expect("submit action center");
    session
        .dispatch_pointer(FfiPointerPhase::Down, center.x, center.y)
        .unwrap();
    session
        .dispatch_pointer(FfiPointerPhase::Up, center.x, center.y)
        .unwrap();
    let report = session.tick().unwrap();
    assert_eq!(
        report.fired_actions,
        vec!["submit".to_owned()],
        "re-mount must not duplicate bound listeners"
    );
    assert_eq!(*pushed.lock().unwrap(), vec!["submit".to_owned()]);
}
