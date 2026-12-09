//! 四轴自适应环境裁决(platform-dlp §4.1/§4.2)。
//!
//! 输入是宿主上报的原始环境信号;输出是**确定性**的布局/命中/材质/动效裁决,
//! 供 DLP 与引擎消费。仲裁顺序按 §4.2 五级链:P1 无障碍 > P2 输入模态 >
//! P3 空间几何 > P4 平台文化;本层不渲染,不依赖 layout/render。

use crate::primitives::MaterialTier;

/// 窗口宽度分类(§4.1 决策矩阵:Compact <600 / Medium 600–839 / Expanded 840–1199 / Large 1200–1599 / XLarge ≥1600)。
#[derive(Copy, Clone, Debug, Eq, PartialEq, Hash, Ord, PartialOrd)]
pub enum WindowSizeClass {
    /// 窄屏。
    Compact,
    /// 中屏。
    Medium,
    /// 展开。
    Expanded,
    /// 大屏。
    Large,
    /// 超大屏。
    XLarge,
}

impl WindowSizeClass {
    /// 按窗口宽度(dp)分类。
    #[must_use]
    pub fn from_width(width_dp: u32) -> Self {
        match width_dp {
            0..=599 => Self::Compact,
            600..=839 => Self::Medium,
            840..=1199 => Self::Expanded,
            1200..=1599 => Self::Large,
            _ => Self::XLarge,
        }
    }
}

/// 主指针模态(§4.1 轴 2)。
#[derive(Copy, Clone, Debug, Eq, PartialEq, Hash)]
pub enum PointerKind {
    /// 精密指针(鼠标/触控板)。
    Fine,
    /// 粗指针(手指)。
    Coarse,
    /// 无指针(纯键盘/辅助技术)。
    None,
}

/// 最近一次真实交互来源(轴 2)。
#[derive(Copy, Clone, Debug, Eq, PartialEq, Hash)]
pub enum ActiveInputMode {
    /// 指针。
    Pointer,
    /// 触摸。
    Touch,
    /// 键盘。
    Keyboard,
    /// 手柄。
    Gamepad,
}

/// 对比度模式(轴 4)。
#[derive(Copy, Clone, Debug, Eq, PartialEq, Hash)]
pub enum ContrastMode {
    /// 标准。
    Standard,
    /// 高对比。
    High,
    /// 强制颜色(系统接管配色)。
    Forced,
}

/// 算力档位(轴 4 GPU 等级)。
#[derive(Copy, Clone, Debug, Eq, PartialEq, Hash)]
pub enum GpuTier {
    /// 低(软渲染/节能)。
    Low,
    /// 标准。
    Standard,
    /// 高。
    High,
}

/// 宿主上报的原始环境信号(§4.1 四轴字段子集)。
#[derive(Copy, Clone, Debug, PartialEq)]
pub struct EnvironmentInput {
    /// 窗口宽度(dp)。
    pub window_width_dp: u32,
    /// 主指针。
    pub pointer: PointerKind,
    /// 是否支持悬停。
    pub hover_capable: bool,
    /// 是否连接键盘。
    pub keyboard_attached: bool,
    /// 最近交互来源。
    pub input_mode: ActiveInputMode,
    /// 动态字体倍率(0.8..=3.0,越界夹取)。
    pub text_scale: f32,
    /// 对比度模式。
    pub contrast: ContrastMode,
    /// 是否减少动效。
    pub reduced_motion: bool,
    /// 是否减少透明。
    pub reduced_transparency: bool,
    /// 玻璃透明度 0..=1(仅 Full/Balanced 有意义)。
    pub glass_opacity: f32,
    /// 是否省电模式。
    pub power_saver: bool,
    /// 窗口是否聚焦。
    pub window_focused: bool,
    /// GPU 档位。
    pub gpu_tier: GpuTier,
    /// 宿主区域(BCP-47 前缀,如 `zh` / `ja` / `en`)。
    pub locale: &'static str,
}

impl Default for EnvironmentInput {
    fn default() -> Self {
        Self {
            window_width_dp: 1280,
            pointer: PointerKind::Fine,
            hover_capable: true,
            keyboard_attached: true,
            input_mode: ActiveInputMode::Pointer,
            text_scale: 1.0,
            contrast: ContrastMode::Standard,
            reduced_motion: false,
            reduced_transparency: false,
            glass_opacity: 0.6,
            power_saver: false,
            window_focused: true,
            gpu_tier: GpuTier::Standard,
            locale: "en",
        }
    }
}

/// 导航形态(§4.1 轴 1 适配输出)。
#[derive(Copy, Clone, Debug, Eq, PartialEq, Hash)]
pub enum NavigationMode {
    /// 窄屏:底栏/抽屉。
    Collapsed,
    /// 中屏:导航栏。
    Rail,
    /// 大屏:侧栏。
    Sidebar,
}

/// 裁决结果。
#[derive(Copy, Clone, Debug, PartialEq)]
pub struct AdaptiveResolution {
    /// 宽度分类。
    pub size_class: WindowSizeClass,
    /// 交互命中热区下限(dp)。
    pub min_hit_target_dp: u16,
    /// 相邻热区间距下限(dp)。
    pub min_hit_gap_dp: u16,
    /// 生效字体倍率(已夹取)。
    pub text_scale: f32,
    /// 材质档位(降级后)。
    pub material_tier: MaterialTier,
    /// 标准过渡时长(ms;减少动效时为 0)。
    pub motion_ms: u16,
    /// 导航形态。
    pub navigation_mode: NavigationMode,
    /// 是否启用正文行宽钳制。
    pub content_clamp: bool,
    /// 建议皮肤 id。
    pub dlp_id: &'static str,
}

/// 最小触控热区(platform-dlp EI-01:Coarse ≥48dp,Fine ≥24px)。
pub const COARSE_MIN_HIT_DP: u16 = 48;
/// 精密指针最小热区。
pub const FINE_MIN_HIT_DP: u16 = 24;
/// 相邻热区最小间距(EI-01)。
pub const MIN_HIT_GAP_DP: u16 = 8;

/// 按 §4.2 仲裁链解析环境。
///
/// P1:强制/高对比 → HighContrast 材质,动效归零;
/// P2:粗指针 → 48dp 热区;P3:窄屏折叠导航并启用内容钳制;P4:locale 选皮肤。
#[must_use]
pub fn resolve(env: &EnvironmentInput) -> AdaptiveResolution {
    let size_class = WindowSizeClass::from_width(env.window_width_dp);
    let text_scale = env.text_scale.clamp(0.8, 3.0);

    // P1:无障碍/生理安全优先于一切视觉提案。
    let a11y_high = matches!(env.contrast, ContrastMode::High | ContrastMode::Forced);
    let material_tier = if a11y_high {
        MaterialTier::HighContrast
    } else if env.reduced_transparency || !env.window_focused {
        MaterialTier::Solid
    } else if env.power_saver || env.gpu_tier == GpuTier::Low {
        MaterialTier::Balanced
    } else {
        MaterialTier::Full
    };
    let motion_ms = if env.reduced_motion { 0 } else { 160 };

    // P2:输入模态决定命中热区底线。
    let coarse =
        matches!(env.pointer, PointerKind::Coarse) || env.input_mode == ActiveInputMode::Touch;
    let min_hit_target_dp = if coarse {
        COARSE_MIN_HIT_DP
    } else {
        FINE_MIN_HIT_DP
    };

    // P3:空间几何决定导航形态与内容钳制。
    let navigation_mode = match size_class {
        WindowSizeClass::Compact | WindowSizeClass::Medium => NavigationMode::Collapsed,
        WindowSizeClass::Expanded => NavigationMode::Rail,
        WindowSizeClass::Large | WindowSizeClass::XLarge => NavigationMode::Sidebar,
    };
    let content_clamp = matches!(
        size_class,
        WindowSizeClass::Expanded | WindowSizeClass::Large | WindowSizeClass::XLarge
    );

    // P4:平台文化选择皮肤(CJK 区域走 cjk 排版皮肤)。
    let dlp_id = if env.locale.starts_with("zh")
        || env.locale.starts_with("ja")
        || env.locale.starts_with("ko")
    {
        "dlp-cjk"
    } else {
        "dlp-default"
    };

    AdaptiveResolution {
        size_class,
        min_hit_target_dp,
        min_hit_gap_dp: MIN_HIT_GAP_DP,
        text_scale,
        material_tier,
        motion_ms,
        navigation_mode,
        content_clamp,
        dlp_id,
    }
}

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used, clippy::expect_used)]

    use super::*;

    #[test]
    fn width_class_boundaries_match_matrix() {
        assert_eq!(WindowSizeClass::from_width(599), WindowSizeClass::Compact);
        assert_eq!(WindowSizeClass::from_width(600), WindowSizeClass::Medium);
        assert_eq!(WindowSizeClass::from_width(839), WindowSizeClass::Medium);
        assert_eq!(WindowSizeClass::from_width(840), WindowSizeClass::Expanded);
        assert_eq!(WindowSizeClass::from_width(1200), WindowSizeClass::Large);
        assert_eq!(WindowSizeClass::from_width(1600), WindowSizeClass::XLarge);
    }

    #[test]
    fn forced_contrast_overrides_material_and_motion() {
        let env = EnvironmentInput {
            contrast: ContrastMode::Forced,
            reduced_motion: true,
            ..EnvironmentInput::default()
        };
        let r = resolve(&env);
        assert_eq!(r.material_tier, MaterialTier::HighContrast);
        assert_eq!(r.motion_ms, 0);
    }

    #[test]
    fn coarse_pointer_raises_hit_target() {
        let env = EnvironmentInput {
            pointer: PointerKind::Coarse,
            ..EnvironmentInput::default()
        };
        let r = resolve(&env);
        assert_eq!(r.min_hit_target_dp, COARSE_MIN_HIT_DP);
        assert_eq!(r.min_hit_gap_dp, MIN_HIT_GAP_DP);
    }

    #[test]
    fn unfocused_window_degrades_to_solid_material() {
        let env = EnvironmentInput {
            window_focused: false,
            ..EnvironmentInput::default()
        };
        assert_eq!(resolve(&env).material_tier, MaterialTier::Solid);
    }

    #[test]
    fn compact_window_collapses_navigation_and_skips_clamp() {
        let env = EnvironmentInput {
            window_width_dp: 480,
            ..EnvironmentInput::default()
        };
        let r = resolve(&env);
        assert_eq!(r.navigation_mode, NavigationMode::Collapsed);
        assert!(!r.content_clamp);
        assert_eq!(r.size_class, WindowSizeClass::Compact);
    }

    #[test]
    fn large_window_uses_sidebar_and_clamps_content() {
        let env = EnvironmentInput {
            window_width_dp: 1440,
            ..EnvironmentInput::default()
        };
        let r = resolve(&env);
        assert_eq!(r.navigation_mode, NavigationMode::Sidebar);
        assert!(r.content_clamp);
    }

    #[test]
    fn text_scale_is_clamped_to_safe_range() {
        let low = resolve(&EnvironmentInput {
            text_scale: 0.1,
            ..EnvironmentInput::default()
        });
        let high = resolve(&EnvironmentInput {
            text_scale: 5.0,
            ..EnvironmentInput::default()
        });
        assert!((low.text_scale - 0.8).abs() < f32::EPSILON);
        assert!((high.text_scale - 3.0).abs() < f32::EPSILON);
    }

    #[test]
    fn cjk_locale_selects_cjk_pack() {
        assert_eq!(
            resolve(&EnvironmentInput {
                locale: "zh-CN",
                ..EnvironmentInput::default()
            })
            .dlp_id,
            "dlp-cjk"
        );
        assert_eq!(
            resolve(&EnvironmentInput {
                locale: "ja",
                ..EnvironmentInput::default()
            })
            .dlp_id,
            "dlp-cjk"
        );
        assert_eq!(
            resolve(&EnvironmentInput {
                locale: "en-US",
                ..EnvironmentInput::default()
            })
            .dlp_id,
            "dlp-default"
        );
    }

    #[test]
    fn power_saver_degrades_material_to_balanced() {
        let env = EnvironmentInput {
            power_saver: true,
            ..EnvironmentInput::default()
        };
        assert_eq!(resolve(&env).material_tier, MaterialTier::Balanced);
    }
}
