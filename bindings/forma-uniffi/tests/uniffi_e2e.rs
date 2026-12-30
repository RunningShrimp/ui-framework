//! End-to-end Rust tests for `forma-uniffi` (`ADR-019`).

#![allow(clippy::unwrap_used, clippy::expect_used)]

use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};
use std::thread;

use forma_kernel::{CommandId, Role};
use forma_runtime::ir_schema::{CommandNodeId, LayoutDirection, NodeKind};
use forma_runtime::{
    CallbackEvent, ColorSpec, Insets, ModifierMode, ModifierOp, SizeSpec, UiCommand, UiEvent,
    decode_events, encode_batch,
};
use forma_uniffi::{
    FfiActionHandler, FfiAlign, FfiColor, FfiDisplay, FfiDragPhase, FfiEdgeInsets,
    FfiFlexDirection, FfiFlexWrap, FfiFoldPosture, FfiFoldState, FfiJustify, FfiKey,
    FfiLayoutStyle, FfiModifiers, FfiOverflow, FfiPlatform, FfiPointerPhase, FfiRect, FfiThemeMode,
    ForeignTextMeasurer, FormaFfiError, FormaLayoutEngine, FormaSession, contrast_ratio,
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

fn sample_fuic_batch(label: &str) -> Vec<u8> {
    let cmds = vec![
        UiCommand::CreateNode {
            id: CommandNodeId(1),
            kind: NodeKind::View,
            key: Some("root".into()),
        },
        UiCommand::SetModifiers {
            id: CommandNodeId(1),
            mode: ModifierMode::Replace,
            ops: vec![
                ModifierOp::Width(SizeSpec::Fixed(400.0)),
                ModifierOp::Height(SizeSpec::Fixed(300.0)),
                ModifierOp::Padding(Insets {
                    top: 16.0,
                    right: 16.0,
                    bottom: 16.0,
                    left: 16.0,
                }),
                ModifierOp::Gap(12.0),
                ModifierOp::Direction(LayoutDirection::Column),
                ModifierOp::Background(ColorSpec::Literal([245, 247, 250, 255])),
                ModifierOp::AxRole(Role::Generic),
            ],
        },
        UiCommand::CreateNode {
            id: CommandNodeId(2),
            kind: NodeKind::Button,
            key: Some("submit-btn".into()),
        },
        UiCommand::SetModifiers {
            id: CommandNodeId(2),
            mode: ModifierMode::Replace,
            ops: vec![
                ModifierOp::Width(SizeSpec::Fixed(160.0)),
                ModifierOp::Height(SizeSpec::Fixed(48.0)),
                ModifierOp::Background(ColorSpec::Literal([37, 99, 235, 255])),
                ModifierOp::Foreground(ColorSpec::Literal([255, 255, 255, 255])),
                ModifierOp::AxRole(Role::Button),
                ModifierOp::AxName(label.into()),
                ModifierOp::Focusable(true),
            ],
        },
        UiCommand::SetText {
            id: CommandNodeId(2),
            text: label.into(),
            role_discriminant: 3,
            multiline: false,
        },
        UiCommand::BindCommand {
            id: CommandNodeId(2),
            command: CommandId(42),
            event: CallbackEvent::Click,
        },
        UiCommand::InsertChild {
            parent: CommandNodeId(1),
            child: CommandNodeId(2),
            index: None,
        },
        UiCommand::CreateNode {
            id: CommandNodeId(3),
            kind: NodeKind::Input,
            key: Some("name-input".into()),
        },
        UiCommand::SetModifiers {
            id: CommandNodeId(3),
            mode: ModifierMode::Replace,
            ops: vec![
                ModifierOp::Width(SizeSpec::Fixed(240.0)),
                ModifierOp::Height(SizeSpec::Fixed(40.0)),
                ModifierOp::Background(ColorSpec::Literal([255, 255, 255, 255])),
                ModifierOp::Foreground(ColorSpec::Literal([17, 24, 39, 255])),
                ModifierOp::AxRole(Role::TextInput),
                ModifierOp::AxName("Name".into()),
                ModifierOp::Focusable(true),
            ],
        },
        UiCommand::SetText {
            id: CommandNodeId(3),
            text: "Hi".into(),
            role_discriminant: 3,
            multiline: false,
        },
        UiCommand::InsertChild {
            parent: CommandNodeId(1),
            child: CommandNodeId(3),
            index: None,
        },
        UiCommand::Commit {
            root: CommandNodeId(1),
        },
    ];
    encode_batch(&cmds).unwrap()
}

type DragLog = Arc<Mutex<Vec<(u64, FfiDragPhase, f32, f32)>>>;

#[derive(Default)]
struct RecordingActionHandler {
    commands: Arc<Mutex<Vec<u64>>>,
    callbacks: Arc<Mutex<Vec<u32>>>,
    drags: DragLog,
    closed_overlays: Arc<Mutex<Vec<u64>>>,
    shortcuts: Arc<Mutex<Vec<u64>>>,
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
fn session_fuic_theme_dtcg_png_ax_events_and_multithreaded_access() {
    let session = Arc::new(FormaSession::new(400, 300, FfiPlatform::MacOs).unwrap());

    session.set_theme(FfiThemeMode::Dark).unwrap();
    let dark_tokens = session.resolve_tokens().unwrap();
    assert_eq!(dark_tokens.background.a, 255);
    assert_eq!(dark_tokens.success.a, 255);
    assert_eq!(dark_tokens.warning.a, 255);
    assert_eq!(dark_tokens.info.a, 255);
    assert_ne!(dark_tokens.success, dark_tokens.warning);
    assert!(dark_tokens.corner_radius_md >= dark_tokens.corner_radius_sm);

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

    // set_platform rebuilds the platform theme cleanly.
    session.set_platform(FfiPlatform::Android).unwrap();
    let android_tokens = session.resolve_tokens().unwrap();
    assert_eq!(android_tokens.background.a, 255);
    let _ = session.load_dtcg_theme_json(dtcg.into()).unwrap();

    let root_id = session.apply_fuic(sample_fuic_batch("Submit")).unwrap();
    let report0 = session.tick().unwrap();
    assert_eq!(report0.frame_index, 0);
    assert!(report0.layout_passes >= 1);

    let hit = session.hit_test(60.0, 40.0).unwrap();
    assert!(hit.is_some());
    assert!(session.node_world_rect(root_id).unwrap().is_some());

    // Without an action handler, command events buffer into drain_events.
    session
        .dispatch_pointer(FfiPointerPhase::Down, 60.0, 40.0)
        .unwrap();
    session
        .dispatch_pointer(FfiPointerPhase::Up, 60.0, 40.0)
        .unwrap();
    let _ = session.tick().unwrap();
    let drained = session.drain_events().unwrap();
    assert_eq!(
        decode_events(&drained).unwrap(),
        vec![UiEvent::Command(CommandId(42))]
    );

    // With an action handler installed, events are pushed and not double-delivered by drain_events.
    let handler = Arc::new(RecordingActionHandler::default());
    let commands = Arc::clone(&handler.commands);
    session.set_action_handler(Some(handler)).unwrap();
    session
        .dispatch_pointer(FfiPointerPhase::Down, 60.0, 40.0)
        .unwrap();
    session
        .dispatch_pointer(FfiPointerPhase::Up, 60.0, 40.0)
        .unwrap();
    let _ = session.tick().unwrap();
    assert_eq!(*commands.lock().unwrap(), vec![42]);
    assert!(
        decode_events(&session.drain_events().unwrap())
            .unwrap()
            .is_empty()
    );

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
fn session_typed_key_text_input_ime_and_pointer_cancel() {
    let session = FormaSession::new(400, 300, FfiPlatform::MacOs).unwrap();
    let _root_id = session.apply_fuic(sample_fuic_batch("Submit")).unwrap();
    let _ = session.tick().unwrap();

    // Pointer cancel clears active capture so subsequent Up does not trigger command 42.
    session
        .dispatch_pointer(FfiPointerPhase::Down, 60.0, 40.0)
        .unwrap();
    let _ = session.tick().unwrap();
    session
        .dispatch_pointer(FfiPointerPhase::Cancel, 60.0, 40.0)
        .unwrap();
    session
        .dispatch_pointer(FfiPointerPhase::Up, 60.0, 40.0)
        .unwrap();
    let _ = session.tick().unwrap();
    assert!(
        decode_events(&session.drain_events().unwrap())
            .unwrap()
            .is_empty()
    );

    // Move focus to the TextInput via Tab key down/up with typed modifiers.
    session
        .dispatch_key(
            FfiKey::Tab,
            true,
            FfiModifiers {
                shift: false,
                ctrl: false,
                alt: false,
                meta: false,
            },
        )
        .unwrap();
    session
        .dispatch_key(
            FfiKey::Tab,
            false,
            FfiModifiers {
                shift: false,
                ctrl: false,
                alt: false,
                meta: false,
            },
        )
        .unwrap();
    let _ = session.tick().unwrap();
    // Advance focus from Button -> Input.
    session
        .dispatch_key(FfiKey::Tab, true, FfiModifiers::default())
        .unwrap();
    let _ = session.tick().unwrap();

    assert!(session.dispatch_text_input("!".into()).unwrap());
    session.begin_composition().unwrap();
    session.update_composition("ni".into()).unwrap();
    session.commit_composition("你好".into()).unwrap();
    session.begin_composition().unwrap();
    session.update_composition("tmp".into()).unwrap();
    session.cancel_composition().unwrap();
    let _ = session.tick().unwrap();

    assert!(session.undo_text().unwrap());
    assert!(session.redo_text().unwrap());
    let _ = session.tick().unwrap();

    let png = session.render_png().unwrap();
    assert_eq!(&png[..8], b"\x89PNG\r\n\x1a\n");
}

#[test]
fn rejected_fuic_batch_preserves_previous_root_and_buffered_events() {
    let session = FormaSession::new(400, 300, FfiPlatform::MacOs).unwrap();
    let root_id = session.apply_fuic(sample_fuic_batch("Live")).unwrap();
    let _ = session.tick().unwrap();

    session
        .dispatch_pointer(FfiPointerPhase::Down, 60.0, 40.0)
        .unwrap();
    session
        .dispatch_pointer(FfiPointerPhase::Up, 60.0, 40.0)
        .unwrap();
    let _ = session.tick().unwrap();

    // Missing Commit must fail atomically without destroying the live root or pending events.
    let bad_bytes = encode_batch(&[UiCommand::CreateNode {
        id: CommandNodeId(1),
        kind: NodeKind::View,
        key: Some("orphan".into()),
    }])
    .unwrap();
    assert!(session.apply_fuic(bad_bytes).is_err());
    assert!(session.node_world_rect(root_id).unwrap().is_some());
    assert_eq!(
        decode_events(&session.drain_events().unwrap()).unwrap(),
        vec![UiEvent::Command(CommandId(42))]
    );
}

#[test]
fn session_focused_text_geometry_and_ios_surface_bridge_roundtrip() {
    use forma_uniffi::{FormaFfiError, FormaIosSurfaceBridge};

    let session = FormaSession::new(400, 300, FfiPlatform::Ios).unwrap();
    let _ = session.apply_fuic(sample_fuic_batch("Submit")).unwrap();
    let _ = session.tick().unwrap();

    // No TextInput focused yet.
    assert_eq!(session.focused_text_geometry().unwrap(), None);

    // Tab to Button, then Tab to TextInput ("Hi").
    session
        .dispatch_key(FfiKey::Tab, true, FfiModifiers::default())
        .unwrap();
    let _ = session.tick().unwrap();
    session
        .dispatch_key(FfiKey::Tab, true, FfiModifiers::default())
        .unwrap();
    let _ = session.tick().unwrap();

    let geom = session
        .focused_text_geometry()
        .unwrap()
        .expect("focused text geometry after tabbing into TextInput");
    assert_eq!(geom.text, "Hi");
    let caret = geom.caret_rect.expect("non-zero caret rect");
    assert!(caret.width > 0.0 && caret.height > 0.0);

    // Non-finite coords return InvalidInput.
    assert!(matches!(
        session.closest_text_byte_offset(geom.node_id, f32::NAN, caret.y),
        Err(FormaFfiError::InvalidInput { .. })
    ));
    let hit = session
        .closest_text_byte_offset(geom.node_id, caret.x, caret.y + 4.0)
        .unwrap();
    assert!(hit.is_some());

    // FormaIosSurfaceBridge works on non-iOS host with honest capability reporting.
    let bridge = FormaIosSurfaceBridge::new().unwrap();
    assert_eq!(
        bridge.platform_supported().unwrap(),
        cfg!(target_os = "ios")
    );
    if !cfg!(target_os = "ios") {
        assert_eq!(bridge.capabilities_bits().unwrap(), 0);
        assert!(!bridge.is_open(1).unwrap());
    }
    assert!(matches!(
        bridge.push_touch_began(1, f32::NAN, 10.0),
        Err(FormaFfiError::InvalidInput { .. })
    ));
    drop(bridge);
}

#[test]
fn session_safe_area_and_fold_posture_roundtrip_and_zero_hinge() {
    let session = FormaSession::new(400, 300, FfiPlatform::Ios).unwrap();
    let root = session.apply_fuic(sample_fuic_batch("Submit")).unwrap();
    let _ = session.tick().unwrap();

    let insets = FfiEdgeInsets {
        top: 54.0,
        right: 8.0,
        bottom: 34.0,
        left: 12.0,
    };
    session.set_safe_area(insets).unwrap();
    assert_eq!(session.safe_area().unwrap(), insets);
    let _ = session.tick().unwrap();
    let root_rect = session.node_world_rect(root).unwrap().unwrap();
    // sample_fuic_batch sets fixed 400x300 border-box root; safe area must not grow outer box.
    assert!((root_rect.width - 400.0).abs() <= 1.0);
    assert!((root_rect.height - 300.0).abs() <= 1.0);

    // Reject negative safe area.
    assert!(matches!(
        session.set_safe_area(FfiEdgeInsets {
            top: -1.0,
            ..insets
        }),
        Err(FormaFfiError::InvalidInput { .. })
    ));

    let zero_hinge = FfiFoldPosture {
        is_foldable: true,
        state: FfiFoldState::HalfOpened,
        hinge_rect: Some(FfiRect {
            x: 195.0,
            y: 0.0,
            width: 0.0,
            height: 844.0,
        }),
    };
    session.set_fold_posture(zero_hinge).unwrap();
    assert_eq!(session.fold_posture().unwrap().hinge_rect, None);

    // Reject negative hinge width.
    assert!(matches!(
        session.set_fold_posture(FfiFoldPosture {
            hinge_rect: Some(FfiRect {
                x: 195.0,
                y: 0.0,
                width: -5.0,
                height: 844.0,
            }),
            ..zero_hinge
        }),
        Err(FormaFfiError::InvalidInput { .. })
    ));
}
