//! 设计语言包(DLP)契约与两套首批皮肤(platform-dlp §3.3 第二支柱)。
//!
//! DLP 把业务写的语义原语解析为视觉指令:配色、间距、圆角、材质与焦点环。
//! 本层只产出**平台无关的视觉指令值**,不接触渲染与几何;因此可被任何后端消费,
//! 也保证 EI-01(业务禁用硬编码色)。

use crate::motion::MotionPhysicsTable;
use crate::primitives::{PrimitiveKind, SurfaceRole, TriggerIntent};

/// 语义色板(RGBA8;色彩空间由 L1 适配器在显示时转换)。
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

/// 字号阶梯(文本引擎消费;行高由文本层按 DLP 的 `line_height` 统一计算)。
#[derive(Copy, Clone, Debug, PartialEq, Eq, Hash)]
pub struct TypeScale {
    /// 正文字号。
    pub body: u16,
    /// 标题字号。
    pub title: u16,
    /// 说明字号。
    pub caption: u16,
    /// 行高倍数(百分比,100 = 1.0 倍)。
    pub line_height_pct: u16,
}

/// 动效物理表(毫秒;曲线由 EI 层在 M2 落地)。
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

impl VisualState {
    /// 从动作相位映射(Idle 的 `hovered` 由调用方补充)。
    #[must_use]
    pub fn from_phase(phase: crate::state::ActionPhase, hovered: bool) -> Self {
        match phase {
            crate::state::ActionPhase::Pressed => Self::Pressed,
            crate::state::ActionPhase::Hovered => Self::Hover,
            crate::state::ActionPhase::Idle if hovered => Self::Hover,
            crate::state::ActionPhase::Idle => Self::Rest,
        }
    }
}

/// 焦点指示器的绘制方式(§3.3 第 5 维)。
#[derive(Copy, Clone, Debug, Eq, PartialEq, Hash)]
pub enum FocusKind {
    /// 单描边环。
    Ring,
    /// 双描边环(Fluent 风格:内描边 + 外描边)。
    DoubleRing,
    /// 强调色外晕(Apple 风格)。
    Glow,
    /// 虚线框(高对比/复古风格)。
    Dashed,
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
    pub tier: crate::primitives::MaterialTier,
    /// 表面颜色(模糊/透明度由 L1 适配器按档位处理)。
    pub color: [u8; 4],
}

/// 设计语言包契约(§3.3;五个可替换维度中的"皮肤"维度)。
pub trait DesignLanguagePack {
    /// 包标识(如 `dlp-default` / `dlp-cjk`)。
    fn id(&self) -> &'static str;
    /// 解析 Token 集。
    fn tokens(&self) -> Tokens;
    /// 解析原语槽位指令;`intent` 仅对可触发原语有意义。
    fn directive(
        &self,
        kind: PrimitiveKind,
        state: VisualState,
        intent: Option<TriggerIntent>,
    ) -> SlotDirective;
    /// 解析角色材质;`tier` 已由环境(EI-04)降级后传入。
    fn material(&self, role: SurfaceRole, tier: crate::primitives::MaterialTier) -> MaterialSpec;

    /// 解析焦点外观(默认:单描边环,取 Token 的环宽与环色)。
    fn focus_style(&self) -> FocusStyle {
        let t = self.tokens();
        FocusStyle {
            kind: FocusKind::Ring,
            width: t.focus_ring_width,
            offset: 2,
            color: t.colors.focus_ring,
        }
    }

    /// 解剖与文化规则(默认:主按钮在尾侧、Ctrl、硬夹紧滚动)。
    fn anatomy(&self) -> Anatomy {
        Anatomy {
            button_order: ButtonOrder::PrimaryTrailing,
            primary_modifier: PrimaryModifier::Ctrl,
            scroll_physics: ScrollPhysics::Clamp,
        }
    }

    /// 按降级档位解析表面颜色(§3.3 四级强制降级):
    /// `Full/Balanced` 用材质色,`Solid` 退纯色,`HighContrast` 落到系统高对比
    /// 调色板(`HighContrastPack` 的令牌;作废留痕见 E-M8 详设 §1.3:原「浮层白、
    /// 其余黑」的黑白二值规则与令牌表并存,会让同一个「高对比」在不同调用点
    /// 得到不同颜色)。
    fn material_color(&self, role: SurfaceRole, tier: crate::primitives::MaterialTier) -> [u8; 4] {
        match tier {
            crate::primitives::MaterialTier::Full | crate::primitives::MaterialTier::Balanced => {
                self.material(role, tier).color
            }
            crate::primitives::MaterialTier::Solid => {
                let t = self.tokens();
                match role {
                    SurfaceRole::Canvas => t.colors.background,
                    _ => t.colors.surface,
                }
            }
            crate::primitives::MaterialTier::HighContrast => {
                let hc = HighContrastPack.tokens();
                match role {
                    SurfaceRole::Canvas => hc.colors.background,
                    SurfaceRole::Elevated => hc.colors.elevated,
                    SurfaceRole::Chrome | SurfaceRole::Transient | SurfaceRole::Scrim => {
                        hc.colors.surface
                    }
                }
            }
        }
    }
}

/// 中性浅色皮肤(默认)。
#[derive(Copy, Clone, Debug, Default)]
pub struct DefaultPack;

impl DefaultPack {
    const TOKENS: Tokens = Tokens {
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
        spacing: SpacingScale {
            xs: 4,
            sm: 8,
            md: 12,
            lg: 24,
        },
        type_scale: TypeScale {
            body: 14,
            title: 20,
            caption: 12,
            line_height_pct: 140,
        },
        motion: Motion {
            standard_ms: 160,
            emphasized_ms: 240,
        },
        physics: MotionPhysicsTable::liquid_glass(),
        corner_radius: 8,
        border_width: 1,
        focus_ring_width: 2,
    };
}

impl DesignLanguagePack for DefaultPack {
    fn id(&self) -> &'static str {
        "dlp-default"
    }

    fn tokens(&self) -> Tokens {
        Self::TOKENS
    }

    fn directive(
        &self,
        kind: PrimitiveKind,
        state: VisualState,
        intent: Option<TriggerIntent>,
    ) -> SlotDirective {
        let t = Self::TOKENS;
        let c = t.colors;
        let pad = t.spacing.md;
        let radius = t.corner_radius;
        let disabled = state == VisualState::Disabled;
        let (fill, foreground) = match kind {
            PrimitiveKind::Surface(SurfaceRole::Canvas) => (c.background, c.text),
            PrimitiveKind::Surface(_) => (c.surface, c.text),
            PrimitiveKind::ActionTrigger => match intent {
                Some(TriggerIntent::Destructive) if !disabled => (c.danger, c.on_accent),
                Some(TriggerIntent::Primary) if !disabled => (c.accent, c.on_accent),
                _ => (c.surface, c.text),
            },
            _ => (c.surface, c.text),
        };
        let fill = if disabled { dim(fill) } else { fill };
        let border = if state == VisualState::Hover && kind.is_interactive() {
            c.focus_ring
        } else {
            c.border
        };
        SlotDirective {
            fill,
            foreground,
            border,
            radius,
            padding: pad,
            focus_ring: false,
        }
    }

    fn material(&self, role: SurfaceRole, tier: crate::primitives::MaterialTier) -> MaterialSpec {
        let color = match role {
            SurfaceRole::Canvas => self.tokens().colors.background,
            SurfaceRole::Chrome | SurfaceRole::Elevated => self.tokens().colors.elevated,
            SurfaceRole::Transient | SurfaceRole::Scrim => self.tokens().colors.surface,
        };
        MaterialSpec { tier, color }
    }
}

/// 东亚排版皮肤:更大字号与行高、更宽松的间距(平台 DLP 维度示范)。
#[derive(Copy, Clone, Debug, Default)]
pub struct CjkPack;

impl CjkPack {
    const TOKENS: Tokens = Tokens {
        colors: DefaultPack::TOKENS.colors,
        spacing: SpacingScale {
            xs: 4,
            sm: 10,
            md: 14,
            lg: 28,
        },
        type_scale: TypeScale {
            body: 15,
            title: 22,
            caption: 13,
            line_height_pct: 160,
        },
        motion: Motion {
            standard_ms: 180,
            emphasized_ms: 260,
        },
        physics: MotionPhysicsTable::liquid_glass(),
        corner_radius: 10,
        border_width: 1,
        focus_ring_width: 2,
    };
}

impl DesignLanguagePack for CjkPack {
    fn id(&self) -> &'static str {
        "dlp-cjk"
    }

    fn tokens(&self) -> Tokens {
        Self::TOKENS
    }

    fn directive(
        &self,
        kind: PrimitiveKind,
        state: VisualState,
        intent: Option<TriggerIntent>,
    ) -> SlotDirective {
        // 复用默认解析后套用 CJK Token 的尺寸面。
        let base = DefaultPack.directive(kind, state, intent);
        let t = Self::TOKENS;
        SlotDirective {
            radius: t.corner_radius,
            padding: t.spacing.md,
            ..base
        }
    }

    fn material(&self, role: SurfaceRole, tier: crate::primitives::MaterialTier) -> MaterialSpec {
        DefaultPack.material(role, tier)
    }
}

/// Android Material 3 Expressive 皮肤(§3.3 官方五包之一的最小面):
/// 紫调主色、20dp 胶囊圆角、双描边焦点、EdgeGlow 滚动。
#[derive(Copy, Clone, Debug, Default)]
pub struct M3ExpressivePack;

impl M3ExpressivePack {
    const TOKENS: Tokens = Tokens {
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
            lg: 24,
        },
        type_scale: TypeScale {
            body: 14,
            title: 22,
            caption: 12,
            line_height_pct: 140,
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
}

impl DesignLanguagePack for M3ExpressivePack {
    fn id(&self) -> &'static str {
        "dlp-android-m3e"
    }

    fn tokens(&self) -> Tokens {
        Self::TOKENS
    }

    fn directive(
        &self,
        kind: PrimitiveKind,
        state: VisualState,
        intent: Option<TriggerIntent>,
    ) -> SlotDirective {
        let t = Self::TOKENS;
        let c = t.colors;
        let disabled = state == VisualState::Disabled;
        let (fill, foreground) = match kind {
            PrimitiveKind::Surface(SurfaceRole::Canvas) => (c.background, c.text),
            PrimitiveKind::Surface(_) => (c.surface, c.text),
            PrimitiveKind::ActionTrigger => match intent {
                Some(TriggerIntent::Destructive) if !disabled => (c.danger, c.on_accent),
                Some(TriggerIntent::Primary) if !disabled => (c.accent, c.on_accent),
                _ => (c.elevated, c.text),
            },
            _ => (c.surface, c.text),
        };
        let fill = if disabled { dim(fill) } else { fill };
        let border = if state == VisualState::Hover && kind.is_interactive() {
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
            focus_ring: false,
        }
    }

    fn material(&self, role: SurfaceRole, tier: crate::primitives::MaterialTier) -> MaterialSpec {
        let color = match role {
            SurfaceRole::Canvas => self.tokens().colors.background,
            SurfaceRole::Chrome | SurfaceRole::Elevated => self.tokens().colors.elevated,
            SurfaceRole::Transient | SurfaceRole::Scrim => self.tokens().colors.surface,
        };
        MaterialSpec { tier, color }
    }

    fn focus_style(&self) -> FocusStyle {
        FocusStyle {
            kind: FocusKind::DoubleRing,
            width: 2,
            offset: 2,
            color: self.tokens().colors.focus_ring,
        }
    }

    fn anatomy(&self) -> Anatomy {
        Anatomy {
            button_order: ButtonOrder::PrimaryTrailing,
            primary_modifier: PrimaryModifier::Ctrl,
            scroll_physics: ScrollPhysics::EdgeGlow,
        }
    }
}

/// 高对比皮肤(轴 4:Forced Colors/高对比模式):黑底白字、黄强调、4dp 实线焦点。
#[derive(Copy, Clone, Debug, Default)]
pub struct HighContrastPack;

impl HighContrastPack {
    const TOKENS: Tokens = Tokens {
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
            body: 16,
            title: 24,
            caption: 14,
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
    };
}

impl DesignLanguagePack for HighContrastPack {
    fn id(&self) -> &'static str {
        "dlp-high-contrast"
    }

    fn tokens(&self) -> Tokens {
        Self::TOKENS
    }

    fn directive(
        &self,
        kind: PrimitiveKind,
        state: VisualState,
        intent: Option<TriggerIntent>,
    ) -> SlotDirective {
        let t = Self::TOKENS;
        let c = t.colors;
        let disabled = state == VisualState::Disabled;
        let (fill, foreground) = match kind {
            PrimitiveKind::Surface(_) => (c.background, c.text),
            PrimitiveKind::ActionTrigger => match intent {
                Some(TriggerIntent::Destructive) if !disabled => (c.danger, c.on_accent),
                Some(TriggerIntent::Primary) if !disabled => (c.accent, c.on_accent),
                _ => (c.elevated, c.text),
            },
            _ => (c.surface, c.text),
        };
        let fill = if disabled { dim(fill) } else { fill };
        SlotDirective {
            fill,
            foreground,
            border: c.border,
            radius: t.corner_radius,
            padding: t.spacing.md,
            focus_ring: true,
        }
    }

    fn material(&self, role: SurfaceRole, tier: crate::primitives::MaterialTier) -> MaterialSpec {
        MaterialSpec {
            tier,
            color: self.material_color(role, tier),
        }
    }

    fn focus_style(&self) -> FocusStyle {
        FocusStyle {
            kind: FocusKind::Ring,
            width: 4,
            offset: 3,
            color: self.tokens().colors.focus_ring,
        }
    }

    fn anatomy(&self) -> Anatomy {
        Anatomy {
            button_order: ButtonOrder::PrimaryLeading,
            primary_modifier: PrimaryModifier::Ctrl,
            scroll_physics: ScrollPhysics::Clamp,
        }
    }
}

/// 中性浅色槽位指令共享解析(E2 平台包共用;与 DefaultPack 同构语义)。
fn neutral_directive(
    t: Tokens,
    kind: PrimitiveKind,
    state: VisualState,
    intent: Option<TriggerIntent>,
) -> SlotDirective {
    let c = t.colors;
    let disabled = state == VisualState::Disabled;
    let (fill, foreground) = match kind {
        PrimitiveKind::Surface(SurfaceRole::Canvas) => (c.background, c.text),
        PrimitiveKind::Surface(_) => (c.surface, c.text),
        PrimitiveKind::ActionTrigger => match intent {
            Some(TriggerIntent::Destructive) if !disabled => (c.danger, c.on_accent),
            Some(TriggerIntent::Primary) if !disabled => (c.accent, c.on_accent),
            _ => (c.surface, c.text),
        },
        _ => (c.surface, c.text),
    };
    let fill = if disabled { dim(fill) } else { fill };
    let border = if state == VisualState::Hover && kind.is_interactive() {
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
        focus_ring: false,
    }
}

/// 中性材质共享解析(E2 平台包共用):角色取面,档位原样透传,降级走
/// trait 默认的四级强制规则。
fn neutral_material(
    t: Tokens,
    role: SurfaceRole,
    tier: crate::primitives::MaterialTier,
) -> MaterialSpec {
    let color = match role {
        SurfaceRole::Canvas => t.colors.background,
        SurfaceRole::Chrome | SurfaceRole::Elevated => t.colors.elevated,
        SurfaceRole::Transient | SurfaceRole::Scrim => t.colors.surface,
    };
    MaterialSpec { tier, color }
}

/// Apple HIG 皮肤(macOS/iOS;验收计划 §7 E2 官方八包之一,§5 macOS 行):
/// systemBlue 强调、12dp 圆角、苹果弹簧(Liquid Glass 预设)、Glow 焦点外晕。
#[derive(Copy, Clone, Debug, Default)]
pub struct AppleHigPack;

impl AppleHigPack {
    const TOKENS: Tokens = Tokens {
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
            lg: 24,
        },
        type_scale: TypeScale {
            body: 15,
            title: 22,
            caption: 12,
            line_height_pct: 140,
        },
        motion: Motion {
            standard_ms: 150,
            emphasized_ms: 220,
        },
        physics: MotionPhysicsTable::liquid_glass(),
        corner_radius: 12,
        border_width: 1,
        focus_ring_width: 2,
    };
}

impl DesignLanguagePack for AppleHigPack {
    fn id(&self) -> &'static str {
        "dlp-apple-hig"
    }

    fn tokens(&self) -> Tokens {
        Self::TOKENS
    }

    fn directive(
        &self,
        kind: PrimitiveKind,
        state: VisualState,
        intent: Option<TriggerIntent>,
    ) -> SlotDirective {
        neutral_directive(Self::TOKENS, kind, state, intent)
    }

    fn material(&self, role: SurfaceRole, tier: crate::primitives::MaterialTier) -> MaterialSpec {
        neutral_material(Self::TOKENS, role, tier)
    }

    fn focus_style(&self) -> FocusStyle {
        FocusStyle {
            kind: FocusKind::Glow,
            width: 2,
            offset: 2,
            color: Self::TOKENS.colors.accent,
        }
    }

    fn anatomy(&self) -> Anatomy {
        Anatomy {
            button_order: ButtonOrder::PrimaryTrailing,
            primary_modifier: PrimaryModifier::Cmd,
            scroll_physics: ScrollPhysics::RubberBand,
        }
    }
}

/// Windows Fluent 2 皮肤(验收计划 §7 E2 官方八包之一,§5 Windows 行):
/// Fluent 蓝、8dp 圆角、克制弹簧(Fluent 预设)、DoubleRing 双描边焦点。
#[derive(Copy, Clone, Debug, Default)]
pub struct WindowsFluent2Pack;

impl WindowsFluent2Pack {
    const TOKENS: Tokens = Tokens {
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
            lg: 24,
        },
        type_scale: TypeScale {
            body: 14,
            title: 20,
            caption: 12,
            line_height_pct: 140,
        },
        motion: Motion {
            standard_ms: 150,
            emphasized_ms: 250,
        },
        physics: MotionPhysicsTable::fluent(),
        corner_radius: 8,
        border_width: 1,
        focus_ring_width: 2,
    };
}

impl DesignLanguagePack for WindowsFluent2Pack {
    fn id(&self) -> &'static str {
        "dlp-windows-fluent2"
    }

    fn tokens(&self) -> Tokens {
        Self::TOKENS
    }

    fn directive(
        &self,
        kind: PrimitiveKind,
        state: VisualState,
        intent: Option<TriggerIntent>,
    ) -> SlotDirective {
        neutral_directive(Self::TOKENS, kind, state, intent)
    }

    fn material(&self, role: SurfaceRole, tier: crate::primitives::MaterialTier) -> MaterialSpec {
        neutral_material(Self::TOKENS, role, tier)
    }

    fn focus_style(&self) -> FocusStyle {
        FocusStyle {
            kind: FocusKind::DoubleRing,
            width: 2,
            offset: 2,
            color: Self::TOKENS.colors.accent,
        }
    }
}

/// GNOME Libadwaita 皮肤(验收计划 §7 E2 官方八包之一,§5 GNOME 行):
/// GNOME 蓝、6dp 圆角、扁平面、近临界弹簧(web 预设)、单描边聚焦框。
#[derive(Copy, Clone, Debug, Default)]
pub struct GnomeAdwaitaPack;

impl GnomeAdwaitaPack {
    const TOKENS: Tokens = Tokens {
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
            xs: 4,
            sm: 8,
            md: 12,
            lg: 24,
        },
        type_scale: TypeScale {
            body: 14,
            title: 20,
            caption: 12,
            line_height_pct: 140,
        },
        motion: Motion {
            standard_ms: 150,
            emphasized_ms: 220,
        },
        physics: MotionPhysicsTable::web(),
        corner_radius: 6,
        border_width: 1,
        focus_ring_width: 2,
    };
}

impl DesignLanguagePack for GnomeAdwaitaPack {
    fn id(&self) -> &'static str {
        "dlp-gnome-adwaita"
    }

    fn tokens(&self) -> Tokens {
        Self::TOKENS
    }

    fn directive(
        &self,
        kind: PrimitiveKind,
        state: VisualState,
        intent: Option<TriggerIntent>,
    ) -> SlotDirective {
        neutral_directive(Self::TOKENS, kind, state, intent)
    }

    fn material(&self, role: SurfaceRole, tier: crate::primitives::MaterialTier) -> MaterialSpec {
        neutral_material(Self::TOKENS, role, tier)
    }
}

/// HarmonyOS PC 皮肤(验收计划 §7 E2 官方八包之一,§5 鸿蒙 PC 行):
/// 鸿蒙蓝、12dp 圆角、自由多窗桌面密度、近临界弹簧(文档化假设:现成
/// web 预设,§5 未给定鸿蒙弹簧示例,不新造常量)、单描边聚焦框。
#[derive(Copy, Clone, Debug, Default)]
pub struct HarmonyPcPack;

impl HarmonyPcPack {
    const TOKENS: Tokens = Tokens {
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
            md: 12,
            lg: 24,
        },
        type_scale: TypeScale {
            body: 14,
            title: 20,
            caption: 12,
            line_height_pct: 140,
        },
        motion: Motion {
            standard_ms: 180,
            emphasized_ms: 260,
        },
        physics: MotionPhysicsTable::web(),
        corner_radius: 12,
        border_width: 1,
        focus_ring_width: 2,
    };
}

impl DesignLanguagePack for HarmonyPcPack {
    fn id(&self) -> &'static str {
        "dlp-harmonyos-pc"
    }

    fn tokens(&self) -> Tokens {
        Self::TOKENS
    }

    fn directive(
        &self,
        kind: PrimitiveKind,
        state: VisualState,
        intent: Option<TriggerIntent>,
    ) -> SlotDirective {
        neutral_directive(Self::TOKENS, kind, state, intent)
    }

    fn material(&self, role: SurfaceRole, tier: crate::primitives::MaterialTier) -> MaterialSpec {
        neutral_material(Self::TOKENS, role, tier)
    }
}

/// HarmonyOS 移动皮肤(验收计划 §7 E2 官方八包之一,§5 鸿蒙移动行):
/// 与 PC 同族色板,16dp 圆角与 16dp 触控密度(一多断点的移动档)。
#[derive(Copy, Clone, Debug, Default)]
pub struct HarmonyMobilePack;

impl HarmonyMobilePack {
    const TOKENS: Tokens = Tokens {
        colors: HarmonyPcPack::TOKENS.colors,
        spacing: SpacingScale {
            xs: 4,
            sm: 8,
            md: 16,
            lg: 24,
        },
        type_scale: HarmonyPcPack::TOKENS.type_scale,
        motion: HarmonyPcPack::TOKENS.motion,
        physics: MotionPhysicsTable::web(),
        corner_radius: 16,
        border_width: 1,
        focus_ring_width: 2,
    };
}

impl DesignLanguagePack for HarmonyMobilePack {
    fn id(&self) -> &'static str {
        "dlp-harmonyos-mobile"
    }

    fn tokens(&self) -> Tokens {
        Self::TOKENS
    }

    fn directive(
        &self,
        kind: PrimitiveKind,
        state: VisualState,
        intent: Option<TriggerIntent>,
    ) -> SlotDirective {
        neutral_directive(Self::TOKENS, kind, state, intent)
    }

    fn material(&self, role: SurfaceRole, tier: crate::primitives::MaterialTier) -> MaterialSpec {
        neutral_material(Self::TOKENS, role, tier)
    }
}

/// Web Adaptive 皮肤(验收计划 §7 E2 官方八包之一,§5 Web 行):
/// 平台无关的中性靛蓝强调、16px 正文与 150% 行高(浏览器排版基线)、
/// 近临界弹簧(web 预设)、单描边焦点环。
#[derive(Copy, Clone, Debug, Default)]
pub struct WebAdaptivePack;

impl WebAdaptivePack {
    const TOKENS: Tokens = Tokens {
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
            md: 12,
            lg: 24,
        },
        type_scale: TypeScale {
            body: 16,
            title: 20,
            caption: 12,
            line_height_pct: 150,
        },
        motion: Motion {
            standard_ms: 150,
            emphasized_ms: 250,
        },
        physics: MotionPhysicsTable::web(),
        corner_radius: 6,
        border_width: 1,
        focus_ring_width: 2,
    };
}

impl DesignLanguagePack for WebAdaptivePack {
    fn id(&self) -> &'static str {
        "dlp-web-adaptive"
    }

    fn tokens(&self) -> Tokens {
        Self::TOKENS
    }

    fn directive(
        &self,
        kind: PrimitiveKind,
        state: VisualState,
        intent: Option<TriggerIntent>,
    ) -> SlotDirective {
        neutral_directive(Self::TOKENS, kind, state, intent)
    }

    fn material(&self, role: SurfaceRole, tier: crate::primitives::MaterialTier) -> MaterialSpec {
        neutral_material(Self::TOKENS, role, tier)
    }
}

/// 按 id 查内置皮肤包(未知 id 返回 `None`)。
#[must_use]
pub fn pack(id: &str) -> Option<&'static dyn DesignLanguagePack> {
    static DEFAULT: DefaultPack = DefaultPack;
    static CJK: CjkPack = CjkPack;
    static M3: M3ExpressivePack = M3ExpressivePack;
    static HIGH_CONTRAST: HighContrastPack = HighContrastPack;
    static APPLE: AppleHigPack = AppleHigPack;
    static WINDOWS: WindowsFluent2Pack = WindowsFluent2Pack;
    static GNOME: GnomeAdwaitaPack = GnomeAdwaitaPack;
    static HARMONY_PC: HarmonyPcPack = HarmonyPcPack;
    static HARMONY_MOBILE: HarmonyMobilePack = HarmonyMobilePack;
    static WEB: WebAdaptivePack = WebAdaptivePack;
    match id {
        "dlp-default" => Some(&DEFAULT),
        "dlp-cjk" => Some(&CJK),
        "dlp-android-m3e" => Some(&M3),
        "dlp-high-contrast" => Some(&HIGH_CONTRAST),
        // E2 官方八包补齐(验收计划 §7 E2;id 以验收计划为准,规范 §6.2 的
        // `dlp-apple-liquid-glass` 是 DTCG 示例 id,非注册 SSOT)。
        "dlp-apple-hig" => Some(&APPLE),
        "dlp-windows-fluent2" => Some(&WINDOWS),
        "dlp-gnome-adwaita" => Some(&GNOME),
        "dlp-harmonyos-pc" => Some(&HARMONY_PC),
        "dlp-harmonyos-mobile" => Some(&HARMONY_MOBILE),
        "dlp-web-adaptive" => Some(&WEB),
        _ => None,
    }
}

/// 两色对比度(1.0..=21.0;高对比皮肤按 WCAG AA 校验用)。
///
/// 唯一实现在内核 [`forma_kernel::contrast_ratio`],这里只是转发:
/// 审计侧(EI-02 / EI-04)与设计层共用同一份,阈值不会各写一份后漂移。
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
    use crate::primitives::SurfaceRole;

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
        assert_eq!(CjkPack.id(), "dlp-cjk");
    }

    #[test]
    fn material_tier_is_carried_through_resolution() {
        let spec = DefaultPack.material(
            SurfaceRole::Elevated,
            crate::primitives::MaterialTier::Solid,
        );
        assert_eq!(spec.tier, crate::primitives::MaterialTier::Solid);
        assert_eq!(spec.color, DefaultPack.tokens().colors.elevated);
    }

    #[test]
    fn visual_state_maps_from_action_phase() {
        assert_eq!(
            VisualState::from_phase(crate::state::ActionPhase::Pressed, false),
            VisualState::Pressed
        );
        assert_eq!(
            VisualState::from_phase(crate::state::ActionPhase::Idle, true),
            VisualState::Hover
        );
        assert_eq!(
            VisualState::from_phase(crate::state::ActionPhase::Idle, false),
            VisualState::Rest
        );
    }
}
#[cfg(test)]
mod m2_tests {
    #![allow(clippy::unwrap_used, clippy::expect_used)]

    use super::*;
    use crate::primitives::{MaterialTier, SurfaceRole};

    #[test]
    fn pack_lookup_resolves_builtin_ids() {
        assert_eq!(
            pack("dlp-default").map(DesignLanguagePack::id),
            Some("dlp-default")
        );
        assert_eq!(
            pack("dlp-android-m3e").map(DesignLanguagePack::id),
            Some("dlp-android-m3e")
        );
        assert!(pack("dlp-unknown").is_none());
    }

    #[test]
    fn m3_pack_uses_capsule_radius_and_expressive_accent() {
        let t = M3ExpressivePack.tokens();
        assert_eq!(t.corner_radius, 20);
        assert_eq!(t.colors.accent, [103, 80, 164, 255]);
        assert_eq!(M3ExpressivePack.focus_style().kind, FocusKind::DoubleRing);
    }

    #[test]
    fn material_degradation_walks_to_solid_then_high_contrast() {
        let p = DefaultPack;
        let solid = p.material_color(SurfaceRole::Canvas, MaterialTier::Solid);
        assert_eq!(solid, p.tokens().colors.background);
        let hc = p.material_color(SurfaceRole::Canvas, MaterialTier::HighContrast);
        assert_eq!(hc, [0, 0, 0, 255]);
        let hc_elevated = p.material_color(SurfaceRole::Elevated, MaterialTier::HighContrast);
        assert_eq!(hc_elevated, [32, 32, 32, 255]);
        let hc_chrome = p.material_color(SurfaceRole::Chrome, MaterialTier::HighContrast);
        assert_eq!(hc_chrome, [0, 0, 0, 255]);
    }

    #[test]
    fn high_contrast_pack_meets_wcag_aa_for_text() {
        let t = HighContrastPack.tokens();
        assert!(contrast_ratio(t.colors.text, t.colors.background) >= 7.0);
        assert!(contrast_ratio(t.colors.on_accent, t.colors.accent) >= 4.5);
    }

    #[test]
    fn focus_styles_differ_between_packs() {
        assert_eq!(DefaultPack.focus_style().kind, FocusKind::Ring);
        assert_eq!(M3ExpressivePack.focus_style().kind, FocusKind::DoubleRing);
        assert_eq!(HighContrastPack.focus_style().width, 4);
    }

    #[test]
    fn anatomy_declares_platform_idioms() {
        assert_eq!(
            DefaultPack.anatomy().primary_modifier,
            PrimaryModifier::Ctrl
        );
        assert_eq!(
            M3ExpressivePack.anatomy().scroll_physics,
            ScrollPhysics::EdgeGlow
        );
        assert_eq!(
            HighContrastPack.anatomy().button_order,
            ButtonOrder::PrimaryLeading
        );
    }

    #[test]
    fn official_eight_pack_ids_resolve() {
        // 验收计划 §7 E2:8 套官方包 id 全部可解析(既有 default/high-contrast
        // 加六个平台专属包;E2 前六个平台包未注册,本测试先红)。
        const OFFICIAL: [&str; 8] = [
            "dlp-apple-hig",
            "dlp-windows-fluent2",
            "dlp-gnome-adwaita",
            "dlp-web-adaptive",
            "dlp-harmonyos-mobile",
            "dlp-harmonyos-pc",
            "dlp-default",
            "dlp-high-contrast",
        ];
        for id in OFFICIAL {
            assert!(pack(id).is_some(), "官方包未注册:{id}");
        }
        assert!(pack("dlp-unknown").is_none(), "未注册 id 必须返回 None");
    }

    #[test]
    fn apple_hig_pack_declares_apple_idioms() {
        let p = AppleHigPack;
        let a = p.anatomy();
        assert_eq!(a.button_order, ButtonOrder::PrimaryTrailing);
        assert_eq!(a.primary_modifier, PrimaryModifier::Cmd);
        assert_eq!(a.scroll_physics, ScrollPhysics::RubberBand);
        let f = p.focus_style();
        assert_eq!(f.kind, FocusKind::Glow);
        assert_eq!(f.width, 2);
        assert_eq!(p.tokens().physics, MotionPhysicsTable::liquid_glass());
    }

    #[test]
    fn apple_hig_primary_trigger_uses_accent_fill() {
        let d = AppleHigPack.directive(
            PrimitiveKind::ActionTrigger,
            VisualState::Rest,
            Some(TriggerIntent::Primary),
        );
        assert_eq!(d.fill, AppleHigPack.tokens().colors.accent);
        assert_eq!(d.radius, 12);
    }

    #[test]
    fn windows_fluent2_pack_declares_double_ring_and_fluent_springs() {
        let p = WindowsFluent2Pack;
        assert_eq!(p.focus_style().kind, FocusKind::DoubleRing);
        assert_eq!(p.tokens().physics, MotionPhysicsTable::fluent());
        let a = p.anatomy();
        assert_eq!(a.primary_modifier, PrimaryModifier::Ctrl);
        assert_eq!(a.scroll_physics, ScrollPhysics::Clamp);
    }

    #[test]
    fn adwaita_harmony_web_packs_share_restrained_idioms() {
        // GNOME/鸿蒙/Web:默认 Ring 焦点 + Clamp 滚动 + Ctrl(§3.3 第 4/5 维)。
        for p in [
            &GnomeAdwaitaPack as &dyn DesignLanguagePack,
            &HarmonyPcPack,
            &HarmonyMobilePack,
            &WebAdaptivePack,
        ] {
            assert_eq!(p.focus_style().kind, FocusKind::Ring, "{}", p.id());
            let a = p.anatomy();
            assert_eq!(a.scroll_physics, ScrollPhysics::Clamp, "{}", p.id());
            assert_eq!(a.primary_modifier, PrimaryModifier::Ctrl, "{}", p.id());
        }
    }

    #[test]
    fn platform_packs_carry_distinct_brand_accents() {
        // 六包品牌强调色互不相同;鸿蒙 PC 与移动同族(家族一致性是有意为之)。
        let family = [
            AppleHigPack.tokens().colors.accent,
            WindowsFluent2Pack.tokens().colors.accent,
            GnomeAdwaitaPack.tokens().colors.accent,
            WebAdaptivePack.tokens().colors.accent,
            DefaultPack.tokens().colors.accent,
        ];
        for i in 0..family.len() {
            for j in (i + 1)..family.len() {
                assert_ne!(family[i], family[j], "{i} vs {j}");
            }
        }
        assert_eq!(
            HarmonyPcPack.tokens().colors.accent,
            HarmonyMobilePack.tokens().colors.accent
        );
        assert_ne!(
            HarmonyPcPack.tokens().colors.accent,
            DefaultPack.tokens().colors.accent
        );
    }
}
