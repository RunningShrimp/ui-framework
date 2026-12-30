//! Behavior tests for the {{SLICE}} vector micro-charts recipe.

#![allow(clippy::unwrap_used, clippy::expect_used)]

use forma_design::{ColorScheme, ContrastMode, Platform, Theme};
use forma_kernel::{
    COLOR_ROLE_COUNT, ColorRole, Paint, ReactiveGraph, Rect, ResolvedTokenSet, Role, SceneItem,
};
use forma_layout::Size;
use forma_runtime::{CustomPaint, FrameEngine};
use forma_rust_dsl::prelude::{Element, View, mount, sync_mounted};

// When ejected to `tests/{{SLICE}}_behavior.rs`, replace `#[path = "mod.rs"]`
// with `#[path = "../src/features/{{SLICE}}/mod.rs"]` (or replace `mod recipe;`
// with `use <your_crate>::features::{{SLICE}} as recipe;`).
#[allow(dead_code, unused_imports)]
#[path = "mod.rs"]
mod recipe;
use recipe::{
    BarChart, DonutChart, DonutSegment, Gauge, LevelMeter, LineChart, LineSeries,
    RealtimeSparkline, Sparkline, WaveformView,
};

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

fn eval_paint(el: &Element) -> Vec<SceneItem> {
    let mut colors = [[120u8, 120, 120, 255]; COLOR_ROLE_COUNT];
    colors[ColorRole::Accent.index()] = [37, 99, 235, 255];
    let tokens = ResolvedTokenSet::from_colors(colors);
    let theme = Theme::for_platform(Platform::Web, ColorScheme::Light, ContrastMode::Standard);
    match el.custom_paint.as_ref().unwrap() {
        CustomPaint::Dynamic(cb) => cb(
            Rect {
                x: 0.0,
                y: 0.0,
                width: 160.0,
                height: 60.0,
            },
            &theme,
            &tokens,
        ),
        CustomPaint::Static(items) => items.clone(),
    }
}

#[test]
fn sparkline_handles_empty_single_and_nan_without_panic() {
    let empty = Sparkline::new("Empty", &[]).to_element();
    assert_eq!(empty.role, Role::Image);
    assert!(eval_paint(&empty).is_empty());
    assert!(!eval_paint(&Sparkline::new("Single", &[42.0]).to_element()).is_empty());
    assert!(
        eval_paint(
            &Sparkline::new("Mixed", &[1.0, f32::NAN, f32::INFINITY, 3.0, 2.0]).to_element()
        )
        .len()
            >= 3
    );
}

#[test]
fn realtime_sparkline_caps_window_length() {
    let samples: Vec<f32> = (0..50).map(|i| i as f32).collect();
    let rt = RealtimeSparkline::new("CPU", &samples, 10);
    assert_eq!(rt.inner.data.len(), 10);
    assert_eq!(rt.inner.data[0], 40.0);
}

#[test]
fn bar_line_donut_gauge_meter_and_waveform_render_safely() {
    assert_eq!(
        BarChart::new("EmptyBars", Vec::<(&str, f32)>::new())
            .to_element()
            .children
            .len(),
        2
    );
    let chart = LineChart::new(
        "Traffic",
        vec![
            LineSeries::new("RPS", &[10.0, f32::NAN, 18.0], ColorRole::Accent),
            LineSeries::new("Err", &[5.0], ColorRole::Danger),
        ],
    )
    .to_element();
    assert_eq!(chart.children.len(), 2);
    assert_eq!(
        DonutChart::new("Zero", vec![DonutSegment::new("A", 0.0, ColorRole::Accent)])
            .center_label("0%")
            .to_element()
            .children
            .len(),
        2
    );
    assert_eq!(
        Gauge::new("Temp", f32::NAN, 0.0, 100.0)
            .unit("C")
            .to_element()
            .children
            .len(),
        3
    );
    let meter = LevelMeter::new("Signal", 0.75)
        .peak(0.9)
        .vertical(true)
        .to_element();
    assert_eq!((meter.role, meter.children.len()), (Role::Image, 12));
    let wave = WaveformView::new("Audio", &[0.2, 0.8, f32::NAN, 0.5], 0.5).to_element();
    assert_eq!((wave.role, eval_paint(&wave).len()), (Role::Image, 4));
}

#[test]
fn charts_track_runtime_theme_changes() {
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
        .into();

    let mut engine = FrameEngine::new(Size {
        width: 800.0,
        height: 600.0,
    });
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

    let count_path_color = |items: &[SceneItem], target: [u8; 4]| {
        items
            .iter()
            .filter(|item| matches!(item, SceneItem::Path { rgba, .. } if *rgba == target))
            .count()
    };
    assert!(
        count_path_color(&light_scene.items, light_accent) >= 3,
        "expected >= 3 Path items using light accent {light_accent:?}"
    );
    assert!(
        count_path_color(&dark_scene.items, dark_accent) >= 3,
        "expected >= 3 Path items updating to dark accent {dark_accent:?} without rebuild"
    );
    assert_eq!(
        count_path_color(&dark_scene.items, light_accent),
        0,
        "no stale light accent Paths may remain after switching to dark tokens"
    );
    let count_rrect_fill = |items: &[SceneItem], target: [u8; 4]| {
        items
            .iter()
            .filter(|item| {
                matches!(
                    item,
                    SceneItem::RoundedRect {
                        fill: Paint::Solid(rgba),
                        ..
                    } if *rgba == target
                )
            })
            .count()
    };
    assert!(count_rrect_fill(&light_scene.items, light_accent) >= 2);
    assert!(count_rrect_fill(&dark_scene.items, dark_accent) >= 2);
    assert_eq!(count_rrect_fill(&dark_scene.items, light_accent), 0);
}
