//! 可组合纯值 [`Theme`] 与平台控件几何皮肤 [`ControlSkinSpec`](`no_std + alloc`, 零外依)。
//!
//! [`Theme`] 将平台 DLP 基准令牌、控件几何参数、子部件样式覆盖与 W3C DTCG 局部覆盖
//! 统一为单一值对象，并直接承担控件绘制(`paint_control`)、焦点环规范与 EI-01/EI-02/EI-05
//! 护栏收口，取代旧版 `StylePackage` / `ControlStyleDelegate` / `PartStyleDelegate` 三重抽象。

use alloc::collections::BTreeMap;
use alloc::string::String;
use alloc::vec::Vec;

use forma_kernel::{
    AdaptiveEnvironment, ColorRole, ColorScheme, ContrastMode, FormaError, Paint, PointerPrecision,
    Rect, ResolvedMaterial, ResolvedTokenSet, SceneItem, Size, Stroke, SurfaceRole,
};

use crate::dlp::{
    Anatomy, CornerRadii, ExtendedColors, FocusStyle, PackSpec, ShadowScale, SpacingScale, Tokens,
    TypeScale, VisualState, find_builtin_spec_owned, high_contrast_tokens,
};
use crate::dtcg::apply_dtcg_json;
use crate::icons::{IconId, IconRegistry};
use crate::math::round_f32;
use crate::motion::{SpringSpec, Springs};
use crate::platform::Platform;
use crate::primitives::{MaterialTier, TriggerIntent};
use crate::resolution::{
    enforce_level3, resolve_material_for_tokens, resolve_tokens_for_tokens,
    tokens_to_resolved_with_ext,
};
use crate::style::{
    ControlKind, ControlVisualState, FocusKind, FocusRingSpec, PartId, PartStyle, emit_focus_ring,
    enforce_apca_body_contrast, enforce_hit_target,
};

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
    /// HarmonyOS 移动端(柔和胶囊控件)。
    HarmonyCapsule,
    /// HarmonyOS PC 2-in-1 桌面(紧凑桌面几何)。
    HarmonyDesktop,
    /// Web Adaptive(跨浏览器均衡默认几何)。
    WebAdaptive,
    /// 高对比 / ForcedColors 安全态几何。
    HighContrast,
}

impl ControlSkinSpec {
    /// 全部 8 种控件皮肤变体。
    pub const ALL: [Self; 8] = [
        Self::AppleLiquid,
        Self::FluentUnderline,
        Self::MaterialExpressive,
        Self::AdwaitaFlat,
        Self::HarmonyCapsule,
        Self::HarmonyDesktop,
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
            Platform::HarmonyPc => Self::HarmonyDesktop,
            Platform::HarmonyMobile => Self::HarmonyCapsule,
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
            Self::FluentUnderline | Self::HarmonyDesktop => 40.0,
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
            Self::FluentUnderline | Self::HarmonyDesktop => 20.0,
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
    /// 复合控件子部件样式覆写表。
    pub part_overrides: BTreeMap<PartId, PartStyle>,
    /// Unclamped wide-gamut / HDR colors keyed by canonical flat DTCG path (`SPEC-V4-06-R2`).
    pub wide_colors: BTreeMap<String, crate::color::WideColor>,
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

fn platform_for_spec_id(id: &str) -> Platform {
    match id {
        "apple-hig-macos" => Platform::MacOS,
        "apple-hig-ios" => Platform::Ios,
        "windows-fluent2" => Platform::Windows,
        "android-m3-expressive" => Platform::Android,
        "gnome-adwaita" => Platform::LinuxGnome,
        "harmonyos-pc" => Platform::HarmonyPc,
        "harmonyos-mobile" => Platform::HarmonyMobile,
        _ => Platform::Web,
    }
}

fn shade(color: [u8; 4], factor_num: u16, factor_den: u16) -> [u8; 4] {
    [
        ((u16::from(color[0]) * factor_num) / factor_den).min(255) as u8,
        ((u16::from(color[1]) * factor_num) / factor_den).min(255) as u8,
        ((u16::from(color[2]) * factor_num) / factor_den).min(255) as u8,
        color[3],
    ]
}

fn state_tint(base: [u8; 4], state: VisualState) -> [u8; 4] {
    match state {
        VisualState::Rest => base,
        VisualState::Hover => shade(base, 11, 12),
        VisualState::Pressed => shade(base, 5, 6),
        VisualState::Disabled => shade(base, 3, 4),
    }
}

impl Default for Theme {
    /// 默认 `"default"` 浅色标准主题(零 panic 回退至 [`crate::dlp::embedded_hmi_pack`])。
    fn default() -> Self {
        Self::by_id("default", ColorScheme::Light, ContrastMode::Standard).unwrap_or_else(|| {
            let spec = crate::dlp::embedded_hmi_pack();
            Self::from_pack_spec(
                &spec,
                Platform::Web,
                ColorScheme::Light,
                ContrastMode::Standard,
            )
        })
    }
}

/// OS appearance snapshot routed into [`ThemeProvider`] (`SPEC-V4-05-R1`, `PC-07`).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct ThemeAppearance {
    /// Light or Dark color scheme.
    pub scheme: ColorScheme,
    /// Standard, High, or ForcedColors contrast mode.
    pub contrast: ContrastMode,
    /// OS reduced-motion preference (`EI-05`).
    pub reduced_motion: bool,
}

impl Default for ThemeAppearance {
    fn default() -> Self {
        Self {
            scheme: ColorScheme::Light,
            contrast: ContrastMode::Standard,
            reduced_motion: false,
        }
    }
}

/// Idempotent OS appearance -> [`Theme`] resolver & cache (`no_std + alloc`, flat owned API).
///
/// Identical `(platform, appearance)` notifications return `false` without rebuilding [`Theme`]
/// or incrementing [`Self::recompute_count`].
#[derive(Clone, Debug, PartialEq)]
pub struct ThemeProvider {
    platform: Platform,
    appearance: ThemeAppearance,
    active_theme: Theme,
    recompute_count: u64,
}

impl ThemeProvider {
    /// Create a provider for `platform` and initial `(scheme, contrast)` (`recompute_count == 1`).
    #[must_use]
    pub fn new(platform: Platform, scheme: ColorScheme, contrast: ContrastMode) -> Self {
        let appearance = ThemeAppearance {
            scheme,
            contrast,
            reduced_motion: false,
        };
        let env = AdaptiveEnvironment {
            color_scheme: scheme,
            contrast_mode: contrast,
            reduced_motion: false,
            ..AdaptiveEnvironment::default()
        };
        Self {
            platform,
            appearance,
            active_theme: Theme::for_environment(platform, &env),
            recompute_count: 1,
        }
    }

    /// Create a provider initialized from an [`AdaptiveEnvironment`] (`recompute_count == 1`).
    #[must_use]
    pub fn for_environment(platform: Platform, env: &AdaptiveEnvironment) -> Self {
        Self {
            platform,
            appearance: ThemeAppearance {
                scheme: env.color_scheme,
                contrast: env.contrast_mode,
                reduced_motion: env.reduced_motion,
            },
            active_theme: Theme::for_environment(platform, env),
            recompute_count: 1,
        }
    }

    fn recompute(&mut self) {
        let env = AdaptiveEnvironment {
            color_scheme: self.appearance.scheme,
            contrast_mode: self.appearance.contrast,
            reduced_motion: self.appearance.reduced_motion,
            ..AdaptiveEnvironment::default()
        };
        self.active_theme = Theme::for_environment(self.platform, &env);
        self.recompute_count = self.recompute_count.saturating_add(1);
    }

    /// Apply a full [`ThemeAppearance`]; returns `true` iff the effective theme changed.
    pub fn update(&mut self, next: ThemeAppearance) -> bool {
        if self.appearance == next {
            return false;
        }
        self.appearance = next;
        self.recompute();
        true
    }

    /// Toggle dark/light scheme idempotently; returns `true` iff changed.
    pub fn set_dark_mode(&mut self, dark: bool) -> bool {
        let scheme = if dark {
            ColorScheme::Dark
        } else {
            ColorScheme::Light
        };
        self.update(ThemeAppearance {
            scheme,
            ..self.appearance
        })
    }

    /// Update contrast mode idempotently; returns `true` iff changed.
    pub fn set_contrast_mode(&mut self, contrast: ContrastMode) -> bool {
        self.update(ThemeAppearance {
            contrast,
            ..self.appearance
        })
    }

    /// Update reduced-motion flag idempotently; returns `true` iff changed.
    pub fn set_reduced_motion(&mut self, reduced_motion: bool) -> bool {
        self.update(ThemeAppearance {
            reduced_motion,
            ..self.appearance
        })
    }

    /// Switch target platform DLP idempotently (e.g. `HarmonyMobile` -> `HarmonyPc`).
    pub fn set_platform(&mut self, platform: Platform) -> bool {
        if self.platform == platform {
            return false;
        }
        self.platform = platform;
        self.recompute();
        true
    }

    /// Current resolved theme (flat owned clone, zero `<'a>`).
    #[must_use]
    pub fn resolved_theme(&self) -> Theme {
        self.active_theme.clone()
    }

    /// Current appearance snapshot (`Copy`).
    #[must_use]
    pub const fn appearance(&self) -> ThemeAppearance {
        self.appearance
    }

    /// Current platform (`Copy`).
    #[must_use]
    pub const fn platform(&self) -> Platform {
        self.platform
    }

    /// Number of theme computations performed (starts at `1` after construction).
    #[must_use]
    pub const fn recompute_count(&self) -> u64 {
        self.recompute_count
    }
}

impl Theme {
    /// 按平台、配色方案与对比度模式构建基准 [`Theme`]。
    #[must_use]
    pub fn for_platform(platform: Platform, scheme: ColorScheme, contrast: ContrastMode) -> Self {
        let high_contrast = matches!(contrast, ContrastMode::High | ContrastMode::ForcedColors);
        let dlp_id = if high_contrast {
            "high-contrast"
        } else if matches!(platform, Platform::Ios) {
            // `Platform::Ios.profile().dlp_id` now returns `"apple-hig-ios"`.
            "apple-hig-ios"
        } else {
            platform.profile().dlp_id
        };
        let spec = find_builtin_spec_owned(dlp_id)
            .or_else(|| find_builtin_spec_owned("default"))
            .unwrap_or_else(crate::dlp::embedded_hmi_pack);
        Self::from_pack_spec(&spec, platform, scheme, contrast)
    }

    /// 按平台与完整 [`AdaptiveEnvironment`] 解析 [`Theme`](EI-02 / EI-05)。
    ///
    /// 当 `env.reduced_motion` 为 `true` 时归零时长与空间弹簧刚度(`EI-05`)，
    /// 保留临界阻尼的 `effects` 弹簧表。
    #[must_use]
    pub fn for_environment(platform: Platform, env: &AdaptiveEnvironment) -> Self {
        let mut theme = if !env.dlp.is_empty() {
            Self::by_id(&env.dlp, env.color_scheme, env.contrast_mode).unwrap_or_else(|| {
                Self::for_platform(platform, env.color_scheme, env.contrast_mode)
            })
        } else {
            Self::for_platform(platform, env.color_scheme, env.contrast_mode)
        };
        if env.glass_opacity == 0.0 {
            theme.tokens.colors.background[3] = 255;
            theme.tokens.colors.surface[3] = 255;
            theme.tokens.colors.elevated[3] = 255;
        }
        if env.reduced_motion {
            theme.tokens.motion.standard_ms = 0;
            theme.tokens.motion.emphasized_ms = 0;
            // Zero stiffness snaps `motion::sample` directly to 1.0 while keeping `damping_milli = 1000`.
            let zero_spatial = SpringSpec::from_milli(1000, 0);
            theme.tokens.physics.spatial = Springs {
                fast: zero_spatial,
                default: zero_spatial,
                slow: zero_spatial,
            };
        }
        theme
    }

    /// 按内置规范 ID 或兼容别名查找并构建 [`Theme`]。
    #[must_use]
    pub fn by_id(id: &str, scheme: ColorScheme, contrast: ContrastMode) -> Option<Self> {
        let spec = find_builtin_spec_owned(id)?;
        let platform = platform_for_spec_id(&spec.id);
        let effective_contrast = if spec.id == "high-contrast" {
            match contrast {
                ContrastMode::ForcedColors => ContrastMode::ForcedColors,
                ContrastMode::High | ContrastMode::Standard => ContrastMode::High,
            }
        } else {
            contrast
        };
        Some(Self::from_pack_spec(
            &spec,
            platform,
            scheme,
            effective_contrast,
        ))
    }

    /// 从任意 [`PackSpec`] 结合平台、配色方案与对比度模式构建 [`Theme`]。
    #[must_use]
    pub fn from_pack_spec(
        spec: &PackSpec,
        platform: Platform,
        scheme: ColorScheme,
        contrast: ContrastMode,
    ) -> Self {
        let high_contrast = matches!(contrast, ContrastMode::High | ContrastMode::ForcedColors);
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
        let focus_style = if high_contrast {
            FocusStyle {
                width: spec.focus_style.width.max(2),
                color: tokens.colors.focus_ring,
                ..spec.focus_style
            }
        } else {
            spec.focus_style
        };
        Self {
            id: spec.id.clone(),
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
            focus_style,
            anatomy: spec.anatomy,
            part_overrides: BTreeMap::new(),
            wide_colors: spec.wide_colors.clone(),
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

    /// 写入指定复合控件子部件的样式覆写。
    #[must_use]
    pub fn with_part_style(mut self, part: PartId, style: PartStyle) -> Self {
        self.part_overrides.insert(part, style);
        self
    }

    /// 查询指定复合控件子部件的样式覆写。
    #[must_use]
    pub fn part_style(&self, part: PartId) -> Option<PartStyle> {
        self.part_overrides.get(&part).copied()
    }

    /// 按表面角色与材质档位解析当前主题材质(高对比档强制不透明并在浮层加 2px 实边框)。
    #[must_use]
    pub fn resolve_material(&self, role: SurfaceRole, tier: MaterialTier) -> ResolvedMaterial {
        resolve_material_for_tokens(&self.tokens, role, tier)
    }

    /// 按材质档位解析当前主题的 13 角色令牌集(规范 §6.2 降级底线)。
    #[must_use]
    pub fn tokens_for_tier(&self, tier: MaterialTier) -> ResolvedTokenSet {
        resolve_tokens_for_tokens(&self.tokens, &self.extended_colors, tier)
    }

    /// 解析运行时 13 角色令牌集并强制 `EI-02` APCA `|Lc| >= 75` 与高对比描边下限。
    #[must_use]
    pub fn resolved_tokens(&self) -> ResolvedTokenSet {
        let mut resolved = tokens_to_resolved_with_ext(&self.tokens, &self.extended_colors);
        if self.control_skin == ControlSkinSpec::HighContrast {
            #[allow(clippy::cast_possible_truncation, clippy::cast_sign_loss)]
            let forced_w = round_f32(self.surface_border_width.max(2.0))
                .clamp(2.0, f32::from(u16::MAX)) as u16;
            resolved.surface_border_width = forced_w.max(self.tokens.border_width).max(2);
            resolved = enforce_level3(resolved);
        } else if self.surface_border_width >= 2.0 {
            // Standard mode keeps `surface_border_width = 0` (ADR-021) for pixel parity
            // unless an explicit >= 2dp border width override is configured.
            #[allow(clippy::cast_possible_truncation, clippy::cast_sign_loss)]
            {
                resolved.surface_border_width =
                    round_f32(self.surface_border_width).clamp(2.0, f32::from(u16::MAX)) as u16;
            }
        }
        enforce_apca_body_contrast(resolved)
    }

    /// 当前主题的焦点环绘制规范。
    #[must_use]
    pub fn focus_ring_spec(&self) -> FocusRingSpec {
        let kind = if self.control_skin.focus_double_ring() {
            FocusKind::DoubleRing
        } else {
            self.focus_style.kind
        };
        let min_width = if self.control_skin == ControlSkinSpec::HighContrast {
            self.surface_border_width.max(2.0)
        } else {
            0.0
        };
        FocusRingSpec {
            kind,
            width: f32::from(self.focus_style.width).max(min_width),
            offset: f32::from(self.focus_style.offset),
            color: self.focus_style.color,
        }
    }

    fn focus_ring_spec_with_tokens(&self, resolved: &ResolvedTokenSet) -> FocusRingSpec {
        let kind = if self.control_skin.focus_double_ring() {
            FocusKind::DoubleRing
        } else {
            self.focus_style.kind
        };
        let min_width = if self.control_skin == ControlSkinSpec::HighContrast {
            self.surface_border_width
                .max(2.0)
                .max(f32::from(resolved.surface_border_width))
        } else {
            f32::from(resolved.surface_border_width)
        };
        FocusRingSpec {
            kind,
            width: f32::from(self.focus_style.width).max(min_width),
            offset: f32::from(self.focus_style.offset),
            color: resolved.get(ColorRole::FocusRing),
        }
    }

    fn control_corner_radius(&self, kind: ControlKind) -> f32 {
        let capsule = self.control_skin.capsule_controls();
        match kind {
            ControlKind::Button(_) => {
                if capsule {
                    self.radii.pill
                } else {
                    self.radii.md
                }
            }
            ControlKind::Checkbox { .. } => self.radii.sm.clamp(2.0, 6.0),
            ControlKind::Radio { .. } | ControlKind::Switch { .. } | ControlKind::Slider { .. } => {
                self.radii.pill
            }
            ControlKind::TextInput { .. } | ControlKind::Tab { .. } => {
                if capsule {
                    self.radii.pill
                } else {
                    self.radii.sm
                }
            }
            ControlKind::FocusRing { .. } => self.radii.sm,
        }
    }

    /// 使用 [`Self::resolved_tokens`] 生成控件绘制指令列表。
    #[must_use]
    pub fn paint_control(
        &self,
        kind: ControlKind,
        state: ControlVisualState,
        rect: Rect,
    ) -> Vec<SceneItem> {
        let resolved = self.resolved_tokens();
        self.paint_control_with_tokens(kind, state, rect, &resolved)
    }

    /// 使用给定解析令牌集生成控件绘制指令列表(按 [`ControlSkinSpec`]、圆角与焦点样式分化)。
    #[must_use]
    #[allow(clippy::too_many_lines)]
    pub fn paint_control_with_tokens(
        &self,
        kind: ControlKind,
        state: ControlVisualState,
        rect: Rect,
        resolved: &ResolvedTokenSet,
    ) -> Vec<SceneItem> {
        let mut items = Vec::new();
        let accent = resolved.get(ColorRole::Accent);
        let on_accent = resolved.get(ColorRole::OnAccent);
        let surface = resolved.get(ColorRole::Surface);
        let border = resolved.get(ColorRole::Border);
        let danger = resolved.get(ColorRole::Danger);
        let text = resolved.get(ColorRole::Text);
        let muted = resolved.get(ColorRole::TextMuted);
        let focus_color = resolved.focus_ring_color_for(Some(surface));
        let disabled = state.visual == VisualState::Disabled;
        let forced_border_w = f32::from(resolved.surface_border_width.max(1));

        match kind {
            ControlKind::Button(intent) => {
                let r = self.control_corner_radius(kind);
                let (base_fill, stroke) = match intent {
                    TriggerIntent::Primary => (
                        state_tint(accent, state.visual),
                        (resolved.surface_border_width > 0).then_some(Stroke {
                            width: forced_border_w,
                            color: border,
                        }),
                    ),
                    TriggerIntent::Destructive => (
                        state_tint(danger, state.visual),
                        (resolved.surface_border_width > 0).then_some(Stroke {
                            width: forced_border_w,
                            color: border,
                        }),
                    ),
                    TriggerIntent::Secondary => (
                        state_tint(surface, state.visual),
                        Some(Stroke {
                            width: forced_border_w,
                            color: border,
                        }),
                    ),
                    TriggerIntent::Subtle => (
                        state_tint(resolved.get(ColorRole::Background), state.visual),
                        None,
                    ),
                    TriggerIntent::Ghost => (
                        match state.visual {
                            VisualState::Hover | VisualState::Pressed => {
                                [text[0], text[1], text[2], 24]
                            }
                            _ => [0, 0, 0, 0],
                        },
                        None,
                    ),
                };
                if matches!(intent, TriggerIntent::Primary | TriggerIntent::Secondary) && !disabled
                {
                    items.push(SceneItem::BoxShadow {
                        rect,
                        radii: [r; 4],
                        color: [0, 0, 0, 28],
                        blur: 4.0,
                        spread: 0.0,
                        offset: (0.0, 1.0),
                        clip: None,
                    });
                }
                items.push(SceneItem::RoundedRect {
                    rect,
                    radii: [r; 4],
                    fill: Paint::Solid(base_fill),
                    border: stroke,
                    clip: None,
                });
            }
            ControlKind::Checkbox {
                checked,
                indeterminate,
            } => {
                let r = self.control_corner_radius(kind);
                let is_on = checked || indeterminate;
                let fill = if disabled {
                    muted
                } else if is_on {
                    state_tint(accent, state.visual)
                } else {
                    surface
                };
                let stroke_color = if state.error {
                    danger
                } else if is_on && !disabled {
                    accent
                } else {
                    border
                };
                items.push(SceneItem::RoundedRect {
                    rect,
                    radii: [r; 4],
                    fill: Paint::Solid(fill),
                    border: Some(Stroke {
                        width: forced_border_w.max(1.5),
                        color: stroke_color,
                    }),
                    clip: None,
                });
                if checked {
                    #[cfg(feature = "std")]
                    let check_item = IconRegistry::builtins().to_scene_item(
                        IconId::Check,
                        rect,
                        on_accent,
                        None,
                    );
                    #[cfg(not(feature = "std"))]
                    let check_item = IconRegistry::with_builtins().to_scene_item(
                        IconId::Check,
                        rect,
                        on_accent,
                        None,
                    );
                    if let Some(check) = check_item {
                        items.push(check);
                    }
                } else if indeterminate {
                    let bar_h = (rect.height * 0.16).max(2.0);
                    let bar_w = rect.width * 0.54;
                    items.push(SceneItem::RoundedRect {
                        rect: Rect {
                            x: rect.x + (rect.width - bar_w) * 0.5,
                            y: rect.y + (rect.height - bar_h) * 0.5,
                            width: bar_w,
                            height: bar_h,
                        },
                        radii: [bar_h * 0.5; 4],
                        fill: Paint::Solid(on_accent),
                        border: None,
                        clip: None,
                    });
                }
            }
            ControlKind::Radio { selected } => {
                let r = rect.width.min(rect.height) * 0.5;
                let stroke_color = if state.error {
                    danger
                } else if selected && !disabled {
                    accent
                } else {
                    border
                };
                items.push(SceneItem::RoundedRect {
                    rect,
                    radii: [r; 4],
                    fill: Paint::Solid(surface),
                    border: Some(Stroke {
                        width: forced_border_w.max(1.5),
                        color: stroke_color,
                    }),
                    clip: None,
                });
                if selected {
                    let dot_s = rect.width.min(rect.height) * 0.46;
                    let dot_color = if disabled { muted } else { accent };
                    items.push(SceneItem::RoundedRect {
                        rect: Rect {
                            x: rect.x + (rect.width - dot_s) * 0.5,
                            y: rect.y + (rect.height - dot_s) * 0.5,
                            width: dot_s,
                            height: dot_s,
                        },
                        radii: [dot_s * 0.5; 4],
                        fill: Paint::Solid(dot_color),
                        border: None,
                        clip: None,
                    });
                }
            }
            ControlKind::Switch { checked } => {
                let r = rect.height * 0.5;
                let track_fill = if disabled {
                    muted
                } else if checked {
                    state_tint(accent, state.visual)
                } else {
                    shade(border, 19, 20)
                };
                let track_border = if checked {
                    accent
                } else if resolved.surface_border_width > 0 {
                    border
                } else {
                    muted
                };
                items.push(SceneItem::RoundedRect {
                    rect,
                    radii: [r; 4],
                    fill: Paint::Solid(track_fill),
                    border: Some(Stroke {
                        width: forced_border_w.max(1.0),
                        color: track_border,
                    }),
                    clip: None,
                });
                let pad = 2.0_f32;
                let thumb_d = (rect.height - 2.0 * pad).max(4.0);
                let thumb_x = if checked {
                    rect.x + rect.width - pad - thumb_d
                } else {
                    rect.x + pad
                };
                let thumb_rect = Rect {
                    x: thumb_x,
                    y: rect.y + pad,
                    width: thumb_d,
                    height: thumb_d,
                };
                items.push(SceneItem::BoxShadow {
                    rect: thumb_rect,
                    radii: [thumb_d * 0.5; 4],
                    color: [0, 0, 0, 40],
                    blur: 2.0,
                    spread: 0.0,
                    offset: (0.0, 1.0),
                    clip: None,
                });
                items.push(SceneItem::RoundedRect {
                    rect: thumb_rect,
                    radii: [thumb_d * 0.5; 4],
                    fill: Paint::Solid(on_accent),
                    border: None,
                    clip: None,
                });
                if self.control_skin.switch_inner_icon() {
                    let icon = if checked {
                        IconId::Check
                    } else {
                        IconId::Close
                    };
                    let icon_pad = (thumb_d * 0.18).max(1.0);
                    let icon_rect = Rect {
                        x: thumb_rect.x + icon_pad,
                        y: thumb_rect.y + icon_pad,
                        width: (thumb_rect.width - 2.0 * icon_pad).max(1.0),
                        height: (thumb_rect.height - 2.0 * icon_pad).max(1.0),
                    };
                    let icon_color = if disabled {
                        surface
                    } else if checked {
                        accent
                    } else {
                        border
                    };
                    #[cfg(feature = "std")]
                    let icon_item =
                        IconRegistry::builtins().to_scene_item(icon, icon_rect, icon_color, None);
                    #[cfg(not(feature = "std"))]
                    let icon_item = IconRegistry::with_builtins()
                        .to_scene_item(icon, icon_rect, icon_color, None);
                    if let Some(item) = icon_item {
                        items.push(item);
                    }
                }
            }
            ControlKind::Slider { ratio } => {
                let t = if ratio.is_finite() {
                    ratio.clamp(0.0, 1.0)
                } else {
                    0.0
                };
                let track_h = 4.0_f32;
                let track_y = rect.y + (rect.height - track_h) * 0.5;
                let thumb_d = 16.0_f32.min(rect.height);
                let track_w = (rect.width - thumb_d).max(1.0);
                let track_x = rect.x + thumb_d * 0.5;
                items.push(SceneItem::RoundedRect {
                    rect: Rect {
                        x: track_x,
                        y: track_y,
                        width: track_w,
                        height: track_h,
                    },
                    radii: [track_h * 0.5; 4],
                    fill: Paint::Solid(border),
                    border: None,
                    clip: None,
                });
                if t > 0.0 {
                    items.push(SceneItem::RoundedRect {
                        rect: Rect {
                            x: track_x,
                            y: track_y,
                            width: track_w * t,
                            height: track_h,
                        },
                        radii: [track_h * 0.5; 4],
                        fill: Paint::Solid(if disabled { muted } else { accent }),
                        border: None,
                        clip: None,
                    });
                }
                let thumb_rect = Rect {
                    x: track_x + track_w * t - thumb_d * 0.5,
                    y: rect.y + (rect.height - thumb_d) * 0.5,
                    width: thumb_d,
                    height: thumb_d,
                };
                items.push(SceneItem::RoundedRect {
                    rect: thumb_rect,
                    radii: [thumb_d * 0.5; 4],
                    fill: Paint::Solid(on_accent),
                    border: Some(Stroke {
                        width: forced_border_w.max(2.0),
                        color: if disabled { muted } else { accent },
                    }),
                    clip: None,
                });
            }
            ControlKind::TextInput { focused, .. } => {
                let r = self.control_corner_radius(kind);
                let is_focused = focused || state.focused;
                let stroke_color = if state.error {
                    danger
                } else if is_focused {
                    accent
                } else {
                    border
                };
                if self.control_skin.input_border_bottom_only() {
                    let bar_h = if is_focused || state.error {
                        forced_border_w.max(2.0)
                    } else {
                        forced_border_w
                    };
                    items.push(SceneItem::RoundedRect {
                        rect,
                        radii: [r; 4],
                        fill: Paint::Solid(surface),
                        border: None,
                        clip: None,
                    });
                    items.push(SceneItem::RoundedRect {
                        rect: Rect {
                            x: rect.x,
                            y: rect.y + (rect.height - bar_h).max(0.0),
                            width: rect.width,
                            height: bar_h.min(rect.height.max(0.0)),
                        },
                        radii: [bar_h * 0.5; 4],
                        fill: Paint::Solid(stroke_color),
                        border: None,
                        clip: None,
                    });
                } else {
                    let stroke_w = if is_focused || state.error {
                        forced_border_w.max(1.5)
                    } else {
                        forced_border_w
                    };
                    items.push(SceneItem::RoundedRect {
                        rect,
                        radii: [r; 4],
                        fill: Paint::Solid(surface),
                        border: Some(Stroke {
                            width: stroke_w,
                            color: stroke_color,
                        }),
                        clip: None,
                    });
                }
            }
            ControlKind::Tab { selected } => {
                let r = self.control_corner_radius(kind);
                if selected {
                    let bar_h = 2.5_f32;
                    items.push(SceneItem::RoundedRect {
                        rect,
                        radii: [r; 4],
                        fill: Paint::Solid([accent[0], accent[1], accent[2], 24]),
                        border: None,
                        clip: None,
                    });
                    items.push(SceneItem::RoundedRect {
                        rect: Rect {
                            x: rect.x + 6.0,
                            y: rect.y + rect.height - bar_h,
                            width: (rect.width - 12.0).max(2.0),
                            height: bar_h,
                        },
                        radii: [bar_h * 0.5; 4],
                        fill: Paint::Solid(accent),
                        border: None,
                        clip: None,
                    });
                } else if state.visual == VisualState::Hover {
                    items.push(SceneItem::RoundedRect {
                        rect,
                        radii: [r; 4],
                        fill: Paint::Solid([text[0], text[1], text[2], 14]),
                        border: None,
                        clip: None,
                    });
                }
            }
            ControlKind::FocusRing { kind: ring_kind } => {
                let mut spec = self.focus_ring_spec_with_tokens(resolved);
                spec.kind = ring_kind;
                spec.color = focus_color;
                emit_focus_ring(&mut items, rect, spec);
            }
        }

        if state.focused && !matches!(kind, ControlKind::FocusRing { .. }) {
            emit_focus_ring(&mut items, rect, self.focus_ring_spec_with_tokens(resolved));
        }

        items
    }

    /// 控件建议固有尺寸(dp),对交互控件强制执行 `EI-01` 命中热区下限。
    #[must_use]
    pub fn preferred_control_size(
        &self,
        kind: ControlKind,
        precision: PointerPrecision,
    ) -> Size<f32> {
        let base = match kind {
            ControlKind::Button(_) => Size {
                width: 88.0,
                height: 36.0,
            },
            ControlKind::Checkbox { .. } | ControlKind::Radio { .. } => Size {
                width: 16.0,
                height: 16.0,
            },
            ControlKind::Switch { .. } => Size {
                width: self.control_skin.switch_width_dp(),
                height: self.control_skin.switch_height_dp(),
            },
            ControlKind::Slider { .. } => Size {
                width: 160.0,
                height: 24.0,
            },
            ControlKind::TextInput { .. } => Size {
                width: 200.0,
                height: 36.0,
            },
            ControlKind::Tab { .. } => Size {
                width: 80.0,
                height: 32.0,
            },
            ControlKind::FocusRing { .. } => {
                return Size {
                    width: 0.0,
                    height: 0.0,
                };
            }
        };
        enforce_hit_target(base, precision)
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
            aliases: Vec::new(),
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
            wide_colors: self.wide_colors,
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
        let surface_border_width = if self.control_skin == ControlSkinSpec::HighContrast {
            surface_border_width.max(2.0)
        } else {
            surface_border_width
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
            part_overrides: self.part_overrides,
            wide_colors: patched.wide_colors,
        })
    }

    /// Look up an unclamped wide-gamut / HDR color token by canonical flat DTCG key.
    #[must_use]
    pub fn wide_color(&self, key: &str) -> Option<crate::color::WideColor> {
        self.wide_colors.get(key).copied()
    }

    /// Insert or replace an unclamped wide-gamut / HDR color token.
    #[must_use]
    pub fn with_wide_color(
        mut self,
        key: impl Into<String>,
        color: crate::color::WideColor,
    ) -> Self {
        self.wide_colors.insert(key.into(), color);
        self
    }
}

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used, clippy::expect_used)]

    use super::*;
    use crate::dlp::{ButtonOrder, PrimaryModifier, ScrollPhysics};
    use crate::style::APCA_BODY_MIN_LC;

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
        let themes: Vec<Theme> = platforms
            .iter()
            .map(|&p| Theme::for_platform(p, ColorScheme::Light, ContrastMode::Standard))
            .collect();

        let win = &themes[1];
        assert_eq!(win.anatomy.button_order, ButtonOrder::PrimaryLeading);
        assert_eq!(win.control_skin, ControlSkinSpec::FluentUnderline);
        assert!(win.control_skin.input_border_bottom_only());
        assert!(win.control_skin.focus_double_ring());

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
        let part_override = PartStyle {
            fill: Some(ColorRole::Accent),
            radius: Some(16.0),
            ..PartStyle::default()
        };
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
            .with_control_skin(ControlSkinSpec::HarmonyCapsule)
            .with_part_style(PartId::Header, part_override);

        assert_eq!(custom.id, "acme-desktop");
        assert_eq!(custom.tokens.colors.accent, [124, 58, 237, 255]);
        assert_eq!(custom.tokens.colors.surface, [252, 250, 255, 255]);
        assert_eq!(custom.tokens.corner_radius, 12);
        assert_eq!(custom.focus_style.kind, FocusKind::DoubleRing);
        assert_eq!(custom.tokens.focus_ring_width, 3);
        assert_eq!(custom.anatomy.button_order, ButtonOrder::PrimaryLeading);
        assert_eq!(custom.control_skin, ControlSkinSpec::HarmonyCapsule);
        assert_eq!(custom.part_style(PartId::Header), Some(part_override));
        assert_eq!(base.part_style(PartId::Header), None);
        assert_eq!(base.id, "apple-hig-macos");
        assert_eq!(base.control_skin, ControlSkinSpec::AppleLiquid);
    }

    #[test]
    fn with_dtcg_json_overlays_partial_tokens_and_preserves_part_overrides() {
        let override_style = PartStyle {
            border_width: Some(2.0),
            padding_x: Some(12.0),
            ..PartStyle::default()
        };
        let base = Theme::for_platform(
            Platform::Windows,
            ColorScheme::Light,
            ContrastMode::Standard,
        )
        .with_part_style(PartId::Trigger, override_style);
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
        assert_eq!(patched.part_style(PartId::Trigger), Some(override_style));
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

    #[test]
    fn for_environment_zeroes_spatial_motion_and_enforces_high_contrast() {
        let env = AdaptiveEnvironment {
            color_scheme: ColorScheme::Dark,
            contrast_mode: ContrastMode::ForcedColors,
            reduced_motion: true,
            ..AdaptiveEnvironment::default()
        };
        let theme = Theme::for_environment(Platform::Android, &env);
        assert_eq!(theme.control_skin, ControlSkinSpec::HighContrast);
        assert_eq!(theme.tokens.motion.standard_ms, 0);
        assert_eq!(theme.tokens.motion.emphasized_ms, 0);
        assert_eq!(theme.tokens.physics.spatial.fast.stiffness, 0);
        assert_eq!(theme.tokens.physics.spatial.default.stiffness, 0);
        assert_eq!(theme.tokens.physics.spatial.slow.stiffness, 0);
        assert!(theme.tokens.physics.validate().is_ok());
        assert!(
            (crate::motion::sample(theme.tokens.physics.spatial.default, 0.001) - 1.0).abs()
                < f32::EPSILON
        );

        let resolved = theme.resolved_tokens();
        assert!(resolved.surface_border_width >= 2);
        let lc = crate::style::apca_lc(
            resolved.get(ColorRole::Text),
            resolved.get(ColorRole::Background),
        )
        .abs();
        assert!(lc >= APCA_BODY_MIN_LC);
    }

    #[test]
    fn by_id_and_from_pack_spec_resolve_builtin_and_alias_ids() {
        let fluent = Theme::by_id(
            "dlp-windows-fluent2",
            ColorScheme::Light,
            ContrastMode::Standard,
        )
        .expect("legacy alias must resolve");
        assert_eq!(fluent.id, "windows-fluent2");
        assert_eq!(fluent.control_skin, ControlSkinSpec::FluentUnderline);

        let hc = Theme::by_id("high-contrast", ColorScheme::Light, ContrastMode::Standard)
            .expect("high-contrast must resolve");
        assert_eq!(hc.control_skin, ControlSkinSpec::HighContrast);
        assert!(hc.surface_border_width >= 2.0);
        assert!(
            Theme::by_id(
                "nonexistent-theme",
                ColorScheme::Light,
                ContrastMode::Standard
            )
            .is_none()
        );
    }

    #[test]
    fn paint_control_differentiates_skins_and_preserves_web_parity() {
        let rect = Rect {
            x: 10.0,
            y: 20.0,
            width: 120.0,
            height: 36.0,
        };
        let web = Theme::for_platform(Platform::Web, ColorScheme::Light, ContrastMode::Standard);
        let fluent = Theme::for_platform(
            Platform::Windows,
            ColorScheme::Light,
            ContrastMode::Standard,
        );
        let m3 = Theme::for_platform(
            Platform::Android,
            ColorScheme::Light,
            ContrastMode::Standard,
        );
        let hc = Theme::for_platform(Platform::Web, ColorScheme::Dark, ContrastMode::ForcedColors);

        // WebAdaptive keeps ADR-021 borderless primary buttons and 4-sided TextInput border.
        let web_resolved = web.resolved_tokens();
        assert_eq!(web_resolved.surface_border_width, 0);
        let web_input = web.paint_control(
            ControlKind::TextInput {
                focused: true,
                has_value: false,
            },
            ControlVisualState::rest(),
            rect,
        );
        assert_eq!(web_input.len(), 1);
        assert!(matches!(
            web_input[0],
            SceneItem::RoundedRect {
                radii,
                border: Some(_),
                ..
            } if (radii[0] - web.radii.sm).abs() < f32::EPSILON
        ));

        // WebAdaptive checkbox emits IconId::Check matching IconRegistry.
        let cb_rect = Rect {
            x: 0.0,
            y: 0.0,
            width: 16.0,
            height: 16.0,
        };
        let web_cb = web.paint_control(
            ControlKind::Checkbox {
                checked: true,
                indeterminate: false,
            },
            ControlVisualState::rest(),
            cb_rect,
        );
        let expected_check = IconRegistry::with_builtins()
            .to_scene_item(
                IconId::Check,
                cb_rect,
                web_resolved.get(ColorRole::OnAccent),
                None,
            )
            .expect("IconId::Check exists");
        assert!(web_cb.iter().any(|item| item == &expected_check));

        // FluentUnderline draws borderless input fill + bottom accent bar + double focus ring.
        let fluent_input = fluent.paint_control(
            ControlKind::TextInput {
                focused: true,
                has_value: true,
            },
            ControlVisualState::focused(),
            rect,
        );
        assert!(matches!(
            fluent_input[0],
            SceneItem::RoundedRect { border: None, .. }
        ));
        assert!(matches!(
            fluent_input[1],
            SceneItem::RoundedRect {
                rect: bar,
                border: None,
                ..
            } if bar.height <= 3.0 && (bar.y + bar.height - (rect.y + rect.height)).abs() < 0.01
        ));
        assert_eq!(fluent_input.len(), 4, "fill + bottom bar + 2 focus rings");
        assert_eq!(fluent.focus_ring_spec().kind, FocusKind::DoubleRing);

        // MaterialExpressive & HighContrast switches embed an icon inside the thumb.
        let web_switch = web.paint_control(
            ControlKind::Switch { checked: true },
            ControlVisualState::rest(),
            Rect {
                x: 0.0,
                y: 0.0,
                width: 44.0,
                height: 24.0,
            },
        );
        let m3_switch = m3.paint_control(
            ControlKind::Switch { checked: true },
            ControlVisualState::rest(),
            Rect {
                x: 0.0,
                y: 0.0,
                width: 52.0,
                height: 32.0,
            },
        );
        let hc_switch = hc.paint_control(
            ControlKind::Switch { checked: false },
            ControlVisualState::rest(),
            Rect {
                x: 0.0,
                y: 0.0,
                width: 52.0,
                height: 28.0,
            },
        );
        assert_eq!(web_switch.len(), 3, "track + shadow + thumb");
        assert_eq!(m3_switch.len(), 4, "track + shadow + thumb + check icon");
        assert_eq!(hc_switch.len(), 4, "track + shadow + thumb + close icon");

        // MaterialExpressive buttons use capsule pill radius.
        let m3_btn = m3.paint_control(
            ControlKind::Button(TriggerIntent::Primary),
            ControlVisualState::rest(),
            rect,
        );
        assert!(m3_btn.iter().any(|item| matches!(
            item,
            SceneItem::RoundedRect { radii, .. } if (radii[0] - m3.radii.pill).abs() < f32::EPSILON
        )));
    }

    #[test]
    fn slider_nan_ratio_focus_ring_border_floor_and_hc_dtcg_border_floor() {
        let rect = Rect {
            x: 0.0,
            y: 0.0,
            width: 120.0,
            height: 24.0,
        };
        let web = Theme::for_platform(Platform::Web, ColorScheme::Light, ContrastMode::Standard);
        let nan_slider = web.paint_control(
            ControlKind::Slider { ratio: f32::NAN },
            ControlVisualState::rest(),
            rect,
        );
        let zero_slider = web.paint_control(
            ControlKind::Slider { ratio: 0.0 },
            ControlVisualState::rest(),
            rect,
        );
        assert_eq!(nan_slider, zero_slider);

        // FocusRing enforces resolved.surface_border_width minimum.
        let mut thick_tokens = web.resolved_tokens();
        thick_tokens.surface_border_width = 5;
        let ring = web.paint_control_with_tokens(
            ControlKind::FocusRing {
                kind: FocusKind::Ring,
            },
            ControlVisualState::rest(),
            rect,
            &thick_tokens,
        );
        assert!(matches!(
            ring[0],
            SceneItem::RoundedRect {
                border: Some(Stroke { width, .. }),
                ..
            } if (width - 5.0).abs() < f32::EPSILON
        ));

        // HighContrast theme retains >= 2dp border floor even if DTCG requests 1px.
        let hc = Theme::for_platform(Platform::Web, ColorScheme::Dark, ContrastMode::ForcedColors);
        let patched_hc = hc
            .with_dtcg_json(
                r##"{ "border": { "width": { "$type": "dimension", "$value": "1px" } } }"##,
            )
            .expect("valid DTCG border override");
        assert!(patched_hc.surface_border_width >= 2.0);
    }

    #[test]
    fn default_theme_matches_default_spec_and_resolves_material_and_tier() {
        let theme = Theme::default();
        let default_spec = crate::dlp::pack_spec("default").expect("default spec");
        assert_eq!(theme.id, "default");
        assert_eq!(theme.tokens, default_spec.tokens());
        assert_eq!(
            theme.tokens_for_tier(MaterialTier::Full),
            default_spec.resolve_tokens_for_tier(ColorScheme::Light, MaterialTier::Full)
        );

        let mut translucent = theme.extend();
        translucent.tokens.colors.surface[3] = 128;
        translucent.tokens.colors.text[3] = 200;
        let solid_tokens = translucent.tokens_for_tier(MaterialTier::Solid);
        assert_eq!(solid_tokens.get(ColorRole::Surface)[3], 255);
        assert_eq!(solid_tokens.get(ColorRole::Text)[3], 200);
        let solid_mat = translucent.resolve_material(SurfaceRole::Elevated, MaterialTier::Solid);
        assert_eq!(solid_mat.color[3], 255);
        assert_eq!(solid_mat.border, None);

        let hc_tokens = theme.tokens_for_tier(MaterialTier::HighContrast);
        assert!(hc_tokens.surface_border_width >= 2);
        for role in ColorRole::ALL {
            assert_eq!(hc_tokens.get(role)[3], 255, "{role:?}");
        }
        let hc_elev = theme.resolve_material(SurfaceRole::Elevated, MaterialTier::HighContrast);
        assert_eq!(hc_elev.color[3], 255);
        assert!(hc_elev.border.is_some());
        assert_eq!(
            theme
                .resolve_material(SurfaceRole::Canvas, MaterialTier::HighContrast)
                .border,
            None
        );
    }

    #[test]
    fn design_preserves_display_p3_floats_in_dtcg_and_theme() {
        use crate::color::{ColorSpace, WideColor};

        let base_json = r##"{
            "$id": "p3-theme",
            "color": {
                "accent": {
                    "$type": "color",
                    "$value": {
                        "colorSpace": "display-p3",
                        "components": [1.0, 0.25, 0.0],
                        "alpha": 0.8
                    }
                },
                "hex_only": {
                    "$type": "color",
                    "$value": "#112233"
                }
            },
            "spacing": {
                "md": { "$type": "dimension", "$value": "16px" }
            },
            "shadow": {
                "sm": {
                    "$type": "shadow",
                    "$value": { "offsetX": "0px", "offsetY": "2px", "blur": "4px", "color": "#00000033" }
                }
            }
        }"##;
        let spec = crate::dtcg::load_dtcg_json(base_json).expect("load p3 dtcg");
        let expected = WideColor {
            space: ColorSpace::DisplayP3,
            r: 1.0,
            g: 0.25,
            b: 0.0,
            alpha: 0.8,
        };
        assert_eq!(spec.wide_colors.get("color.accent"), Some(&expected));
        assert!(!spec.wide_colors.contains_key("color.hex_only"));
        assert!(!spec.wide_colors.contains_key("spacing.md"));
        assert!(!spec.wide_colors.contains_key("shadow.sm"));

        let theme = Theme::from_pack_spec(
            &spec,
            Platform::MacOS,
            ColorScheme::Light,
            ContrastMode::Standard,
        );
        assert_eq!(theme.wide_color("color.accent"), Some(expected));

        // Partial overlay touching only spacing must preserve prior wide_colors.
        let overlay_json = r#"{ "spacing": { "md": { "$value": "20px" } } }"#;
        let patched = theme.with_dtcg_json(overlay_json).expect("patch overlay");
        assert_eq!(patched.tokens.spacing.md, 20);
        assert_eq!(patched.wide_color("color.accent"), Some(expected));
        assert_eq!(patched.wide_color("spacing.md"), None);

        let override_wc = WideColor {
            space: ColorSpace::ExtendedLinear,
            r: 2.0,
            g: 0.5,
            b: 0.25,
            alpha: 1.0,
        };
        let manual = patched.with_wide_color("color.hdr", override_wc);
        assert_eq!(manual.wide_color("color.hdr"), Some(override_wc));
        assert_eq!(manual.wide_color("color.accent"), Some(expected));

        // Partial overlay redefining a wide-color token to plain hex without repeating `$type`
        // must evict the stale wide_colors entry so Theme stays consistent with RGBA8 tokens.
        let hex_override_json = r##"{ "color": { "accent": { "$value": "#112233" } } }"##;
        let cleared = manual
            .with_dtcg_json(hex_override_json)
            .expect("hex override without $type");
        assert_eq!(cleared.wide_color("color.accent"), None);
        assert_eq!(cleared.tokens.colors.accent, [0x11, 0x22, 0x33, 0xff]);
        assert_eq!(cleared.wide_color("color.hdr"), Some(override_wc));
    }

    #[test]
    fn control_skin_splits_harmony_pc_and_mobile() {
        let pc = ControlSkinSpec::for_platform(Platform::HarmonyPc, ContrastMode::Standard);
        let mobile = ControlSkinSpec::for_platform(Platform::HarmonyMobile, ContrastMode::Standard);
        assert_eq!(pc, ControlSkinSpec::HarmonyDesktop);
        assert_eq!(mobile, ControlSkinSpec::HarmonyCapsule);
        assert_ne!(pc, mobile);
        assert!(!pc.capsule_controls());
        assert!(mobile.capsule_controls());
        assert!(pc.switch_width_dp() < mobile.switch_width_dp());
        assert!(pc.switch_height_dp() < mobile.switch_height_dp());
        assert!(!pc.input_border_bottom_only());
        assert!(!pc.switch_inner_icon());
        assert!(!pc.focus_double_ring());
        assert!(ControlSkinSpec::ALL.contains(&ControlSkinSpec::HarmonyDesktop));
        assert_eq!(
            ControlSkinSpec::for_platform(Platform::HarmonyPc, ContrastMode::High),
            ControlSkinSpec::HighContrast
        );
        assert_eq!(
            ControlSkinSpec::for_platform(Platform::HarmonyMobile, ContrastMode::ForcedColors),
            ControlSkinSpec::HighContrast
        );
    }
}
