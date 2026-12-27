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

#[test]
fn drag_arena_drives_slider_range_slider_and_seekbar_without_crossover() {
    use forma_design::RangeSliderState;
    use forma_rust_dsl::{RangeSlider, SeekBar, Slider};

    let rs_state = RangeSliderState::new(0.0, 100.0, 10.0, 10.0);
    let mut engine = test_engine();
    let env = AdaptiveEnvironment {
        primary_pointer: PointerPrecision::Coarse,
        ..Default::default()
    };
    engine.set_adaptive_environment(env).unwrap();

    let slider = Slider::new("Volume", 0.25)
        .width(200.0)
        .action_prefix("vol");
    let range = RangeSlider::from_state("Price", &rs_state)
        .width(200.0)
        .action_prefix("price");
    let seek = SeekBar::new("Playback", 30.0, 60.0, 120.0)
        .width(200.0)
        .action_prefix("seek");

    let view: View = Element::column(12.0)
        .push(slider)
        .push(range)
        .push(seek)
        .into();
    let mounted = mount(&mut engine, None, &view).unwrap();
    sync_mounted(&mut engine, &mounted).unwrap();

    let sliders: Vec<_> = mounted
        .semantics
        .iter()
        .filter(|s| s.role == Role::Slider)
        .map(|s| s.node)
        .collect();
    assert_eq!(sliders.len(), 3, "expected Slider, RangeSlider, SeekBar");

    for &node in &sliders {
        assert!(
            mounted.gesture_callbacks.iter().any(|g| g.node == node),
            "slider node {node:?} must register Gesture::Drag with EI-08 fallback"
        );
    }
    assert!(
        engine.gestures_missing_a11y_fallback().is_empty(),
        "every Gesture::Drag must expose GestureA11yFallback (EI-08)"
    );

    // Dispatch PointerDown -> PointerMove (> DRAG_THRESHOLD_COARSE_DP 8.0) -> PointerUp on Slider.
    let graph = ReactiveGraph::new();
    engine.tick(&graph, mounted.root).unwrap();
    let rect = engine.world_rect(sliders[0]).unwrap();
    let start = Point {
        x: rect.x + rect.width * 0.25,
        y: rect.y + rect.height * 0.5,
    };
    let moved_40 = Point {
        x: start.x + 40.0,
        y: start.y,
    };
    let moved_60 = Point {
        x: start.x + 60.0,
        y: start.y,
    };
    engine
        .tick_with_inputs(
            &graph,
            mounted.root,
            &[
                EngineInput {
                    event_type: EventType::PointerDown,
                    source: InputSource::Human,
                    at: start,
                    delta: 0.0,
                    key: None,
                    shift: false,
                },
                EngineInput {
                    event_type: EventType::PointerMove,
                    source: InputSource::Human,
                    at: moved_40,
                    delta: 0.0,
                    key: None,
                    shift: false,
                },
                EngineInput {
                    event_type: EventType::PointerMove,
                    source: InputSource::Human,
                    at: moved_60,
                    delta: 0.0,
                    key: None,
                    shift: false,
                },
                EngineInput {
                    event_type: EventType::PointerUp,
                    source: InputSource::Human,
                    at: moved_60,
                    delta: 0.0,
                    key: None,
                    shift: false,
                },
            ],
        )
        .unwrap();
    let outcomes = engine.drain_gesture_outcomes();
    assert!(
        outcomes.iter().any(|o| matches!(
            o,
            GestureOutcome::Drag { node, phase: GesturePhase::Changed, .. } if *node == sliders[0]
        )),
        "expected GesturePhase::Changed drag outcome on Slider, got {outcomes:?}"
    );
    assert!(
        outcomes.iter().any(|o| matches!(
            o,
            GestureOutcome::Drag { node, phase: GesturePhase::Ended, .. } if *node == sliders[0]
        )),
        "expected GesturePhase::Ended drag outcome on Slider, got {outcomes:?}"
    );

    // Controlled Slider fed real cumulative GestureArena outcomes:
    // 0.25 -> +40dp (0.45) -> +60dp (0.55) -> Ended +60dp (0.55); no exponential overshoot.
    let cx = forma_rust_dsl::ViewContext::new(ReactiveGraph::new());
    let vol_sig = cx.signal(0.25_f64).unwrap();
    let mut ctrl_slider = Slider::new("VolCtrl", 0.25)
        .width(200.0)
        .binding(vol_sig.clone());
    let slider_ratio_in_el = |s: &Slider| match s.to_element().control_kind {
        Some(forma_design::ControlKind::Slider { ratio }) => ratio,
        other => panic!("expected Slider control_kind, got {other:?}"),
    };
    let mut last_preview = 0.25_f32;
    for outcome in &outcomes {
        if let Some((phase, val)) = ctrl_slider.apply_drag_outcome(outcome, sliders[0]) {
            last_preview = val;
            if matches!(phase, GesturePhase::Began | GesturePhase::Changed) {
                assert!(
                    (vol_sig.get().unwrap() - 0.25).abs() < 1e-6,
                    "Began/Changed must preview without committing Binding"
                );
                assert!(
                    (slider_ratio_in_el(&ctrl_slider) - val).abs() < 1e-4,
                    "Controlled Slider to_element() must reflect live drag preview"
                );
            }
        }
    }
    assert!(
        (last_preview - 0.55).abs() < 1e-3,
        "cumulative +40dp/+60dp on 200dp track from 0.25 must land at 0.55, got {last_preview}"
    );
    assert!(
        (vol_sig.get().unwrap() - 0.55).abs() < 1e-3,
        "Ended phase must commit cumulative ratio 0.55 to Binding"
    );

    // Cancelled drag must clear preview and revert to drag origin without committing.
    ctrl_slider
        .apply_drag_outcome(
            &GestureOutcome::Drag {
                node: sliders[0],
                phase: GesturePhase::Began,
                delta: Point { x: 20.0, y: 0.0 },
            },
            sliders[0],
        )
        .unwrap();
    assert!((slider_ratio_in_el(&ctrl_slider) - 0.65).abs() < 1e-3);
    let (cph, reverted) = ctrl_slider
        .apply_drag_outcome(
            &GestureOutcome::Drag {
                node: sliders[0],
                phase: GesturePhase::Cancelled,
                delta: Point { x: 40.0, y: 0.0 },
            },
            sliders[0],
        )
        .unwrap();
    assert_eq!(cph, GesturePhase::Cancelled);
    assert!((reverted - 0.55).abs() < 1e-3);
    assert!((slider_ratio_in_el(&ctrl_slider) - 0.55).abs() < 1e-3);
    assert!((vol_sig.get().unwrap() - 0.55).abs() < 1e-3);

    // Disabled Slider must ignore drag outcomes.
    let mut disabled_slider = Slider::new("DisabledVol", 0.3).width(200.0).disabled(true);
    assert!(
        disabled_slider
            .apply_drag_outcome(
                &GestureOutcome::Drag {
                    node: sliders[0],
                    phase: GesturePhase::Changed,
                    delta: Point { x: 80.0, y: 0.0 },
                },
                sliders[0],
            )
            .is_none()
    );
    assert!((disabled_slider.ratio - 0.3).abs() < 1e-6);

    // RangeSlider: cumulative drag clamps low thumb to high - min_gap and Cancelled reverts.
    let mut rs = RangeSliderState::new(0.0, 100.0, 10.0, 10.0);
    rs.set_low(20.0);
    rs.set_high(60.0);
    let mut range_w = RangeSlider::from_state("PriceClamp", &rs).width(200.0);
    range_w
        .apply_thumb_drag(
            true,
            &GestureOutcome::Drag {
                node: sliders[1],
                phase: GesturePhase::Began,
                delta: Point { x: 20.0, y: 0.0 },
            },
            sliders[1],
        )
        .unwrap();
    range_w
        .apply_thumb_drag(
            true,
            &GestureOutcome::Drag {
                node: sliders[1],
                phase: GesturePhase::Changed,
                delta: Point { x: 180.0, y: 0.0 },
            },
            sliders[1],
        )
        .unwrap();
    assert!(
        range_w.low <= range_w.high - 10.0 + 1e-6,
        "low thumb must not cross high - min_gap: low={}, high={}",
        range_w.low,
        range_w.high
    );
    range_w
        .apply_thumb_drag(
            true,
            &GestureOutcome::Drag {
                node: sliders[1],
                phase: GesturePhase::Cancelled,
                delta: Point { x: 180.0, y: 0.0 },
            },
            sliders[1],
        )
        .unwrap();
    assert!((range_w.low - 20.0).abs() < 1e-6);

    // SeekBar: cumulative deltas must not overshoot (30s + 40/200*120s = 54s, +60/200*120s = 66s).
    let mut seek_w = SeekBar::new("SeekDrag", 30.0, 60.0, 120.0).width(200.0);
    seek_w
        .apply_drag_outcome(
            &GestureOutcome::Drag {
                node: sliders[2],
                phase: GesturePhase::Began,
                delta: Point { x: 40.0, y: 0.0 },
            },
            sliders[2],
        )
        .unwrap();
    let (_, secs_mid) = seek_w
        .apply_drag_outcome(
            &GestureOutcome::Drag {
                node: sliders[2],
                phase: GesturePhase::Changed,
                delta: Point { x: 60.0, y: 0.0 },
            },
            sliders[2],
        )
        .unwrap();
    assert!(
        (secs_mid - 66.0).abs() < 1e-3,
        "expected 66.0s, got {secs_mid}"
    );
    let (sph, secs_end) = seek_w
        .apply_drag_outcome(
            &GestureOutcome::Drag {
                node: sliders[2],
                phase: GesturePhase::Ended,
                delta: Point { x: 60.0, y: 0.0 },
            },
            sliders[2],
        )
        .unwrap();
    assert_eq!(sph, GesturePhase::Ended);
    assert!(
        (secs_end - 66.0).abs() < 1e-3,
        "expected 66.0s, got {secs_end}"
    );
}

#[test]
fn log_viewer_persists_bottom_sticky_and_emits_spacers() {
    use forma_rust_dsl::widgets::VIRTUAL_WINDOW_STATE_KEY;
    use forma_rust_dsl::{LogEntry, LogLevel, LogViewer};
    use std::cell::RefCell;
    use std::rc::Rc;

    let count = Rc::new(RefCell::new(10_000_usize));
    let count_cl = Rc::clone(&count);
    let graph = ReactiveGraph::new();
    let mut app = MountedApp::new(
        Size {
            width: 800.0,
            height: 600.0,
        },
        graph,
        move || {
            let n = *count_cl.borrow();
            let entries: Vec<LogEntry> = (0..n)
                .map(|i| LogEntry::new("12:00:00", LogLevel::Info, "core", format!("line #{i}")))
                .collect();
            LogViewer::new("Stream", entries)
                .viewport_height(180.0)
                .sticky_bottom(true)
                .into()
        },
    )
    .unwrap();

    let rendered_rows = app
        .mounted()
        .semantics
        .iter()
        .filter(|s| s.role == Role::ListItem)
        .count();
    assert!(
        rendered_rows < 25,
        "virtualized LogViewer must render < 25 rows for 10k entries, got {rendered_rows}"
    );
    let list_node = app
        .mounted()
        .semantics
        .iter()
        .find(|s| s.role == Role::List)
        .unwrap()
        .node;
    let init_st = app
        .engine()
        .state_store()
        .get(list_node, &VIRTUAL_WINDOW_STATE_KEY)
        .unwrap();
    assert!(
        init_st.window().top_spacer > 0.0,
        "expected non-zero top_spacer at bottom of 10k log"
    );
    assert!(init_st.is_stuck_to_bottom());

    // Append 50 -> stays pinned at bottom.
    *count.borrow_mut() = 10_050;
    app.refresh().unwrap();
    assert!(
        app.engine()
            .state_store()
            .get(list_node, &VIRTUAL_WINDOW_STATE_KEY)
            .unwrap()
            .is_stuck_to_bottom()
    );

    // Scroll up 200dp -> unpinned; both top_spacer and bottom_spacer non-zero.
    LogViewer::scroll_by(app.engine_mut(), list_node, -200.0);
    let mid_win = app
        .engine()
        .state_store()
        .get(list_node, &VIRTUAL_WINDOW_STATE_KEY)
        .unwrap()
        .window();
    assert!(mid_win.top_spacer > 0.0 && mid_win.bottom_spacer > 0.0);
    assert!(
        !app.engine()
            .state_store()
            .get(list_node, &VIRTUAL_WINDOW_STATE_KEY)
            .unwrap()
            .is_stuck_to_bottom()
    );

    // Append 50 while scrolled up -> stays unpinned.
    *count.borrow_mut() = 10_100;
    app.refresh().unwrap();
    assert!(
        !app.engine()
            .state_store()
            .get(list_node, &VIRTUAL_WINDOW_STATE_KEY)
            .unwrap()
            .is_stuck_to_bottom()
    );

    // Click "Jump to latest" -> internal LocalStateBinding re-pins to bottom.
    let jump_node = app
        .mounted()
        .semantics
        .iter()
        .find(|s| s.role == Role::Button && s.name == "Jump to latest")
        .expect("Jump to latest button")
        .node;
    let rect = app.engine().world_rect(jump_node).unwrap();
    app.tick(&click_at(Point {
        x: rect.x + rect.width * 0.5,
        y: rect.y + rect.height * 0.5,
    }))
    .unwrap();
    assert!(
        app.engine()
            .state_store()
            .get(list_node, &VIRTUAL_WINDOW_STATE_KEY)
            .unwrap()
            .is_stuck_to_bottom(),
        "clicking 'Jump to latest' must re-pin LogViewer to bottom"
    );
}

#[test]
fn charts_and_rating_track_runtime_theme_changes() {
    use forma_rust_dsl::{
        BarChart, DonutChart, DonutSegment, Gauge, LineChart, LineSeries, Rating, Sparkline,
        WaveformView,
    };

    let light = token_set(
        [200, 205, 215, 255],
        [37, 99, 235, 255],
        [250, 250, 252, 255],
    );
    let dark = token_set([60, 68, 82, 255], [244, 114, 182, 255], [24, 26, 32, 255]);

    let view: View = Element::column(6.0)
        .push(Sparkline::new("CPU", &[1.0, 4.0, 2.0, 6.0]))
        .push(BarChart::new("Sales", [("Q1", 10.0), ("Q2", 25.0)]))
        .push(LineChart::new(
            "Traffic",
            vec![LineSeries::new("RPS", &[5.0, 9.0, 7.0], ColorRole::Accent)],
        ))
        .push(DonutChart::new(
            "Share",
            vec![DonutSegment::new("A", 60.0, ColorRole::Accent)],
        ))
        .push(Gauge::new("Load", 50.0, 0.0, 100.0))
        .push(WaveformView::new("Audio", &[0.3, 0.9, 0.5], 0.5))
        .push(Rating::new("Score", 3, 5))
        .into();

    let mut engine = test_engine();
    let mounted = mount(&mut engine, None, &view).unwrap();
    sync_mounted(&mut engine, &mounted).unwrap();
    let graph = ReactiveGraph::new();

    engine.set_resolved_tokens(light);
    engine.tick(&graph, mounted.root).unwrap();
    let light_scene = engine.record_scene(mounted.root).unwrap();
    let light_accent = light.get(ColorRole::Accent);

    engine.set_resolved_tokens(dark);
    engine.tick(&graph, mounted.root).unwrap();
    let dark_scene = engine.record_scene(mounted.root).unwrap();
    let dark_accent = dark.get(ColorRole::Accent);

    let has_path_or_rect_color = |items: &[SceneItem], target: [u8; 4]| {
        items
            .iter()
            .filter(|item| matches!(item, SceneItem::Path { rgba, .. } if *rgba == target))
            .count()
    };
    assert!(
        has_path_or_rect_color(&light_scene.items, light_accent) >= 3,
        "expected >= 3 Path items (Sparkline/LineChart/DonutChart) using light accent {light_accent:?}"
    );
    assert!(
        has_path_or_rect_color(&dark_scene.items, dark_accent) >= 3,
        "expected >= 3 Path items (Sparkline/LineChart/DonutChart) updating to dark accent {dark_accent:?} without rebuild"
    );
    assert_eq!(
        has_path_or_rect_color(&dark_scene.items, light_accent),
        0,
        "no stale light accent Paths may remain after switching to dark tokens"
    );
    let count_rrect_fill = |items: &[SceneItem], target: [u8; 4]| {
        items
            .iter()
            .filter(|item| matches!(item, SceneItem::RoundedRect { fill: Paint::Solid(rgba), .. } if *rgba == target))
            .count()
    };
    assert!(count_rrect_fill(&light_scene.items, light_accent) >= 2);
    assert!(count_rrect_fill(&dark_scene.items, dark_accent) >= 2);
    assert_eq!(count_rrect_fill(&dark_scene.items, light_accent), 0);
}

#[test]
fn markdown_inline_spans_preserved() {
    use forma_rust_dsl::parse_inline_markdown;

    let src = "Use **bold**, *italic*, `code`, and [Forma](https://forma.ui).";
    let parsed = parse_inline_markdown(src, 14.0);
    assert_eq!(parsed.plain, "Use bold, italic, code, and Forma.");
    assert_eq!(parsed.spans.len(), 4);
    assert_eq!(parsed.spans[0].weight, 700);
    assert!(parsed.spans[1].italic);
    assert!(parsed.spans[2].background.is_some());
    assert!(parsed.spans[3].underline);
    assert_eq!(
        parsed.links,
        vec![("Forma".to_owned(), "https://forma.ui".to_owned())]
    );
}
