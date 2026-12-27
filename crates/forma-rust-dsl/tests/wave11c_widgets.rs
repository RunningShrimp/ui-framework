//! Wave 11C Task 5 integration tests for Batch 1 widget consolidation.
#![allow(clippy::unwrap_used, clippy::expect_used)]

use std::sync::Arc;
use std::sync::atomic::{AtomicUsize, Ordering};

use forma_design::{
    PartId, PartStyle, SafeAreaInsets, TabsState, ToastQueueState, ViewportMetrics,
};
use forma_kernel::{
    AdaptiveEnvironment, AxStates, COLOR_ROLE_COUNT, ColorRole, EventType, InputSource, Key, Paint,
    PointerPrecision, ReactiveGraph, ResolvedTokenSet, Role, SceneItem,
};
use forma_layout::{Point, Size};
use forma_runtime::{EngineInput, FrameEngine, GestureOutcome, GesturePhase, SizeSpec};
use forma_rust_dsl::widgets::{ACCORDION_STATE_KEY, TABS_STATE_KEY};
use forma_rust_dsl::{
    Accordion, AdaptiveShell, AlertBanner, Avatar, AvatarGroup, Badge, BadgeTone, BottomSheet,
    Breadcrumb, Button, Card, CommandItem, CommandPalette, CompoundWidget, ConfirmPopover,
    ContainerQueryBox, ContextMenu, Controllable, Drawer, DrawerSide, Element, EmptyState, MenuBar,
    MenuEntry, ModalDialog, Modifier, MountedApp, Pagination, PartOverride, Popover, ProgressBar,
    ResponsiveGrid, Select, SheetDetent, Skeleton, Slot, SplitPane, StatusDot, Stepper, Tabs, Text,
    ToastStack, Tooltip, View, bind, mount, sync_mounted,
};

fn test_engine() -> FrameEngine {
    FrameEngine::new(Size {
        width: 800.0,
        height: 600.0,
    })
}

fn token_set(border: [u8; 4], accent: [u8; 4], surface: [u8; 4]) -> ResolvedTokenSet {
    let mut colors = [[0u8; 4]; COLOR_ROLE_COUNT];
    colors[ColorRole::Background.index()] = surface;
    colors[ColorRole::Surface.index()] = surface;
    colors[ColorRole::Elevated.index()] = surface;
    colors[ColorRole::Border.index()] = border;
    colors[ColorRole::Accent.index()] = accent;
    colors[ColorRole::OnAccent.index()] = [255, 255, 255, 255];
    colors[ColorRole::Text.index()] = [20, 20, 20, 255];
    colors[ColorRole::TextMuted.index()] = [110, 110, 110, 255];
    colors[ColorRole::Success.index()] = [16, 185, 129, 255];
    colors[ColorRole::Warning.index()] = [245, 158, 11, 255];
    colors[ColorRole::Info.index()] = [59, 130, 246, 255];
    colors[ColorRole::Danger.index()] = [239, 68, 68, 255];
    ResolvedTokenSet::from_colors(colors)
}

fn key_input(key: Key) -> EngineInput {
    EngineInput {
        event_type: EventType::KeyDown,
        source: InputSource::Human,
        at: Point { x: 0.0, y: 0.0 },
        delta: 0.0,
        key: Some(key),
        shift: false,
    }
}

fn click_at(at: Point<f32>) -> [EngineInput; 2] {
    [
        EngineInput {
            event_type: EventType::PointerDown,
            source: InputSource::Human,
            at,
            delta: 0.0,
            key: None,
            shift: false,
        },
        EngineInput {
            event_type: EventType::PointerUp,
            source: InputSource::Human,
            at,
            delta: 0.0,
            key: None,
            shift: false,
        },
    ]
}

#[test]
fn display_and_navigation_resolve_dark_and_high_contrast_without_fallback() {
    let light = token_set(
        [200, 205, 215, 255],
        [37, 99, 235, 255],
        [250, 250, 252, 255],
    );
    let dark = token_set([60, 68, 82, 255], [96, 165, 250, 255], [24, 26, 32, 255]);
    let hc = token_set([255, 255, 0, 255], [0, 255, 255, 255], [0, 0, 0, 255]);

    assert_ne!(light.get(ColorRole::Border), dark.get(ColorRole::Border));
    assert_ne!(light.get(ColorRole::Accent), dark.get(ColorRole::Accent));

    let tabs_state = TabsState::new(2);
    let view: View = Element::column(8.0)
        .push(Card::new("ThemedCard").push(Text::new("Body")))
        .push(Badge::new("LIVE").tone(BadgeTone::Accent))
        .push(Tabs::new("ThemedTabs", ["One", "Two"], &tabs_state))
        .push(Accordion::new("ThemedAcc", false).push(Text::new("Hidden")))
        .into();

    let mut engine = test_engine();
    let mounted = mount(&mut engine, None, &view).unwrap();
    sync_mounted(&mut engine, &mounted).unwrap();
    let graph = ReactiveGraph::new();

    for tokens in [light, dark, hc] {
        engine.set_resolved_tokens(tokens);
        engine.tick(&graph, mounted.root).unwrap();
        let scene = engine.record_scene(mounted.root).unwrap();

        let expected_border = tokens.get(ColorRole::Border);
        let expected_accent = tokens.get(ColorRole::Accent);

        assert!(
            scene.items.iter().any(|item| matches!(
                item,
                SceneItem::RoundedRect { border: Some(s), .. } if s.color == expected_border
            )),
            "expected border {expected_border:?} in scene"
        );
        assert!(
            scene.items.iter().any(|item| matches!(
                item,
                SceneItem::RoundedRect { fill: Paint::Solid(c), .. } if *c == expected_accent
            )),
            "expected accent fill {expected_accent:?} in scene (badge + active tab indicator)"
        );
    }
}

#[test]
fn all_overlay_widgets_use_portal_stack_swallow_outside_click_and_restore_focus() {
    let graph = ReactiveGraph::new();

    // 1. All 9 overlay widgets register on FrameEngine::overlay_stack.
    let mut engine = test_engine();
    let mut queue = ToastQueueState::new(3);
    queue.push("Saved", 3000, true);
    let overlays_view: View = Element::column(8.0)
        .push(Select::new("Country", ["CN", "US"], 0).open(true))
        .push(Popover::new("Pop", "Info"))
        .push(Tooltip::new("TipAnchor", "Hint"))
        .push(ConfirmPopover::new("ConfirmPop", "Delete?", "Sure?"))
        .push(ModalDialog::new("Dlg", "Title").action(Button::new("Ok").action("ok")))
        .push(CommandPalette::new(
            "Cmd",
            "",
            vec![CommandItem::new("a", "Alpha")],
        ))
        .push(
            Drawer::new("Draw", "Details")
                .side(DrawerSide::Right)
                .width(240.0)
                .close_action("draw:close"),
        )
        .push(
            BottomSheet::new("Sheet", "Filters")
                .detent(SheetDetent::Peek)
                .close_action("sheet:close"),
        )
        .push(ToastStack::from_queue("Toasts", &queue))
        .into();

    let mounted = mount(&mut engine, None, &overlays_view).unwrap();
    sync_mounted(&mut engine, &mounted).unwrap();
    assert_eq!(
        engine.overlay_count(),
        9,
        "all 9 overlay widgets must push to portal stack"
    );

    // 2. Outside click on Drawer / BottomSheet / CommandPalette swallows underlying click,
    //    and Escape pops overlay + restores pre-open focus.
    let cases: Vec<(&str, View)> = vec![
        (
            "Drawer",
            Drawer::new("Drawer", "Inspector")
                .side(DrawerSide::Right)
                .width(220.0)
                .close_action("d:close")
                .into(),
        ),
        (
            "BottomSheet",
            BottomSheet::new("Sheet", "Options")
                .detent(SheetDetent::Peek)
                .close_action("s:close")
                .into(),
        ),
        (
            "CommandPalette",
            CommandPalette::new("Palette", "", vec![CommandItem::new("run", "Run Build")])
                .width(300.0)
                .close_action("c:close")
                .into(),
        ),
    ];

    for (label, overlay_view) in cases {
        let mut eng = test_engine();
        let hits = Arc::new(AtomicUsize::new(0));
        let base_view: View = Element::column(8.0)
            .push(Button::new("Trigger").action("trigger"))
            .push(Button::new("Underlying").action("underlying"))
            .into();
        let base = mount(&mut eng, None, &base_view).unwrap();
        sync_mounted(&mut eng, &base).unwrap();
        let under_ref = base
            .actions
            .iter()
            .find(|a| a.name == "underlying")
            .unwrap();
        let hits_cl = Arc::clone(&hits);
        bind(&mut eng, under_ref, move || {
            hits_cl.fetch_add(1, Ordering::SeqCst);
        })
        .unwrap();
        let trigger_node = base
            .actions
            .iter()
            .find(|a| a.name == "trigger")
            .unwrap()
            .node;
        eng.tick(&graph, base.root).unwrap();
        eng.set_focus(Some(trigger_node)).unwrap();
        let under_rect = eng.world_rect(under_ref.node).unwrap();

        // Mount overlay and push to portal stack.
        let ov = mount(&mut eng, Some(base.root), &overlay_view).unwrap();
        sync_mounted(&mut eng, &ov).unwrap();
        assert_eq!(eng.overlay_count(), 1, "{label} should push 1 overlay");
        eng.tick(&graph, base.root).unwrap();

        // Click outside on underlying button coordinates: must NOT fire underlying button.
        let outside = Point {
            x: under_rect.x + under_rect.width * 0.5,
            y: under_rect.y + under_rect.height * 0.5,
        };
        eng.tick_with_inputs(&graph, base.root, &click_at(outside))
            .unwrap();
        assert_eq!(
            hits.load(Ordering::SeqCst),
            0,
            "{label} must swallow outside click without firing underlying button"
        );

        // Re-open if outside click dismissed it, then press Escape and assert focus returns.
        if eng.overlay_count() == 0 {
            sync_mounted(&mut eng, &ov).unwrap();
            assert_eq!(eng.overlay_count(), 1, "{label} re-push");
        }
        eng.tick_with_inputs(&graph, base.root, &[key_input(Key::Escape)])
            .unwrap();
        assert_eq!(eng.overlay_count(), 0, "{label} should pop on Escape");
        assert_eq!(
            eng.focus(),
            Some(trigger_node),
            "{label} should restore pre-open focus on Escape"
        );
    }
}

#[test]
fn uncontrolled_tabs_and_accordion_persist_fsm_in_state_store() {
    let graph = ReactiveGraph::new();
    let mut app = MountedApp::new(
        Size {
            width: 800.0,
            height: 600.0,
        },
        graph,
        || {
            Element::column(8.0)
                .push(Tabs::uncontrolled("MainTabs", ["One", "Two", "Three"], 0))
                .push(Accordion::uncontrolled("Details", false).push(Text::new("Expanded Secret")))
                .into()
        },
    )
    .unwrap();

    // Find tab 2 ("Three") and accordion header ("Details").
    let tab2_node = app
        .mounted()
        .semantics
        .iter()
        .find(|s| s.role == Role::Tab && s.name == "Three")
        .unwrap()
        .node;
    let tab2_rect = app.engine().world_rect(tab2_node).unwrap();
    app.tick(&click_at(Point {
        x: tab2_rect.x + tab2_rect.width * 0.5,
        y: tab2_rect.y + tab2_rect.height * 0.5,
    }))
    .unwrap();

    // Re-render the exact same uncontrolled view tree.
    app.refresh().unwrap();
    app.tick(&[]).unwrap();

    let tabs_root = app
        .mounted()
        .semantics
        .iter()
        .find(|s| s.role == Role::TabList && s.name == "MainTabs")
        .unwrap()
        .node;
    let saved_tabs = app
        .engine()
        .state_store()
        .get(tabs_root, &TABS_STATE_KEY)
        .expect("TabsState should persist in NodeStateStore");
    assert_eq!(saved_tabs.selected(), 2);

    let tab2_after = app
        .mounted()
        .semantics
        .iter()
        .find(|s| s.role == Role::Tab && s.name == "Three")
        .unwrap()
        .node;
    assert!(
        app.engine()
            .ax()
            .states(tab2_after)
            .unwrap()
            .intersects(AxStates::SELECTED),
        "tab 2 should remain SELECTED after re-render"
    );

    // Now click the Accordion header to expand it and re-render the same view tree.
    let acc_header = app
        .mounted()
        .semantics
        .iter()
        .find(|s| s.role == Role::Button && s.name == "Details")
        .unwrap()
        .node;
    let acc_rect = app.engine().world_rect(acc_header).unwrap();
    app.tick(&click_at(Point {
        x: acc_rect.x + acc_rect.width * 0.5,
        y: acc_rect.y + acc_rect.height * 0.5,
    }))
    .unwrap();
    app.refresh().unwrap();
    app.tick(&[]).unwrap();

    let acc_root = app
        .mounted()
        .semantics
        .iter()
        .find(|s| s.name == "Details Accordion")
        .unwrap()
        .node;
    let saved_acc = app
        .engine()
        .state_store()
        .get(acc_root, &ACCORDION_STATE_KEY)
        .expect("OverlayState should persist in NodeStateStore");
    assert!(
        saved_acc.is_open(),
        "Accordion should stay expanded after re-render"
    );
    assert!(
        app.mounted()
            .semantics
            .iter()
            .any(|s| s.name == "Expanded Secret"),
        "Accordion body should remain visible when persisted open"
    );
}

#[test]
fn compound_select_slots_preserve_combobox_role_and_ei01_hit_floor() {
    let select = Select::new("Country", ["CN", "US"], 0)
        .selected_controllable(Controllable::default_value(Some(0)))
        .open(true)
        .leading(Slot::new(Text::caption("L")))
        .trailing(Slot::new(Text::caption("T")))
        .empty(Slot::new(Text::caption("No options")))
        .header(Slot::new(Text::caption("Pick one")))
        .footer(Slot::new(Text::caption("End")))
        .item_renderer(Arc::new(|idx, label, selected| {
            Text::new(format!("{idx}:{label}:{selected}")).into()
        }))
        .part(
            PartId::Trigger,
            PartOverride::Modifier(Modifier::new().height(SizeSpec::Fixed(10.0))),
        )
        .part(
            PartId::Popup,
            PartOverride::Style(PartStyle {
                fill: Some(ColorRole::Elevated),
                ..PartStyle::default()
            }),
        );

    let mut engine = test_engine();
    let _ = engine.set_adaptive_environment(AdaptiveEnvironment {
        primary_pointer: PointerPrecision::Coarse,
        ..AdaptiveEnvironment::default()
    });
    let view: View = select.into();
    let mounted = mount(&mut engine, None, &view).unwrap();
    sync_mounted(&mut engine, &mounted).unwrap();
    let graph = ReactiveGraph::new();
    engine.tick(&graph, mounted.root).unwrap();

    let combo = mounted
        .semantics
        .iter()
        .find(|s| s.role == Role::ComboBox)
        .expect("Select must keep Role::ComboBox");
    assert!(!combo.name.is_empty());

    let trigger = mounted
        .actions
        .iter()
        .find(|a| a.name == "Country:toggle")
        .expect("Select trigger action")
        .node;
    let slop = engine.slop_rect(trigger).expect("trigger slop rect");
    assert!(
        slop.height >= 48.0,
        "EI-01 Coarse pointer floor must keep hit height >= 48.0, got {}",
        slop.height
    );
}

#[test]
fn split_pane_drag_via_gesture_arena_clamps_ratio() {
    let mut split = SplitPane::new("MainSplit", 200.0, Text::new("L"), Text::new("R"))
        .ratio(0.5)
        .handle_action("split");
    let view: View = split.clone().into();
    let mut engine = test_engine();
    let mounted = mount(&mut engine, None, &view).unwrap();
    sync_mounted(&mut engine, &mounted).unwrap();
    let sash_node = mounted
        .actions
        .iter()
        .find(|a| a.name == "split:drag")
        .expect("split sash node")
        .node;
    assert!(
        mounted
            .gesture_callbacks
            .iter()
            .any(|g| g.node == sash_node),
        "SplitPane sash must register Gesture::Drag"
    );

    let outcome = GestureOutcome::Drag {
        node: sash_node,
        phase: GesturePhase::Changed,
        delta: Point { x: 400.0, y: 0.0 },
    };
    assert!(split.apply_drag_outcome(&outcome, sash_node, 800.0));
    assert!(
        (split.ratio.unwrap() - 0.9).abs() < f32::EPSILON,
        "ratio past 0.95 must clamp to 0.9, got {:?}",
        split.ratio
    );
}

#[test]
fn batch1_merged_widgets_smoke() {
    let mobile = ViewportMetrics::new(390.0, 844.0, 3.0).with_safe_area(SafeAreaInsets {
        top: 54.0,
        right: 0.0,
        bottom: 34.0,
        left: 0.0,
    });
    let view: View = Element::column(6.0)
        .push(Skeleton::bar(100.0, 10.0))
        .push(EmptyState::new("Empty", "None").cta(Button::new("Reset").action("reset")))
        .push(StatusDot::new(BadgeTone::Success).label("OK"))
        .push(AvatarGroup::new(
            "Team",
            vec![Avatar::new("Ada Lovelace"), Avatar::new("Grace Hopper")],
            1,
        ))
        .push(MenuBar::new("Menu", ["File", "Edit"]).action_prefix("mb"))
        .push(ContextMenu::new(
            "Ctx",
            vec![MenuEntry::item("copy", "Copy")],
        ))
        .push(ProgressBar::new("Job", 0.5).show_label(true))
        .push(AlertBanner::new(BadgeTone::Warning, "Warn", "Msg").dismiss_action("alert:x"))
        .push(Breadcrumb::new("BC", ["Home", "Docs"]).action_prefix("bc"))
        .push(Pagination::from_state(
            "PG",
            &forma_design::PaginationState::new(30, 10),
        ))
        .push(Stepper::new("ST", ["A", "B", "C"], 1).action_prefix("st"))
        .push(
            AdaptiveShell::new("Shell", mobile)
                .nav_items(vec!["Home".into(), "Settings".into()])
                .body(ResponsiveGrid::from_viewport("G", mobile).item(Text::new("Cell"))),
        )
        .push(ContainerQueryBox::new("CQ", 480.0, |c, _| {
            Element::new(Role::Generic, format!("{c:?}"))
        }))
        .into();

    let mut engine = test_engine();
    let mounted = mount(&mut engine, None, &view).unwrap();
    sync_mounted(&mut engine, &mounted).unwrap();
    assert!(mounted.semantics.iter().any(|s| s.role == Role::Navigation));
    assert!(mounted.semantics.iter().any(|s| s.role == Role::Menu));
    assert!(mounted.semantics.iter().any(|s| s.role == Role::Alert));
    assert!(
        mounted
            .semantics
            .iter()
            .any(|s| s.role == Role::ProgressBar)
    );
}

#[test]
fn uncontrolled_tabs_repeated_clicks_keep_listeners_after_refresh() {
    let graph = ReactiveGraph::new();
    let mut app = MountedApp::new(
        Size {
            width: 800.0,
            height: 600.0,
        },
        graph,
        || Tabs::uncontrolled("RepeatTabs", ["Alpha", "Beta", "Gamma"], 0).into(),
    )
    .unwrap();

    for (label, expected) in [("Beta", 1usize), ("Gamma", 2usize)] {
        let node = app
            .mounted()
            .semantics
            .iter()
            .find(|s| s.role == Role::Tab && s.name == label)
            .unwrap()
            .node;
        let rect = app.engine().world_rect(node).unwrap();
        app.tick(&click_at(Point {
            x: rect.x + rect.width * 0.5,
            y: rect.y + rect.height * 0.5,
        }))
        .unwrap();
        app.refresh().unwrap();
        app.tick(&[]).unwrap();

        let root = app
            .mounted()
            .semantics
            .iter()
            .find(|s| s.role == Role::TabList && s.name == "RepeatTabs")
            .unwrap()
            .node;
        let saved = app
            .engine()
            .state_store()
            .get(root, &TABS_STATE_KEY)
            .unwrap();
        assert_eq!(saved.selected(), expected, "click on {label} must persist");
    }
}

#[test]
fn trap_focus_activates_for_drawer_modal_sheet_and_modal_confirm_popover() {
    let cases: Vec<(&str, View, bool)> = vec![
        (
            "Drawer",
            Drawer::new("D", "Inspector").close_action("d:x").into(),
            true,
        ),
        (
            "ModalBottomSheet",
            BottomSheet::new("BS", "Filters").modal(true).into(),
            true,
        ),
        (
            "NonModalBottomSheet",
            BottomSheet::new("BS2", "Filters").modal(false).into(),
            false,
        ),
        (
            "ModalConfirmPopover",
            ConfirmPopover::new("CP", "Delete?", "Sure?")
                .modal(true)
                .into(),
            true,
        ),
        (
            "NonModalConfirmPopover",
            ConfirmPopover::new("CP2", "Delete?", "Sure?")
                .modal(false)
                .into(),
            false,
        ),
    ];

    for (label, view, expect_trap) in cases {
        let mut engine = test_engine();
        let mounted = mount(&mut engine, None, &view).unwrap();
        sync_mounted(&mut engine, &mounted).unwrap();
        assert_eq!(
            engine.active_focus_trap().is_some(),
            expect_trap,
            "{label} trap_focus mismatch"
        );
        assert!(engine.pop_overlay().is_some());
        assert!(
            engine.active_focus_trap().is_none(),
            "{label} focus trap must release on pop_overlay"
        );
    }
}

#[test]
fn tabs_delegate_and_custom_renderer_preserved_on_update() {
    use forma_design::{ControlKind, ControlStyleDelegate, ControlVisualState, FocusKind};
    use forma_kernel::FocusRingSpec;

    struct CustomTabDelegate;
    impl ControlStyleDelegate for CustomTabDelegate {
        fn paint_control(
            &self,
            _kind: ControlKind,
            _state: ControlVisualState,
            _tokens: &ResolvedTokenSet,
            rect: forma_kernel::Rect,
        ) -> Vec<SceneItem> {
            vec![SceneItem::Rect {
                rect,
                rgba: [12, 234, 156, 255],
                clip: None,
            }]
        }
        fn suggested_size(&self, _kind: ControlKind) -> (f32, f32) {
            (80.0, 32.0)
        }
        fn focus_ring_spec(&self, tokens: &ResolvedTokenSet) -> FocusRingSpec {
            FocusRingSpec {
                kind: FocusKind::Ring,
                width: 2.0,
                offset: 2.0,
                color: tokens.get(ColorRole::FocusRing),
            }
        }
        fn corner_radius(&self, _kind: ControlKind) -> f32 {
            4.0
        }
    }

    let graph = ReactiveGraph::new();
    let mut app = MountedApp::new(
        Size {
            width: 800.0,
            height: 600.0,
        },
        graph,
        || {
            Tabs::uncontrolled("StyledTabs", ["First", "Second"], 0)
                .part(
                    PartId::Tab,
                    PartOverride::Delegate(Arc::new(CustomTabDelegate)),
                )
                .tab_renderer(Arc::new(|_i, label, _sel| {
                    Text::new(label).color_role(ColorRole::Danger).into()
                }))
                .into()
        },
    )
    .unwrap();

    let second = app
        .mounted()
        .semantics
        .iter()
        .find(|s| s.role == Role::Tab && s.name == "Second")
        .unwrap()
        .node;
    let rect = app.engine().world_rect(second).unwrap();
    app.tick(&click_at(Point {
        x: rect.x + rect.width * 0.5,
        y: rect.y + rect.height * 0.5,
    }))
    .unwrap();

    let scene = app.engine().record_scene(app.root()).unwrap();
    assert!(
        scene.items.iter().any(|item| matches!(
            item,
            SceneItem::Rect { rgba, .. } if *rgba == [12, 234, 156, 255]
        )),
        "PartOverride::Delegate paint on PartId::Tab must not be overwritten"
    );
    let second_after = app
        .mounted()
        .semantics
        .iter()
        .find(|s| s.role == Role::Tab && s.name == "Second")
        .unwrap()
        .node;
    let child_text = app.engine().tree().children(second_after).unwrap()[0];
    assert_eq!(
        app.engine().color_role(child_text),
        Some(ColorRole::Danger),
        "custom tab_renderer text color_role must not be overwritten"
    );
}

#[test]
fn uncontrolled_tabs_skip_spurious_refresh_and_sync_grown_label_count() {
    use std::cell::RefCell;
    use std::rc::Rc;

    let builds = Rc::new(AtomicUsize::new(0));
    let labels = Rc::new(RefCell::new(vec!["A", "B"]));
    let builds_cl = Rc::clone(&builds);
    let labels_cl = Rc::clone(&labels);
    let graph = ReactiveGraph::new();
    let mut app = MountedApp::new(
        Size {
            width: 800.0,
            height: 600.0,
        },
        graph,
        move || {
            builds_cl.fetch_add(1, Ordering::SeqCst);
            let cur = labels_cl.borrow().clone();
            Tabs::uncontrolled("GrowTabs", cur, 0).into()
        },
    )
    .unwrap();

    let after_mount = builds.load(Ordering::SeqCst);
    let tab_a = app
        .mounted()
        .semantics
        .iter()
        .find(|s| s.role == Role::Tab && s.name == "A")
        .unwrap()
        .node;
    let rect_a = app.engine().world_rect(tab_a).unwrap();
    app.tick(&click_at(Point {
        x: rect_a.x + rect_a.width * 0.5,
        y: rect_a.y + rect_a.height * 0.5,
    }))
    .unwrap();
    assert_eq!(
        builds.load(Ordering::SeqCst),
        after_mount,
        "re-clicking already selected tab must not trigger spurious refresh"
    );

    *labels.borrow_mut() = vec!["A", "B", "C", "D"];
    app.refresh().unwrap();
    app.tick(&[]).unwrap();

    let tab_d = app
        .mounted()
        .semantics
        .iter()
        .find(|s| s.role == Role::Tab && s.name == "D")
        .unwrap()
        .node;
    let rect_d = app.engine().world_rect(tab_d).unwrap();
    app.tick(&click_at(Point {
        x: rect_d.x + rect_d.width * 0.5,
        y: rect_d.y + rect_d.height * 0.5,
    }))
    .unwrap();

    let root = app
        .mounted()
        .semantics
        .iter()
        .find(|s| s.role == Role::TabList && s.name == "GrowTabs")
        .unwrap()
        .node;
    let saved = app
        .engine()
        .state_store()
        .get(root, &TABS_STATE_KEY)
        .unwrap();
    assert_eq!(
        saved.selected(),
        3,
        "growing labels must sync TabsState count so index 3 is selectable"
    );
}

#[test]
fn sync_overlays_preserves_drawer_focus_trap_when_tooltip_evicted() {
    let mut engine = test_engine();
    let drawer_view: View = Drawer::new("Inspector", "Details")
        .close_action("d:close")
        .into();
    let mut mounted = mount(
        &mut engine,
        None,
        &Element::column(8.0)
            .push(drawer_view.clone())
            .push(Tooltip::new("Tip", "Hint").open(true))
            .into(),
    )
    .unwrap();
    sync_mounted(&mut engine, &mounted).unwrap();

    let drawer_node = mounted
        .semantics
        .iter()
        .find(|s| s.role == Role::Dialog && s.name == "Inspector")
        .unwrap()
        .node;
    assert_eq!(engine.overlay_count(), 2);
    assert!(engine.is_overlay_trapped(drawer_node));
    assert_eq!(engine.active_focus_trap(), Some(drawer_node));

    // Close Tooltip so sync_overlays pops & rebuilds the overlay stack.
    let next_view: View = Element::column(8.0)
        .push(drawer_view)
        .push(Tooltip::new("Tip", "Hint").open(false))
        .into();
    forma_rust_dsl::update(&mut engine, &mut mounted, &next_view).unwrap();
    sync_mounted(&mut engine, &mounted).unwrap();

    assert_eq!(engine.overlay_count(), 1);
    assert!(
        engine.is_overlay_trapped(drawer_node),
        "Drawer trap_focus must survive sibling overlay eviction"
    );
    assert_eq!(
        engine.active_focus_trap(),
        Some(drawer_node),
        "active_focus_trap must remain bound to Drawer after Tooltip closes"
    );
}
