//! 四轴自适应环境裁决(platform-dlp §4.1/§4.2)。
//!
//! 输入是宿主上报的原始环境信号;输出是**确定性**的布局/命中/材质/动效裁决,
//! 供 DLP 与引擎消费。仲裁顺序按 §4.2 五级链:P1 无障碍 > P2 输入模态 >
//! P3 空间几何 > P4 平台文化;本层不渲染,不依赖 layout/render。

use crate::dlp::Anatomy;
use crate::i18n::{TextDirection, is_rtl_locale};
use crate::platform::{Platform, WindowDecoration};
use crate::primitives::MaterialTier;
use crate::style::FocusKind;
use forma_kernel::NativeBackdrop;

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

// 主指针精度与对比度模式的定义在内核(AX-M17 详设 §2.1:单一真源),本层再导出。
pub use forma_kernel::ContrastMode;
pub use forma_kernel::PointerPrecision;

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
    pub pointer: PointerPrecision,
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
    /// 运行端身份(轴 3;§1.1 八端取值域,宿主必须显式上报)。
    pub platform: Platform,
}

impl Default for EnvironmentInput {
    fn default() -> Self {
        Self {
            window_width_dp: 1280,
            pointer: PointerPrecision::Fine,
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
            platform: Platform::MacOS,
        }
    }
}

/// 导航形态(§4.1 轴 1 适配输出)。
#[derive(Copy, Clone, Debug, Eq, PartialEq, Hash)]
pub enum NavigationMode {
    /// 窄屏:桌面/Web 收纳式导航(汉堡/抽屉)。
    Collapsed,
    /// 中屏:导航栏。
    Rail,
    /// 大屏:侧栏。
    Sidebar,
    /// 窄/中屏:底部标签栏(HIG TabView / M3 NavigationBar / HdsTabs)。
    BottomTabs,
}

/// 屏幕安全区避让边距(dp: 刘海/灵动岛/状态栏/手势条等)。
#[derive(Copy, Clone, Debug, Default, PartialEq)]
pub struct SafeAreaInsets {
    /// Top safe-area inset (dp).
    pub top: f32,
    /// Right safe-area inset (dp).
    pub right: f32,
    /// Bottom safe-area inset (dp).
    pub bottom: f32,
    /// Left safe-area inset (dp).
    pub left: f32,
}

impl SafeAreaInsets {
    /// 全零安全区(桌面/Web 或无避让需求)。
    #[must_use]
    pub const fn zero() -> Self {
        Self {
            top: 0.0,
            right: 0.0,
            bottom: 0.0,
            left: 0.0,
        }
    }

    /// 返回指定运行端的默认安全区边距(dp)。
    #[must_use]
    pub const fn for_platform(platform: Platform) -> Self {
        match platform {
            Platform::Ios => Self {
                top: 54.0,
                right: 0.0,
                bottom: 34.0,
                left: 0.0,
            },
            Platform::Android => Self {
                top: 28.0,
                right: 0.0,
                bottom: 20.0,
                left: 0.0,
            },
            Platform::HarmonyMobile => Self {
                top: 44.0,
                right: 0.0,
                bottom: 24.0,
                left: 0.0,
            },
            Platform::MacOS
            | Platform::Windows
            | Platform::LinuxGnome
            | Platform::HarmonyPc
            | Platform::Web => Self::zero(),
        }
    }

    /// Validate that all four edges are finite and non-negative.
    ///
    /// # Errors
    /// Returns [`forma_kernel::FormaError::InvalidOperation`] if any edge is NaN, infinite, or negative.
    pub fn validate(&self) -> Result<(), forma_kernel::FormaError> {
        let edges = [self.top, self.right, self.bottom, self.left];
        if edges.iter().any(|&v| !v.is_finite() || v < 0.0) {
            return Err(forma_kernel::FormaError::InvalidOperation {
                reason: alloc::string::String::from(
                    "safe area insets must be finite and non-negative",
                ),
            });
        }
        Ok(())
    }

    /// Return a validated copy with `-0.0` normalized to `+0.0` on all four edges.
    ///
    /// # Errors
    /// Returns [`forma_kernel::FormaError::InvalidOperation`] if any edge is NaN, infinite, or negative.
    pub fn validated_normalized(self) -> Result<Self, forma_kernel::FormaError> {
        self.validate()?;
        let norm = |v: f32| if v == 0.0 { 0.0 } else { v };
        Ok(Self {
            top: norm(self.top),
            right: norm(self.right),
            bottom: norm(self.bottom),
            left: norm(self.left),
        })
    }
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
    /// 平台解剖表取值:按钮序/主修饰键/滚动物理(§3.3 第 4 维)。
    pub anatomy: Anatomy,
    /// 焦点环绘制方式(§3.3 第 5 维)。
    pub focus_kind: FocusKind,
    /// 窗口装饰与布局避让侧(§3.4)。
    pub window_decoration: WindowDecoration,
    /// 材质窗口底板惯用值(§3.4;真实配方随激活 DLP,E2 落地)。
    pub backdrop: NativeBackdrop,
    /// 由宿主 locale 推导出的文本/布局书写方向(`SPEC-V4-04-R4`)。
    pub text_direction: TextDirection,
}

/// 最小触控热区(platform-dlp EI-01:Coarse ≥48dp,Fine ≥24px)。
///
/// 数值真源在内核(`forma_kernel::COARSE_MIN_HIT_DP`),此处为 dp 侧对齐视图。
pub const COARSE_MIN_HIT_DP: u16 = forma_kernel::COARSE_MIN_HIT_DP as u16;
/// 精密指针最小热区。
pub const FINE_MIN_HIT_DP: u16 = forma_kernel::FINE_MIN_HIT_DP as u16;
/// 相邻热区最小间距(EI-01)。
pub const MIN_HIT_GAP_DP: u16 = 8;

/// 按 §4.2 仲裁链解析环境。
///
/// P1:强制/高对比 → HighContrast 材质;动效归零仅由 Reduced Motion 触发(EI-05)。
/// P2:粗指针 → 48dp 热区;P3:平台+宽度+输入模态裁决导航形态(§4.1 轴 1/2/3);
/// P4:平台基包优先,通用包上 CJK 区域细化(§4.2 P4)。
#[must_use]
pub fn resolve(env: &EnvironmentInput) -> AdaptiveResolution {
    let size_class = WindowSizeClass::from_width(env.window_width_dp);
    let text_scale = env.text_scale.clamp(0.8, 3.0);

    // P1:无障碍/生理安全优先于一切视觉提案。
    let a11y_high = matches!(
        env.contrast,
        ContrastMode::High | ContrastMode::ForcedColors
    );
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
        matches!(env.pointer, PointerPrecision::Coarse) || env.input_mode == ActiveInputMode::Touch;
    let min_hit_target_dp = if coarse {
        COARSE_MIN_HIT_DP
    } else {
        FINE_MIN_HIT_DP
    };

    // P3:导航形态 = f(平台, 宽度档, 输入模态)(K2;桌面四端保持既有宽度阶梯)。
    let navigation_mode = env.platform.navigation_mode(size_class, coarse);
    let content_clamp = matches!(
        size_class,
        WindowSizeClass::Expanded | WindowSizeClass::Large | WindowSizeClass::XLarge
    );

    let profile = env.platform.profile();
    let text_direction = if is_rtl_locale(env.locale) {
        TextDirection::Rtl
    } else {
        TextDirection::Ltr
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
        dlp_id: profile.dlp_id,
        anatomy: profile.anatomy,
        focus_kind: profile.focus_kind,
        window_decoration: profile.window_decoration,
        backdrop: profile.backdrop,
        text_direction,
    }
}

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used, clippy::expect_used)]

    use super::*;
    use crate::dlp::{ButtonOrder, PrimaryModifier, ScrollPhysics};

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
    fn forced_contrast_sets_high_contrast_and_reduced_motion_zeroes_motion() {
        let env = EnvironmentInput {
            contrast: ContrastMode::ForcedColors,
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
            pointer: PointerPrecision::Coarse,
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
    fn macos_locale_binds_apple_hig_base() {
        // E2:macOS 基包 = dlp-apple-hig,排版文化由包内承载,locale 不再换包。
        for locale in ["zh-CN", "ja", "en-US"] {
            assert_eq!(
                resolve(&EnvironmentInput {
                    platform: Platform::MacOS,
                    locale,
                    ..EnvironmentInput::default()
                })
                .dlp_id,
                "dlp-apple-hig",
                "{locale}"
            );
        }
    }

    #[test]
    fn power_saver_degrades_material_to_balanced() {
        let env = EnvironmentInput {
            power_saver: true,
            ..EnvironmentInput::default()
        };
        assert_eq!(resolve(&env).material_tier, MaterialTier::Balanced);
    }

    // —— E1:平台轴驱动(K1/K2),断言按验收计划目标行为书写。——

    #[test]
    fn android_platform_selects_m3e_pack() {
        let env = EnvironmentInput {
            platform: Platform::Android,
            locale: "en-US",
            ..EnvironmentInput::default()
        };
        assert_eq!(resolve(&env).dlp_id, "dlp-android-m3e");
    }

    #[test]
    fn platform_pack_takes_precedence_over_cjk_locale() {
        let env = EnvironmentInput {
            platform: Platform::Android,
            locale: "zh-CN",
            ..EnvironmentInput::default()
        };
        assert_eq!(resolve(&env).dlp_id, "dlp-android-m3e");
    }

    #[test]
    fn windows_locale_binds_fluent2_base() {
        // E2:Windows 基包 = dlp-windows-fluent2,locale 不再换包。
        for locale in ["zh-CN", "en-US"] {
            assert_eq!(
                resolve(&EnvironmentInput {
                    platform: Platform::Windows,
                    locale,
                    ..EnvironmentInput::default()
                })
                .dlp_id,
                "dlp-windows-fluent2",
                "{locale}"
            );
        }
    }

    #[test]
    fn resolve_binds_official_platform_packs_end_to_end() {
        // 验收计划 §7 E2:resolve() 输出八端官方专属包(E2 前先红:
        // 鸿蒙移动/Web/macOS+zh 均未绑定专属包)。
        let zh_mobile = resolve(&EnvironmentInput {
            platform: Platform::HarmonyMobile,
            locale: "zh-CN",
            ..EnvironmentInput::default()
        });
        assert_eq!(zh_mobile.dlp_id, "dlp-harmonyos-mobile");
        let web = resolve(&EnvironmentInput {
            platform: Platform::Web,
            locale: "en-US",
            ..EnvironmentInput::default()
        });
        assert_eq!(web.dlp_id, "dlp-web-adaptive");
        let zh_mac = resolve(&EnvironmentInput {
            platform: Platform::MacOS,
            locale: "zh-CN",
            ..EnvironmentInput::default()
        });
        assert_eq!(zh_mac.dlp_id, "dlp-apple-hig");
    }

    #[test]
    fn desktop_platforms_keep_width_ladder() {
        let mac_narrow = resolve(&EnvironmentInput {
            platform: Platform::MacOS,
            window_width_dp: 480,
            ..EnvironmentInput::default()
        });
        let harmony_pc_mid = resolve(&EnvironmentInput {
            platform: Platform::HarmonyPc,
            window_width_dp: 900,
            ..EnvironmentInput::default()
        });
        assert_eq!(mac_narrow.navigation_mode, NavigationMode::Collapsed);
        assert_eq!(harmony_pc_mid.navigation_mode, NavigationMode::Rail);
    }

    #[test]
    fn handheld_compact_and_medium_use_bottom_tabs() {
        let ios = resolve(&EnvironmentInput {
            platform: Platform::Ios,
            window_width_dp: 480,
            ..EnvironmentInput::default()
        });
        let harmony = resolve(&EnvironmentInput {
            platform: Platform::HarmonyMobile,
            window_width_dp: 700,
            ..EnvironmentInput::default()
        });
        assert_eq!(ios.navigation_mode, NavigationMode::BottomTabs);
        assert_eq!(harmony.navigation_mode, NavigationMode::BottomTabs);
    }

    #[test]
    fn handheld_expanded_promotes_to_sidebar() {
        let env = resolve(&EnvironmentInput {
            platform: Platform::Ios,
            window_width_dp: 900,
            ..EnvironmentInput::default()
        });
        assert_eq!(env.navigation_mode, NavigationMode::Sidebar);
    }

    #[test]
    fn android_follows_m3_navigation_ladder() {
        let ladder = |width: u32| {
            resolve(&EnvironmentInput {
                platform: Platform::Android,
                window_width_dp: width,
                ..EnvironmentInput::default()
            })
            .navigation_mode
        };
        assert_eq!(ladder(480), NavigationMode::BottomTabs);
        assert_eq!(ladder(700), NavigationMode::Rail);
        assert_eq!(ladder(900), NavigationMode::Sidebar);
    }

    #[test]
    fn web_coarse_compact_uses_bottom_tabs_but_fine_pointer_does_not() {
        let coarse = resolve(&EnvironmentInput {
            platform: Platform::Web,
            window_width_dp: 480,
            pointer: PointerPrecision::Coarse,
            ..EnvironmentInput::default()
        });
        let fine = resolve(&EnvironmentInput {
            platform: Platform::Web,
            window_width_dp: 480,
            ..EnvironmentInput::default()
        });
        assert_eq!(coarse.navigation_mode, NavigationMode::BottomTabs);
        assert_eq!(fine.navigation_mode, NavigationMode::Collapsed);
    }

    #[test]
    fn windows_profile_binds_fluent_idiom() {
        let r = resolve(&EnvironmentInput {
            platform: Platform::Windows,
            ..EnvironmentInput::default()
        });
        assert_eq!(r.anatomy.button_order, ButtonOrder::PrimaryLeading);
        assert_eq!(r.anatomy.primary_modifier, PrimaryModifier::Ctrl);
        assert_eq!(r.anatomy.scroll_physics, ScrollPhysics::Clamp);
        assert_eq!(r.focus_kind, FocusKind::DoubleRing);
        assert_eq!(r.window_decoration, WindowDecoration::NativeTrailing);
        assert_eq!(r.backdrop, NativeBackdrop::Mica);
    }

    #[test]
    fn android_profile_matches_m3e_pack_anatomy() {
        let r = resolve(&EnvironmentInput {
            platform: Platform::Android,
            ..EnvironmentInput::default()
        });
        assert_eq!(
            r.anatomy,
            crate::dlp::pack_spec("android-m3-expressive")
                .expect("m3e spec")
                .anatomy
        );
        assert_eq!(r.focus_kind, FocusKind::DoubleRing);
    }

    #[test]
    fn default_platform_is_macos_and_resolution_carries_profile() {
        let r = resolve(&EnvironmentInput::default());
        let profile = Platform::default().profile();
        assert_eq!(Platform::default(), Platform::MacOS);
        assert_eq!(r.anatomy, profile.anatomy);
        assert_eq!(r.focus_kind, profile.focus_kind);
        assert_eq!(r.window_decoration, profile.window_decoration);
        assert_eq!(r.backdrop, profile.backdrop);
        assert_eq!(r.window_decoration, WindowDecoration::TrafficLeading);
        assert_eq!(r.anatomy.primary_modifier, PrimaryModifier::Cmd);
        assert_eq!(r.backdrop, NativeBackdrop::Acrylic);
        assert_eq!(r.text_direction, TextDirection::Ltr);
    }

    #[test]
    fn environment_resolve_sets_text_direction_from_locale() {
        for loc in ["ar-SA", "he-IL", "fa", "ur-PK"] {
            assert_eq!(
                resolve(&EnvironmentInput {
                    locale: loc,
                    ..EnvironmentInput::default()
                })
                .text_direction,
                TextDirection::Rtl,
                "{loc}"
            );
        }
        for loc in ["en-US", "zh-CN", "ja"] {
            assert_eq!(
                resolve(&EnvironmentInput {
                    locale: loc,
                    ..EnvironmentInput::default()
                })
                .text_direction,
                TextDirection::Ltr,
                "{loc}"
            );
        }
    }

    #[test]
    fn safe_area_insets_match_platform_defaults() {
        assert_eq!(SafeAreaInsets::zero(), SafeAreaInsets::default());
        assert_eq!(
            SafeAreaInsets::for_platform(Platform::Ios),
            SafeAreaInsets {
                top: 54.0,
                right: 0.0,
                bottom: 34.0,
                left: 0.0,
            }
        );
        assert_eq!(
            SafeAreaInsets::for_platform(Platform::Android),
            SafeAreaInsets {
                top: 28.0,
                right: 0.0,
                bottom: 20.0,
                left: 0.0,
            }
        );
        assert_eq!(
            SafeAreaInsets::for_platform(Platform::HarmonyMobile),
            SafeAreaInsets {
                top: 44.0,
                right: 0.0,
                bottom: 24.0,
                left: 0.0,
            }
        );
        for desktop in [
            Platform::MacOS,
            Platform::Windows,
            Platform::LinuxGnome,
            Platform::HarmonyPc,
            Platform::Web,
        ] {
            assert_eq!(
                SafeAreaInsets::for_platform(desktop),
                SafeAreaInsets::zero(),
                "{desktop:?}"
            );
        }
    }

    #[test]
    fn safe_area_insets_validate_rejects_negative_and_non_finite() {
        let valid = SafeAreaInsets {
            top: 44.0,
            right: -0.0,
            bottom: 300.0,
            left: 12.0,
        };
        assert!(valid.validate().is_ok());
        let norm = valid.validated_normalized().unwrap();
        assert_eq!(norm.top, 44.0);
        assert_eq!(norm.right.to_bits(), 0.0_f32.to_bits());
        assert_eq!(norm.bottom, 300.0);
        assert_eq!(norm.left, 12.0);

        for bad in [
            SafeAreaInsets {
                top: -1.0,
                ..SafeAreaInsets::zero()
            },
            SafeAreaInsets {
                right: f32::NAN,
                ..SafeAreaInsets::zero()
            },
            SafeAreaInsets {
                bottom: f32::INFINITY,
                ..SafeAreaInsets::zero()
            },
            SafeAreaInsets {
                left: f32::NEG_INFINITY,
                ..SafeAreaInsets::zero()
            },
        ] {
            assert!(matches!(
                bad.validate(),
                Err(forma_kernel::FormaError::InvalidOperation { .. })
            ));
            assert!(bad.validated_normalized().is_err());
        }
    }
}
