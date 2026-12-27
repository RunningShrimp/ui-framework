//! Ten built-in workbench addons plus custom `CyberpunkWorkbenchStyle` and embedded W3C DTCG
//! 2025.10 JSON theme (`SPEC-04-R3.3`).

use std::sync::Arc;

use forma_design::dlp::{
    Anatomy, ButtonOrder, ColorScheme, Colors, CornerRadii, ExtendedColors, FocusKind, FocusStyle,
    MaterialSpec, PackSpec, PrimaryModifier, ScrollPhysics, ShadowScale, SlotDirective, Tokens,
    VisualState,
};
use forma_design::dtcg::load_dtcg_json;
use forma_design::primitives::{MaterialTier, PrimitiveKind, SurfaceRole, TriggerIntent};
use forma_design::{
    BrandOverlay, BrandStrategy, ControlKind, ControlStyleDelegate, ControlVisualState,
    PartStyleDelegate, Platform, StylePackage, tokens_to_resolved,
};
use forma_kernel::{
    AdaptiveEnvironment, ColorRole, ContrastMode, DesignLanguagePack, FocusRingSpec, FormaError,
    MotionPhysicsTable, Paint, PlatformIdioms, Rect, ResolvedMaterial, ResolvedTokenSet, SceneItem,
    Stroke,
};
use forma_rust_dsl::view::{Button, Checkbox, Element, Text, View};

/// Embedded W3C DTCG 2025.10 JSON theme ("Sunset Amber / Teal") proving live JSON token loading.
pub const SUNSET_DTCG_JSON: &str = r##"{
  "$id": "dlp-sunset-dtcg",
  "color": {
    "light": {
      "background": { "$value": "#FFFBF5" },
      "surface": { "$value": "#FFFFFF" },
      "elevated": { "$value": "#FFF3E0" },
      "text": { "$value": "#1C1917" },
      "text_muted": { "$value": "#57534E" },
      "accent": { "$value": "#C2410C" },
      "on_accent": { "$value": "#FFFFFF" },
      "danger": { "$value": "#B91C1C" },
      "border": { "$value": "#E7D5C4" },
      "focus_ring": { "$value": "#0F766E" },
      "success": { "$value": "#0F766E" },
      "warning": { "$value": "#B45309" }
    },
    "dark": {
      "background": { "$value": "#171210" },
      "surface": { "$value": "#241C18" },
      "elevated": { "$value": "#312620" },
      "text": { "$value": "#FAF5F0" },
      "text_muted": { "$value": "#C6B6AA" },
      "accent": { "$value": "#FB923C" },
      "on_accent": { "$value": "#171210" },
      "danger": { "$value": "#F87171" },
      "border": { "$value": "#4A3A30" },
      "focus_ring": { "$value": "#2DD4BF" },
      "success": { "$value": "#2DD4BF" },
      "warning": { "$value": "#FBBF24" }
    }
  },
  "radius": {
    "sm": { "$value": "6dp" },
    "md": { "$value": "10dp" },
    "lg": { "$value": "16dp" },
    "pill": { "$value": "999dp" }
  },
  "focus": {
    "kind": { "$value": "ring" },
    "width": { "$value": "2dp" }
  },
  "anatomy": {
    "button_order": { "$value": "primary-trailing" }
  }
}"##;

/// Parse the embedded W3C DTCG 2025.10 JSON theme into a concrete [`PackSpec`].
///
/// # Errors
/// Returns [`FormaError`] if the embedded DTCG document fails validation.
pub fn load_sunset_dtcg_pack() -> Result<PackSpec, FormaError> {
    load_dtcg_json(SUNSET_DTCG_JSON)
}

/// Active visual debugging overlay flags toggled by `InspectorOverlayAddon` & `LayoutGuidesAddon`.
#[derive(Copy, Clone, Debug, Default, Eq, PartialEq)]
pub struct InspectorFlags {
    /// Draw node layout bounds.
    pub bounds: bool,
    /// Draw interactive hit rectangles.
    pub hit_rects: bool,
    /// Draw focus order indices.
    pub focus_order: bool,
    /// Draw AX role markers.
    pub ax_roles: bool,
    /// Draw crisp 8dp baseline grid overlay lines.
    pub grid: bool,
    /// Draw translucent safe-area top/bottom guide overlays.
    pub safe_area: bool,
    /// Draw Voronoi target-spacing heatmap boundaries (`EI-01`/`EI-03`).
    pub voronoi: bool,
    /// Draw APCA luminance contrast badges (`EI-02`).
    pub apca: bool,
    /// Draw `@eN` accessibility anchor tags (`EI-04`/`EI-08`).
    pub ax_tags: bool,
}

impl InspectorFlags {
    /// Encode flags compactly (9-bit string) for `RouterState`.
    #[must_use]
    pub fn encode(self) -> String {
        format!(
            "{}{}{}{}{}{}{}{}{}",
            u8::from(self.bounds),
            u8::from(self.hit_rects),
            u8::from(self.focus_order),
            u8::from(self.ax_roles),
            u8::from(self.grid),
            u8::from(self.safe_area),
            u8::from(self.voronoi),
            u8::from(self.apca),
            u8::from(self.ax_tags),
        )
    }

    /// Decode compact 4-bit (legacy), 6-bit (legacy), or 9-bit string encoding.
    #[must_use]
    pub fn decode(raw: &str) -> Self {
        let bytes = raw.as_bytes();
        let bit = |idx: usize| bytes.get(idx) == Some(&b'1');
        Self {
            bounds: bit(0),
            hit_rects: bit(1),
            focus_order: bit(2),
            ax_roles: bit(3),
            grid: bit(4),
            safe_area: bit(5),
            voronoi: bit(6),
            apca: bit(7),
            ax_tags: bit(8),
        }
    }
}

/// Preview color/contrast mode controlled by `ThemeModeAddon`.
#[derive(Copy, Clone, Debug, Default, Eq, PartialEq, Hash)]
pub enum ThemeMode {
    /// Standard light palette.
    #[default]
    Light,
    /// Standard dark palette.
    Dark,
    /// High-contrast accessibility palette (`EI-02`).
    HighContrast,
}

impl ThemeMode {
    /// Stable router slug.
    #[must_use]
    pub const fn slug(self) -> &'static str {
        match self {
            Self::Light => "light",
            Self::Dark => "dark",
            Self::HighContrast => "high-contrast",
        }
    }

    /// Display label.
    #[must_use]
    pub const fn label(self) -> &'static str {
        match self {
            Self::Light => "Light",
            Self::Dark => "Dark",
            Self::HighContrast => "High Contrast",
        }
    }

    /// Cycle through `Light -> Dark -> HighContrast`.
    #[must_use]
    pub const fn next(self) -> Self {
        match self {
            Self::Light => Self::Dark,
            Self::Dark => Self::HighContrast,
            Self::HighContrast => Self::Light,
        }
    }

    /// Parse from CLI or router slug.
    #[must_use]
    pub fn parse(raw: &str) -> Option<Self> {
        match raw.to_ascii_lowercase().as_str() {
            "light" => Some(Self::Light),
            "dark" => Some(Self::Dark),
            "high-contrast" | "highcontrast" | "hc" => Some(Self::HighContrast),
            _ => None,
        }
    }
}

/// Brand styling mode controlled by `BrandStrategyAddon`.
#[derive(Copy, Clone, Debug, Default, Eq, PartialEq, Hash)]
pub enum BrandMode {
    /// Inherit host OS DLP tokens, anatomy, and focus rings.
    #[default]
    NativeFirst,
    /// Overlay custom brand palette/radii while preserving host OS anatomy.
    BrandAdaptive,
    /// Load a live W3C DTCG 2025.10 JSON theme (`Sunset Amber / Teal`) via `forma_design::dtcg`.
    DtcgJson,
    /// Replace full control geometry and focus rings via [`CyberpunkWorkbenchStyle`].
    CustomStyle,
}

impl BrandMode {
    /// Stable router slug.
    #[must_use]
    pub const fn slug(self) -> &'static str {
        match self {
            Self::NativeFirst => "native",
            Self::BrandAdaptive => "brand",
            Self::DtcgJson => "dtcg",
            Self::CustomStyle => "custom",
        }
    }

    /// Display label.
    #[must_use]
    pub const fn label(self) -> &'static str {
        match self {
            Self::NativeFirst => "NativeFirst",
            Self::BrandAdaptive => "BrandAdaptive",
            Self::DtcgJson => "DTCG JSON",
            Self::CustomStyle => "CustomStyle",
        }
    }

    /// Cycle through `NativeFirst -> BrandAdaptive -> DtcgJson -> CustomStyle`.
    #[must_use]
    pub const fn next(self) -> Self {
        match self {
            Self::NativeFirst => Self::BrandAdaptive,
            Self::BrandAdaptive => Self::DtcgJson,
            Self::DtcgJson => Self::CustomStyle,
            Self::CustomStyle => Self::NativeFirst,
        }
    }

    /// Parse from CLI or router slug.
    #[must_use]
    pub fn parse(raw: &str) -> Option<Self> {
        match raw.to_ascii_lowercase().as_str() {
            "native" | "nativefirst" | "native-first" => Some(Self::NativeFirst),
            "brand" | "brandadaptive" | "brand-adaptive" => Some(Self::BrandAdaptive),
            "dtcg" | "dtcg-json" | "dtcgjson" | "sunset" => Some(Self::DtcgJson),
            "custom" | "customstyle" | "custom-style" | "cyberpunk" => Some(Self::CustomStyle),
            _ => None,
        }
    }

    /// Materialize the corresponding [`BrandStrategy`].
    #[must_use]
    pub fn to_strategy(self) -> BrandStrategy {
        match self {
            Self::NativeFirst => BrandStrategy::NativeFirst,
            Self::BrandAdaptive => BrandStrategy::BrandAdaptive(BrandOverlay {
                name: Some(String::from("Forma Indigo Brand")),
                accent: Some([124, 58, 237, 255]),
                on_accent: Some([255, 255, 255, 255]),
                focus_ring: Some([167, 139, 250, 255]),
                corner_radii: Some(CornerRadii {
                    sm: 8.0,
                    md: 12.0,
                    lg: 18.0,
                    pill: 999.0,
                }),
                ..BrandOverlay::default()
            }),
            Self::DtcgJson => {
                if let Ok(spec) = load_sunset_dtcg_pack() {
                    BrandStrategy::CustomStyle(Arc::new(spec))
                } else {
                    BrandStrategy::NativeFirst
                }
            }
            Self::CustomStyle => BrandStrategy::CustomStyle(Arc::new(CyberpunkWorkbenchStyle)),
        }
    }
}

/// Preview frame alignment inside the center stage (`AlignmentAddon`).
#[derive(Copy, Clone, Debug, Default, Eq, PartialEq, Hash)]
pub enum AlignmentOption {
    /// Pin preview frame to top-left corner of the stage.
    TopLeft,
    /// Center preview frame horizontally and vertically inside the stage.
    #[default]
    Center,
    /// Stretch preview frame to fill the available stage bounds.
    Stretch,
}

impl AlignmentOption {
    /// Stable router slug.
    #[must_use]
    pub const fn slug(self) -> &'static str {
        match self {
            Self::TopLeft => "top-left",
            Self::Center => "center",
            Self::Stretch => "stretch",
        }
    }

    /// Display label.
    #[must_use]
    pub const fn label(self) -> &'static str {
        match self {
            Self::TopLeft => "Top-Left",
            Self::Center => "Center",
            Self::Stretch => "Stretch",
        }
    }

    /// Cycle through `TopLeft -> Center -> Stretch`.
    #[must_use]
    pub const fn next(self) -> Self {
        match self {
            Self::TopLeft => Self::Center,
            Self::Center => Self::Stretch,
            Self::Stretch => Self::TopLeft,
        }
    }

    /// Parse from router/CLI slug.
    #[must_use]
    pub fn parse(raw: &str) -> Option<Self> {
        match raw.to_ascii_lowercase().as_str() {
            "top-left" | "topleft" | "start" => Some(Self::TopLeft),
            "center" | "middle" => Some(Self::Center),
            "stretch" | "fill" => Some(Self::Stretch),
            _ => None,
        }
    }
}

/// Preview device frame presets controlled by `DeviceFrameAddon`.
#[derive(Copy, Clone, Debug, Default, Eq, PartialEq, Hash)]
pub enum DevicePreset {
    /// 360×640 phone viewport.
    Compact,
    /// 720×540 tablet/medium viewport.
    #[default]
    Medium,
    /// 960×600 expanded desktop viewport.
    Expanded,
    /// 840×640 dual-screen foldable viewport with hinge guide.
    Foldable,
    /// 960×480 landscape viewport.
    Landscape,
}

impl DevicePreset {
    /// Logical preview dimensions `(width, height)`.
    #[must_use]
    pub const fn dimensions(self) -> (u32, u32) {
        match self {
            Self::Compact => (360, 640),
            Self::Medium => (720, 540),
            Self::Expanded => (960, 600),
            Self::Foldable => (840, 640),
            Self::Landscape => (960, 480),
        }
    }

    /// Stable router slug.
    #[must_use]
    pub const fn slug(self) -> &'static str {
        match self {
            Self::Compact => "compact",
            Self::Medium => "medium",
            Self::Expanded => "expanded",
            Self::Foldable => "foldable",
            Self::Landscape => "landscape",
        }
    }

    /// Display label.
    #[must_use]
    pub const fn label(self) -> &'static str {
        match self {
            Self::Compact => "Compact 360×640",
            Self::Medium => "Medium 720×540",
            Self::Expanded => "Expanded 960×600",
            Self::Foldable => "Foldable 840×640",
            Self::Landscape => "Landscape 960×480",
        }
    }

    /// Parse from router slug.
    #[must_use]
    pub fn parse(raw: &str) -> Option<Self> {
        match raw.to_ascii_lowercase().as_str() {
            "compact" => Some(Self::Compact),
            "medium" => Some(Self::Medium),
            "expanded" => Some(Self::Expanded),
            "foldable" => Some(Self::Foldable),
            "landscape" => Some(Self::Landscape),
            _ => None,
        }
    }
}

/// Locale presets controlled by `LocaleAddon`.
///
/// Switching locale never mutates the active platform DLP (`SPEC-04-R3.3`).
#[derive(Copy, Clone, Debug, Default, Eq, PartialEq, Hash)]
pub enum LocaleOption {
    /// Simplified Chinese (`zh-CN`, LTR).
    #[default]
    ZhCn,
    /// English US (`en-US`, LTR).
    EnUs,
    /// Arabic (`ar`, RTL).
    Ar,
}

impl LocaleOption {
    /// BCP-47 tag.
    #[must_use]
    pub const fn tag(self) -> &'static str {
        match self {
            Self::ZhCn => "zh-CN",
            Self::EnUs => "en-US",
            Self::Ar => "ar",
        }
    }

    /// Whether the locale flows right-to-left.
    #[must_use]
    pub const fn is_rtl(self) -> bool {
        matches!(self, Self::Ar)
    }

    /// Parse from router/CLI string.
    #[must_use]
    pub fn parse(raw: &str) -> Option<Self> {
        match raw.to_ascii_lowercase().as_str() {
            "zh-cn" | "zh" => Some(Self::ZhCn),
            "en-us" | "en" => Some(Self::EnUs),
            "ar" | "ar-sa" | "rtl" => Some(Self::Ar),
            _ => None,
        }
    }
}

/// Return the canonical slug for any of the 8 supported platforms.
#[must_use]
pub const fn platform_slug(platform: Platform) -> &'static str {
    match platform {
        Platform::MacOS => "macos",
        Platform::Windows => "windows",
        Platform::LinuxGnome => "linux",
        Platform::Ios => "ios",
        Platform::Android => "android",
        Platform::HarmonyMobile => "harmonyos-mobile",
        Platform::HarmonyPc => "harmonyos-pc",
        Platform::Web => "web",
    }
}

/// Parse one of the 8 supported platforms from slug.
#[must_use]
pub fn parse_platform(raw: &str) -> Option<Platform> {
    match raw.to_ascii_lowercase().as_str() {
        "macos" | "mac" | "hig" => Some(Platform::MacOS),
        "windows" | "win" | "win32" | "fluent" => Some(Platform::Windows),
        "linux" | "gnome" | "gtk" | "adwaita" => Some(Platform::LinuxGnome),
        "ios" => Some(Platform::Ios),
        "android" | "m3" => Some(Platform::Android),
        "harmonyos-mobile" | "harmony-mobile" | "ohos-mobile" => Some(Platform::HarmonyMobile),
        "harmonyos-pc" | "harmony-pc" | "ohos-pc" => Some(Platform::HarmonyPc),
        "web" | "wasm" => Some(Platform::Web),
        _ => None,
    }
}

/// Ordered list of all 8 platform DLP targets.
pub const ALL_PLATFORMS: [Platform; 8] = [
    Platform::MacOS,
    Platform::Windows,
    Platform::LinuxGnome,
    Platform::Ios,
    Platform::Android,
    Platform::HarmonyMobile,
    Platform::HarmonyPc,
    Platform::Web,
];

/// Third-party custom style package demonstrating complete delegate takeover
/// without altering any widget state machine (`BrandStrategy::CustomStyle`).
#[derive(Copy, Clone, Debug, Default)]
pub struct CyberpunkWorkbenchStyle;

impl CyberpunkWorkbenchStyle {
    const BG_DARK: [u8; 4] = [10, 12, 24, 255];
    const SURFACE_DARK: [u8; 4] = [18, 22, 42, 255];
    const ELEVATED_DARK: [u8; 4] = [28, 34, 64, 255];
    const NEON_CYAN: [u8; 4] = [0, 245, 255, 255];
    const NEON_MAGENTA: [u8; 4] = [255, 0, 170, 255];
    const NEON_YELLOW: [u8; 4] = [250, 230, 50, 255];
    const INK_LIGHT: [u8; 4] = [235, 255, 255, 255];
    const INK_MUTED: [u8; 4] = [138, 170, 200, 255];
    const BORDER: [u8; 4] = [0, 220, 240, 255];
    const DANGER: [u8; 4] = [255, 48, 96, 255];
}

/// Control delegate that paints sharp chamfered neon controls for [`CyberpunkWorkbenchStyle`].
#[derive(Copy, Clone, Debug, Default)]
pub struct CyberpunkControlDelegate;

impl PartStyleDelegate for CyberpunkControlDelegate {}

impl ControlStyleDelegate for CyberpunkControlDelegate {
    fn paint_control(
        &self,
        kind: ControlKind,
        state: ControlVisualState,
        tokens: &ResolvedTokenSet,
        rect: Rect,
    ) -> Vec<SceneItem> {
        let mut items = Vec::new();
        let border_color = if state.focused {
            CyberpunkWorkbenchStyle::NEON_YELLOW
        } else {
            CyberpunkWorkbenchStyle::NEON_CYAN
        };
        let fill = match kind {
            ControlKind::Button(TriggerIntent::Destructive) => CyberpunkWorkbenchStyle::DANGER,
            ControlKind::Button(TriggerIntent::Primary) => CyberpunkWorkbenchStyle::NEON_MAGENTA,
            ControlKind::Button(_) => CyberpunkWorkbenchStyle::ELEVATED_DARK,
            ControlKind::Switch { checked: true } => CyberpunkWorkbenchStyle::NEON_MAGENTA,
            ControlKind::Switch { checked: false } => CyberpunkWorkbenchStyle::SURFACE_DARK,
            ControlKind::Checkbox { checked: true, .. } | ControlKind::Radio { selected: true } => {
                CyberpunkWorkbenchStyle::NEON_CYAN
            }
            ControlKind::Slider { .. } => CyberpunkWorkbenchStyle::SURFACE_DARK,
            _ => tokens.get(ColorRole::Surface),
        };
        items.push(SceneItem::RoundedRect {
            rect,
            radii: [0.0; 4],
            fill: Paint::Solid(fill),
            border: Some(Stroke {
                width: 2.0,
                color: border_color,
            }),
            clip: None,
        });
        match kind {
            ControlKind::Switch { checked } => {
                let thumb_w = (rect.height - 6.0).max(8.0);
                let x = if checked {
                    rect.x + rect.width - thumb_w - 3.0
                } else {
                    rect.x + 3.0
                };
                items.push(SceneItem::Rect {
                    rect: Rect {
                        x,
                        y: rect.y + 3.0,
                        width: thumb_w,
                        height: (rect.height - 6.0).max(8.0),
                    },
                    rgba: CyberpunkWorkbenchStyle::NEON_YELLOW,
                    clip: None,
                });
            }
            ControlKind::Slider { ratio } => {
                let t = ratio.clamp(0.0, 1.0);
                let track_h = 6.0;
                let y = rect.y + (rect.height - track_h) * 0.5;
                items.push(SceneItem::Rect {
                    rect: Rect {
                        x: rect.x + 2.0,
                        y,
                        width: (rect.width - 4.0) * t,
                        height: track_h,
                    },
                    rgba: CyberpunkWorkbenchStyle::NEON_MAGENTA,
                    clip: None,
                });
                let thumb_x = rect.x + (rect.width - 12.0) * t;
                items.push(SceneItem::Rect {
                    rect: Rect {
                        x: thumb_x,
                        y: rect.y + 2.0,
                        width: 12.0,
                        height: (rect.height - 4.0).max(8.0),
                    },
                    rgba: CyberpunkWorkbenchStyle::NEON_YELLOW,
                    clip: None,
                });
            }
            _ => {}
        }
        items
    }

    fn suggested_size(&self, kind: ControlKind) -> (f32, f32) {
        match kind {
            ControlKind::Button(_) => (116.0, 38.0),
            ControlKind::Switch { .. } => (52.0, 26.0),
            ControlKind::Slider { .. } => (180.0, 26.0),
            _ => (24.0, 24.0),
        }
    }

    fn focus_ring_spec(&self, _tokens: &ResolvedTokenSet) -> FocusRingSpec {
        FocusRingSpec {
            kind: FocusKind::DoubleRing,
            width: 3.0,
            offset: 2.0,
            color: CyberpunkWorkbenchStyle::NEON_YELLOW,
        }
    }

    fn corner_radius(&self, _kind: ControlKind) -> f32 {
        0.0
    }
}

static CYBER_DELEGATE: CyberpunkControlDelegate = CyberpunkControlDelegate;

impl DesignLanguagePack for CyberpunkWorkbenchStyle {
    fn id(&self) -> String {
        String::from("dlp-cyberpunk-custom")
    }

    fn resolve_tokens(&self, env: &AdaptiveEnvironment) -> ResolvedTokenSet {
        tokens_to_resolved(&self.tokens_for(env.color_scheme))
    }

    fn resolve_material(&self, role: SurfaceRole, _env: &AdaptiveEnvironment) -> ResolvedMaterial {
        let color = match role {
            SurfaceRole::Canvas => Self::BG_DARK,
            SurfaceRole::Chrome | SurfaceRole::Elevated => Self::ELEVATED_DARK,
            SurfaceRole::Transient | SurfaceRole::Scrim => Self::SURFACE_DARK,
        };
        ResolvedMaterial {
            color,
            border: Some(Self::NEON_CYAN),
        }
    }

    fn motion_table(&self, _env: &AdaptiveEnvironment) -> MotionPhysicsTable {
        MotionPhysicsTable::web()
    }

    fn idioms(&self) -> PlatformIdioms {
        PlatformIdioms::default()
    }
}

impl StylePackage for CyberpunkWorkbenchStyle {
    fn tokens_for(&self, scheme: ColorScheme) -> Tokens {
        let _ = scheme;
        let base = forma_design::dlp::DefaultPack.tokens();
        Tokens {
            colors: Colors {
                background: Self::BG_DARK,
                surface: Self::SURFACE_DARK,
                elevated: Self::ELEVATED_DARK,
                text: Self::INK_LIGHT,
                text_muted: Self::INK_MUTED,
                accent: Self::NEON_MAGENTA,
                on_accent: Self::BG_DARK,
                danger: Self::DANGER,
                border: Self::BORDER,
                focus_ring: Self::NEON_YELLOW,
            },
            corner_radius: 0,
            border_width: 2,
            ..base
        }
    }

    fn extended_colors(&self, _scheme: ColorScheme) -> ExtendedColors {
        ExtendedColors {
            surface_container: Self::ELEVATED_DARK,
            outline: Self::NEON_CYAN,
            warning: Self::NEON_YELLOW,
            success: Self::NEON_CYAN,
            info: Self::NEON_CYAN,
            scrim: [6, 8, 18, 210],
            shadow: [255, 0, 170, 96],
        }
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
        ShadowScale::standard([255, 0, 170, 96])
    }

    fn focus_style(&self) -> FocusStyle {
        FocusStyle {
            kind: FocusKind::DoubleRing,
            width: 3,
            offset: 2,
            color: Self::NEON_YELLOW,
        }
    }

    fn anatomy(&self) -> Anatomy {
        Anatomy {
            button_order: ButtonOrder::PrimaryTrailing,
            primary_modifier: PrimaryModifier::Ctrl,
            scroll_physics: ScrollPhysics::Clamp,
        }
    }

    fn directive(
        &self,
        kind: PrimitiveKind,
        state: VisualState,
        intent: Option<TriggerIntent>,
    ) -> SlotDirective {
        let _ = (kind, state, intent);
        SlotDirective {
            fill: Self::SURFACE_DARK,
            foreground: Self::INK_LIGHT,
            border: Self::NEON_CYAN,
            radius: 0,
            padding: 10,
            focus_ring: true,
        }
    }

    fn material(&self, _role: SurfaceRole, tier: MaterialTier) -> MaterialSpec {
        MaterialSpec {
            tier,
            color: Self::SURFACE_DARK,
        }
    }

    fn delegate(&self) -> &dyn PartStyleDelegate {
        &CYBER_DELEGATE
    }
}

/// Addon contract matching `SPEC-04-R3.2`.
pub trait WorkbenchAddon {
    /// Stable addon identifier.
    fn id(&self) -> &str;

    /// Render FormaUI controls for the inspector Addons tab.
    fn controls(&self) -> View;

    /// Apply this addon's state onto the preview environment, brand, and overlay flags.
    fn apply(
        &self,
        env: &mut AdaptiveEnvironment,
        brand: &mut BrandStrategy,
        overlay: &mut InspectorFlags,
    );
}

/// 1. Platform DLP selector across all 8 official OS packs.
#[derive(Copy, Clone, Debug)]
pub struct PlatformDlpAddon {
    /// Currently selected target platform DLP.
    pub platform: Platform,
}

impl WorkbenchAddon for PlatformDlpAddon {
    fn id(&self) -> &str {
        "platform-dlp"
    }

    fn controls(&self) -> View {
        Element::column(4.0)
            .push(Text::caption(format!(
                "Platform DLP: {}",
                platform_slug(self.platform)
            )))
            .push(Button::new("Cycle Platform").action("addon:cycle-platform"))
            .into()
    }

    fn apply(
        &self,
        _env: &mut AdaptiveEnvironment,
        _brand: &mut BrandStrategy,
        _overlay: &mut InspectorFlags,
    ) {
        // Platform DLP ID is read directly via `platform.profile().dlp_id`.
    }
}

/// 2. Theme mode selector (`Light` / `Dark` / `HighContrast`).
#[derive(Copy, Clone, Debug)]
pub struct ThemeModeAddon {
    /// Active theme mode.
    pub mode: ThemeMode,
}

impl WorkbenchAddon for ThemeModeAddon {
    fn id(&self) -> &str {
        "theme-mode"
    }

    fn controls(&self) -> View {
        Element::column(4.0)
            .push(Text::caption(format!("Theme: {}", self.mode.label())))
            .push(Button::new("Cycle Theme").action("addon:cycle-theme"))
            .into()
    }

    fn apply(
        &self,
        env: &mut AdaptiveEnvironment,
        _brand: &mut BrandStrategy,
        _overlay: &mut InspectorFlags,
    ) {
        match self.mode {
            ThemeMode::Light => {
                env.color_scheme = ColorScheme::Light;
                env.contrast_mode = ContrastMode::Standard;
            }
            ThemeMode::Dark => {
                env.color_scheme = ColorScheme::Dark;
                env.contrast_mode = ContrastMode::Standard;
            }
            ThemeMode::HighContrast => {
                env.color_scheme = ColorScheme::Dark;
                env.contrast_mode = ContrastMode::High;
            }
        }
    }
}

/// 3. Brand strategy selector (`NativeFirst` / `BrandAdaptive` / `CustomStyle`).
#[derive(Copy, Clone, Debug)]
pub struct BrandStrategyAddon {
    /// Active brand strategy mode.
    pub mode: BrandMode,
}

impl WorkbenchAddon for BrandStrategyAddon {
    fn id(&self) -> &str {
        "brand-strategy"
    }

    fn controls(&self) -> View {
        Element::column(4.0)
            .push(Text::caption(format!("Brand: {}", self.mode.label())))
            .push(Button::new("Cycle Brand").action("addon:cycle-brand"))
            .into()
    }

    fn apply(
        &self,
        _env: &mut AdaptiveEnvironment,
        brand: &mut BrandStrategy,
        _overlay: &mut InspectorFlags,
    ) {
        *brand = self.mode.to_strategy();
    }
}

/// 4. Device frame preset selector.
#[derive(Copy, Clone, Debug)]
pub struct DeviceFrameAddon {
    /// Active device frame preset.
    pub preset: DevicePreset,
}

impl WorkbenchAddon for DeviceFrameAddon {
    fn id(&self) -> &str {
        "device-frame"
    }

    fn controls(&self) -> View {
        Element::column(4.0)
            .push(Text::caption(format!("Device: {}", self.preset.label())))
            .into()
    }

    fn apply(
        &self,
        _env: &mut AdaptiveEnvironment,
        _brand: &mut BrandStrategy,
        _overlay: &mut InspectorFlags,
    ) {
        // Dimensions applied by `PreviewViewport`.
    }
}

/// 5. Dynamic text scaling addon (`0.8x`–`3.0x`).
#[derive(Copy, Clone, Debug)]
pub struct TextScaleAddon {
    /// Continuous scale factor clamped to `[0.8, 3.0]`.
    pub scale: f32,
}

impl WorkbenchAddon for TextScaleAddon {
    fn id(&self) -> &str {
        "text-scale"
    }

    fn controls(&self) -> View {
        Element::column(4.0)
            .push(Text::caption(format!(
                "Text Scale: {:.0}%",
                self.scale.clamp(0.8, 3.0) * 100.0
            )))
            .into()
    }

    fn apply(
        &self,
        env: &mut AdaptiveEnvironment,
        _brand: &mut BrandStrategy,
        _overlay: &mut InspectorFlags,
    ) {
        env.text_scale = self.scale.clamp(0.8, 3.0);
    }
}

/// 6. Locale & RTL addon (`zh-CN` / `en-US` / `ar`).
#[derive(Copy, Clone, Debug)]
pub struct LocaleAddon {
    /// Active locale option.
    pub locale: LocaleOption,
}

impl WorkbenchAddon for LocaleAddon {
    fn id(&self) -> &str {
        "locale"
    }

    fn controls(&self) -> View {
        Element::column(4.0)
            .push(Text::caption(format!(
                "Locale: {} ({})",
                self.locale.tag(),
                if self.locale.is_rtl() { "RTL" } else { "LTR" }
            )))
            .into()
    }

    fn apply(
        &self,
        _env: &mut AdaptiveEnvironment,
        _brand: &mut BrandStrategy,
        _overlay: &mut InspectorFlags,
    ) {
        // Explicitly does NOT modify platform DLP (`SPEC-04-R3.3`).
    }
}

/// 7. Inspector overlay addon (bounds / hit-rects / focus-order / AX roles).
#[derive(Copy, Clone, Debug)]
pub struct InspectorOverlayAddon {
    /// Active overlay flags.
    pub flags: InspectorFlags,
}

impl WorkbenchAddon for InspectorOverlayAddon {
    fn id(&self) -> &str {
        "inspector-overlay"
    }

    fn controls(&self) -> View {
        Element::column(4.0)
            .push(Checkbox::new("Bounds Overlay").checked(self.flags.bounds))
            .push(Checkbox::new("Hit Rects").checked(self.flags.hit_rects))
            .push(Checkbox::new("Focus Order").checked(self.flags.focus_order))
            .into()
    }

    fn apply(
        &self,
        _env: &mut AdaptiveEnvironment,
        _brand: &mut BrandStrategy,
        overlay: &mut InspectorFlags,
    ) {
        *overlay = self.flags;
    }
}

/// 8. Preview zoom and pan addon (`0.5x`–`2.0x`).
#[derive(Copy, Clone, Debug)]
pub struct ZoomPanAddon {
    /// Zoom multiplier clamped to `[0.5, 2.0]`.
    pub zoom: f32,
    /// Horizontal pan offset (dp).
    pub pan_x: f32,
    /// Vertical pan offset (dp).
    pub pan_y: f32,
}

impl WorkbenchAddon for ZoomPanAddon {
    fn id(&self) -> &str {
        "zoom-pan"
    }

    fn controls(&self) -> View {
        Element::column(4.0)
            .push(Text::caption(format!(
                "Zoom: {:.0}% ({:.0}, {:.0})",
                self.zoom.clamp(0.5, 2.0) * 100.0,
                self.pan_x,
                self.pan_y
            )))
            .into()
    }

    fn apply(
        &self,
        _env: &mut AdaptiveEnvironment,
        _brand: &mut BrandStrategy,
        _overlay: &mut InspectorFlags,
    ) {
        // Transform applied by the preview stage compositor.
    }
}

/// 9. Stage frame alignment addon (`TopLeft` / `Center` / `Stretch`).
#[derive(Copy, Clone, Debug)]
pub struct AlignmentAddon {
    /// Active stage alignment mode.
    pub alignment: AlignmentOption,
}

impl WorkbenchAddon for AlignmentAddon {
    fn id(&self) -> &str {
        "alignment"
    }

    fn controls(&self) -> View {
        Element::column(4.0)
            .push(Text::caption(format!(
                "Alignment: {}",
                self.alignment.label()
            )))
            .into()
    }

    fn apply(
        &self,
        _env: &mut AdaptiveEnvironment,
        _brand: &mut BrandStrategy,
        _overlay: &mut InspectorFlags,
    ) {
        // Alignment is applied by the stage compositor.
    }
}

/// 10. Layout guides addon (8dp baseline grid & translucent safe-area overlay).
#[derive(Copy, Clone, Debug)]
pub struct LayoutGuidesAddon {
    /// Draw 8dp baseline grid overlay.
    pub grid: bool,
    /// Draw translucent safe-area guide overlays.
    pub safe_area: bool,
}

impl WorkbenchAddon for LayoutGuidesAddon {
    fn id(&self) -> &str {
        "layout-guides"
    }

    fn controls(&self) -> View {
        Element::column(4.0)
            .push(Checkbox::new("8dp Grid").checked(self.grid))
            .push(Checkbox::new("Safe Area Guides").checked(self.safe_area))
            .into()
    }

    fn apply(
        &self,
        _env: &mut AdaptiveEnvironment,
        _brand: &mut BrandStrategy,
        overlay: &mut InspectorFlags,
    ) {
        overlay.grid = self.grid;
        overlay.safe_area = self.safe_area;
    }
}

/// Combined state for all 10 built-in addons.
#[derive(Copy, Clone, Debug)]
pub struct AddonState {
    /// Active platform DLP (never overwritten by locale changes).
    pub platform: Platform,
    /// Active color/contrast mode.
    pub theme: ThemeMode,
    /// Active brand strategy mode.
    pub brand: BrandMode,
    /// Active device preset.
    pub device: DevicePreset,
    /// Active dynamic text scale (`0.8..=3.0`).
    pub text_scale: f32,
    /// Active locale (`zh-CN` / `en-US` / `ar` RTL).
    pub locale: LocaleOption,
    /// Active inspector overlay & layout guide flags.
    pub overlay: InspectorFlags,
    /// Preview zoom factor (`0.5..=2.0`).
    pub zoom: f32,
    /// Preview pan offset `(x, y)`.
    pub pan: (f32, f32),
    /// Stage frame alignment (`TopLeft` / `Center` / `Stretch`).
    pub alignment: AlignmentOption,
}

impl Default for AddonState {
    fn default() -> Self {
        Self {
            platform: default_host_platform(),
            theme: ThemeMode::Light,
            brand: BrandMode::NativeFirst,
            device: DevicePreset::Medium,
            text_scale: 1.0,
            locale: LocaleOption::EnUs,
            overlay: InspectorFlags::default(),
            zoom: 1.0,
            pan: (0.0, 0.0),
            alignment: AlignmentOption::Center,
        }
    }
}

/// Infer the host's default platform DLP without blocking explicit overrides.
#[must_use]
pub const fn default_host_platform() -> Platform {
    if cfg!(target_os = "macos") {
        Platform::MacOS
    } else if cfg!(target_os = "windows") {
        Platform::Windows
    } else if cfg!(target_env = "ohos") {
        Platform::HarmonyMobile
    } else if cfg!(all(target_os = "linux", not(target_env = "ohos"))) {
        Platform::LinuxGnome
    } else {
        Platform::Web
    }
}

impl AddonState {
    /// Apply all 10 addons to produce the effective environment, brand strategy, and overlays.
    #[must_use]
    pub fn apply_all(&self) -> (AdaptiveEnvironment, BrandStrategy, InspectorFlags) {
        let mut env = AdaptiveEnvironment::default();
        let mut brand = BrandStrategy::NativeFirst;
        let mut overlay = InspectorFlags::default();
        let addons: [&dyn WorkbenchAddon; 10] = [
            &PlatformDlpAddon {
                platform: self.platform,
            },
            &ThemeModeAddon { mode: self.theme },
            &BrandStrategyAddon { mode: self.brand },
            &DeviceFrameAddon {
                preset: self.device,
            },
            &TextScaleAddon {
                scale: self.text_scale,
            },
            &LocaleAddon {
                locale: self.locale,
            },
            &InspectorOverlayAddon {
                flags: self.overlay,
            },
            &ZoomPanAddon {
                zoom: self.zoom,
                pan_x: self.pan.0,
                pan_y: self.pan.1,
            },
            &AlignmentAddon {
                alignment: self.alignment,
            },
            &LayoutGuidesAddon {
                grid: self.overlay.grid,
                safe_area: self.overlay.safe_area,
            },
        ];
        for addon in addons {
            addon.apply(&mut env, &mut brand, &mut overlay);
        }
        (env, brand, overlay)
    }

    /// Return the active canonical DLP pack ID matching `self.platform`.
    #[must_use]
    pub fn platform_dlp_id(&self) -> &'static str {
        self.platform.profile().dlp_id
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn default_host_platform_matches_compile_target() {
        let actual = default_host_platform();
        #[cfg(target_os = "macos")]
        assert_eq!(actual, Platform::MacOS);
        #[cfg(target_os = "windows")]
        assert_eq!(actual, Platform::Windows);
        #[cfg(target_env = "ohos")]
        assert_eq!(actual, Platform::HarmonyMobile);
        #[cfg(all(target_os = "linux", not(target_env = "ohos")))]
        assert_eq!(actual, Platform::LinuxGnome);
        #[cfg(not(any(target_os = "macos", target_os = "windows", target_os = "linux")))]
        assert_eq!(actual, Platform::Web);
    }
}
