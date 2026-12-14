//! F6 自适应矩阵(无头):15 断点 ×4 输入模态 ×3 对比度 = 180 格回归。
//!
//! 出处:验收计划 §3 F6;platform-dlp §4.1/§4.2 五级仲裁链。矩阵是
//! `forma_design::environment::resolve` 纯函数回归,不渲染;300% 字号、
//! 减少动效与 DLP 归属另设探针。真机分辨率/动态字体属运行级,归 E10。

use crate::workbench::{WorkbenchModel, build_workbench};
use forma_design::environment::{COARSE_MIN_HIT_DP, FINE_MIN_HIT_DP};
use forma_design::{
    ActiveInputMode, AdaptiveResolution, ContrastMode, EnvironmentInput, MaterialTier,
    NavigationMode, Platform, PointerPrecision, WindowSizeClass, resolve,
};
use forma_kernel::ActionIntent;
use forma_rust_dsl::prelude::*;
use forma_rust_dsl::view::Direction;

/// 宽度断点:五档边界值与档内中值各取若干,共 15 档。
pub const WIDTHS: [u32; 15] = [
    0, 320, 599, 600, 720, 839, 840, 1000, 1199, 1200, 1400, 1599, 1600, 1920, 2560,
];
/// 输入模态四轴。
pub const MODES: [ActiveInputMode; 4] = [
    ActiveInputMode::Pointer,
    ActiveInputMode::Touch,
    ActiveInputMode::Keyboard,
    ActiveInputMode::Gamepad,
];
/// 对比度三档。
pub const CONTRASTS: [ContrastMode; 3] = [
    ContrastMode::Standard,
    ContrastMode::High,
    ContrastMode::ForcedColors,
];

/// 矩阵回归汇总。
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct MatrixReport {
    /// 参与回归的格子数(15×4×3=180)。
    pub cells: usize,
    /// 全部格子 resolve 两次相等,且 size_class/min_hit/material/motion
    /// 逐格对拍仲裁链口径无一违例(动效归零只随 Reduced Motion,规格 §4.2)。
    pub invariants_hold: bool,
    /// 五档宽度分类是否各被至少一个断点命中。
    pub classes_seen: [bool; 5],
    /// 是否观察到粗指针 48dp 与精指针 24dp 两档命中热区。
    pub hit_targets_seen: [bool; 2],
    /// 高对比/强制颜色格子数(应为 15×4×2=120;材质切档,动效不联动)。
    pub high_contrast_cells: usize,
    /// 动效归零格子数(矩阵内恒 0:环境固定 reduced_motion=false)。
    pub zero_motion_cells: usize,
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

/// 对指定平台跑满 180 格矩阵,产出汇总。
#[must_use]
pub fn matrix_report(platform: Platform) -> MatrixReport {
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
                    // 矩阵内指针轴随模态联动:Touch 粗指针,其余精指针。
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
                // 规范 §4.2 P1:高对比只切材质;动效归零仅由 Reduced Motion 触发
                // (EI-05)。矩阵环境固定 reduced_motion=false → 一律 160。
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

/// 导航标签条(F6 外壳用;桌面侧栏/窄屏底部条共用一组 Tab)。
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

/// 工作台外壳随裁决变形:窄屏(BottomTabs/Collapsed)标签置底,
/// 宽屏(Rail/Sidebar)左侧导航栏 + 主内容。同一份模型,布局随平台裁决。
#[must_use]
pub fn workbench_shell(model: WorkbenchModel, resolution: AdaptiveResolution) -> View {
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

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used, clippy::expect_used)]

    use super::*;
    use crate::workbench::AuditRow;

    #[test]
    fn matrix_invariants_hold_across_180_cells() {
        let report = matrix_report(Platform::MacOS);
        assert_eq!(report.cells, WIDTHS.len() * MODES.len() * CONTRASTS.len());
        assert_eq!(report.cells, 180);
        assert!(report.invariants_hold, "180 格逐格对拍仲裁链口径");
        assert!(
            report.classes_seen == [true; 5],
            "15 断点必须覆盖全部五档宽度分类"
        );
        assert_eq!(report.hit_targets_seen, [true, true]);
        assert_eq!(report.high_contrast_cells, 120);
        assert_eq!(report.zero_motion_cells, 0, "矩阵不动用 Reduced Motion");
    }

    #[test]
    fn shell_adapts_to_navigation_mode() {
        let rows: Vec<AuditRow> = Vec::new();
        let selected = std::collections::BTreeSet::new();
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
        let narrow_model = WorkbenchModel {
            heading: "工作台",
            status: "状态",
            selected: &selected,
            audit_rows: &rows,
            list_scroll_px: 0.0,
        };
        let narrow_shell = workbench_shell(narrow_model, narrow);
        let wide_model = WorkbenchModel {
            heading: "工作台",
            status: "状态",
            selected: &selected,
            audit_rows: &rows,
            list_scroll_px: 0.0,
        };
        let wide_shell = workbench_shell(wide_model, wide);
        // 两种裁决产出不同布局形态:外壳确实随环境变形。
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
        assert_eq!(narrow_root.children.len(), 2, "窄屏=主内容+底部标签");
        assert_eq!(wide_root.children.len(), 2, "宽屏=侧栏+主内容");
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
        assert_eq!(resolved.text_scale, 3.0, "字号夹取上限 300%");
        assert_eq!(resolved.motion_ms, 0, "减少动效必须归零");
        assert_eq!(
            resolved.dlp_id,
            env.platform.profile().dlp_id,
            "DLP 跟随平台基包"
        );
    }
}
