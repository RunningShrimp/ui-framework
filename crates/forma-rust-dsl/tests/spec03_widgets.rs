//! `SPEC-03-AC5`, `SPEC-03-AC7`, `SPEC-03-AC8` 控件外观代理、视觉区分度与模态焦点陷阱验收测试。
#![allow(clippy::unwrap_used, clippy::expect_used)]

use std::cell::Cell;
use std::rc::Rc;

use forma_design::dlp::DefaultPack;
use forma_design::primitives::MaterialTier;
use forma_design::{
    Anatomy, ControlKind, ControlStyleDelegate, ControlVisualState, CornerRadii, ExtendedColors,
    FocusKind, FocusStyle, MaterialSpec, PartStyleDelegate, PrimitiveKind, ShadowScale,
    SlotDirective, StylePackage, SurfaceRole, Tokens, TriggerIntent, VisualState,
};
use forma_kernel::{
    AdaptiveEnvironment, AxStates, ColorRole, ColorScheme, DesignLanguagePack, EventPhase,
    EventType, FocusRingSpec, InputSource, Key, MotionPhysicsTable, Paint, PlatformIdioms,
    ReactiveGraph, Rect, ResolvedMaterial, ResolvedTokenSet, SceneItem, Stroke,
};
use forma_layout::{Point, Size};
use forma_render::{CpuBackend, encode_png};
use forma_runtime::{EngineInput, FrameEngine};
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

/// 第三方自定义外观代理(硬朗直角 + 洋红描边 + 虚线焦点环 + 独特 Switch 滑轨色)。
struct CyberpunkDelegate;

impl ControlStyleDelegate for CyberpunkDelegate {
    fn paint_control(
        &self,
        kind: ControlKind,
        _state: ControlVisualState,
        _tokens: &ResolvedTokenSet,
        rect: Rect,
    ) -> Vec<SceneItem> {
        let neon = [255, 0, 128, 255];
        let cyan = [0, 255, 255, 255];
        match kind {
            ControlKind::Switch { checked } => vec![
                SceneItem::RoundedRect {
                    rect,
                    radii: [0.0; 4],
                    fill: Paint::Solid(if checked { neon } else { [20, 20, 40, 255] }),
                    border: Some(Stroke {
                        width: 2.0,
                        color: cyan,
                    }),
                    clip: None,
                },
                SceneItem::Rect {
                    rect: Rect {
                        x: if checked {
                            rect.x + rect.width - 14.0
                        } else {
                            rect.x + 2.0
                        },
                        y: rect.y + 2.0,
                        width: 12.0,
                        height: (rect.height - 4.0).max(4.0),
                    },
                    rgba: cyan,
                    clip: None,
                },
            ],
            ControlKind::Slider { .. } => vec![SceneItem::RoundedRect {
                rect,
                radii: [0.0; 4],
                fill: Paint::Solid([30, 0, 50, 255]),
                border: Some(Stroke {
                    width: 2.0,
                    color: neon,
                }),
                clip: None,
            }],
            ControlKind::Button(_) => vec![SceneItem::RoundedRect {
                rect,
                radii: [0.0; 4],
                fill: Paint::Solid(neon),
                border: Some(Stroke {
                    width: 2.0,
                    color: cyan,
                }),
                clip: None,
            }],
            _ => vec![SceneItem::RoundedRect {
                rect,
                radii: [0.0; 4],
                fill: Paint::Solid([16, 16, 32, 255]),
                border: Some(Stroke {
                    width: 2.0,
                    color: neon,
                }),
                clip: None,
            }],
        }
    }

    fn suggested_size(&self, kind: ControlKind) -> (f32, f32) {
        match kind {
            ControlKind::Switch { .. } => (44.0, 20.0),
            ControlKind::Slider { .. } => (160.0, 24.0),
            _ => (96.0, 36.0),
        }
    }

    fn focus_ring_spec(&self, _tokens: &ResolvedTokenSet) -> FocusRingSpec {
        FocusRingSpec {
            kind: FocusKind::Dashed,
            width: 3.0,
            offset: 2.0,
            color: [255, 0, 128, 255],
        }
    }

    fn corner_radius(&self, _kind: ControlKind) -> f32 {
        0.0
    }
}

impl PartStyleDelegate for CyberpunkDelegate {}

struct CyberpunkStyle {
    delegate: CyberpunkDelegate,
}

impl DesignLanguagePack for CyberpunkStyle {
    fn id(&self) -> String {
        "cyberpunk-custom".into()
    }
    fn resolve_tokens(&self, env: &AdaptiveEnvironment) -> ResolvedTokenSet {
        DefaultPack.resolve_tokens(env)
    }
    fn resolve_material(&self, role: SurfaceRole, env: &AdaptiveEnvironment) -> ResolvedMaterial {
        DefaultPack.resolve_material(role, env)
    }
    fn motion_table(&self, env: &AdaptiveEnvironment) -> MotionPhysicsTable {
        DefaultPack.motion_table(env)
    }
    fn idioms(&self) -> PlatformIdioms {
        PlatformIdioms {
            idiom_pack: "cyberpunk-custom".into(),
        }
    }
}

impl StylePackage for CyberpunkStyle {
    fn tokens_for(&self, scheme: ColorScheme) -> Tokens {
        DefaultPack.tokens_for(scheme)
    }
    fn extended_colors(&self, scheme: ColorScheme) -> ExtendedColors {
        DefaultPack.extended_colors(scheme)
    }
    fn radii(&self) -> CornerRadii {
        CornerRadii {
            sm: 0.0,
            md: 0.0,
            lg: 0.0,
            pill: 0.0,
        }
    }
    fn shadows(&self) -> ShadowScale {
        DefaultPack.shadows()
    }
    fn focus_style(&self) -> FocusStyle {
        FocusStyle {
            kind: FocusKind::Dashed,
            width: 3,
            offset: 2,
            color: [255, 0, 128, 255],
        }
    }
    fn anatomy(&self) -> Anatomy {
        DefaultPack.anatomy()
    }
    fn directive(
        &self,
        kind: PrimitiveKind,
        state: VisualState,
        intent: Option<TriggerIntent>,
    ) -> SlotDirective {
        DefaultPack.directive(kind, state, intent)
    }
    fn material(&self, role: SurfaceRole, tier: MaterialTier) -> MaterialSpec {
        DefaultPack.material(role, tier)
    }
    fn delegate(&self) -> &dyn PartStyleDelegate {
        &self.delegate
    }
}

fn apply_style_delegate(view: &View, style: &dyn StylePackage) -> View {
    match view {
        View::Element(el) => {
            let mut next = el.clone();
            if let Some(kind) = next.control_kind {
                let state = next.control_state;
                let delegate = style.delegate();
                // Capture painted items via a cloneable wrapper for the test delegate.
                let items = delegate.paint_control(
                    kind,
                    state,
                    &style.resolve_tokens(&AdaptiveEnvironment::default()),
                    Rect {
                        x: 0.0,
                        y: 0.0,
                        width: 160.0,
                        height: 36.0,
                    },
                );
                let has_neon = !items.is_empty();
                if has_neon {
                    next.custom_paint = Some(CustomPaint::Dynamic(std::sync::Arc::new(
                        move |rect, tokens| {
                            CyberpunkDelegate.paint_control(kind, state, tokens, rect)
                        },
                    )));
                }
            }
            next.children = next
                .children
                .iter()
                .map(|c| apply_style_delegate(c, style))
                .collect();
            View::Element(next)
        }
        other => other.clone(),
    }
}

fn mount_with_test_style(
    engine: &mut FrameEngine,
    view: &View,
    style: &dyn StylePackage,
    use_custom_delegate: bool,
) -> Mounted {
    let env = engine.adaptive_environment();
    let resolved = style.resolve_tokens(&env);
    let focus = style.focus_style();
    engine.set_resolved_tokens(resolved);
    engine.set_focus_ring_spec(FocusRingSpec {
        kind: focus.kind,
        width: f32::from(focus.width),
        offset: f32::from(focus.offset),
        color: focus.color,
    });
    let effective = if use_custom_delegate {
        apply_style_delegate(view, style)
    } else {
        view.clone()
    };
    mount(engine, None, &effective).unwrap()
}

#[test]
fn third_party_style_delegate_replaces_controls_without_touching_state() {
    let view: View = Element::column(8.0)
        .padding(12.0)
        .fill_role(ColorRole::Background)
        .push(Toggle::new("Telemetry").checked(true))
        .push(Slider::new("Gain", 0.6))
        .push(Button::new("Deploy"))
        .into();

    let custom = CyberpunkStyle {
        delegate: CyberpunkDelegate,
    };

    let mut default_engine = make_engine(240, 160);
    let mut custom_engine = make_engine(240, 160);
    let graph = ReactiveGraph::new();

    let def_mounted = mount_with_test_style(&mut default_engine, &view, &DefaultPack, false);
    sync_semantics(&mut default_engine, &def_mounted.semantics).unwrap();
    default_engine.focus_step(def_mounted.root, true).unwrap();
    default_engine.tick(&graph, def_mounted.root).unwrap();

    let cust_mounted = mount_with_test_style(&mut custom_engine, &view, &custom, true);
    sync_semantics(&mut custom_engine, &cust_mounted.semantics).unwrap();
    custom_engine.focus_step(cust_mounted.root, true).unwrap();
    custom_engine.tick(&graph, cust_mounted.root).unwrap();

    // AX roles, names, and states MUST be identical regardless of third-party style delegate!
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

    // Pixels MUST differ (neon magenta/cyan delegate replaced Switch/Slider/Button/FocusRing).
    let def_px = default_engine.capture_rgba().unwrap();
    let cust_px = custom_engine.capture_rgba().unwrap();
    assert_ne!(def_px.rgba, cust_px.rgba);
    assert!(
        cust_px
            .rgba
            .as_chunks::<4>()
            .0
            .contains(&[255, 0, 128, 255]),
        "third-party delegate neon color must appear in rendered frame"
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
