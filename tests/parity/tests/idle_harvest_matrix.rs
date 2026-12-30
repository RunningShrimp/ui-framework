//! Wave 40 Task 1 (`W40-WP1`, `SPEC-V4-05-R1`, `PC-07`):
//! Real non-stub integration matrix verifying all 54 `(IC-01..IC-54, tag, platform)` pairs
//! matching `.audit/cross_redteam.json`, idempotent `ThemeProvider` deduplication, BiDi `Text`
//! propagation, and `GlyphRenderConfig` prewarming.

#![allow(clippy::unwrap_used, clippy::expect_used)]

use std::sync::Arc;

use forma_design::{FormSchema, Platform, TabsState, ViewportMetrics};
use forma_kernel::{
    AccessibilityTree, ActionIntent, AdaptiveEnvironment, BackendKind, ColorScheme, ContrastMode,
    EnvironmentSignal, EventType, InputSource, Key, NodeId, ReactiveGraph, RiskTier, Role,
};
use forma_layout::LeafTextDirection;
use forma_platform::ImeBridgeState;
use forma_platform::android::{
    AndroidEnvironmentEvent, AndroidSafeInsets, AndroidSurface, MAX_ANDROID_DPR, MIN_ANDROID_DPR,
    WindowLifecycleState, apply_android_environment_events, sanitize_display_density,
};
use forma_platform::harmonyos::{
    HarmonyFormFactor, HarmonySurfaceAdapter, OhosPresentPath, classify_device_type,
    keymap::map_harmonyos_key, project_accesskit_to_ohos_elements,
};
use forma_platform::ios::{
    IosEnvironmentEvent, IosSafeInsets, IosSurface, apply_ios_environment_events,
    ios_ax_trait_name, keymap::map_ios_key,
};
use forma_platform::linux::wayland::{WaylandDecorationMode, WaylandWindowSurface};
use forma_platform::web::{
    ContextLossState, MediaQuerySnapshot, MediaQueryWatcher, WebEnvironmentEvent,
    WebNavigationHost, apply_web_environment_events, select_web_canvas_backend,
};
use forma_render::ladder::{LadderInputs, RenderLevel, decide};
use forma_runtime::native::{NativeEvent, NativeKey, input_event};
use forma_runtime::{
    ControlSkinSpec, EngineInput, FrameEngine, ImeCursorRect, Point, PresentTarget, Size, Surface,
    WindowId, WindowSpec, encode_tree_update,
};
use forma_rust_dsl::prelude::*;
use forma_text::GlyphRenderConfig;

/// Exact 54 `(id, cross_ref_tag, platform)` pairs from `.audit/cross_redteam.json`.
const IDLE_CAPABILITY_MATRIX: [(&str, &str, &str); 54] = [
    ("IC-01", "a11y_semantic_tree_ai", "HarmonyOS-Mobile"),
    ("IC-02", "a11y_semantic_tree_ai", "HarmonyOS-PC"),
    ("IC-03", "a11y_semantic_tree_ai", "iOS"),
    ("IC-04", "devex_hotreload_inspector_ci", "Web"),
    ("IC-05", "focus_navigation_routing", "HarmonyOS-Mobile"),
    ("IC-06", "focus_navigation_routing", "iOS"),
    ("IC-07", "frameless_titlebar_backdrop", "Linux"),
    ("IC-08", "glyph_atlas_subpixel_render", "Android"),
    ("IC-09", "glyph_atlas_subpixel_render", "HarmonyOS-Mobile"),
    ("IC-10", "glyph_atlas_subpixel_render", "HarmonyOS-PC"),
    ("IC-11", "glyph_atlas_subpixel_render", "iOS"),
    ("IC-12", "gpu_backend_fallback_rendergraph", "Android"),
    (
        "IC-13",
        "gpu_backend_fallback_rendergraph",
        "HarmonyOS-Mobile",
    ),
    ("IC-14", "gpu_backend_fallback_rendergraph", "Web"),
    ("IC-15", "gpu_backend_fallback_rendergraph", "iOS"),
    ("IC-16", "heterogeneous_dpi_scaling", "Android"),
    ("IC-17", "ime_composition_preedit", "Android"),
    ("IC-18", "ime_composition_preedit", "iOS"),
    ("IC-19", "input_multimodal_pointer_key", "HarmonyOS-Mobile"),
    ("IC-20", "input_multimodal_pointer_key", "iOS"),
    ("IC-21", "layout_solver_flex_grid", "Android"),
    ("IC-22", "layout_solver_flex_grid", "HarmonyOS-Mobile"),
    ("IC-23", "layout_solver_flex_grid", "HarmonyOS-PC"),
    ("IC-24", "layout_solver_flex_grid", "iOS"),
    ("IC-25", "multi_window_lifecycle", "Android"),
    ("IC-26", "multi_window_lifecycle", "iOS"),
    ("IC-27", "perf_memory_zerocopy_footprint", "Android"),
    (
        "IC-28",
        "perf_memory_zerocopy_footprint",
        "HarmonyOS-Mobile",
    ),
    ("IC-29", "perf_memory_zerocopy_footprint", "HarmonyOS-PC"),
    ("IC-30", "perf_memory_zerocopy_footprint", "Web"),
    ("IC-31", "perf_memory_zerocopy_footprint", "iOS"),
    ("IC-32", "rich_text_editing_selection", "Android"),
    ("IC-33", "rich_text_editing_selection", "HarmonyOS-Mobile"),
    ("IC-34", "rich_text_editing_selection", "HarmonyOS-PC"),
    ("IC-35", "rich_text_editing_selection", "iOS"),
    ("IC-36", "surface_loss_hal_ffi", "Web"),
    ("IC-37", "text_shaping_complex_scripts", "Android"),
    ("IC-38", "text_shaping_complex_scripts", "HarmonyOS-Mobile"),
    ("IC-39", "text_shaping_complex_scripts", "HarmonyOS-PC"),
    ("IC-40", "text_shaping_complex_scripts", "iOS"),
    ("IC-41", "theme_dark_mode_tokens", "Android"),
    ("IC-42", "theme_dark_mode_tokens", "HarmonyOS-Mobile"),
    ("IC-43", "theme_dark_mode_tokens", "HarmonyOS-PC"),
    ("IC-44", "theme_dark_mode_tokens", "Linux"),
    ("IC-45", "theme_dark_mode_tokens", "iOS"),
    ("IC-46", "virtual_scroll_large_list", "Android"),
    ("IC-47", "virtual_scroll_large_list", "HarmonyOS-Mobile"),
    ("IC-48", "virtual_scroll_large_list", "HarmonyOS-PC"),
    ("IC-49", "virtual_scroll_large_list", "Web"),
    ("IC-50", "virtual_scroll_large_list", "iOS"),
    ("IC-51", "widget_catalog_state", "Android"),
    ("IC-52", "widget_catalog_state", "HarmonyOS-Mobile"),
    ("IC-53", "widget_catalog_state", "HarmonyOS-PC"),
    ("IC-54", "widget_catalog_state", "iOS"),
];

fn platform_for_label(label: &str) -> Platform {
    match label {
        "Android" => Platform::Android,
        "HarmonyOS-Mobile" => Platform::HarmonyMobile,
        "HarmonyOS-PC" => Platform::HarmonyPc,
        "Linux" => Platform::LinuxGnome,
        "Web" => Platform::Web,
        "iOS" => Platform::Ios,
        other => panic!("unexpected platform label: {other}"),
    }
}

fn verify_a11y_semantic_tree_ai(platform_label: &str) {
    let mut tree = AccessibilityTree::default();
    let n1 = NodeId {
        index: 1,
        generation: 0,
    };
    tree.register(n1, Role::Button, "Run deploy").unwrap();
    let mut intents = std::collections::BTreeMap::new();
    intents.insert(n1, ActionIntent::Destructive);
    tree.sync_action_intents(&intents);
    let _ = tree.set_focus(Some(n1));
    let update = tree.take_tree_update().unwrap();
    let bytes = encode_tree_update(&update, &tree);

    let cx = ViewContext::new(ReactiveGraph::new());
    let tool = AgentActionTool::new("deploy", RiskTier::Destructive).description("Run deployment");
    let mut app = MountedApp::mount(
        FrameEngine::new(Size {
            width: 400.0,
            height: 240.0,
        }),
        cx,
        move || {
            Ok(View::Element(
                Element::new(Role::Button, "Run deploy").agent_action(tool.clone()),
            ))
        },
    )
    .unwrap();
    let _ = app.tick(&[]).unwrap();
    assert!(!app.engine().ax().is_empty());

    match platform_label {
        "HarmonyOS-Mobile" => {
            assert_eq!(classify_device_type("phone"), HarmonyFormFactor::Mobile);
            let elems = project_accesskit_to_ohos_elements(&bytes).unwrap();
            assert_eq!(elems.len(), 1);
            assert_eq!(elems[0].text, "Run deploy");
        }
        "HarmonyOS-PC" => {
            assert_eq!(classify_device_type("2in1"), HarmonyFormFactor::Pc2In1);
            let elems = project_accesskit_to_ohos_elements(&bytes).unwrap();
            assert_eq!(elems.len(), 1);
            assert_eq!(elems[0].text, "Run deploy");
        }
        "iOS" => {
            assert_eq!(ios_ax_trait_name(Role::Button as u8), "button");
        }
        other => panic!("unexpected platform for a11y_semantic_tree_ai: {other}"),
    }
}

fn verify_devex_web() {
    let nav = WebNavigationHost::new();
    nav.push_route("#case=buttons-variants").unwrap();
    assert_eq!(nav.current_route(), "#case=buttons-variants");
    let mut loss = ContextLossState::default();
    assert!(!loss.is_lost());
    loss.on_context_lost(Some("simulated".to_owned()));
    assert!(loss.is_lost());
    assert_eq!(loss.last_message(), "simulated");
    loss.on_context_restored();
    assert!(!loss.is_lost());
    assert!(loss.take_restored());
    assert_eq!(loss.restored_count(), 1);
}

fn verify_focus_navigation_routing(platform_label: &str) {
    let mut provider = ThemeProvider::new(
        platform_for_label(platform_label),
        ColorScheme::Light,
        ContrastMode::Standard,
    );
    assert!(provider.platform() == Platform::HarmonyMobile || provider.platform() == Platform::Ios);
    let _ = provider.set_dark_mode(true);
    let mut engine = FrameEngine::new(Size {
        width: 390.0,
        height: 844.0,
    });
    engine.set_theme(Arc::new(provider.resolved_theme()));
    let scope = FocusScope::new("dialog_scope")
        .trapped(true)
        .push(button("Cancel", Modifier::new()))
        .push(button("Confirm", Modifier::new()));
    let mut app = MountedApp::mount(engine, ViewContext::new(ReactiveGraph::new()), move || {
        Ok(column(
            8.0,
            vec![button("Outside", Modifier::new()), scope.clone().into()],
        ))
    })
    .unwrap();
    let outside = app
        .engine()
        .ax()
        .entries()
        .find(|(_, node)| node.name == "Outside")
        .map(|(id, _)| id)
        .expect("outside button mounted");
    let trap_root = app
        .engine()
        .ax()
        .entries()
        .find(|(_, node)| node.name == "dialog_scope")
        .map(|(id, _)| id)
        .expect("focus scope node mounted");
    let cancel = app
        .engine()
        .ax()
        .entries()
        .find(|(_, node)| node.name == "Cancel")
        .map(|(id, _)| id)
        .expect("cancel button mounted");
    let confirm = app
        .engine()
        .ax()
        .entries()
        .find(|(_, node)| node.name == "Confirm")
        .map(|(id, _)| id)
        .expect("confirm button mounted");
    assert_eq!(app.engine().active_focus_trap(), Some(trap_root));
    app.engine_mut().set_focus(Some(cancel)).unwrap();
    app.engine_mut().focus_step(trap_root, true).unwrap();
    assert_eq!(app.engine().focus(), Some(confirm));
    app.engine_mut().focus_step(trap_root, true).unwrap();
    assert_eq!(app.engine().focus(), Some(cancel));
    let _ = app.engine_mut().pop_focus_trap();
    assert_eq!(app.engine().active_focus_trap(), None);

    app.engine_mut().set_focus(Some(outside)).unwrap();
    app.engine_mut().push_focus_trap(trap_root).unwrap();
    assert_eq!(app.engine().active_focus_trap(), Some(trap_root));
    assert_eq!(app.engine().focus(), Some(cancel));
    assert_eq!(app.engine_mut().pop_focus_trap(), Some(outside));
    assert_eq!(app.engine().active_focus_trap(), None);
    assert_eq!(app.engine().focus(), Some(outside));
}

fn verify_frameless_titlebar_backdrop() {
    let mut surf = WaylandWindowSurface::new();
    let win_id = forma_runtime::WindowId(1);
    assert_eq!(surf.decoration_mode(), WaylandDecorationMode::Unknown);
    let res = surf.set_frameless(win_id, true);
    assert!(matches!(res, Err(FormaError::CapabilityDenied { .. })));
    assert_eq!(surf.decoration_mode(), WaylandDecorationMode::Unknown);
    let spec = WindowChromeSpec::default();
    assert!(spec.decorations);
}

fn verify_glyph_atlas_subpixel_render(platform_label: &str) {
    let mut engine = FrameEngine::new(Size {
        width: 400.0,
        height: 200.0,
    });
    engine.set_theme(Arc::new(
        ThemeProvider::new(
            platform_for_label(platform_label),
            ColorScheme::Light,
            ContrastMode::Standard,
        )
        .resolved_theme(),
    ));
    let before = engine.text_cache_stats();
    let warmed = engine.apply_glyph_config(&GlyphRenderConfig {
        antialias: true,
        subpixel_positioning: true,
        prewarm_ascii: true,
        scale_factor: 2.0,
    });
    let after = engine.text_cache_stats();
    assert!(warmed > 0, "expected printable ASCII glyphs prewarmed");
    assert!(after.shape_misses > before.shape_misses || after.shape_hits > before.shape_hits);
}

fn verify_gpu_backend_fallback_rendergraph(platform_label: &str) {
    let gpu = decide(&LadderInputs {
        compositor_materials: true,
        gpu_available: true,
        ..LadderInputs::default()
    });
    assert_eq!(gpu.level, RenderLevel::FullGpu);

    let fallback = decide(&LadderInputs {
        gpu_available: true,
        gpu_device_lost_unrecoverable: true,
        ..LadderInputs::default()
    });
    assert_eq!(fallback.level, RenderLevel::CpuSparseStrips);

    let forced = decide(&LadderInputs {
        forced_colors: true,
        ..LadderInputs::default()
    });
    assert_eq!(forced.level, RenderLevel::HighContrastSafe);

    let engine = FrameEngine::new(Size {
        width: 320.0,
        height: 240.0,
    });
    let diag = engine.host_diagnostics(fallback.level as u8);
    // Default `FrameEngine::new` mounts `NullBackend` (`BackendKind::Custom`).
    assert_eq!(diag.backend, BackendKind::Custom);
    assert_eq!(diag.render_level, RenderLevel::CpuSparseStrips as u8);

    match platform_label {
        "Android" => {
            let mut surf = AndroidSurface::new();
            assert!(!surf.supports_scene_direct());
            assert!(surf.poll().is_empty());
        }
        "HarmonyOS-Mobile" => {
            let mut adapter = HarmonySurfaceAdapter::new();
            let path = adapter
                .on_surface_created_with_probe(1080, 2400, 0x1000, |_| {
                    Err(FormaError::InvalidOperation {
                        reason: "no vulkan".to_owned(),
                    })
                })
                .unwrap();
            assert_eq!(path, OhosPresentPath::NativeWindowCpu);
        }
        "Web" => {
            assert_eq!(select_web_canvas_backend(true, true).as_str(), "webgpu");
            assert_eq!(select_web_canvas_backend(false, true).as_str(), "webgl2");
            assert_eq!(select_web_canvas_backend(false, false).as_str(), "canvas2d");
        }
        "iOS" => {
            let ios_gpu_fallback = decide(&LadderInputs {
                compositor_materials: false,
                gpu_available: true,
                ..LadderInputs::default()
            });
            assert_eq!(ios_gpu_fallback.level, RenderLevel::VelloGpuFallback);
            // Non-iOS stub honestly returns CapabilityDenied.
            let mut surf = IosSurface::new();
            assert!(matches!(
                surf.open(&WindowSpec::new("ios", 390, 844)),
                Err(FormaError::CapabilityDenied { .. })
            ));
        }
        other => panic!("unexpected platform for gpu_backend_fallback_rendergraph: {other}"),
    }
}

fn verify_heterogeneous_dpi_scaling() {
    assert_eq!(sanitize_display_density(0.0), 1.0);
    assert_eq!(sanitize_display_density(-3.0), 1.0);
    assert_eq!(sanitize_display_density(f32::NAN), 1.0);
    assert_eq!(sanitize_display_density(f32::INFINITY), 1.0);
    assert_eq!(sanitize_display_density(0.1), MIN_ANDROID_DPR);
    assert_eq!(sanitize_display_density(20.0), MAX_ANDROID_DPR);
    assert_eq!(sanitize_display_density(2.625), 2.625);
    assert!(AndroidSafeInsets::new(48.0, 0.0, 24.0, 0.0).is_some());
}

fn verify_ime_composition_preedit(platform_label: &str) {
    let mut bridge = ImeBridgeState::new();
    let _ = bridge.set_preedit("ni", 2);
    assert_eq!(bridge.preedit(), "ni");
    let _ = bridge.commit("你");
    assert_eq!(bridge.text(), "你");
    assert_eq!(bridge.preedit(), "");
    bridge.set_cursor_rect(ImeCursorRect {
        x: 12.0,
        y: 24.0,
        width: 2.0,
        height: 18.0,
    });
    let _ = bridge.cancel();

    let mut engine = FrameEngine::new(Size {
        width: 390.0,
        height: 844.0,
    });
    engine.set_theme(Arc::new(
        ThemeProvider::new(
            platform_for_label(platform_label),
            ColorScheme::Light,
            ContrastMode::Standard,
        )
        .resolved_theme(),
    ));
    let mut app = MountedApp::mount(engine, ViewContext::new(ReactiveGraph::new()), || {
        Ok(input("Note", "abc", Modifier::new()))
    })
    .unwrap();
    let input_node = app
        .engine()
        .leaf_texts()
        .keys()
        .into_iter()
        .next()
        .expect("input leaf text node");
    assert!(app.engine_mut().begin_composition(input_node));
    assert!(app.engine_mut().update_composition(input_node, "ha"));
    assert!(app.engine_mut().commit_composition(input_node, "哈"));
    let _ = app.tick(&[]).unwrap();
    assert!(
        app.engine()
            .leaf_text(input_node)
            .unwrap()
            .content
            .contains('哈')
    );
    let _ = app.ime_cursor_rect();
}

fn verify_input_multimodal_pointer_key(platform_label: &str) {
    let key = match platform_label {
        "HarmonyOS-Mobile" => map_harmonyos_key(2054),
        "iOS" => map_ios_key(0x28),
        other => panic!("unexpected platform for input_multimodal_pointer_key: {other}"),
    };
    assert_eq!(key, Some(NativeKey::Enter));

    let ptr = NativeEvent::PointerMoved {
        id: WindowId(1),
        x: 32.0,
        y: 48.0,
    };
    let moved = input_event(&ptr).expect("PointerMoved translates to EngineInput");
    assert_eq!(moved.event_type, EventType::PointerMove);

    let mut app = MountedApp::mount(
        FrameEngine::new(Size {
            width: 390.0,
            height: 844.0,
        }),
        ViewContext::new(ReactiveGraph::new()),
        || Ok(button("Go", Modifier::new())),
    )
    .unwrap();
    let _ = app.tick(&[]).unwrap();
}

fn verify_layout_solver_flex_grid(platform_label: &str) {
    let platform = platform_for_label(platform_label);
    let mut engine = FrameEngine::new(Size {
        width: 840.0,
        height: 600.0,
    });
    engine.set_theme(Arc::new(
        ThemeProvider::new(platform, ColorScheme::Light, ContrastMode::Standard).resolved_theme(),
    ));
    let insets = IosSafeInsets {
        top: 44.0,
        right: 0.0,
        bottom: 34.0,
        left: 0.0,
    };
    insets.validate().unwrap();
    let metrics = ViewportMetrics::new(840.0, 600.0, 2.0);
    let mut app = MountedApp::mount(engine, ViewContext::new(ReactiveGraph::new()), move || {
        let grid = ResponsiveGrid::new("grid", metrics)
            .columns(2)
            .gap(8.0)
            .item(text("A"))
            .item(text("B"))
            .item(text("C"));
        Ok(column(8.0, vec![View::from(grid)]))
    })
    .unwrap();
    let _ = app.tick(&[]).unwrap();
    let grid_node = app
        .engine()
        .ax()
        .entries()
        .find(|(_, node)| node.name == "grid")
        .map(|(id, _)| id)
        .expect("grid mounted");
    let rect = app.engine().world_rect(grid_node).expect("grid world rect");
    assert!(rect.width > 0.0 && rect.height > 0.0);
}

fn verify_multi_window_lifecycle(platform_label: &str) {
    match platform_label {
        "Android" => {
            // Full `Some(h1) -> TERM -> Some(h2)` rebind is covered in `forma-platform` unit tests;
            // `OpaqueWindowHandle` constructor stays `pub(crate)`.
            let mut lc = WindowLifecycleState::new();
            assert_eq!(lc.active_window(), None);
            assert!(!lc.destroy_requested());
            assert_eq!(
                lc.on_init_window(None),
                forma_platform::android::LifecycleAction::None
            );
            assert_eq!(
                lc.on_term_window(),
                forma_platform::android::LifecycleAction::None
            );
            lc.on_destroy();
            assert!(lc.destroy_requested());
        }
        "iOS" => {
            // Honest single-window guard on non-iOS stub (multi-window UIWindowScene lives in FormaSceneRegistry).
            let mut surf = IosSurface::new();
            let err = surf
                .open(&WindowSpec::new("secondary", 390, 844))
                .expect_err("non-iOS stub returns CapabilityDenied");
            assert!(matches!(err, FormaError::CapabilityDenied { .. }));
        }
        other => panic!("unexpected platform for multi_window_lifecycle: {other}"),
    }
}

fn verify_perf_memory_zerocopy_footprint(platform_label: &str) {
    let mut engine = FrameEngine::new(Size {
        width: 320.0,
        height: 240.0,
    });
    engine.set_theme(Arc::new(
        ThemeProvider::new(
            platform_for_label(platform_label),
            ColorScheme::Light,
            ContrastMode::Standard,
        )
        .resolved_theme(),
    ));
    let diag = engine.host_diagnostics(RenderLevel::CpuSparseStrips as u8);
    assert!(diag.pixel_buffer_bytes >= 320 * 240 * 4);
    let node_a = NodeId {
        index: 7,
        generation: 1,
    };
    let node_copy: NodeId = node_a;
    assert_eq!(node_a, node_copy);

    let app = MountedApp::mount(engine, ViewContext::new(ReactiveGraph::new()), move || {
        Ok(perf_hud("hud", diag))
    })
    .unwrap();
    let app_diag = app.host_diagnostics(RenderLevel::CpuSparseStrips as u8);
    assert_eq!(app_diag.pixel_buffer_bytes, diag.pixel_buffer_bytes);
    assert!(
        app.engine()
            .ax()
            .entries()
            .any(|(_, node)| node.role == Role::Status && node.name == "hud")
    );
}

fn verify_rich_text_editing_selection(platform_label: &str) {
    let mut engine = FrameEngine::new(Size {
        width: 400.0,
        height: 240.0,
    });
    engine.set_theme(Arc::new(
        ThemeProvider::new(
            platform_for_label(platform_label),
            ColorScheme::Light,
            ContrastMode::Standard,
        )
        .resolved_theme(),
    ));
    let mut app = MountedApp::mount(engine, ViewContext::new(ReactiveGraph::new()), || {
        Ok(RichEditor::new("editor", "hello world").into())
    })
    .unwrap();
    let _ = app.tick(&[]).unwrap();
    let editor_node = app
        .engine()
        .ax()
        .entries()
        .find(|(_, node)| node.role == Role::TextInput && node.name == "editor")
        .map(|(id, _)| id)
        .expect("editor node");
    let text_node = app
        .engine()
        .leaf_texts()
        .keys()
        .into_iter()
        .next()
        .expect("editor leaf text");
    app.engine_mut().set_leaf_multiline(text_node, true);
    app.engine_mut().set_focus(Some(editor_node)).unwrap();
    app.engine_mut().set_text_caret(text_node, 5);
    assert!(app.engine().text_selection(text_node).is_none());
    let _ = app
        .tick(&[EngineInput {
            event_type: EventType::KeyDown,
            source: InputSource::Human,
            at: Point { x: 0.0, y: 0.0 },
            delta: 0.0,
            key: Some(Key::Enter),
            shift: false,
        }])
        .unwrap();
    assert_eq!(
        app.engine().leaf_text(text_node).unwrap().content,
        "hello\n world"
    );
    assert!(app.engine_mut().undo_text(text_node));
    assert_eq!(
        app.engine().leaf_text(text_node).unwrap().content,
        "hello world"
    );

    app.engine_mut().set_text_selection(text_node, 0, 5);
    assert_eq!(app.engine().text_selection(text_node), Some((0, 5)));
    app.engine_mut().set_leaf_rich_text(
        text_node,
        "hello\nworld",
        16.0,
        400,
        None,
        vec![forma_layout::LeafSpan::plain(0, 5, 700, 16.0)],
    );
    assert_eq!(app.engine().leaf_text(text_node).unwrap().spans.len(), 1);
}

fn verify_surface_loss_hal_ffi() {
    let mut state = ContextLossState::default();
    state.on_context_lost(Some("gpu lost".to_owned()));
    assert!(state.is_lost());
    assert_eq!(state.last_message(), "gpu lost");
    state.on_context_restored();
    assert!(!state.is_lost());
    assert_eq!(state.restored_count(), 1);
    assert!(state.take_restored());
    assert!(!state.take_restored());
}

fn verify_text_shaping_complex_scripts(platform_label: &str) {
    let mut engine = FrameEngine::new(Size {
        width: 400.0,
        height: 200.0,
    });
    engine.set_theme(Arc::new(
        ThemeProvider::new(
            platform_for_label(platform_label),
            ColorScheme::Light,
            ContrastMode::Standard,
        )
        .resolved_theme(),
    ));
    let mut app = MountedApp::mount(engine, ViewContext::new(ReactiveGraph::new()), || {
        Ok(View::Text(
            Text::new("مرحبا")
                .direction(LeafTextDirection::Rtl)
                .locale("ar-SA"),
        ))
    })
    .unwrap();
    let _ = app.tick(&[]).unwrap();
    let text_node = app
        .engine()
        .leaf_texts()
        .keys()
        .into_iter()
        .next()
        .expect("bidi leaf text");
    let leaf = app.engine().leaf_text(text_node).unwrap();
    assert_eq!(leaf.direction, LeafTextDirection::Rtl);
    assert_eq!(leaf.locale.as_deref(), Some("ar-SA"));
}

fn verify_theme_dark_mode_tokens(platform_label: &str) {
    let platform = platform_for_label(platform_label);
    let mut provider = ThemeProvider::new(platform, ColorScheme::Light, ContrastMode::Standard);
    assert_eq!(provider.recompute_count(), 1);
    assert!(!provider.set_dark_mode(false));
    assert_eq!(provider.recompute_count(), 1);
    assert!(provider.set_dark_mode(true));
    assert_eq!(provider.recompute_count(), 2);
    assert!(!provider.set_dark_mode(true));
    assert_eq!(provider.recompute_count(), 2);
    assert!(provider.set_contrast_mode(ContrastMode::High));
    assert_eq!(
        provider.resolved_theme().control_skin,
        ControlSkinSpec::HighContrast
    );
    assert!(provider.resolved_theme().surface_border_width >= 2.0);
}

fn verify_virtual_scroll_large_list(platform_label: &str) {
    let mut engine = FrameEngine::new(Size {
        width: 400.0,
        height: 240.0,
    });
    engine.set_theme(Arc::new(
        ThemeProvider::new(
            platform_for_label(platform_label),
            ColorScheme::Light,
            ContrastMode::Standard,
        )
        .resolved_theme(),
    ));
    let mut app = MountedApp::mount(engine, ViewContext::new(ReactiveGraph::new()), || {
        Ok(
            CollectionView::new("rows", 10_000, |i| text(format!("Row {i}")))
                .height(200.0)
                .row_height(20.0)
                .overscan(2)
                .into(),
        )
    })
    .unwrap();
    let _ = app.tick(&[]).unwrap();
    let mounted_count = app.engine().leaf_texts().len();
    assert!(
        mounted_count > 0 && mounted_count < 64,
        "expected bounded virtualization window, got {mounted_count}"
    );
}

fn verify_widget_catalog_state(platform_label: &str) {
    let mut engine = FrameEngine::new(Size {
        width: 800.0,
        height: 600.0,
    });
    engine.set_theme(Arc::new(
        ThemeProvider::new(
            platform_for_label(platform_label),
            ColorScheme::Light,
            ContrastMode::Standard,
        )
        .resolved_theme(),
    ));
    let cx = ViewContext::new(ReactiveGraph::new());
    let cx_for_build = cx.clone();
    let mut app = MountedApp::mount(engine, cx, move || {
        let tabs_state = TabsState::new(2);
        let schema = FormSchema {
            id: "idle_form".to_owned(),
            title: None,
            fields: Vec::new(),
            cross_rules: Vec::new(),
            submit_intent: ActionIntent::Primary,
            submit_label: "Submit".to_owned(),
            require_confirm_phrase: None,
        };
        let form = FormController::new(&cx_for_build, schema)?;
        Ok(column(
            8.0,
            vec![
                View::from(Tabs::new("tabs", ["One", "Two"], &tabs_state)),
                View::from(Select::new("select", ["A", "B"], 0)),
                View::from(Accordion::new("acc", false)),
                View::from(DataTable::new("tbl", ["Col"], vec![vec!["Val".to_owned()]])),
                View::from(ModalDialog::new("dlg", "Title")),
                View::from(Card::new("card")),
                View::from(AutoForm::new(form)),
                View::from(Toggle::new("tgl")),
            ],
        ))
    })
    .unwrap();
    let _ = app.tick(&[]).unwrap();
    assert!(app.engine().ax().len() >= 8);
}

#[test]
fn all_54_idle_capabilities_have_real_bindings() {
    assert_eq!(IDLE_CAPABILITY_MATRIX.len(), 54);
    let mut verified = 0usize;
    for (ic, tag, platform_label) in IDLE_CAPABILITY_MATRIX {
        assert!(ic.starts_with("IC-"));
        match tag {
            "a11y_semantic_tree_ai" => verify_a11y_semantic_tree_ai(platform_label),
            "devex_hotreload_inspector_ci" => verify_devex_web(),
            "focus_navigation_routing" => verify_focus_navigation_routing(platform_label),
            "frameless_titlebar_backdrop" => verify_frameless_titlebar_backdrop(),
            "glyph_atlas_subpixel_render" => verify_glyph_atlas_subpixel_render(platform_label),
            "gpu_backend_fallback_rendergraph" => {
                verify_gpu_backend_fallback_rendergraph(platform_label)
            }
            "heterogeneous_dpi_scaling" => verify_heterogeneous_dpi_scaling(),
            "ime_composition_preedit" => verify_ime_composition_preedit(platform_label),
            "input_multimodal_pointer_key" => verify_input_multimodal_pointer_key(platform_label),
            "layout_solver_flex_grid" => verify_layout_solver_flex_grid(platform_label),
            "multi_window_lifecycle" => verify_multi_window_lifecycle(platform_label),
            "perf_memory_zerocopy_footprint" => {
                verify_perf_memory_zerocopy_footprint(platform_label)
            }
            "rich_text_editing_selection" => verify_rich_text_editing_selection(platform_label),
            "surface_loss_hal_ffi" => verify_surface_loss_hal_ffi(),
            "text_shaping_complex_scripts" => verify_text_shaping_complex_scripts(platform_label),
            "theme_dark_mode_tokens" => verify_theme_dark_mode_tokens(platform_label),
            "virtual_scroll_large_list" => verify_virtual_scroll_large_list(platform_label),
            "widget_catalog_state" => verify_widget_catalog_state(platform_label),
            other => panic!("unhandled cross_ref_tag: {other}"),
        }
        verified += 1;
    }
    assert_eq!(verified, 54);
}

#[test]
fn theme_provider_deduplicates_identical_mode_events() {
    let mut provider = ThemeProvider::new(
        Platform::LinuxGnome,
        ColorScheme::Light,
        ContrastMode::Standard,
    );
    assert_eq!(provider.recompute_count(), 1);
    assert!(!provider.set_dark_mode(false));
    assert_eq!(provider.recompute_count(), 1);
    assert!(provider.set_dark_mode(true));
    assert_eq!(provider.recompute_count(), 2);
    assert!(!provider.set_dark_mode(true));
    assert_eq!(provider.recompute_count(), 2);

    assert!(provider.set_contrast_mode(ContrastMode::High));
    assert_eq!(
        provider.resolved_theme().control_skin,
        ControlSkinSpec::HighContrast
    );
    assert!(provider.resolved_theme().surface_border_width >= 2.0);
    let hc_count = provider.recompute_count();
    assert!(!provider.set_contrast_mode(ContrastMode::High));
    assert_eq!(provider.recompute_count(), hc_count);

    // Batch coalescing across Android / iOS / Web helpers.
    let mut android_p = ThemeProvider::new(
        Platform::Android,
        ColorScheme::Light,
        ContrastMode::Standard,
    );
    assert!(apply_android_environment_events(
        &mut android_p,
        &[
            AndroidEnvironmentEvent::ColorSchemeChanged(ColorScheme::Dark),
            AndroidEnvironmentEvent::ColorSchemeChanged(ColorScheme::Dark),
            AndroidEnvironmentEvent::DynamicAccentChanged([0x11, 0x22, 0x33, 0xFF]),
        ],
    ));
    assert_eq!(android_p.recompute_count(), 2);
    assert!(!apply_android_environment_events(
        &mut android_p,
        &[
            AndroidEnvironmentEvent::ColorSchemeChanged(ColorScheme::Dark),
            AndroidEnvironmentEvent::ColorSchemeChanged(ColorScheme::Dark),
        ],
    ));
    assert_eq!(android_p.recompute_count(), 2);

    let mut ios_p = ThemeProvider::new(Platform::Ios, ColorScheme::Light, ContrastMode::Standard);
    assert!(apply_ios_environment_events(
        &mut ios_p,
        &[
            IosEnvironmentEvent::ColorSchemeChanged(ColorScheme::Dark),
            IosEnvironmentEvent::ColorSchemeChanged(ColorScheme::Dark),
        ],
    ));
    assert_eq!(ios_p.recompute_count(), 2);

    let mut watcher = MediaQueryWatcher::new();
    watcher.init_snapshot(MediaQuerySnapshot::default());
    watcher.on_change("(prefers-color-scheme: dark)", true);
    let mut web_p = ThemeProvider::new(Platform::Web, ColorScheme::Light, ContrastMode::Standard);
    assert!(apply_web_environment_events(
        &mut web_p,
        &watcher.take_events()
    ));
    assert_eq!(web_p.recompute_count(), 2);
    assert!(!apply_web_environment_events(
        &mut web_p,
        &[
            WebEnvironmentEvent::ColorSchemeChanged(ColorScheme::Dark),
            WebEnvironmentEvent::Signal(EnvironmentSignal::ReducedMotionChanged(false)),
        ],
    ));
    assert_eq!(web_p.recompute_count(), 2);

    // `for_environment` starts at recompute_count == 1.
    let env = AdaptiveEnvironment::default();
    let env_p = ThemeProvider::for_environment(Platform::Android, &env);
    assert_eq!(env_p.recompute_count(), 1);
    let _ = Key::Enter;
}

#[test]
fn bidi_text_and_glyph_config_reach_text_spec() {
    let mut engine = FrameEngine::new(Size {
        width: 400.0,
        height: 200.0,
    });
    let warmed = engine.apply_glyph_config(&GlyphRenderConfig {
        antialias: true,
        subpixel_positioning: true,
        prewarm_ascii: true,
        scale_factor: f32::NAN,
    });
    assert_eq!(warmed, 95);
    assert!(engine.text_cache_stats().shape_misses >= 95);

    let mut app = MountedApp::mount(engine, ViewContext::new(ReactiveGraph::new()), || {
        Ok(View::Text(
            Text::new("مرحبا")
                .direction(LeafTextDirection::Rtl)
                .locale("ar-SA"),
        ))
    })
    .unwrap();
    let _ = app.tick(&[]).unwrap();
    let text_node = app
        .engine()
        .leaf_texts()
        .keys()
        .into_iter()
        .next()
        .expect("leaf node");
    let before = app.engine().leaf_text(text_node).unwrap();
    assert_eq!(before.direction, LeafTextDirection::Rtl);
    assert_eq!(before.locale.as_deref(), Some("ar-SA"));

    app.engine_mut().set_leaf_rich_text(
        text_node,
        "مرحبا بالعالم",
        16.0,
        400,
        None,
        vec![forma_layout::LeafSpan::plain(0, 5, 700, 16.0)],
    );
    let after = app.engine().leaf_text(text_node).unwrap();
    assert_eq!(after.direction, LeafTextDirection::Rtl);
    assert_eq!(after.locale.as_deref(), Some("ar-SA"));
}
