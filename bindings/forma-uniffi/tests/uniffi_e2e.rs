//! End-to-end Rust tests for `forma-uniffi` (`ADR-019`).

#![allow(clippy::unwrap_used, clippy::expect_used)]

use std::sync::Arc;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::thread;

use forma_runtime::ir_schema::{CommandNodeId, LayoutDirection, NodeKindV2};
use forma_runtime::{
    ColorSpecV2, ModifierOp, SizeSpec, UiCommandV2, UiEventV2, decode_events_v2, encode_batch_v2,
};
use forma_uniffi::{
    FfiActionHandler, FfiAlign, FfiAxRole, FfiCallbackEvent, FfiColor, FfiColorSpec, FfiDisplay,
    FfiDragPhase, FfiEdgeInsets, FfiFlexDirection, FfiFlexWrap, FfiJustify, FfiLayoutStyle,
    FfiModifierOp, FfiOverflow, FfiPlatform, FfiPointerPhase, FfiSizeSpec, FfiThemeMode,
    FfiViewNode, FfiViewNodeKind, FfiViewNodeKindV2, ForeignTextMeasurer, FormaLayoutEngine,
    FormaSession, contrast_ratio, forma_uniffi_version, safe_area_insets,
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
    assert!(ver.contains("+fuic-v2"), "unexpected version: {ver}");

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
fn session_applies_fuic_v2_binary_command_batch() {
    let session = FormaSession::new(320, 240, FfiPlatform::LinuxGnome).unwrap();
    let cmds = vec![
        UiCommandV2::CreateNode {
            id: CommandNodeId(1),
            kind: NodeKindV2::View,
            key: Some("fuic-root".into()),
        },
        UiCommandV2::SetModifiers {
            id: CommandNodeId(1),
            mode: forma_runtime::ModifierMode::Replace,
            ops: vec![
                ModifierOp::Width(SizeSpec::Fixed(320.0)),
                ModifierOp::Height(SizeSpec::Fixed(240.0)),
                ModifierOp::Direction(LayoutDirection::Column),
                ModifierOp::Background(ColorSpecV2::Literal([20, 30, 40, 255])),
            ],
        },
        UiCommandV2::Commit {
            root: CommandNodeId(1),
        },
    ];
    let bytes = encode_batch_v2(&cmds).unwrap();
    let _root_id = session.apply_fuic_v2(bytes).unwrap();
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

type DragLog = Arc<std::sync::Mutex<Vec<(u64, FfiDragPhase, f32, f32)>>>;

#[derive(Default)]
struct RecordingActionHandler {
    commands: Arc<std::sync::Mutex<Vec<u64>>>,
    callbacks: Arc<std::sync::Mutex<Vec<u32>>>,
    drags: DragLog,
    closed_overlays: Arc<std::sync::Mutex<Vec<u64>>>,
    shortcuts: Arc<std::sync::Mutex<Vec<u64>>>,
}

impl FfiActionHandler for RecordingActionHandler {
    fn on_command(&self, command_id: u64) {
        self.commands.lock().unwrap().push(command_id);
    }

    fn on_callback(&self, callback_id: u32) {
        self.callbacks.lock().unwrap().push(callback_id);
    }

    fn on_drag(&self, node_id: u64, phase: FfiDragPhase, dx: f32, dy: f32) {
        self.drags.lock().unwrap().push((node_id, phase, dx, dy));
    }

    fn on_overlay_closed(&self, node_id: u64) {
        self.closed_overlays.lock().unwrap().push(node_id);
    }

    fn on_key_shortcut(&self, command_id: u64) {
        self.shortcuts.lock().unwrap().push(command_id);
    }
}

fn v2_node(
    kind: FfiViewNodeKindV2,
    key: Option<&str>,
    text: Option<&str>,
    role: Option<FfiAxRole>,
    modifiers: Vec<FfiModifierOp>,
    children: Vec<forma_uniffi::FfiViewNodeV2>,
) -> forma_uniffi::FfiViewNodeV2 {
    forma_uniffi::FfiViewNodeV2 {
        kind,
        key: key.map(str::to_owned),
        text: text.map(str::to_owned),
        text_role: 3,
        multiline: false,
        role,
        accessible_name: String::new(),
        ax_states: 0,
        command_id: None,
        command_event: None,
        modifiers,
        children,
    }
}

fn five_node_keyed_tree(label_text: &str) -> forma_uniffi::FfiViewNodeV2 {
    let mut submit_btn = v2_node(
        FfiViewNodeKindV2::Button,
        Some("btn-primary"),
        Some("Submit"),
        Some(FfiAxRole::Button),
        vec![
            FfiModifierOp::Width {
                spec: FfiSizeSpec::Fixed { dp: 160.0 },
            },
            FfiModifierOp::Height {
                spec: FfiSizeSpec::Fixed { dp: 48.0 },
            },
            FfiModifierOp::Background {
                color: FfiColorSpec::Literal {
                    color: FfiColor {
                        r: 37,
                        g: 99,
                        b: 235,
                        a: 255,
                    },
                },
            },
        ],
        Vec::new(),
    );
    submit_btn.accessible_name = "Submit".to_owned();
    submit_btn.command_id = Some(42);
    submit_btn.command_event = Some(FfiCallbackEvent::Click);

    v2_node(
        FfiViewNodeKindV2::View,
        Some("root"),
        None,
        Some(FfiAxRole::Generic),
        vec![
            FfiModifierOp::Width {
                spec: FfiSizeSpec::Fixed { dp: 400.0 },
            },
            FfiModifierOp::Height {
                spec: FfiSizeSpec::Fixed { dp: 300.0 },
            },
            FfiModifierOp::Direction {
                direction: FfiFlexDirection::Column,
            },
        ],
        vec![
            v2_node(
                FfiViewNodeKindV2::Text,
                Some("label"),
                Some(label_text),
                Some(FfiAxRole::Text),
                vec![FfiModifierOp::Height {
                    spec: FfiSizeSpec::Fixed { dp: 24.0 },
                }],
                Vec::new(),
            ),
            submit_btn,
            v2_node(
                FfiViewNodeKindV2::View,
                Some("row"),
                None,
                Some(FfiAxRole::Generic),
                vec![FfiModifierOp::Height {
                    spec: FfiSizeSpec::Fixed { dp: 40.0 },
                }],
                vec![v2_node(
                    FfiViewNodeKindV2::Text,
                    Some("footer"),
                    Some("Footer"),
                    Some(FfiAxRole::Text),
                    vec![FfiModifierOp::Height {
                        spec: FfiSizeSpec::Fixed { dp: 20.0 },
                    }],
                    Vec::new(),
                )],
            ),
        ],
    )
}

#[test]
fn uniffi_sync_tree_preserves_node_identity() {
    let session = FormaSession::new(400, 300, FfiPlatform::MacOs).unwrap();
    let handler = Arc::new(RecordingActionHandler::default());
    let commands = Arc::clone(&handler.commands);
    session.set_action_handler(Some(handler)).unwrap();

    let report1 = session.sync_tree(five_node_keyed_tree("Hello")).unwrap();
    assert_eq!(report1.created, 5);
    assert_eq!(report1.updated, 0);
    assert_eq!(report1.moved, 0);
    assert_eq!(report1.removed, 0);
    let _ = session.tick().unwrap();

    // Hit-test the button & footer sibling before update.
    let btn_id_before = session.hit_test(80.0, 48.0).unwrap().expect("button hit");
    let footer_id_before = session.hit_test(20.0, 82.0).unwrap().expect("footer hit");

    // Change only 1 text label.
    let report2 = session.sync_tree(five_node_keyed_tree("World")).unwrap();
    assert_eq!(report2.root_node_id, report1.root_node_id);
    assert_eq!(report2.created, 0);
    assert_eq!(report2.updated, 1);
    assert_eq!(report2.moved, 0);
    assert_eq!(report2.removed, 0);
    let _ = session.tick().unwrap();

    let btn_id_after = session.hit_test(80.0, 48.0).unwrap().expect("button hit");
    let footer_id_after = session.hit_test(20.0, 82.0).unwrap().expect("footer hit");
    assert_eq!(btn_id_before, btn_id_after);
    assert_eq!(footer_id_before, footer_id_after);

    // Clicking the button fires FfiActionHandler::on_command(42) and consumes event.
    session
        .dispatch_pointer(FfiPointerPhase::Down, 80.0, 48.0)
        .unwrap();
    session
        .dispatch_pointer(FfiPointerPhase::Up, 80.0, 48.0)
        .unwrap();
    let _ = session.tick().unwrap();
    assert_eq!(*commands.lock().unwrap(), vec![42]);

    let drained = session.drain_events_v2().unwrap();
    let parsed = decode_events_v2(&drained).unwrap();
    assert!(
        parsed.is_empty(),
        "pushed events must not be double-delivered by drain_events_v2"
    );

    // Verify FfiResolvedTokensV2 exposes all 13 roles + 3 radii.
    let tokens_v2 = session.resolve_tokens_v2().unwrap();
    assert_eq!(tokens_v2.success.a, 255);
    assert_eq!(tokens_v2.warning.a, 255);
    assert_eq!(tokens_v2.info.a, 255);
    assert!(tokens_v2.corner_radius_md >= tokens_v2.corner_radius_sm);
}

#[test]
fn uniffi_sync_tree_keyed_reorder_and_duplicate_key_fallback() {
    let session = FormaSession::new(300, 300, FfiPlatform::MacOs).unwrap();
    let make_item = |key: &str, text: &str| {
        v2_node(
            FfiViewNodeKindV2::Text,
            Some(key),
            Some(text),
            Some(FfiAxRole::Text),
            vec![
                FfiModifierOp::Width {
                    spec: FfiSizeSpec::Fixed { dp: 200.0 },
                },
                FfiModifierOp::Height {
                    spec: FfiSizeSpec::Fixed { dp: 40.0 },
                },
            ],
            Vec::new(),
        )
    };
    let make_root = |children: Vec<forma_uniffi::FfiViewNodeV2>| {
        v2_node(
            FfiViewNodeKindV2::View,
            Some("root"),
            None,
            Some(FfiAxRole::Generic),
            vec![
                FfiModifierOp::Width {
                    spec: FfiSizeSpec::Fixed { dp: 300.0 },
                },
                FfiModifierOp::Height {
                    spec: FfiSizeSpec::Fixed { dp: 300.0 },
                },
                FfiModifierOp::Direction {
                    direction: FfiFlexDirection::Column,
                },
            ],
            children,
        )
    };

    let _ = session
        .sync_tree(make_root(vec![
            make_item("a", "A"),
            make_item("b", "B"),
            make_item("c", "C"),
        ]))
        .unwrap();
    let _ = session.tick().unwrap();
    let id_a_before = session.hit_test(50.0, 20.0).unwrap().unwrap();
    let id_b_before = session.hit_test(50.0, 60.0).unwrap().unwrap();
    let id_c_before = session.hit_test(50.0, 100.0).unwrap().unwrap();

    // Reorder [a, b, c] -> [c, a, b].
    let reordered = session
        .sync_tree(make_root(vec![
            make_item("c", "C"),
            make_item("a", "A"),
            make_item("b", "B"),
        ]))
        .unwrap();
    assert!(reordered.moved > 0, "expected moved > 0, got {reordered:?}");
    assert_eq!(reordered.created, 0);
    assert_eq!(reordered.removed, 0);
    let _ = session.tick().unwrap();

    assert_eq!(session.hit_test(50.0, 20.0).unwrap().unwrap(), id_c_before);
    assert_eq!(session.hit_test(50.0, 60.0).unwrap().unwrap(), id_a_before);
    assert_eq!(session.hit_test(50.0, 100.0).unwrap().unwrap(), id_b_before);

    // Duplicate keys fall back cleanly to positional diff without error.
    let dup = session
        .sync_tree(make_root(vec![
            make_item("dup", "First"),
            make_item("dup", "Second"),
            make_item("unique", "Third"),
        ]))
        .unwrap();
    assert_eq!(dup.created, 0);
    assert_eq!(dup.removed, 0);
}

#[test]
fn uniffi_sync_tree_rejects_bad_ax_bits_and_nameless_button() {
    let session = FormaSession::new(400, 300, FfiPlatform::MacOs).unwrap();
    let r1 = session.sync_tree(five_node_keyed_tree("Valid")).unwrap();
    let _ = session.tick().unwrap();

    // Bad AxStates reserved bit (1 << 14).
    let mut bad_bits_tree = five_node_keyed_tree("BadBits");
    bad_bits_tree.ax_states = 1 << 14;
    assert!(session.sync_tree(bad_bits_tree).is_err());

    // Nameless interactive button.
    let mut nameless_btn_tree = five_node_keyed_tree("Nameless");
    nameless_btn_tree.children[1].accessible_name = String::new();
    assert!(session.sync_tree(nameless_btn_tree).is_err());

    // Previous tree remains intact after rejected calls.
    let ax_json = session.export_ax_tree_json().unwrap();
    assert!(
        ax_json.contains("\"Submit\""),
        "previous tree lost: {ax_json}"
    );
    let btn_id = session
        .hit_test(80.0, 48.0)
        .unwrap()
        .expect("button still alive");
    assert_ne!(btn_id, r1.root_node_id);

    // set_action_handler(None) buffers events into drain_events_v2 cleanly.
    let handler = Arc::new(RecordingActionHandler::default());
    let commands = Arc::clone(&handler.commands);
    session.set_action_handler(Some(handler)).unwrap();
    session.set_action_handler(None).unwrap();

    session
        .dispatch_pointer(FfiPointerPhase::Down, 80.0, 48.0)
        .unwrap();
    session
        .dispatch_pointer(FfiPointerPhase::Up, 80.0, 48.0)
        .unwrap();
    let _ = session.tick().unwrap();
    assert!(commands.lock().unwrap().is_empty());

    let bytes = session.drain_events_v2().unwrap();
    let events = decode_events_v2(&bytes).unwrap();
    assert_eq!(
        events,
        vec![UiEventV2::Command(forma_kernel::CommandId(42))]
    );
}

#[test]
fn rejected_cross_owner_switches_preserve_live_root_and_buffered_events() {
    let session = FormaSession::new(400, 300, FfiPlatform::MacOs).unwrap();

    // 1. DslV1 -> invalid SyncTreeV2 (nameless interactive button) preserves DslV1 root.
    let dsl_root = session.mount_view_tree(sample_view_tree()).unwrap();
    let _ = session.tick().unwrap();

    let mut bad_v2 = five_node_keyed_tree("BadSwitch");
    bad_v2.children[1].accessible_name = String::new();
    assert!(session.sync_tree(bad_v2).is_err());

    assert!(session.node_world_rect(dsl_root).unwrap().is_some());
    assert!(session.action_center("submit".into()).unwrap().is_some());

    // Valid switch DslV1 -> SyncTreeV2 succeeds cleanly.
    let v2_report = session.sync_tree(five_node_keyed_tree("LiveV2")).unwrap();
    let _ = session.tick().unwrap();
    // Queue a buffered v2 command event while action_handler is None.
    session
        .dispatch_pointer(FfiPointerPhase::Down, 80.0, 48.0)
        .unwrap();
    session
        .dispatch_pointer(FfiPointerPhase::Up, 80.0, 48.0)
        .unwrap();
    let _ = session.tick().unwrap();

    // 2. SyncTreeV2 -> invalid FuicBytesV2 (missing Commit) preserves SyncTreeV2 root + buffered event.
    let missing_commit_bytes = encode_batch_v2(&[UiCommandV2::CreateNode {
        id: CommandNodeId(1),
        kind: NodeKindV2::View,
        key: Some("orphan".into()),
    }])
    .unwrap();
    assert!(session.apply_fuic_v2(missing_commit_bytes).is_err());
    assert!(
        session
            .node_world_rect(v2_report.root_node_id)
            .unwrap()
            .is_some()
    );
    let drained_after_bad_fuic = decode_events_v2(&session.drain_events_v2().unwrap()).unwrap();
    assert_eq!(
        drained_after_bad_fuic,
        vec![UiEventV2::Command(forma_kernel::CommandId(42))]
    );

    // Valid switch SyncTreeV2 -> FuicBytesV2 succeeds cleanly.
    let fuic_cmds = vec![
        UiCommandV2::CreateNode {
            id: CommandNodeId(1),
            kind: NodeKindV2::View,
            key: Some("fuic-live".into()),
        },
        UiCommandV2::SetModifiers {
            id: CommandNodeId(1),
            mode: forma_runtime::ModifierMode::Replace,
            ops: vec![
                ModifierOp::Width(SizeSpec::Fixed(400.0)),
                ModifierOp::Height(SizeSpec::Fixed(300.0)),
                ModifierOp::Background(ColorSpecV2::Literal([10, 20, 30, 255])),
            ],
        },
        UiCommandV2::Commit {
            root: CommandNodeId(1),
        },
    ];
    let fuic_root = session
        .apply_fuic_v2(encode_batch_v2(&fuic_cmds).unwrap())
        .unwrap();
    let _ = session.tick().unwrap();

    // 3. FuicBytesV2 -> invalid DslV1 (nameless interactive button) preserves FuicBytesV2 root.
    let bad_dsl = FfiViewNode {
        kind: FfiViewNodeKind::Button,
        key: Some("bad-btn".into()),
        text: None,
        role: Some("button".into()),
        accessible_name: String::new(),
        action_name: None,
        style: default_style(),
        background: None,
        foreground: None,
        disabled: false,
        checked: false,
        selected: false,
        children: Vec::new(),
    };
    assert!(session.mount_view_tree(bad_dsl).is_err());
    assert!(session.node_world_rect(fuic_root).unwrap().is_some());
    let rgba = session.render_rgba().unwrap();
    assert_eq!(&rgba.rgba[..4], &[10, 20, 30, 255]);

    // Valid switch FuicBytesV2 -> DslV1 succeeds cleanly.
    let next_dsl_root = session.mount_view_tree(sample_view_tree()).unwrap();
    let _ = session.tick().unwrap();
    assert!(session.node_world_rect(next_dsl_root).unwrap().is_some());
}
