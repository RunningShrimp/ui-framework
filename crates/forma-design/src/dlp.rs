//! 设计语言包(DLP)契约与两套首批皮肤(platform-dlp §3.3 第二支柱)。
//!
//! DLP 把业务写的语义原语解析为视觉指令:配色、间距、圆角、材质与焦点环。
//! 本层只产出**平台无关的视觉指令值**,不接触渲染与几何;因此可被任何后端消费,
//! 也保证 EI-01(业务禁用硬编码色)。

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
    /// 动效。
    pub motion: Motion,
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
