//! 数据驱动设计语言包(DLP)规范(`PackSpec`, `SPEC-03-R3.1`–`R3.2`)。
//!
//! 统一复用 [`forma_kernel::DesignLanguagePack`]、[`forma_kernel::SurfaceRole`]、
//! [`forma_kernel::ColorScheme`] 与 [`forma_kernel::FocusKind`],消除内核与设计层双套契约。
//! 内置 11 套规范(`default`/`cjk`/`high-contrast`/`apple-hig-macos`/`apple-hig-ios`/
//! `windows-fluent2`/`android-m3-expressive`/`gnome-adwaita`/`harmonyos-mobile`/
//! `harmonyos-pc`/`web-adaptive`),同时保留 `dlp-*` 历史别名兼容。

use alloc::string::String;
use alloc::vec;
use alloc::vec::Vec;
#[cfg(feature = "std")]
use std::sync::OnceLock;

use forma_kernel::{AdaptiveEnvironment, PlatformIdioms, ResolvedMaterial, ResolvedTokenSet};

pub use forma_kernel::{ColorScheme, DesignLanguagePack, FocusKind, SurfaceRole};

use crate::motion::MotionPhysicsTable;
use crate::primitives::{MaterialTier, PrimitiveKind, TriggerIntent};
use crate::resolution::{
    enforce_level3, material_tier, tokens_to_resolved, tokens_to_resolved_with_ext,
};
use crate::style::{DefaultStyleDelegate, PartStyleDelegate, StylePackage};

/// 核心语义色板(RGBA8;与 `forma_kernel::ColorRole` 10 个核心槽位一一对应)。
#[derive(Copy, Clone, Debug, PartialEq, Eq, Hash)]
pub struct Colors {
    /// 窗口背景。
    pub background: [u8; 4],
    /// 常规表面。
    pub surface: [u8; 4],
    /// 浮层表面。
    pub elevated: [u8; 4],
    /// 主文本。
    pub text: [u8; 4],
    /// 次文本。
    pub text_muted: [u8; 4],
    /// 强调色(主按钮/焦点)。
    pub accent: [u8; 4],
    /// 强调色上的前景。
    pub on_accent: [u8; 4],
    /// 危险动作。
    pub danger: [u8; 4],
    /// 描边。
    pub border: [u8; 4],
    /// 焦点环。
    pub focus_ring: [u8; 4],
}

/// 扩展语义色(SPEC-03-R3.2:容器表面、轮廓、警告、成功、信息、遮罩与阴影)。
#[derive(Copy, Clone, Debug, PartialEq, Eq, Hash)]
pub struct ExtendedColors {
    /// 嵌套容器底色。
    pub surface_container: [u8; 4],
    /// 轮廓线色。
    pub outline: [u8; 4],
    /// 警告色。
    pub warning: [u8; 4],
    /// 成功色。
    pub success: [u8; 4],
    /// 信息色。
    pub info: [u8; 4],
    /// 模态遮罩色。
    pub scrim: [u8; 4],
    /// 阴影基础色。
    pub shadow: [u8; 4],
}

impl ExtendedColors {
    /// 标准浅色扩展语义色。
    #[must_use]
    pub const fn light_default() -> Self {
        Self {
            surface_container: [241, 243, 245, 255],
            outline: [148, 163, 184, 255],
            warning: [217, 119, 6, 255],
            success: [22, 163, 74, 255],
            info: [2, 132, 199, 255],
            scrim: [0, 0, 0, 82],
            shadow: [0, 0, 0, 32],
        }
    }

    /// 标准深色扩展语义色。
    #[must_use]
    pub const fn dark_default() -> Self {
        Self {
            surface_container: [39, 39, 42, 255],
            outline: [113, 113, 122, 255],
            warning: [245, 158, 11, 255],
            success: [34, 197, 94, 255],
            info: [56, 189, 248, 255],
            scrim: [0, 0, 0, 140],
            shadow: [0, 0, 0, 110],
        }
    }
}

/// 圆角阶梯(dp;SPEC-03-R3.2)。
#[derive(Copy, Clone, Debug, PartialEq)]
pub struct CornerRadii {
    /// 小圆角(输入框/复选框/标签)。
    pub sm: f32,
    /// 中圆角(按钮/卡片)。
    pub md: f32,
    /// 大圆角(对话框/浮层)。
    pub lg: f32,
    /// 胶囊圆角(开关/滑轨/单选)。
    pub pill: f32,
}

impl Default for CornerRadii {
    fn default() -> Self {
        Self {
            sm: 4.0,
            md: 8.0,
            lg: 12.0,
            pill: 999.0,
        }
    }
}

impl CornerRadii {
    /// 高对比模式下收窄过圆边角以保证强制描边清晰可见。
    #[must_use]
    pub fn min_border_safe(self) -> Self {
        Self {
            sm: self.sm.min(4.0),
            md: self.md.min(6.0),
            lg: self.lg.min(8.0),
            pill: self.pill,
        }
    }
}

/// 单级阴影参数。
#[derive(Copy, Clone, Debug, PartialEq)]
pub struct ShadowLevel {
    /// 水平偏移(dp)。
    pub offset_x: f32,
    /// 垂直偏移(dp)。
    pub offset_y: f32,
    /// 模糊半径(dp)。
    pub blur: f32,
    /// 扩散半径(dp)。
    pub spread: f32,
    /// 阴影颜色。
    pub color: [u8; 4],
}

impl ShadowLevel {
    /// 无阴影。
    pub const NONE: Self = Self {
        offset_x: 0.0,
        offset_y: 0.0,
        blur: 0.0,
        spread: 0.0,
        color: [0, 0, 0, 0],
    };
}

/// 阴影阶梯(SPEC-03-R3.2)。
#[derive(Copy, Clone, Debug, PartialEq)]
pub struct ShadowScale {
    /// 无阴影。
    pub none: ShadowLevel,
    /// 轻抬升(按钮/卡片)。
    pub sm: ShadowLevel,
    /// 中抬升(下拉/气泡)。
    pub md: ShadowLevel,
    /// 高抬升(模态对话框)。
    pub lg: ShadowLevel,
}

impl ShadowScale {
    /// 标准平台阴影阶梯。
    #[must_use]
    pub const fn standard(color: [u8; 4]) -> Self {
        Self {
            none: ShadowLevel::NONE,
            sm: ShadowLevel {
                offset_x: 0.0,
                offset_y: 1.0,
                blur: 3.0,
                spread: 0.0,
                color,
            },
            md: ShadowLevel {
                offset_x: 0.0,
                offset_y: 4.0,
                blur: 10.0,
                spread: 0.0,
                color,
            },
            lg: ShadowLevel {
                offset_x: 0.0,
                offset_y: 12.0,
                blur: 28.0,
                spread: 0.0,
                color,
            },
        }
    }
}

/// 间距阶梯(dp)。
#[derive(Copy, Clone, Debug, PartialEq, Eq, Hash)]
pub struct SpacingScale {
    /// 紧凑间距。
    pub xs: u16,
    /// 常规间距。
    pub sm: u16,
    /// 组件内边距。
    pub md: u16,
    /// 区块间距。
    pub lg: u16,
}

/// 字号阶梯(文本引擎消费;行高由文本层按 DLP 的 `line_height_pct` 统一计算)。
#[derive(Copy, Clone, Debug, PartialEq, Eq, Hash)]
pub struct TypeScale {
    /// 展示级大标题字号(Hero/大数字)。
    pub display: u16,
    /// 区块主标题字号。
    pub headline: u16,
    /// 标题字号。
    pub title: u16,
    /// 正文字号。
    pub body: u16,
    /// 标签/按钮/控件文案字号。
    pub label: u16,
    /// 说明字号。
    pub caption: u16,
    /// 等宽代码/数据字号。
    pub mono: u16,
    /// 行高倍数(百分比,100 = 1.0 倍)。
    pub line_height_pct: u16,
}

/// 动效物理表(毫秒)。
#[derive(Copy, Clone, Debug, PartialEq, Eq, Hash)]
pub struct Motion {
    /// 标准过渡。
    pub standard_ms: u16,
    /// 强调过渡。
    pub emphasized_ms: u16,
}

/// 解析后的完整 Token 集。
#[derive(Copy, Clone, Debug, PartialEq, Eq, Hash)]
pub struct Tokens {
    /// 色板。
    pub colors: Colors,
    /// 间距。
    pub spacing: SpacingScale,
    /// 字号。
    pub type_scale: TypeScale,
    /// 动效(时长,毫秒)。
    pub motion: Motion,
    /// 统一物理弹簧表(空间/效果各三档,§3.3)。
    pub physics: MotionPhysicsTable,
    /// 控件圆角(dp)。
    pub corner_radius: u16,
    /// 描边宽度(dp)。
    pub border_width: u16,
    /// 焦点环宽度(dp)。
    pub focus_ring_width: u16,
}

/// 视觉交互态(由无头状态机的相位映射)。
#[derive(Copy, Clone, Debug, Eq, PartialEq, Hash)]
pub enum VisualState {
    /// 静止。
    Rest,
    /// 悬停。
    Hover,
    /// 按下。
    Pressed,
    /// 禁用。
    Disabled,
}

/// 焦点外观(DLP 输出;平台适配器据此绘制)。
#[derive(Copy, Clone, Debug, PartialEq, Eq, Hash)]
pub struct FocusStyle {
    /// 绘制方式。
    pub kind: FocusKind,
    /// 环宽(dp)。
    pub width: u16,
    /// 与节点边缘的偏移(dp)。
    pub offset: u16,
    /// 环颜色。
    pub color: [u8; 4],
}

/// 对话框主行动按钮位置(§3.3 第 4 维:PrimaryTrailing = 主按钮在右)。
#[derive(Copy, Clone, Debug, Eq, PartialEq, Hash)]
pub enum ButtonOrder {
    /// 主行动在尾侧(Windows/GNOME/macOS 习惯:取消在左、确认在右)。
    PrimaryTrailing,
    /// 主行动在首侧(部分 Android 习惯)。
    PrimaryLeading,
}

/// 主修饰键映射。
#[derive(Copy, Clone, Debug, Eq, PartialEq, Hash)]
pub enum PrimaryModifier {
    /// Command。
    Cmd,
    /// Control。
    Ctrl,
}

/// 滚动越界物理。
#[derive(Copy, Clone, Debug, Eq, PartialEq, Hash)]
pub enum ScrollPhysics {
    /// 橡皮筋回弹(Apple)。
    RubberBand,
    /// 边缘发光(Android 12+)。
    EdgeGlow,
    /// 硬夹紧(GNOME/Web 默认)。
    Clamp,
}

/// 解剖模板与文化规则(§3.3 第 4 维)。
#[derive(Copy, Clone, Debug, Eq, PartialEq, Hash)]
pub struct Anatomy {
    /// 对话框按钮序。
    pub button_order: ButtonOrder,
    /// 主修饰键。
    pub primary_modifier: PrimaryModifier,
    /// 滚动越界物理。
    pub scroll_physics: ScrollPhysics,
}

/// 原语的视觉槽位指令(DLP 输出;渲染层直接消费)。
#[derive(Copy, Clone, Debug, PartialEq, Eq, Hash)]
pub struct SlotDirective {
    /// 填充色。
    pub fill: [u8; 4],
    /// 前景色。
    pub foreground: [u8; 4],
    /// 描边色。
    pub border: [u8; 4],
    /// 圆角。
    pub radius: u16,
    /// 内边距。
    pub padding: u16,
    /// 焦点环是否可见(焦点态由焦点管理器提供)。
    pub focus_ring: bool,
}

/// 材质解析结果(§3.3 图层五维契约的最小面)。
#[derive(Copy, Clone, Debug, PartialEq, Eq, Hash)]
pub struct MaterialSpec {
    /// 材质档位(降级后)。
    pub tier: MaterialTier,
    /// 表面颜色(模糊/透明度由 L1 适配器按档位处理)。
    pub color: [u8; 4],
}

/// 数据驱动设计语言包规范(SPEC-03-R3.2)。
///
/// 同时实现 [`DesignLanguagePack`] 与 [`StylePackage`],可从内置静态表构建或经
/// [`crate::load_dtcg_json`] 在运行时从 W3C DTCG JSON 加载。
#[derive(Clone, Debug)]
pub struct PackSpec {
    /// 规范包 ID(如 `"apple-hig-macos"` / `"windows-fluent2"`)。
    pub id: String,
    /// 历史兼容别名(如 `"dlp-apple-hig"` / `"dlp-default"`)。
    pub aliases: Vec<String>,
    /// 浅色模式令牌。
    pub light: Tokens,
    /// 深色模式令牌。
    pub dark: Tokens,
    /// 浅色扩展语义色。
    pub light_ext: ExtendedColors,
    /// 深色扩展语义色。
    pub dark_ext: ExtendedColors,
    /// 圆角阶梯。
    pub radii: CornerRadii,
    /// 阴影阶梯。
    pub shadows: ShadowScale,
    /// 焦点样式。
    pub focus_style: FocusStyle,
    /// 平台解剖。
    pub anatomy: Anatomy,
    /// 习语包名。
    pub idiom_pack: String,
    /// 是否默认强制绘制焦点环(高对比包为 `true`)。
    pub force_focus_ring: bool,
    /// 非主/非危险按钮是否用 `elevated` 底色(M3 / 高对比风格)。
    pub secondary_elevated: bool,
    /// 默认控件外观代理。
    pub(crate) delegate: DefaultStyleDelegate,
}

impl PackSpec {
    /// 根据当前配色方案取令牌。
    #[must_use]
    pub fn tokens_for_scheme(&self, scheme: ColorScheme) -> Tokens {
        match scheme {
            ColorScheme::Light => self.light,
            ColorScheme::Dark => self.dark,
        }
    }

    /// 默认(浅色)令牌。
    #[must_use]
    pub fn tokens(&self) -> Tokens {
        self.light
    }

    /// 根据降级档位解析表面颜色。
    #[must_use]
    pub fn material_color(&self, role: SurfaceRole, tier: MaterialTier) -> [u8; 4] {
        match tier {
            MaterialTier::Full | MaterialTier::Balanced => self.material(role, tier).color,
            MaterialTier::Solid => {
                let t = self.light;
                match role {
                    SurfaceRole::Canvas => t.colors.background,
                    _ => t.colors.surface,
                }
            }
            MaterialTier::HighContrast => {
                let hc = high_contrast_tokens().colors;
                match role {
                    SurfaceRole::Canvas => hc.background,
                    SurfaceRole::Elevated => hc.elevated,
                    SurfaceRole::Chrome | SurfaceRole::Transient | SurfaceRole::Scrim => hc.surface,
                }
            }
        }
    }

    /// 解析原语槽位指令。
    #[must_use]
    pub fn directive_for(
        &self,
        kind: PrimitiveKind,
        state: VisualState,
        intent: Option<TriggerIntent>,
    ) -> SlotDirective {
        let t = self.light;
        let c = t.colors;
        let disabled = state == VisualState::Disabled;
        let secondary_fill = if self.secondary_elevated {
            c.elevated
        } else {
            c.surface
        };
        let (fill, foreground) = match kind {
            PrimitiveKind::Surface(SurfaceRole::Canvas) => (c.background, c.text),
            PrimitiveKind::Surface(_) => {
                if self.force_focus_ring {
                    (c.background, c.text)
                } else {
                    (c.surface, c.text)
                }
            }
            PrimitiveKind::ActionTrigger => match intent {
                Some(TriggerIntent::Destructive) if !disabled => (c.danger, c.on_accent),
                Some(TriggerIntent::Primary) if !disabled => (c.accent, c.on_accent),
                _ => (secondary_fill, c.text),
            },
            _ => (c.surface, c.text),
        };
        let fill = if disabled { dim(fill) } else { fill };
        let border =
            if !self.force_focus_ring && state == VisualState::Hover && kind.is_interactive() {
                c.focus_ring
            } else {
                c.border
            };
        SlotDirective {
            fill,
            foreground,
            border,
            radius: t.corner_radius,
            padding: t.spacing.md,
            focus_ring: self.force_focus_ring,
        }
    }
}

impl DesignLanguagePack for PackSpec {
    fn id(&self) -> String {
        self.id.clone()
    }

    fn resolve_tokens(&self, env: &AdaptiveEnvironment) -> ResolvedTokenSet {
        let tier = material_tier(env);
        match tier {
            MaterialTier::HighContrast => {
                let hc = high_contrast_tokens();
                let mut resolved = tokens_to_resolved(&hc);
                resolved.surface_border_width = hc.border_width.max(2);
                enforce_level3(resolved)
            }
            MaterialTier::Solid => {
                let ext = match env.color_scheme {
                    ColorScheme::Light => &self.light_ext,
                    ColorScheme::Dark => &self.dark_ext,
                };
                let plain =
                    tokens_to_resolved_with_ext(&self.tokens_for_scheme(env.color_scheme), ext);
                let mut colors = [[0, 0, 0, 255]; forma_kernel::COLOR_ROLE_COUNT];
                for role in forma_kernel::ColorRole::ALL {
                    let mut rgba = plain.get(role);
                    if matches!(
                        role,
                        forma_kernel::ColorRole::Background
                            | forma_kernel::ColorRole::Surface
                            | forma_kernel::ColorRole::Elevated
                    ) {
                        rgba[3] = 255;
                    }
                    colors[role.index()] = rgba;
                }
                ResolvedTokenSet::from_colors(colors)
            }
            MaterialTier::Full | MaterialTier::Balanced => {
                let ext = match env.color_scheme {
                    ColorScheme::Light => &self.light_ext,
                    ColorScheme::Dark => &self.dark_ext,
                };
                tokens_to_resolved_with_ext(&self.tokens_for_scheme(env.color_scheme), ext)
            }
        }
    }

    fn resolve_material(&self, role: SurfaceRole, env: &AdaptiveEnvironment) -> ResolvedMaterial {
        let tier = material_tier(env);
        let base = self.tokens_for_scheme(env.color_scheme);
        let border = match (tier, role) {
            (MaterialTier::HighContrast, SurfaceRole::Elevated | SurfaceRole::Transient) => {
                let b = high_contrast_tokens().colors.border;
                Some([b[0], b[1], b[2], 255])
            }
            _ => None,
        };
        let mut color = match tier {
            MaterialTier::HighContrast => {
                let hc = high_contrast_tokens().colors;
                match role {
                    SurfaceRole::Canvas => hc.background,
                    SurfaceRole::Elevated => hc.elevated,
                    SurfaceRole::Chrome | SurfaceRole::Transient | SurfaceRole::Scrim => hc.surface,
                }
            }
            MaterialTier::Solid => match role {
                SurfaceRole::Canvas => base.colors.background,
                _ => base.colors.surface,
            },
            MaterialTier::Full | MaterialTier::Balanced => match role {
                SurfaceRole::Canvas => base.colors.background,
                SurfaceRole::Chrome | SurfaceRole::Elevated => base.colors.elevated,
                SurfaceRole::Transient | SurfaceRole::Scrim => base.colors.surface,
            },
        };
        if tier == MaterialTier::HighContrast {
            color[3] = 255;
        }
        ResolvedMaterial { color, border }
    }

    fn motion_table(&self, _env: &AdaptiveEnvironment) -> MotionPhysicsTable {
        self.light.physics
    }

    fn idioms(&self) -> PlatformIdioms {
        PlatformIdioms {
            idiom_pack: self.idiom_pack.clone(),
        }
    }
}

impl StylePackage for PackSpec {
    fn tokens_for(&self, scheme: ColorScheme) -> Tokens {
        self.tokens_for_scheme(scheme)
    }

    fn extended_colors(&self, scheme: ColorScheme) -> ExtendedColors {
        match scheme {
            ColorScheme::Light => self.light_ext,
            ColorScheme::Dark => self.dark_ext,
        }
    }

    fn radii(&self) -> CornerRadii {
        self.radii
    }

    fn shadows(&self) -> ShadowScale {
        self.shadows
    }

    fn focus_style(&self) -> FocusStyle {
        self.focus_style
    }

    fn anatomy(&self) -> Anatomy {
        self.anatomy
    }

    fn directive(
        &self,
        kind: PrimitiveKind,
        state: VisualState,
        intent: Option<TriggerIntent>,
    ) -> SlotDirective {
        self.directive_for(kind, state, intent)
    }

    fn material(&self, role: SurfaceRole, tier: MaterialTier) -> MaterialSpec {
        let color = if self.force_focus_ring {
            self.material_color(role, tier)
        } else {
            match role {
                SurfaceRole::Canvas => self.light.colors.background,
                SurfaceRole::Chrome | SurfaceRole::Elevated => self.light.colors.elevated,
                SurfaceRole::Transient | SurfaceRole::Scrim => self.light.colors.surface,
            }
        };
        MaterialSpec { tier, color }
    }

    fn delegate(&self) -> &dyn PartStyleDelegate {
        &self.delegate
    }

    fn pack_spec(&self) -> Option<&PackSpec> {
        Some(self)
    }
}

/// 生成深色模式令牌(以浅色为基础保持品牌强调色、字阶、圆角与弹簧一致)。
fn derive_dark(
    light: Tokens,
    bg: [u8; 4],
    surface: [u8; 4],
    elevated: [u8; 4],
    border: [u8; 4],
) -> Tokens {
    Tokens {
        colors: Colors {
            background: bg,
            surface,
            elevated,
            text: [244, 244, 245, 255],
            text_muted: [161, 161, 170, 255],
            accent: light.colors.accent,
            on_accent: light.colors.on_accent,
            danger: light.colors.danger,
            border,
            focus_ring: light.colors.focus_ring,
        },
        ..light
    }
}

#[allow(clippy::too_many_arguments)]
fn make_spec(
    id: &str,
    aliases: &[&str],
    light: Tokens,
    dark: Tokens,
    radii: CornerRadii,
    focus_kind: FocusKind,
    focus_offset: u16,
    anatomy: Anatomy,
    force_focus_ring: bool,
    secondary_elevated: bool,
) -> PackSpec {
    let focus_style = FocusStyle {
        kind: focus_kind,
        width: light.focus_ring_width,
        offset: focus_offset,
        color: light.colors.focus_ring,
    };
    let light_ext = ExtendedColors::light_default();
    let dark_ext = ExtendedColors::dark_default();
    let delegate = DefaultStyleDelegate {
        radii,
        focus_kind,
        focus_width: f32::from(focus_style.width),
        focus_offset: f32::from(focus_offset),
    };
    PackSpec {
        id: String::from(id),
        aliases: aliases.iter().map(|s| String::from(*s)).collect(),
        light,
        dark,
        light_ext,
        dark_ext,
        radii,
        shadows: ShadowScale::standard(light_ext.shadow),
        focus_style,
        anatomy,
        idiom_pack: String::from(id),
        force_focus_ring,
        secondary_elevated,
        delegate,
    }
}

const DEFAULT_SPACING: SpacingScale = SpacingScale {
    xs: 4,
    sm: 8,
    md: 12,
    lg: 24,
};

const DEFAULT_TYPE: TypeScale = TypeScale {
    display: 32,
    headline: 24,
    title: 20,
    body: 14,
    label: 13,
    caption: 12,
    mono: 13,
    line_height_pct: 140,
};

const CTRL_CLAMP: Anatomy = Anatomy {
    button_order: ButtonOrder::PrimaryTrailing,
    primary_modifier: PrimaryModifier::Ctrl,
    scroll_physics: ScrollPhysics::Clamp,
};

// Windows Fluent 2 places primary confirmation on the leading side (OK left, Cancel right).
const FLUENT_ANATOMY: Anatomy = Anatomy {
    button_order: ButtonOrder::PrimaryLeading,
    primary_modifier: PrimaryModifier::Ctrl,
    scroll_physics: ScrollPhysics::Clamp,
};

const APPLE_ANATOMY: Anatomy = Anatomy {
    button_order: ButtonOrder::PrimaryTrailing,
    primary_modifier: PrimaryModifier::Cmd,
    scroll_physics: ScrollPhysics::RubberBand,
};

const ANDROID_ANATOMY: Anatomy = Anatomy {
    button_order: ButtonOrder::PrimaryTrailing,
    primary_modifier: PrimaryModifier::Ctrl,
    scroll_physics: ScrollPhysics::EdgeGlow,
};

const HIGH_CONTRAST_ANATOMY: Anatomy = Anatomy {
    button_order: ButtonOrder::PrimaryLeading,
    primary_modifier: PrimaryModifier::Ctrl,
    scroll_physics: ScrollPhysics::Clamp,
};

fn spring_table(spatial: [(u16, u16); 3], effects: [(u16, u16); 3]) -> MotionPhysicsTable {
    use forma_kernel::{SpringSpec, Springs};
    MotionPhysicsTable {
        spatial: Springs {
            fast: SpringSpec::from_milli(spatial[0].0, spatial[0].1),
            default: SpringSpec::from_milli(spatial[1].0, spatial[1].1),
            slow: SpringSpec::from_milli(spatial[2].0, spatial[2].1),
        },
        effects: Springs {
            fast: SpringSpec::from_milli(effects[0].0, effects[0].1),
            default: SpringSpec::from_milli(effects[1].0, effects[1].1),
            slow: SpringSpec::from_milli(effects[2].0, effects[2].1),
        },
    }
}

fn default_tokens() -> Tokens {
    Tokens {
        colors: Colors {
            background: [250, 250, 250, 255],
            surface: [255, 255, 255, 255],
            elevated: [255, 255, 255, 255],
            text: [24, 24, 27, 255],
            text_muted: [107, 114, 128, 255],
            accent: [59, 130, 246, 255],
            on_accent: [255, 255, 255, 255],
            danger: [220, 38, 38, 255],
            border: [229, 231, 235, 255],
            focus_ring: [59, 130, 246, 255],
        },
        spacing: DEFAULT_SPACING,
        type_scale: DEFAULT_TYPE,
        motion: Motion {
            standard_ms: 160,
            emphasized_ms: 240,
        },
        physics: MotionPhysicsTable::liquid_glass(),
        corner_radius: 8,
        border_width: 1,
        focus_ring_width: 2,
    }
}

pub(crate) fn high_contrast_tokens() -> Tokens {
    Tokens {
        colors: Colors {
            background: [0, 0, 0, 255],
            surface: [0, 0, 0, 255],
            elevated: [32, 32, 32, 255],
            text: [255, 255, 255, 255],
            text_muted: [210, 210, 210, 255],
            accent: [255, 212, 0, 255],
            on_accent: [0, 0, 0, 255],
            danger: [255, 110, 110, 255],
            border: [255, 255, 255, 255],
            focus_ring: [255, 255, 255, 255],
        },
        spacing: SpacingScale {
            xs: 8,
            sm: 12,
            md: 16,
            lg: 24,
        },
        type_scale: TypeScale {
            display: 36,
            headline: 28,
            title: 24,
            body: 16,
            label: 15,
            caption: 14,
            mono: 15,
            line_height_pct: 150,
        },
        motion: Motion {
            standard_ms: 0,
            emphasized_ms: 0,
        },
        physics: MotionPhysicsTable::web(),
        corner_radius: 4,
        border_width: 2,
        focus_ring_width: 4,
    }
}

/// 全部 11 套内置 [`PackSpec`] 构造表(单点维护,无重复实现)。
fn build_builtin_specs() -> Vec<PackSpec> {
    let def = default_tokens();
    let cjk = Tokens {
        spacing: SpacingScale {
            xs: 4,
            sm: 10,
            md: 14,
            lg: 28,
        },
        type_scale: TypeScale {
            display: 34,
            headline: 26,
            title: 22,
            body: 15,
            label: 14,
            caption: 13,
            mono: 14,
            line_height_pct: 160,
        },
        motion: Motion {
            standard_ms: 180,
            emphasized_ms: 260,
        },
        corner_radius: 10,
        ..def
    };
    let m3 = Tokens {
        colors: Colors {
            background: [255, 251, 254, 255],
            surface: [255, 251, 254, 255],
            elevated: [240, 234, 246, 255],
            text: [28, 27, 31, 255],
            text_muted: [73, 69, 79, 255],
            accent: [103, 80, 164, 255],
            on_accent: [255, 255, 255, 255],
            danger: [179, 38, 30, 255],
            border: [121, 116, 126, 255],
            focus_ring: [103, 80, 164, 255],
        },
        spacing: SpacingScale {
            xs: 4,
            sm: 8,
            md: 16,
            lg: 28,
        },
        type_scale: TypeScale {
            display: 36,
            headline: 24,
            title: 22,
            body: 16,
            label: 14,
            caption: 12,
            mono: 14,
            line_height_pct: 150,
        },
        motion: Motion {
            standard_ms: 200,
            emphasized_ms: 300,
        },
        physics: MotionPhysicsTable::material3_expressive(),
        corner_radius: 20,
        border_width: 1,
        focus_ring_width: 3,
    };
    let hc = high_contrast_tokens();
    let apple_mac = Tokens {
        colors: Colors {
            background: [246, 246, 248, 255],
            surface: [255, 255, 255, 255],
            elevated: [255, 255, 255, 255],
            text: [0, 0, 0, 255],
            text_muted: [110, 110, 115, 255],
            accent: [0, 122, 255, 255],
            on_accent: [255, 255, 255, 255],
            danger: [255, 59, 48, 255],
            border: [210, 210, 215, 255],
            focus_ring: [0, 122, 255, 255],
        },
        spacing: SpacingScale {
            xs: 4,
            sm: 8,
            md: 12,
            lg: 20,
        },
        type_scale: TypeScale {
            display: 30,
            headline: 22,
            title: 17,
            body: 13,
            label: 12,
            caption: 11,
            mono: 12,
            line_height_pct: 135,
        },
        motion: Motion {
            standard_ms: 150,
            emphasized_ms: 220,
        },
        physics: MotionPhysicsTable::liquid_glass(),
        corner_radius: 10,
        border_width: 1,
        focus_ring_width: 3,
    };
    let apple_ios = Tokens {
        spacing: SpacingScale {
            xs: 4,
            sm: 8,
            md: 16,
            lg: 24,
        },
        type_scale: TypeScale {
            display: 34,
            headline: 28,
            title: 22,
            body: 17,
            label: 15,
            caption: 12,
            mono: 14,
            line_height_pct: 130,
        },
        physics: spring_table(
            [(820, 560), (850, 400), (880, 280)],
            [(1000, 620), (1000, 440), (1000, 320)],
        ),
        corner_radius: 14,
        ..apple_mac
    };
    let fluent = Tokens {
        colors: Colors {
            background: [243, 243, 243, 255],
            surface: [249, 249, 249, 255],
            elevated: [251, 251, 251, 255],
            text: [26, 26, 26, 255],
            text_muted: [96, 96, 96, 255],
            accent: [0, 103, 192, 255],
            on_accent: [255, 255, 255, 255],
            danger: [196, 43, 28, 255],
            border: [224, 224, 224, 255],
            focus_ring: [0, 103, 192, 255],
        },
        spacing: SpacingScale {
            xs: 4,
            sm: 8,
            md: 12,
            lg: 16,
        },
        type_scale: TypeScale {
            display: 40,
            headline: 28,
            title: 20,
            body: 14,
            label: 14,
            caption: 12,
            mono: 13,
            line_height_pct: 143,
        },
        motion: Motion {
            standard_ms: 150,
            emphasized_ms: 250,
        },
        physics: MotionPhysicsTable::fluent(),
        corner_radius: 4,
        border_width: 1,
        focus_ring_width: 2,
    };
    let gnome = Tokens {
        colors: Colors {
            background: [250, 250, 249, 255],
            surface: [255, 255, 255, 255],
            elevated: [255, 255, 255, 255],
            text: [45, 45, 45, 255],
            text_muted: [115, 115, 115, 255],
            accent: [53, 132, 228, 255],
            on_accent: [255, 255, 255, 255],
            danger: [224, 27, 36, 255],
            border: [222, 221, 218, 255],
            focus_ring: [53, 132, 228, 255],
        },
        spacing: SpacingScale {
            xs: 6,
            sm: 6,
            md: 12,
            lg: 18,
        },
        type_scale: TypeScale {
            display: 26,
            headline: 20,
            title: 16,
            body: 15,
            label: 13,
            caption: 11,
            mono: 13,
            line_height_pct: 133,
        },
        motion: Motion {
            standard_ms: 150,
            emphasized_ms: 220,
        },
        physics: spring_table(
            [(980, 600), (1000, 420), (1000, 280)],
            [(1000, 650), (1000, 460), (1000, 320)],
        ),
        corner_radius: 6,
        border_width: 1,
        focus_ring_width: 2,
    };
    let harmony_pc = Tokens {
        colors: Colors {
            background: [241, 243, 245, 255],
            surface: [255, 255, 255, 255],
            elevated: [255, 255, 255, 255],
            text: [26, 26, 26, 255],
            text_muted: [102, 102, 102, 255],
            accent: [10, 89, 247, 255],
            on_accent: [255, 255, 255, 255],
            danger: [232, 64, 38, 255],
            border: [224, 224, 226, 255],
            focus_ring: [10, 89, 247, 255],
        },
        spacing: SpacingScale {
            xs: 4,
            sm: 8,
            md: 14,
            lg: 24,
        },
        type_scale: TypeScale {
            display: 38,
            headline: 24,
            title: 18,
            body: 14,
            label: 13,
            caption: 11,
            mono: 13,
            line_height_pct: 145,
        },
        motion: Motion {
            standard_ms: 180,
            emphasized_ms: 260,
        },
        physics: spring_table(
            [(880, 480), (920, 340), (960, 220)],
            [(1000, 580), (1000, 400), (1000, 280)],
        ),
        corner_radius: 12,
        border_width: 1,
        focus_ring_width: 2,
    };
    let harmony_mobile = Tokens {
        spacing: SpacingScale {
            xs: 4,
            sm: 12,
            md: 16,
            lg: 24,
        },
        type_scale: TypeScale {
            display: 38,
            headline: 26,
            title: 20,
            body: 16,
            label: 14,
            caption: 12,
            mono: 14,
            line_height_pct: 140,
        },
        physics: spring_table(
            [(850, 460), (890, 320), (930, 210)],
            [(1000, 560), (1000, 380), (1000, 260)],
        ),
        corner_radius: 18,
        focus_ring_width: 3,
        ..harmony_pc
    };
    let web = Tokens {
        colors: Colors {
            background: [248, 249, 250, 255],
            surface: [255, 255, 255, 255],
            elevated: [255, 255, 255, 255],
            text: [17, 24, 39, 255],
            text_muted: [107, 114, 128, 255],
            accent: [79, 70, 229, 255],
            on_accent: [255, 255, 255, 255],
            danger: [220, 38, 38, 255],
            border: [229, 231, 235, 255],
            focus_ring: [79, 70, 229, 255],
        },
        spacing: SpacingScale {
            xs: 4,
            sm: 8,
            md: 16,
            lg: 32,
        },
        type_scale: TypeScale {
            display: 32,
            headline: 24,
            title: 20,
            body: 16,
            label: 14,
            caption: 12,
            mono: 13,
            line_height_pct: 155,
        },
        motion: Motion {
            standard_ms: 150,
            emphasized_ms: 250,
        },
        physics: MotionPhysicsTable::web(),
        corner_radius: 8,
        border_width: 1,
        focus_ring_width: 2,
    };

    let radii = |sm, md, lg| CornerRadii {
        sm,
        md,
        lg,
        pill: 999.0,
    };

    vec![
        make_spec(
            "default",
            &["dlp-default"],
            def,
            derive_dark(
                def,
                [18, 18, 20, 255],
                [24, 24, 27, 255],
                [39, 39, 42, 255],
                [63, 63, 70, 255],
            ),
            radii(4.0, 8.0, 12.0),
            FocusKind::Ring,
            2,
            CTRL_CLAMP,
            false,
            false,
        ),
        make_spec(
            "cjk",
            &["dlp-cjk"],
            cjk,
            derive_dark(
                cjk,
                [18, 18, 20, 255],
                [24, 24, 27, 255],
                [39, 39, 42, 255],
                [63, 63, 70, 255],
            ),
            radii(5.0, 10.0, 14.0),
            FocusKind::Ring,
            2,
            CTRL_CLAMP,
            false,
            false,
        ),
        make_spec(
            "android-m3-expressive",
            &["dlp-android-m3e"],
            m3,
            derive_dark(
                m3,
                [20, 18, 24, 255],
                [29, 27, 32, 255],
                [43, 41, 48, 255],
                [147, 143, 153, 255],
            ),
            radii(8.0, 20.0, 28.0),
            FocusKind::DoubleRing,
            2,
            ANDROID_ANATOMY,
            false,
            true,
        ),
        make_spec(
            "high-contrast",
            &["dlp-high-contrast"],
            hc,
            hc,
            radii(3.0, 4.0, 8.0),
            FocusKind::Ring,
            3,
            HIGH_CONTRAST_ANATOMY,
            true,
            true,
        ),
        make_spec(
            "apple-hig-macos",
            &["dlp-apple-hig"],
            apple_mac,
            derive_dark(
                apple_mac,
                [28, 28, 30, 255],
                [44, 44, 46, 255],
                [58, 58, 60, 255],
                [72, 72, 74, 255],
            ),
            radii(5.0, 10.0, 14.0),
            FocusKind::Glow,
            1,
            APPLE_ANATOMY,
            false,
            false,
        ),
        make_spec(
            "apple-hig-ios",
            &["dlp-apple-hig-ios"],
            apple_ios,
            derive_dark(
                apple_ios,
                [0, 0, 0, 255],
                [28, 28, 30, 255],
                [44, 44, 46, 255],
                [56, 56, 58, 255],
            ),
            radii(8.0, 14.0, 22.0),
            FocusKind::Glow,
            2,
            APPLE_ANATOMY,
            false,
            false,
        ),
        make_spec(
            "windows-fluent2",
            &["dlp-windows-fluent2"],
            fluent,
            derive_dark(
                fluent,
                [32, 32, 32, 255],
                [43, 43, 43, 255],
                [54, 54, 54, 255],
                [70, 70, 70, 255],
            ),
            radii(2.0, 4.0, 8.0),
            FocusKind::DoubleRing,
            1,
            FLUENT_ANATOMY,
            false,
            false,
        ),
        make_spec(
            "gnome-adwaita",
            &["dlp-gnome-adwaita"],
            gnome,
            derive_dark(
                gnome,
                [36, 36, 36, 255],
                [48, 48, 48, 255],
                [58, 58, 58, 255],
                [75, 75, 75, 255],
            ),
            radii(6.0, 6.0, 12.0),
            FocusKind::Ring,
            1,
            CTRL_CLAMP,
            false,
            false,
        ),
        make_spec(
            "harmonyos-pc",
            &["dlp-harmonyos-pc"],
            harmony_pc,
            derive_dark(
                harmony_pc,
                [24, 25, 28, 255],
                [35, 37, 41, 255],
                [46, 49, 54, 255],
                [68, 71, 78, 255],
            ),
            radii(6.0, 12.0, 20.0),
            FocusKind::Ring,
            3,
            CTRL_CLAMP,
            false,
            false,
        ),
        make_spec(
            "harmonyos-mobile",
            &["dlp-harmonyos-mobile"],
            harmony_mobile,
            derive_dark(
                harmony_mobile,
                [0, 0, 0, 255],
                [24, 25, 28, 255],
                [36, 38, 42, 255],
                [64, 66, 72, 255],
            ),
            radii(10.0, 18.0, 24.0),
            FocusKind::Ring,
            2,
            CTRL_CLAMP,
            false,
            false,
        ),
        make_spec(
            "web-adaptive",
            &["dlp-web-adaptive"],
            web,
            derive_dark(
                web,
                [15, 23, 42, 255],
                [30, 41, 59, 255],
                [51, 65, 85, 255],
                [71, 85, 105, 255],
            ),
            radii(4.0, 8.0, 12.0),
            FocusKind::Ring,
            2,
            CTRL_CLAMP,
            false,
            false,
        ),
    ]
}

/// 全部 11 套内置 [`PackSpec`] 静态表(启用 `std` 时通过 `OnceLock` 缓存)。
#[cfg(feature = "std")]
#[must_use]
pub fn builtin_specs() -> &'static [PackSpec] {
    static SPECS: OnceLock<Vec<PackSpec>> = OnceLock::new();
    SPECS.get_or_init(build_builtin_specs)
}

/// 全部 11 套内置 [`PackSpec`] 表(`no_std` 模式按需构造,无静态缓存)。
#[cfg(not(feature = "std"))]
#[must_use]
pub fn builtin_specs() -> Vec<PackSpec> {
    build_builtin_specs()
}

/// 按规范 ID 或历史别名查找内置 [`PackSpec`](`std` / `no_std` 通用,按值克隆)。
pub(crate) fn find_builtin_spec_owned(id: &str) -> Option<PackSpec> {
    #[cfg(feature = "std")]
    {
        pack_spec(id).cloned()
    }
    #[cfg(not(feature = "std"))]
    {
        builtin_specs()
            .into_iter()
            .find(|s| s.id == id || s.aliases.iter().any(|a| a == id))
    }
}

/// 按规范 ID 或历史别名查找内置包的解剖与焦点样式(`std` / `no_std` 通用)。
pub(crate) fn find_builtin_anatomy(id: &str) -> Option<(Anatomy, FocusKind)> {
    #[cfg(feature = "std")]
    {
        pack_spec(id).map(|s| (s.anatomy, s.focus_style.kind))
    }
    #[cfg(not(feature = "std"))]
    {
        builtin_specs()
            .into_iter()
            .find(|s| s.id == id || s.aliases.iter().any(|a| a == id))
            .map(|s| (s.anatomy, s.focus_style.kind))
    }
}

/// 独立嵌入式 HMI 深色高对比皮肤包构造器(不改动 11 套内置表长度)。
///
/// 面向低功耗 TFT/OLED 仪表、旋钮与 D-pad 交互:
/// - 正文对比度满足 APCA `|Lc| >= 75`;
/// - 1px 清晰边框与高可见琥珀色焦点环;
/// - 零空间动效(`standard_ms = emphasized_ms = 0`);
/// - 适配 48–56dp 触控/旋钮人体工学节奏。
#[must_use]
pub fn embedded_hmi_pack() -> PackSpec {
    let tokens = Tokens {
        colors: Colors {
            background: [10, 12, 16, 255],
            surface: [20, 24, 32, 255],
            elevated: [32, 38, 50, 255],
            text: [244, 247, 252, 255],
            text_muted: [188, 198, 214, 255],
            accent: [56, 189, 248, 255],
            on_accent: [8, 12, 18, 255],
            danger: [248, 113, 113, 255],
            border: [92, 108, 130, 255],
            focus_ring: [250, 204, 21, 255],
        },
        spacing: SpacingScale {
            xs: 4,
            sm: 8,
            md: 12,
            lg: 20,
        },
        type_scale: TypeScale {
            display: 32,
            headline: 24,
            title: 20,
            body: 14,
            label: 13,
            caption: 12,
            mono: 13,
            line_height_pct: 140,
        },
        motion: Motion {
            standard_ms: 0,
            emphasized_ms: 0,
        },
        physics: MotionPhysicsTable::web(),
        corner_radius: 4,
        border_width: 1,
        focus_ring_width: 2,
    };
    let dark_ext = ExtendedColors::dark_default();
    let radii = CornerRadii {
        sm: 2.0,
        md: 4.0,
        lg: 6.0,
        pill: 999.0,
    };
    let focus_style = FocusStyle {
        kind: FocusKind::Ring,
        width: tokens.focus_ring_width,
        offset: 2,
        color: tokens.colors.focus_ring,
    };
    let delegate = DefaultStyleDelegate {
        radii,
        focus_kind: FocusKind::Ring,
        focus_width: f32::from(focus_style.width),
        focus_offset: 2.0,
    };
    PackSpec {
        id: String::from("embedded-hmi"),
        aliases: vec![String::from("dlp-embedded-hmi")],
        light: tokens,
        dark: tokens,
        light_ext: dark_ext,
        dark_ext,
        radii,
        shadows: ShadowScale::standard(dark_ext.shadow),
        focus_style,
        anatomy: CTRL_CLAMP,
        idiom_pack: String::from("embedded-hmi"),
        force_focus_ring: true,
        secondary_elevated: true,
        delegate,
    }
}

/// 按规范 ID 或历史别名查内置 [`PackSpec`]。
#[cfg(feature = "std")]
#[must_use]
pub fn pack_spec(id: &str) -> Option<&'static PackSpec> {
    builtin_specs()
        .iter()
        .find(|s| s.id == id || s.aliases.iter().any(|a| a == id))
}

/// 按 id 查内置皮肤包(支持规范 ID 与 `dlp-*` 别名;未知 id 返回 `None`)。
#[cfg(feature = "std")]
#[must_use]
pub fn pack(id: &str) -> Option<&'static dyn DesignLanguagePack> {
    pack_spec(id).map(|s| s as &dyn DesignLanguagePack)
}

/// 辅助宏:生成薄包装 ZST,全部逻辑单一收口到 [`PackSpec`]。
#[cfg(feature = "std")]
macro_rules! define_builtin_pack {
    ($(#[$doc:meta])* $name:ident, $canonical:literal) => {
        $(#[$doc])*
        #[derive(Copy, Clone, Debug, Default)]
        pub struct $name;

        impl $name {
            /// 对应的静态 [`PackSpec`]。
            #[must_use]
            pub fn spec(&self) -> &'static PackSpec {
                // Builtin canonical IDs are statically registered in `builtin_specs()`.
                builtin_specs()
                    .iter()
                    .find(|s| s.id == $canonical)
                    .unwrap_or_else(|| &builtin_specs()[0])
            }

            /// 浅色令牌。
            #[must_use]
            pub fn tokens(&self) -> Tokens {
                self.spec().tokens()
            }

            /// 原语槽位指令。
            #[must_use]
            pub fn directive(
                &self,
                kind: PrimitiveKind,
                state: VisualState,
                intent: Option<TriggerIntent>,
            ) -> SlotDirective {
                self.spec().directive_for(kind, state, intent)
            }

            /// 角色材质。
            #[must_use]
            pub fn material(&self, role: SurfaceRole, tier: MaterialTier) -> MaterialSpec {
                StylePackage::material(self.spec(), role, tier)
            }

            /// 按降级档位解析表面颜色。
            #[must_use]
            pub fn material_color(&self, role: SurfaceRole, tier: MaterialTier) -> [u8; 4] {
                self.spec().material_color(role, tier)
            }

            /// 焦点外观。
            #[must_use]
            pub fn focus_style(&self) -> FocusStyle {
                self.spec().focus_style
            }

            /// 平台解剖。
            #[must_use]
            pub fn anatomy(&self) -> Anatomy {
                self.spec().anatomy
            }
        }

        impl DesignLanguagePack for $name {
            fn id(&self) -> String {
                self.spec().id()
            }

            fn resolve_tokens(&self, env: &AdaptiveEnvironment) -> ResolvedTokenSet {
                self.spec().resolve_tokens(env)
            }

            fn resolve_material(
                &self,
                role: SurfaceRole,
                env: &AdaptiveEnvironment,
            ) -> ResolvedMaterial {
                self.spec().resolve_material(role, env)
            }

            fn motion_table(&self, env: &AdaptiveEnvironment) -> MotionPhysicsTable {
                self.spec().motion_table(env)
            }

            fn idioms(&self) -> PlatformIdioms {
                self.spec().idioms()
            }
        }

        impl StylePackage for $name {
            fn tokens_for(&self, scheme: ColorScheme) -> Tokens {
                self.spec().tokens_for(scheme)
            }

            fn extended_colors(&self, scheme: ColorScheme) -> ExtendedColors {
                self.spec().extended_colors(scheme)
            }

            fn radii(&self) -> CornerRadii {
                self.spec().radii()
            }

            fn shadows(&self) -> ShadowScale {
                self.spec().shadows()
            }

            fn focus_style(&self) -> FocusStyle {
                self.spec().focus_style()
            }

            fn anatomy(&self) -> Anatomy {
                self.spec().anatomy()
            }

            fn directive(
                &self,
                kind: PrimitiveKind,
                state: VisualState,
                intent: Option<TriggerIntent>,
            ) -> SlotDirective {
                StylePackage::directive(self.spec(), kind, state, intent)
            }

            fn material(&self, role: SurfaceRole, tier: MaterialTier) -> MaterialSpec {
                StylePackage::material(self.spec(), role, tier)
            }

            fn delegate(&self) -> &dyn PartStyleDelegate {
                self.spec().delegate()
            }

            fn pack_spec(&self) -> Option<&PackSpec> {
                Some(self.spec())
            }
        }
    };
}

#[cfg(feature = "std")]
define_builtin_pack!(
    /// 中性浅色皮肤(默认;`default`, 别名 `dlp-default`)。
    DefaultPack,
    "default"
);
#[cfg(feature = "std")]
define_builtin_pack!(
    /// 东亚排版皮肤(`cjk`, 别名 `dlp-cjk`)。
    CjkPack,
    "cjk"
);
#[cfg(feature = "std")]
define_builtin_pack!(
    /// Android Material 3 Expressive 皮肤(`android-m3-expressive`, 别名 `dlp-android-m3e`)。
    M3ExpressivePack,
    "android-m3-expressive"
);
#[cfg(feature = "std")]
define_builtin_pack!(
    /// 高对比皮肤(`high-contrast`, 别名 `dlp-high-contrast`)。
    HighContrastPack,
    "high-contrast"
);
#[cfg(feature = "std")]
define_builtin_pack!(
    /// Apple HIG macOS 皮肤(`apple-hig-macos`, 别名 `dlp-apple-hig`)。
    AppleHigPack,
    "apple-hig-macos"
);
#[cfg(feature = "std")]
define_builtin_pack!(
    /// Apple HIG iOS 皮肤(`apple-hig-ios`, 别名 `dlp-apple-hig-ios`)。
    AppleHigIosPack,
    "apple-hig-ios"
);
#[cfg(feature = "std")]
define_builtin_pack!(
    /// Windows Fluent 2 皮肤(`windows-fluent2`, 别名 `dlp-windows-fluent2`)。
    WindowsFluent2Pack,
    "windows-fluent2"
);
#[cfg(feature = "std")]
define_builtin_pack!(
    /// GNOME Libadwaita 皮肤(`gnome-adwaita`, 别名 `dlp-gnome-adwaita`)。
    GnomeAdwaitaPack,
    "gnome-adwaita"
);
#[cfg(feature = "std")]
define_builtin_pack!(
    /// HarmonyOS PC 皮肤(`harmonyos-pc`, 别名 `dlp-harmonyos-pc`)。
    HarmonyPcPack,
    "harmonyos-pc"
);
#[cfg(feature = "std")]
define_builtin_pack!(
    /// HarmonyOS 移动皮肤(`harmonyos-mobile`, 别名 `dlp-harmonyos-mobile`)。
    HarmonyMobilePack,
    "harmonyos-mobile"
);
#[cfg(feature = "std")]
define_builtin_pack!(
    /// Web Adaptive 皮肤(`web-adaptive`, 别名 `dlp-web-adaptive`)。
    WebAdaptivePack,
    "web-adaptive"
);

/// 两色对比度(1.0..=21.0;委托内核唯一实现)。
#[must_use]
pub fn contrast_ratio(a: [u8; 4], b: [u8; 4]) -> f32 {
    forma_kernel::contrast_ratio(a, b)
}

/// 禁用态颜色压暗(75%)。
fn dim(color: [u8; 4]) -> [u8; 4] {
    [
        (u16::from(color[0]) * 3 / 4) as u8,
        (u16::from(color[1]) * 3 / 4) as u8,
        (u16::from(color[2]) * 3 / 4) as u8,
        color[3],
    ]
}

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used, clippy::expect_used)]

    use super::*;

    #[test]
    fn default_pack_keeps_business_text_on_surface() {
        let p = DefaultPack;
        let d = p.directive(
            PrimitiveKind::Surface(SurfaceRole::Elevated),
            VisualState::Rest,
            None,
        );
        assert_eq!(d.foreground, p.tokens().colors.text);
        assert_eq!(d.fill, p.tokens().colors.surface);
    }

    #[test]
    fn destructive_intent_uses_danger_fill() {
        let p = DefaultPack;
        let d = p.directive(
            PrimitiveKind::ActionTrigger,
            VisualState::Rest,
            Some(TriggerIntent::Destructive),
        );
        assert_eq!(d.fill, p.tokens().colors.danger);
    }

    #[test]
    fn disabled_dim_is_three_quarters() {
        let p = DefaultPack;
        let rest = p.directive(
            PrimitiveKind::ActionTrigger,
            VisualState::Rest,
            Some(TriggerIntent::Primary),
        );
        let disabled = p.directive(
            PrimitiveKind::ActionTrigger,
            VisualState::Disabled,
            Some(TriggerIntent::Primary),
        );
        assert!(disabled.fill[0] < rest.fill[0] || disabled.fill[2] < rest.fill[2]);
        assert_eq!(disabled.fill[3], 255);
    }

    #[test]
    fn cjk_pack_scales_type_and_spacing() {
        let d = DefaultPack.tokens();
        let c = CjkPack.tokens();
        assert!(c.type_scale.body > d.type_scale.body);
        assert!(c.type_scale.line_height_pct > d.type_scale.line_height_pct);
        assert!(c.spacing.md > d.spacing.md);
        assert_eq!(CjkPack.id(), "cjk");
        assert!(pack("dlp-cjk").is_some());
    }

    #[test]
    fn material_tier_is_carried_through_resolution() {
        let spec = DefaultPack.material(SurfaceRole::Elevated, MaterialTier::Solid);
        assert_eq!(spec.tier, MaterialTier::Solid);
        assert_eq!(spec.color, DefaultPack.tokens().colors.elevated);
    }

    #[test]
    fn all_canonical_and_legacy_ids_resolve() {
        for id in [
            "default",
            "dlp-default",
            "cjk",
            "dlp-cjk",
            "high-contrast",
            "dlp-high-contrast",
            "apple-hig-macos",
            "dlp-apple-hig",
            "apple-hig-ios",
            "windows-fluent2",
            "dlp-windows-fluent2",
            "android-m3-expressive",
            "dlp-android-m3e",
            "gnome-adwaita",
            "dlp-gnome-adwaita",
            "harmonyos-pc",
            "dlp-harmonyos-pc",
            "harmonyos-mobile",
            "dlp-harmonyos-mobile",
            "web-adaptive",
            "dlp-web-adaptive",
        ] {
            assert!(pack(id).is_some(), "pack `{id}` must resolve");
        }
        assert!(pack("dlp-unknown").is_none());
        assert!(pack("unknown-pack").is_none());
    }

    #[test]
    fn embedded_hmi_pack_meets_contrast_and_reduced_motion() {
        assert_eq!(
            builtin_specs().len(),
            11,
            "builtin_specs length must remain 11"
        );
        let hmi = embedded_hmi_pack();
        assert_eq!(hmi.id, "embedded-hmi");
        assert_eq!(hmi.light.motion.standard_ms, 0);
        assert_eq!(hmi.light.motion.emphasized_ms, 0);
        assert_eq!(hmi.light.border_width, 1);
        let lc_bg = crate::style::apca_lc(hmi.dark.colors.text, hmi.dark.colors.background).abs();
        let lc_surf = crate::style::apca_lc(hmi.dark.colors.text, hmi.dark.colors.surface).abs();
        let lc_elev = crate::style::apca_lc(hmi.dark.colors.text, hmi.dark.colors.elevated).abs();
        assert!(lc_bg >= crate::style::APCA_BODY_MIN_LC, "lc_bg={lc_bg}");
        assert!(
            lc_surf >= crate::style::APCA_BODY_MIN_LC,
            "lc_surf={lc_surf}"
        );
        assert!(
            lc_elev >= crate::style::APCA_BODY_MIN_LC,
            "lc_elev={lc_elev}"
        );
    }

    #[test]
    fn light_and_dark_schemes_differ_for_standard_packs() {
        let env_light = AdaptiveEnvironment {
            color_scheme: ColorScheme::Light,
            ..AdaptiveEnvironment::default()
        };
        let env_dark = AdaptiveEnvironment {
            color_scheme: ColorScheme::Dark,
            ..AdaptiveEnvironment::default()
        };
        let light = DefaultPack.resolve_tokens(&env_light);
        let dark = DefaultPack.resolve_tokens(&env_dark);
        assert_ne!(
            light.get(forma_kernel::ColorRole::Background),
            dark.get(forma_kernel::ColorRole::Background)
        );
    }
}
