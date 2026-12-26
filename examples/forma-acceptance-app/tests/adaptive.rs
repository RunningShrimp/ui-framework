//! F6 自适应矩阵(无头):15 断点 ×4 输入模态 ×3 对比度 = 180 格回归。
//!
//! 从 `src/adaptive.rs` 迁出(SPEC-01-R4.3)。

#![allow(clippy::unwrap_used, clippy::expect_used)]

use forma_acceptance_app::workbench::{WorkbenchViewModel, build_workbench};
use forma_design::environment::{COARSE_MIN_HIT_DP, FINE_MIN_HIT_DP};
use forma_design::{
    ActiveInputMode, AdaptiveResolution, ContrastMode, EnvironmentInput, MaterialTier,
    NavigationMode, Platform, PointerPrecision, WindowSizeClass, resolve,
};
use forma_kernel::ActionIntent;
use forma_rust_dsl::prelude::*;
use forma_rust_dsl::view::Direction;

const WIDTHS: [u32; 15] = [
    0, 320, 599, 600, 720, 839, 840, 1000, 1199, 1200, 1400, 1599, 1600, 1920, 2560,
];
const MODES: [ActiveInputMode; 4] = [
    ActiveInputMode::Pointer,
    ActiveInputMode::Touch,
    ActiveInputMode::Keyboard,
    ActiveInputMode::Gamepad,
];
const CONTRASTS: [ContrastMode; 3] = [
    ContrastMode::Standard,
    ContrastMode::High,
    ContrastMode::ForcedColors,
];

#[derive(Clone, Debug, PartialEq, Eq)]
struct MatrixReport {
    cells: usize,
    invariants_hold: bool,
    classes_seen: [bool; 5],
    hit_targets_seen: [bool; 2],
    high_contrast_cells: usize,
    zero_motion_cells: usize,
}

fn class_index(class: WindowSizeClass) -> usize {
    match class {
        WindowSizeClass::Compact => 0,
        WindowSizeClass::Medium => 1,
        WindowSizeClass::Expanded => 2,
        WindowSizeClass::Large => 3,
        WindowSizeClass::XLarge => 4,
    }
}

fn matrix_report(platform: Platform) -> MatrixReport {
    let mut report = MatrixReport {
        cells: 0,
        invariants_hold: true,
        classes_seen: [false; 5],
        hit_targets_seen: [false; 2],
        high_contrast_cells: 0,
        zero_motion_cells: 0,
    };
    for &width in &WIDTHS {
        for &mode in &MODES {
            for &contrast in &CONTRASTS {
                let env = EnvironmentInput {
                    window_width_dp: width,
                    pointer: if mode == ActiveInputMode::Touch {
                        PointerPrecision::Coarse
                    } else {
                        PointerPrecision::Fine
                    },
                    input_mode: mode,
                    platform,
                    contrast,
                    ..EnvironmentInput::default()
                };
                let a = resolve(&env);
                let b = resolve(&env);
                let coarse = mode == ActiveInputMode::Touch;
                let a11y_high = matches!(contrast, ContrastMode::High | ContrastMode::ForcedColors);
                let motion_expected = 160;
                let ok = a == b
                    && a.size_class == WindowSizeClass::from_width(width)
                    && a.min_hit_target_dp
                        == if coarse {
                            COARSE_MIN_HIT_DP
                        } else {
                            FINE_MIN_HIT_DP
                        }
                    && a.motion_ms == motion_expected
                    && (!a11y_high || a.material_tier == MaterialTier::HighContrast);
                if !ok {
                    report.invariants_hold = false;
                }
                report.classes_seen[class_index(a.size_class)] = true;
                report.hit_targets_seen[usize::from(!coarse)] = true;
                if a11y_high {
                    report.high_contrast_cells += 1;
                    if a.motion_ms == 0 {
                        report.zero_motion_cells += 1;
                    }
                }
                report.cells += 1;
            }
        }
    }
    report
}

fn nav_tabs() -> Element {
    let mut nav = Element::new(Role::Navigation, "app-nav").direction(Direction::Row);
    for (index, label) in ["变更单", "审计", "详情"].into_iter().enumerate() {
        nav = nav.push(
            Element::new(Role::Tab, format!("tab-{index}"))
                .push(Text::new(label))
                .intent(ActionIntent::Primary),
        );
    }
    nav
}

fn workbench_shell(model: &WorkbenchViewModel, resolution: AdaptiveResolution) -> View {
    match resolution.navigation_mode {
        NavigationMode::BottomTabs | NavigationMode::Collapsed => Element::column(12.0)
            .push(build_workbench(model))
            .push(nav_tabs())
            .into(),
        NavigationMode::Rail | NavigationMode::Sidebar => Element::row(12.0)
            .width(72.0)
            .push(
                Element::new(Role::Navigation, "app-rail")
                    .direction(Direction::Column)
                    .push(Element::new(Role::Tab, "rail-tab-0"))
                    .push(Element::new(Role::Tab, "rail-tab-1"))
                    .push(Element::new(Role::Tab, "rail-tab-2")),
            )
            .push(build_workbench(model))
            .into(),
    }
}

#[test]
fn matrix_invariants_hold_across_180_cells() {
    let report = matrix_report(Platform::MacOS);
    assert_eq!(report.cells, WIDTHS.len() * MODES.len() * CONTRASTS.len());
    assert_eq!(report.cells, 180);
    assert!(report.invariants_hold, "180 格逐格对拍仲裁链口径");
    assert!(report.classes_seen == [true; 5]);
    assert_eq!(report.hit_targets_seen, [true, true]);
    assert_eq!(report.high_contrast_cells, 120);
    assert_eq!(report.zero_motion_cells, 0);
}

#[test]
fn shell_adapts_to_navigation_mode() {
    let model = WorkbenchViewModel::new("工作台", "状态");
    let narrow = resolve(&EnvironmentInput {
        window_width_dp: 480,
        platform: Platform::Android,
        ..EnvironmentInput::default()
    });
    let wide = resolve(&EnvironmentInput {
        window_width_dp: 1920,
        platform: Platform::MacOS,
        ..EnvironmentInput::default()
    });
    let narrow_shell = workbench_shell(&model, narrow);
    let wide_shell = workbench_shell(&model, wide);
    assert_ne!(
        format!("{narrow_shell:?}"),
        format!("{wide_shell:?}"),
        "窄屏与宽屏外壳必须不同"
    );
    let View::Element(narrow_root) = &narrow_shell else {
        panic!("窄屏外壳应为 Element");
    };
    let View::Element(wide_root) = &wide_shell else {
        panic!("宽屏外壳应为 Element");
    };
    assert_eq!(narrow_root.children.len(), 2);
    assert_eq!(wide_root.children.len(), 2);
}

#[test]
fn text_scale_motion_and_dlp_follow_environment() {
    let env = EnvironmentInput {
        text_scale: 3.5,
        reduced_motion: true,
        platform: Platform::HarmonyPc,
        ..EnvironmentInput::default()
    };
    let resolved = resolve(&env);
    assert_eq!(resolved.text_scale, 3.0);
    assert_eq!(resolved.motion_ms, 0);
    assert_eq!(resolved.dlp_id, env.platform.profile().dlp_id);
}
