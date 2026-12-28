//! `SPEC-03-AC5`, `SPEC-03-AC7`, `SPEC-03-AC8` 控件外观代理、视觉区分度与模态焦点陷阱验收测试。
#![allow(clippy::unwrap_used, clippy::expect_used)]

use std::cell::Cell;
use std::rc::Rc;
use std::sync::Arc;

use forma_design::{CornerRadii, FocusKind, FocusStyle, Platform, Theme};
use forma_kernel::{
    AxStates, ColorRole, ColorScheme, ContrastMode, EventPhase, EventType, InputSource, Key,
    ReactiveGraph,
};
use forma_render::{CpuBackend, encode_png};
use forma_runtime::{EngineInput, FrameEngine, Point, Size};
use forma_rust_dsl::prelude::*;

fn make_engine(w: u16, h: u16) -> FrameEngine {
    let mut engine = FrameEngine::new(Size {
        width: f32::from(w),
        height: f32::from(h),
    });
    engine.set_backend(Box::new(CpuBackend::new(w, h)));
    engine
}

fn render_view_png(view: &View, w: u16, h: u16) -> (Vec<u8>, FrameEngine, Mounted) {
    let mut engine = make_engine(w, h);
    let graph = ReactiveGraph::new();
    let mounted = mount(&mut engine, None, view).unwrap();
    sync_semantics(&mut engine, &mounted.semantics).unwrap();
    engine.tick(&graph, mounted.root).unwrap();
    let pixels = engine.capture_rgba().unwrap();
    let png = encode_png(&pixels).unwrap();
    (png, engine, mounted)
}

fn key_input(key: Key, shift: bool) -> EngineInput {
    EngineInput {
        event_type: EventType::KeyDown,
        source: InputSource::Human,
        at: Point { x: 0.0, y: 0.0 },
        delta: 0.0,
        key: Some(key),
        shift,
    }
}

fn click_input(x: f32, y: f32) -> [EngineInput; 2] {
    [
        EngineInput {
            event_type: EventType::PointerDown,
            source: InputSource::Human,
            at: Point { x, y },
            delta: 0.0,
            key: None,
            shift: false,
        },
        EngineInput {
            event_type: EventType::PointerUp,
            source: InputSource::Human,
            at: Point { x, y },
            delta: 0.0,
            key: None,
            shift: false,
        },
    ]
}

fn cyberpunk_theme() -> Theme {
    Theme::for_platform(Platform::Web, ColorScheme::Dark, ContrastMode::Standard)
        .extend()
        .with_id("cyberpunk-custom")
        .with_accent([255, 0, 128, 255])
        .with_surface([16, 16, 32, 255])
        .with_radii(CornerRadii {
            sm: 0.0,
            md: 0.0,
            lg: 0.0,
            pill: 0.0,
        })
        .with_focus(FocusStyle {
            kind: FocusKind::Dashed,
            width: 3,
            offset: 2,
            color: [255, 0, 128, 255],
        })
        .with_control_skin(ControlSkinSpec::AdwaitaFlat)
}

#[test]
fn third_party_theme_replaces_controls_without_touching_state() {
    let view: View = Element::column(8.0)
        .padding(12.0)
        .fill_role(ColorRole::Background)
        .push(Toggle::new("Telemetry").checked(true))
        .push(Slider::new("Gain", 0.6))
        .push(Button::new("Deploy"))
        .into();

    let default_theme = Arc::new(Theme::for_platform(
        Platform::Web,
        ColorScheme::Light,
        ContrastMode::Standard,
    ));
    let custom_theme = Arc::new(cyberpunk_theme());

    let mut default_engine = make_engine(240, 160);
    default_engine.set_theme(default_theme);
    let mut custom_engine = make_engine(240, 160);
    custom_engine.set_theme(custom_theme);
    let graph = ReactiveGraph::new();

    let def_mounted = mount(&mut default_engine, None, &view).unwrap();
    sync_semantics(&mut default_engine, &def_mounted.semantics).unwrap();
    default_engine.focus_step(def_mounted.root, true).unwrap();
    default_engine.tick(&graph, def_mounted.root).unwrap();

    let cust_mounted = mount(&mut custom_engine, None, &view).unwrap();
    sync_semantics(&mut custom_engine, &cust_mounted.semantics).unwrap();
    custom_engine.focus_step(cust_mounted.root, true).unwrap();
    custom_engine.tick(&graph, cust_mounted.root).unwrap();

    // AX roles, names, and states MUST be identical regardless of theme!
    let def_sem: Vec<_> = def_mounted
        .semantics
        .iter()
        .map(|s| (s.role, s.name.as_str(), s.states))
        .collect();
    let cust_sem: Vec<_> = cust_mounted
        .semantics
        .iter()
        .map(|s| (s.role, s.name.as_str(), s.states))
        .collect();
    assert_eq!(def_sem, cust_sem);

    // Pixels MUST differ (neon magenta accent/focus ring replaced Switch/Slider/Button/FocusRing).
    let def_px = default_engine.capture_rgba().unwrap();
    let cust_px = custom_engine.capture_rgba().unwrap();
    assert_ne!(def_px.rgba, cust_px.rgba);
    assert!(
        cust_px
            .rgba
            .as_chunks::<4>()
            .0
            .contains(&[255, 0, 128, 255]),
        "custom theme neon color must appear in rendered frame"
    );
    assert_eq!(custom_engine.focus_ring_spec().kind, FocusKind::Dashed);
    assert_eq!(default_engine.focus_ring_spec().kind, FocusKind::Ring);
}

#[test]
fn checkbox_radio_switch_are_visually_distinct_and_interactive() {
    // 1. All 3 controls unchecked & checked PNGs must be pairwise distinct.
    let (cb_off, _, _) = render_view_png(&Checkbox::new("Opt").checked(false).into(), 140, 40);
    let (rd_off, _, _) = render_view_png(&Radio::new("Opt").checked(false).into(), 140, 40);
    let (sw_off, _, _) = render_view_png(&Toggle::new("Opt").checked(false).into(), 140, 40);
    assert_ne!(cb_off, rd_off, "unchecked Checkbox vs Radio must differ");
    assert_ne!(cb_off, sw_off, "unchecked Checkbox vs Switch must differ");
    assert_ne!(rd_off, sw_off, "unchecked Radio vs Switch must differ");

    let (cb_on, _, _) = render_view_png(&Checkbox::new("Opt").checked(true).into(), 140, 40);
    let (rd_on, _, _) = render_view_png(&Radio::new("Opt").checked(true).into(), 140, 40);
    let (sw_on, _, _) = render_view_png(&Toggle::new("Opt").checked(true).into(), 140, 40);
    assert_ne!(cb_on, rd_on, "checked Checkbox vs Radio must differ");
    assert_ne!(cb_on, sw_on, "checked Checkbox vs Switch must differ");
    assert_ne!(rd_on, sw_on, "checked Radio vs Switch must differ");
    assert_ne!(cb_off, cb_on, "Checkbox off vs on must differ");
    assert_ne!(rd_off, rd_on, "Radio off vs on must differ");
    assert_ne!(sw_off, sw_on, "Switch off vs on must differ");

    // 2. Click AND Space both toggle checked state & AX AxStates::CHECKED.
    for kind in ["checkbox", "radio", "switch"] {
        let checked = Rc::new(Cell::new(false));
        let make_view = |is_checked: bool| -> View {
            match kind {
                "checkbox" => Checkbox::new("Accept").checked(is_checked).into(),
                "radio" => Radio::new("Accept").checked(is_checked).into(),
                _ => Toggle::new("Accept").checked(is_checked).into(),
            }
        };
        let mut engine = make_engine(160, 48);
        let graph = ReactiveGraph::new();
        let mut mounted = mount(&mut engine, None, &make_view(false)).unwrap();
        sync_semantics(&mut engine, &mounted.semantics).unwrap();
        engine.tick(&graph, mounted.root).unwrap();

        let flag = Rc::clone(&checked);
        engine
            .add_listener(
                mounted.root,
                EventType::Click,
                EventPhase::Bubble,
                move |_| {
                    flag.set(!flag.get());
                },
            )
            .unwrap();

        // Click toggles false -> true.
        let rect = engine.world_rect(mounted.root).unwrap();
        let clicks = click_input(rect.x + 8.0, rect.y + 8.0);
        engine
            .tick_with_inputs(&graph, mounted.root, &clicks)
            .unwrap();
        assert!(checked.get(), "{kind}: click must toggle checked to true");
        update(&mut engine, &mut mounted, &make_view(checked.get())).unwrap();
        sync_semantics(&mut engine, &mounted.semantics).unwrap();
        assert!(
            engine
                .ax()
                .states(mounted.root)
                .unwrap()
                .intersects(AxStates::CHECKED),
            "{kind}: AX CHECKED must be set after click"
        );

        // Focus + Space toggles true -> false.
        engine.set_focus(Some(mounted.root)).unwrap();
        engine
            .tick_with_inputs(&graph, mounted.root, &[key_input(Key::Space, false)])
            .unwrap();
        assert!(!checked.get(), "{kind}: Space must toggle checked to false");
        update(&mut engine, &mut mounted, &make_view(checked.get())).unwrap();
        sync_semantics(&mut engine, &mounted.semantics).unwrap();
        assert!(
            !engine
                .ax()
                .states(mounted.root)
                .unwrap()
                .intersects(AxStates::CHECKED),
            "{kind}: AX CHECKED must clear after Space"
        );
    }
}

#[test]
fn modal_dialog_traps_focus_and_restores_on_esc() {
    let mut engine = make_engine(480, 360);
    let graph = ReactiveGraph::new();

    // Base page with an "Open Modal" trigger button and a background button.
    let base: View = Element::column(8.0)
        .padding(16.0)
        .push(Button::new("Open Modal"))
        .push(Button::new("Background Action"))
        .into();
    let base_mounted = mount(&mut engine, None, &base).unwrap();
    sync_semantics(&mut engine, &base_mounted.semantics).unwrap();
    engine.tick(&graph, base_mounted.root).unwrap();

    let open_btn = base_mounted
        .semantics
        .iter()
        .find(|s| s.name == "Open Modal")
        .unwrap()
        .node;
    let bg_btn = base_mounted
        .semantics
        .iter()
        .find(|s| s.name == "Background Action")
        .unwrap()
        .node;

    // Focus sits on "Open Modal" before the modal opens.
    engine.set_focus(Some(open_btn)).unwrap();
    assert_eq!(engine.focus(), Some(open_btn));

    // Open ModalDialog -> activates focus trap on Dialog root via Portal overlay stack.
    let modal: View = ModalDialog::new("ConfirmDialog", "Delete Item?")
        .action(Button::new("Cancel"))
        .action(Button::new("Confirm"))
        .into();
    let modal_mounted = mount(&mut engine, Some(base_mounted.root), &modal).unwrap();
    sync_mounted(&mut engine, &modal_mounted).unwrap();
    engine.tick(&graph, base_mounted.root).unwrap();

    let cancel_btn = modal_mounted
        .semantics
        .iter()
        .find(|s| s.name == "Cancel")
        .unwrap()
        .node;
    let confirm_btn = modal_mounted
        .semantics
        .iter()
        .find(|s| s.name == "Confirm")
        .unwrap()
        .node;

    // Initial focus moved inside the modal!
    assert_eq!(engine.focus(), Some(cancel_btn));

    // Tab cycles STRICTLY inside the modal: Cancel -> Confirm -> Cancel (never Background/Open).
    engine
        .tick_with_inputs(&graph, base_mounted.root, &[key_input(Key::Tab, false)])
        .unwrap();
    assert_eq!(engine.focus(), Some(confirm_btn));
    engine
        .tick_with_inputs(&graph, base_mounted.root, &[key_input(Key::Tab, false)])
        .unwrap();
    assert_eq!(engine.focus(), Some(cancel_btn));
    assert_ne!(engine.focus(), Some(bg_btn));
    assert_ne!(engine.focus(), Some(open_btn));

    // Shift+Tab cycles backward strictly inside the modal.
    engine
        .tick_with_inputs(&graph, base_mounted.root, &[key_input(Key::Tab, true)])
        .unwrap();
    assert_eq!(engine.focus(), Some(confirm_btn));

    // Pressing Esc closes the focus trap and restores exact pre-open focus ("Open Modal").
    engine
        .tick_with_inputs(&graph, base_mounted.root, &[key_input(Key::Escape, false)])
        .unwrap();
    assert!(engine.active_focus_trap().is_none());
    assert_eq!(engine.focus(), Some(open_btn));

    // Unmount modal cleanly.
    unmount(&mut engine, modal_mounted).unwrap();
    assert_eq!(engine.focus(), Some(open_btn));
}
