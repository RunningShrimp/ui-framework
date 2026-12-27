//! 可组合纯值 [`Theme`] 与平台控件几何皮肤 [`ControlSkinSpec`](`no_std + alloc`, 零外依)。
//!
//! [`Theme`] 将平台 DLP 基准令牌、控件几何参数与 W3C DTCG 局部覆盖统一为单一值对象，
//! 便于在 Stage 1A 中与既有 `DesignLanguagePack` / `StylePackage` 并存，并在后续 Wave
//! 平滑切换运行时引擎至 `Arc<Theme>`。

use alloc::string::String;

use forma_kernel::{ColorScheme, ContrastMode, FormaError};

use crate::dlp::{
    Anatomy, CornerRadii, ExtendedColors, FocusStyle, PackSpec, ShadowScale, SpacingScale, Tokens,
    TypeScale, find_builtin_spec_owned, high_contrast_tokens,
};
use crate::dtcg::apply_dtcg_json;
use crate::math::round_f32;
use crate::platform::Platform;
use crate::style::DefaultStyleDelegate;

/// 平台级控件几何皮肤规范(区分输入框底边线、开关尺寸/内嵌图标、胶囊控件、双层焦点环等)。
#[derive(Copy, Clone, Debug, Eq, PartialEq, Hash)]
pub enum ControlSkinSpec {
    /// Apple HIG Liquid Glass(macOS / iOS)。
    AppleLiquid,
    /// Windows Fluent 2(底边强调输入框、紧凑开关、双层焦点环)。
    FluentUnderline,
    /// Android Material 3 Expressive(高胶囊圆角、大号开关带内嵌图标)。
    MaterialExpressive,
    /// GNOME Libadwaita(扁平圆角、中性开关)。
    AdwaitaFlat,
    /// HarmonyOS(柔和胶囊控件)。
    HarmonyCapsule,
    /// Web Adaptive(跨浏览器均衡默认几何)。
    WebAdaptive,
    /// 高对比 / ForcedColors 安全态几何。
    HighContrast,
}

impl ControlSkinSpec {
    /// 全部 7 种控件皮肤变体。
    pub const ALL: [Self; 7] = [
        Self::AppleLiquid,
        Self::FluentUnderline,
        Self::MaterialExpressive,
        Self::AdwaitaFlat,
        Self::HarmonyCapsule,
        Self::WebAdaptive,
        Self::HighContrast,
    ];

    /// 按运行端与对比度模式选择控件皮肤。
    #[must_use]
    pub const fn for_platform(platform: Platform, contrast: ContrastMode) -> Self {
        if matches!(contrast, ContrastMode::High | ContrastMode::ForcedColors) {
            return Self::HighContrast;
        }
        match platform {
            Platform::MacOS | Platform::Ios => Self::AppleLiquid,
            Platform::Windows => Self::FluentUnderline,
            Platform::Android => Self::MaterialExpressive,
            Platform::LinuxGnome => Self::AdwaitaFlat,
            Platform::HarmonyPc | Platform::HarmonyMobile => Self::HarmonyCapsule,
            Platform::Web => Self::WebAdaptive,
        }
    }

    /// 文本输入框是否仅绘制底边线(Fluent 2 标志特征)。
    #[must_use]
    pub const fn input_border_bottom_only(self) -> bool {
        matches!(self, Self::FluentUnderline)
    }

    /// 开关控件宽度(dp)。
    #[must_use]
    pub const fn switch_width_dp(self) -> f32 {
        match self {
            Self::AppleLiquid => 51.0,
            Self::FluentUnderline => 40.0,
            Self::MaterialExpressive | Self::HighContrast => 52.0,
            Self::AdwaitaFlat => 48.0,
            Self::HarmonyCapsule | Self::WebAdaptive => 44.0,
        }
    }

    /// 开关控件高度(dp)。
    #[must_use]
    pub const fn switch_height_dp(self) -> f32 {
        match self {
            Self::AppleLiquid => 31.0,
            Self::FluentUnderline => 20.0,
            Self::MaterialExpressive => 32.0,
            Self::AdwaitaFlat => 26.0,
            Self::HarmonyCapsule | Self::WebAdaptive => 24.0,
            Self::HighContrast => 28.0,
        }
    }

    /// 开关滑块内是否绘制勾选/叉号图标(M3 Expressive 与高对比特征)。
    #[must_use]
    pub const fn switch_inner_icon(self) -> bool {
        matches!(self, Self::MaterialExpressive | Self::HighContrast)
    }

    /// 按钮/标签/输入控件是否优先采用全胶囊圆角。
    #[must_use]
    pub const fn capsule_controls(self) -> bool {
        matches!(self, Self::MaterialExpressive | Self::HarmonyCapsule)
    }

    /// 是否绘制双层高对比焦点环(Fluent 2 / M3 Expressive / HighContrast)。
    #[must_use]
    pub const fn focus_double_ring(self) -> bool {
        matches!(
            self,
            Self::FluentUnderline | Self::MaterialExpressive | Self::HighContrast
        )
    }
}

/// 可组合纯值主题对象(`no_std + alloc`, 零外部依赖)。
#[derive(Clone, Debug, PartialEq)]
pub struct Theme {
    /// 主题标识符。
    pub id: String,
    /// 核心设计令牌(色板、间距、字阶、动效与圆角基值)。
    pub tokens: Tokens,
    /// 控件几何皮肤。
    pub control_skin: ControlSkinSpec,
    /// 表面强制描边宽度(dp;高对比模式下 `>= 2.0`)。
    pub surface_border_width: f32,
    /// 扩展语义色(警告/成功/信息/遮罩/阴影)。
    pub extended_colors: ExtendedColors,
    /// 圆角阶梯(dp)。
    pub radii: CornerRadii,
    /// 阴影阶梯。
    pub shadows: ShadowScale,
    /// 焦点外观。
    pub focus_style: FocusStyle,
    /// 平台解剖与文化规则。
    pub anatomy: Anatomy,
}

fn is_dark_background(bg: [u8; 4]) -> bool {
    forma_kernel::math::relative_luminance(bg) < 0.18
}

fn opaque_tokens(mut tokens: Tokens) -> Tokens {
    let c = &mut tokens.colors;
    for rgba in [
        &mut c.background,
        &mut c.surface,
        &mut c.elevated,
        &mut c.text,
        &mut c.text_muted,
        &mut c.accent,
        &mut c.on_accent,
        &mut c.danger,
        &mut c.border,
        &mut c.focus_ring,
    ] {
        rgba[3] = 255;
    }
    tokens
}

impl Theme {
    /// 按平台、配色方案与对比度模式构建基准 [`Theme`]。
    #[must_use]
    pub fn for_platform(platform: Platform, scheme: ColorScheme, contrast: ContrastMode) -> Self {
        let high_contrast = matches!(contrast, ContrastMode::High | ContrastMode::ForcedColors);
        let dlp_id = if high_contrast {
            "high-contrast"
        } else if matches!(platform, Platform::Ios) {
            // `Platform::Ios.profile().dlp_id` stays bound to the legacy `dlp-apple-hig`
            // alias for frozen matrix tests, while `Theme` selects the dedicated iOS spec.
            "apple-hig-ios"
        } else {
            platform.profile().dlp_id
        };
        let spec = find_builtin_spec_owned(dlp_id)
            .or_else(|| find_builtin_spec_owned("default"))
            .unwrap_or_else(crate::dlp::embedded_hmi_pack);
        let mut tokens = if high_contrast {
            opaque_tokens(high_contrast_tokens())
        } else {
            spec.tokens_for_scheme(scheme)
        };
        if high_contrast {
            tokens.border_width = tokens.border_width.max(2);
        }
        let extended_colors = match (high_contrast, scheme) {
            (true, _) | (false, ColorScheme::Dark) => spec.dark_ext,
            (false, ColorScheme::Light) => spec.light_ext,
        };
        let control_skin = ControlSkinSpec::for_platform(platform, contrast);
        let surface_border_width = if high_contrast {
            f32::from(tokens.border_width.max(2))
        } else {
            f32::from(tokens.border_width)
        };
        Self {
            id: spec.id,
            tokens,
            control_skin,
            surface_border_width,
            extended_colors,
            radii: if high_contrast {
                spec.radii.min_border_safe()
            } else {
                spec.radii
            },
            shadows: spec.shadows,
            focus_style: spec.focus_style,
            anatomy: spec.anatomy,
        }
    }

    /// 派生可独立修改的副本(流式定制入口)。
    #[must_use]
    pub fn extend(&self) -> Self {
        self.clone()
    }

    /// 覆盖主题标识符。
    #[must_use]
    pub fn with_id(mut self, id: impl Into<String>) -> Self {
        self.id = id.into();
        self
    }

    /// 覆盖主强调色。
    #[must_use]
    pub fn with_accent(mut self, accent: [u8; 4]) -> Self {
        self.tokens.colors.accent = accent;
        self
    }

    /// 覆盖常规表面底色。
    #[must_use]
    pub fn with_surface(mut self, surface: [u8; 4]) -> Self {
        self.tokens.colors.surface = surface;
        self
    }

    /// 覆盖圆角阶梯并同步基础 `corner_radius`。
    #[must_use]
    pub fn with_radii(mut self, radii: CornerRadii) -> Self {
        self.radii = radii;
        #[allow(clippy::cast_possible_truncation, clippy::cast_sign_loss)]
        {
            self.tokens.corner_radius = round_f32(radii.md).clamp(0.0, f32::from(u16::MAX)) as u16;
        }
        self
    }

    /// 覆盖间距阶梯。
    #[must_use]
    pub fn with_spacing(mut self, spacing: SpacingScale) -> Self {
        self.tokens.spacing = spacing;
        self
    }

    /// 覆盖字阶。
    #[must_use]
    pub fn with_type_scale(mut self, type_scale: TypeScale) -> Self {
        self.tokens.type_scale = type_scale;
        self
    }

    /// 覆盖焦点外观并同步焦点环宽度/颜色令牌。
    #[must_use]
    pub fn with_focus(mut self, focus: FocusStyle) -> Self {
        self.focus_style = focus;
        self.tokens.focus_ring_width = focus.width;
        self.tokens.colors.focus_ring = focus.color;
        self
    }

    /// 覆盖平台解剖与文化规则。
    #[must_use]
    pub fn with_anatomy(mut self, anatomy: Anatomy) -> Self {
        self.anatomy = anatomy;
        self
    }

    /// 覆盖控件几何皮肤。
    #[must_use]
    pub fn with_control_skin(mut self, control_skin: ControlSkinSpec) -> Self {
        self.control_skin = control_skin;
        self
    }

    /// 使用 W3C DTCG 2025.10 JSON 局部覆盖当前主题(`$id` 可选)。
    ///
    /// # Errors
    ///
    /// JSON 语法错误、非法色值/尺寸或别名环路时返回 [`FormaError::InvalidOperation`]。
    pub fn with_dtcg_json(self, json: &str) -> Result<Self, FormaError> {
        let dark_mode = is_dark_background(self.tokens.colors.background);
        let prev_border_width = self.tokens.border_width;
        let base = PackSpec {
            id: self.id.clone(),
            aliases: alloc::vec::Vec::new(),
            light: self.tokens,
            dark: self.tokens,
            light_ext: self.extended_colors,
            dark_ext: self.extended_colors,
            radii: self.radii,
            shadows: self.shadows,
            focus_style: self.focus_style,
            anatomy: self.anatomy,
            idiom_pack: self.id,
            force_focus_ring: false,
            secondary_elevated: false,
            delegate: DefaultStyleDelegate {
                radii: self.radii,
                focus_kind: self.focus_style.kind,
                focus_width: f32::from(self.focus_style.width),
                focus_offset: f32::from(self.focus_style.offset),
            },
        };
        let patched = apply_dtcg_json(base, json, false)?;
        let (tokens, extended_colors) = if dark_mode {
            (patched.dark, patched.dark_ext)
        } else {
            (patched.light, patched.light_ext)
        };
        let mut focus_style = patched.focus_style;
        focus_style.color = if tokens.colors.focus_ring != self.tokens.colors.focus_ring {
            tokens.colors.focus_ring
        } else {
            self.focus_style.color
        };
        let surface_border_width = if tokens.border_width != prev_border_width {
            f32::from(tokens.border_width)
        } else {
            self.surface_border_width
        };
        Ok(Self {
            id: patched.id,
            tokens,
            control_skin: self.control_skin,
            surface_border_width,
            extended_colors,
            radii: patched.radii,
            shadows: patched.shadows,
            focus_style,
            anatomy: patched.anatomy,
        })
    }
}

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used, clippy::expect_used)]

    use forma_kernel::FocusKind;

    use super::*;
    use crate::dlp::{ButtonOrder, PrimaryModifier, ScrollPhysics};

    #[test]
    fn platform_dlps_and_control_skins_are_authentically_distinct() {
        let platforms = [
            Platform::MacOS,
            Platform::Windows,
            Platform::Android,
            Platform::LinuxGnome,
            Platform::HarmonyPc,
            Platform::HarmonyMobile,
            Platform::Web,
            Platform::Ios,
        ];
        let themes: alloc::vec::Vec<Theme> = platforms
            .iter()
            .map(|&p| Theme::for_platform(p, ColorScheme::Light, ContrastMode::Standard))
            .collect();

        // Windows Fluent 2 places primary confirmation on the leading side with bottom-border inputs.
        let win = &themes[1];
        assert_eq!(win.anatomy.button_order, ButtonOrder::PrimaryLeading);
        assert_eq!(win.control_skin, ControlSkinSpec::FluentUnderline);
        assert!(win.control_skin.input_border_bottom_only());
        assert!(win.control_skin.focus_double_ring());

        // Every platform DLP carries distinct spacing, type scale, radii, focus, and spring physics.
        for i in 0..themes.len() {
            assert!(
                themes[i].tokens.physics.validate().is_ok(),
                "{}: effects springs must stay critically damped",
                themes[i].id
            );
            for j in (i + 1)..themes.len() {
                let (a, b) = (&themes[i], &themes[j]);
                assert_ne!(a.tokens.spacing, b.tokens.spacing, "{} vs {}", a.id, b.id);
                assert_ne!(
                    a.tokens.type_scale, b.tokens.type_scale,
                    "{} vs {}",
                    a.id, b.id
                );
                assert_ne!(a.radii, b.radii, "{} vs {}", a.id, b.id);
                assert_ne!(
                    (
                        a.focus_style.kind,
                        a.focus_style.width,
                        a.focus_style.offset
                    ),
                    (
                        b.focus_style.kind,
                        b.focus_style.width,
                        b.focus_style.offset
                    ),
                    "{} vs {}",
                    a.id,
                    b.id
                );
                assert_ne!(a.tokens.physics, b.tokens.physics, "{} vs {}", a.id, b.id);
            }
        }

        // ControlSkinSpec exposes distinct geometry parameters across platform families.
        assert!(ControlSkinSpec::MaterialExpressive.switch_inner_icon());
        assert!(ControlSkinSpec::MaterialExpressive.capsule_controls());
        assert!(ControlSkinSpec::HarmonyCapsule.capsule_controls());
        assert!(!ControlSkinSpec::AppleLiquid.capsule_controls());
        assert!(
            ControlSkinSpec::AppleLiquid.switch_width_dp()
                > ControlSkinSpec::FluentUnderline.switch_width_dp()
        );
        let hc = Theme::for_platform(
            Platform::MacOS,
            ColorScheme::Dark,
            ContrastMode::ForcedColors,
        );
        assert_eq!(hc.control_skin, ControlSkinSpec::HighContrast);
        assert!(hc.surface_border_width >= 2.0);
    }

    #[test]
    fn fluent_theme_builder_customizes_tokens_without_mutating_base() {
        let base = Theme::for_platform(Platform::MacOS, ColorScheme::Light, ContrastMode::Standard);
        let custom = base
            .extend()
            .with_id("acme-desktop")
            .with_accent([124, 58, 237, 255])
            .with_surface([252, 250, 255, 255])
            .with_radii(CornerRadii {
                sm: 6.0,
                md: 12.0,
                lg: 20.0,
                pill: 999.0,
            })
            .with_spacing(SpacingScale {
                xs: 6,
                sm: 10,
                md: 16,
                lg: 28,
            })
            .with_focus(FocusStyle {
                kind: FocusKind::DoubleRing,
                width: 3,
                offset: 2,
                color: [124, 58, 237, 255],
            })
            .with_anatomy(Anatomy {
                button_order: ButtonOrder::PrimaryLeading,
                primary_modifier: PrimaryModifier::Ctrl,
                scroll_physics: ScrollPhysics::Clamp,
            })
            .with_control_skin(ControlSkinSpec::HarmonyCapsule);

        assert_eq!(custom.id, "acme-desktop");
        assert_eq!(custom.tokens.colors.accent, [124, 58, 237, 255]);
        assert_eq!(custom.tokens.colors.surface, [252, 250, 255, 255]);
        assert_eq!(custom.tokens.corner_radius, 12);
        assert_eq!(custom.focus_style.kind, FocusKind::DoubleRing);
        assert_eq!(custom.tokens.focus_ring_width, 3);
        assert_eq!(custom.anatomy.button_order, ButtonOrder::PrimaryLeading);
        assert_eq!(custom.control_skin, ControlSkinSpec::HarmonyCapsule);
        assert_eq!(base.id, "apple-hig-macos");
        assert_eq!(base.control_skin, ControlSkinSpec::AppleLiquid);
    }

    #[test]
    fn with_dtcg_json_overlays_partial_tokens_and_preserves_platform_skin() {
        let base = Theme::for_platform(
            Platform::Windows,
            ColorScheme::Light,
            ContrastMode::Standard,
        );
        let patched = base
            .extend()
            .with_dtcg_json(
                r##"{
                    "color": { "primary": { "$type": "color", "$value": "#0F766E" } },
                    "radius": { "md": { "$type": "dimension", "$value": "10px" } },
                    "border": { "width": { "$type": "dimension", "$value": "2px" } }
                }"##,
            )
            .expect("valid partial DTCG JSON");

        assert_eq!(patched.id, "windows-fluent2");
        assert_eq!(patched.tokens.colors.accent, [0x0F, 0x76, 0x6E, 255]);
        assert_eq!(patched.tokens.corner_radius, 10);
        assert!((patched.radii.md - 10.0).abs() < 0.01);
        assert!((patched.surface_border_width - 2.0).abs() < 0.01);
        assert_eq!(patched.anatomy.button_order, ButtonOrder::PrimaryLeading);
        assert_eq!(patched.control_skin, ControlSkinSpec::FluentUnderline);
        assert_eq!(patched.tokens.physics, base.tokens.physics);
        assert!(base.with_dtcg_json("{bad-json").is_err());
    }

    #[test]
    fn with_dtcg_json_preserves_android_radii_and_propagates_dark_overrides() {
        let android = Theme::for_platform(
            Platform::Android,
            ColorScheme::Light,
            ContrastMode::Standard,
        );
        let patched_android = android
            .with_dtcg_json(r##"{ "color": { "primary": { "$value": "#0F766E" } } }"##)
            .expect("partial primary override");
        assert_eq!(
            patched_android.tokens.colors.accent,
            [0x0F, 0x76, 0x6E, 255]
        );
        assert_eq!(
            patched_android.radii,
            CornerRadii {
                sm: 8.0,
                md: 20.0,
                lg: 28.0,
                pill: 999.0,
            }
        );

        let dark_base =
            Theme::for_platform(Platform::MacOS, ColorScheme::Dark, ContrastMode::Standard);
        let patched_dark = dark_base
            .extend()
            .with_dtcg_json(
                r##"{
                    "color": {
                        "primary": { "$value": "#7C3AED" },
                        "dark": {
                            "info": { "$value": "#38BDF8" },
                            "focus_ring": { "$value": "#FACC15" }
                        }
                    },
                    "border": { "default": { "$value": { "width": "2px", "color": "#94A3B8" } } }
                }"##,
            )
            .expect("dark partial override");
        assert_eq!(patched_dark.tokens.colors.accent, [0x7C, 0x3A, 0xED, 255]);
        assert_eq!(patched_dark.tokens.colors.border, [0x94, 0xA3, 0xB8, 255]);
        assert_eq!(patched_dark.extended_colors.info, [0x38, 0xBD, 0xF8, 255]);
        assert_eq!(patched_dark.focus_style.color, [0xFA, 0xCC, 0x15, 255]);
        assert_eq!(
            patched_dark.shadows.md.color, dark_base.shadows.md.color,
            "omitted shadow.md must preserve base dark shadow color"
        );
        assert!(is_dark_background(patched_dark.tokens.colors.background));
    }
}
