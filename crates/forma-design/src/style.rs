//! 控件绘制语义原语、不可突破人体工学护栏与子部件样式类型(`SPEC-03-R3.3`–`R3.6`)。
//!
//! 交互控件拆为两层:
//! 1. 无头行为层(`crate::state` 状态机,拥有相位、键盘语义与 AX 状态);
//! 2. 主题渲染层([`crate::Theme`],输出 `SceneItem` 绘制指令、建议尺寸与焦点环)。
//!
//! 本模块保留跨层复用的纯值类型与不可突破人体工学护栏:
//! - `EI-01`: 触控热区下限(`Coarse >= 48dp`, `Fine >= 24px`);
//! - `EI-02`: `ForcedColors`/`HighContrast` 零透明、描边 `>= 2px` 与正文 `|APCA Lc| >= 75`;
//! - `EI-07`: 破坏性动作禁止默认 Enter/Space 提交。

use alloc::vec::Vec;

use forma_kernel::{
    ActionIntent, AdaptiveEnvironment, ColorRole, ContrastMode, Paint, PointerPrecision, Rect,
    ResolvedMaterial, ResolvedTokenSet, SceneItem, Size, Stroke, SurfaceRole,
};

use crate::dlp::{ShadowLevel, VisualState};
use crate::primitives::TriggerIntent;

/// 焦点指示器的绘制方式(§3.3 第 5 维 / SPEC-03-R3.2)。
#[derive(Copy, Clone, Debug, Default, Eq, PartialEq, Hash)]
pub enum FocusKind {
    /// 单描边环。
    #[default]
    Ring,
    /// 双描边环(Fluent 风格:内描边 + 外描边)。
    DoubleRing,
    /// 强调色外晕(Apple 风格)。
    Glow,
    /// 虚线框(高对比/复古风格)。
    Dashed,
}

/// 焦点环渲染规格(SPEC-03-R3.5)。
#[derive(Copy, Clone, Debug, PartialEq)]
pub struct FocusRingSpec {
    /// 绘制方式。
    pub kind: FocusKind,
    /// 环宽(设备像素)。
    pub width: f32,
    /// 与节点边缘的外扩偏移(设备像素)。
    pub offset: f32,
    /// 环颜色(非预乘 RGBA8)。
    pub color: [u8; 4],
}

impl Default for FocusRingSpec {
    fn default() -> Self {
        Self {
            kind: FocusKind::Ring,
            width: 2.0,
            offset: 0.0,
            color: [24, 24, 27, 255],
        }
    }
}

/// 盒阴影规格(SPEC-03-R3.2/R3.5)。
#[derive(Copy, Clone, Debug, PartialEq)]
pub struct BoxShadowSpec {
    /// 阴影颜色(非预乘 RGBA8)。
    pub color: [u8; 4],
    /// 模糊直径(设备像素)。
    pub blur: f32,
    /// 扩散半径(设备像素)。
    pub spread: f32,
    /// 偏移 `(dx, dy)`(设备像素)。
    pub offset: (f32, f32),
}

/// EI-02 正文最小 APCA 对比度阈值(`|Lc| >= 75`)。
pub const APCA_BODY_MIN_LC: f32 = 75.0;

/// APCA-W3 0.0.98G-4g 亮度对比度(`Lc`,范围约 `-108..+106`;正值=深字浅底,负值=浅字深底)。
///
/// 判定正文可读性时取绝对值 `|Lc| >= 75.0`(`SPEC-03-R3.4` / `EI-02`);
/// 实现委托 `forma_kernel::math::apca_lc` 以保持跨层口径一致。
#[must_use]
#[inline]
pub fn apca_lc(text: [u8; 4], bg: [u8; 4]) -> f32 {
    forma_kernel::math::apca_lc(text, bg)
}

/// 控件种类(主题渲染分发输入)。
#[derive(Copy, Clone, Debug, PartialEq)]
pub enum ControlKind {
    /// 按钮(`Primary`/`Secondary`/`Subtle`/`Ghost`/`Destructive`)。
    Button(TriggerIntent),
    /// 复选框(支持三态)。
    Checkbox {
        /// 是否选中。
        checked: bool,
        /// 是否不确定(半选)。
        indeterminate: bool,
    },
    /// 单选按钮。
    Radio {
        /// 是否选中。
        selected: bool,
    },
    /// 二态胶囊开关。
    Switch {
        /// 是否开启。
        checked: bool,
    },
    /// 数值滑杆(`ratio` in `0.0..=1.0`)。
    Slider {
        /// 归一化进度。
        ratio: f32,
    },
    /// 文本输入框。
    TextInput {
        /// 是否聚焦。
        focused: bool,
        /// 是否有值(空值显示占位态)。
        has_value: bool,
    },
    /// 标签页 / 分段项。
    Tab {
        /// 是否当前选中项。
        selected: bool,
    },
    /// 焦点指示环。
    FocusRing {
        /// 绘制方式。
        kind: FocusKind,
    },
}

/// 控件视觉交互态(独立于无头状态机内部字段)。
#[derive(Copy, Clone, Debug, Eq, PartialEq, Hash)]
pub struct ControlVisualState {
    /// 指针交互态。
    pub visual: VisualState,
    /// 是否持有键盘焦点。
    pub focused: bool,
    /// 是否处于校验错误态。
    pub error: bool,
}

impl ControlVisualState {
    /// 静止态便捷构造。
    #[must_use]
    pub const fn rest() -> Self {
        Self {
            visual: VisualState::Rest,
            focused: false,
            error: false,
        }
    }

    /// 禁用态便捷构造。
    #[must_use]
    pub const fn disabled() -> Self {
        Self {
            visual: VisualState::Disabled,
            focused: false,
            error: false,
        }
    }

    /// 聚焦态便捷构造。
    #[must_use]
    pub const fn focused() -> Self {
        Self {
            visual: VisualState::Rest,
            focused: true,
            error: false,
        }
    }
}

/// 复合控件子部件规范标识(`SPEC-V2-03` §4.3)。
#[derive(Copy, Clone, Debug, Eq, PartialEq, Hash, Ord, PartialOrd)]
#[non_exhaustive]
pub enum PartId {
    /// 根容器。
    Root,
    /// 头部区域。
    Header,
    /// 标题文本。
    Title,
    /// 副标题文本。
    Subtitle,
    /// 主体内容区域。
    Body,
    /// 底部区域。
    Footer,
    /// 前置插槽。
    Leading,
    /// 后置插槽。
    Trailing,
    /// 触发按钮/控件。
    Trigger,
    /// 状态指示器(如勾选框、徽标)。
    Indicator,
    /// 关闭按钮。
    CloseButton,
    /// 弹层容器。
    Popup,
    /// 遮罩背景。
    Scrim,
    /// 列表/菜单项。
    Item,
    /// 激活态列表/菜单项。
    ItemActive,
    /// 空状态插槽。
    Empty,
    /// 轨道背景。
    Track,
    /// 缓冲轨道。
    BufferTrack,
    /// 已填充轨道。
    FillTrack,
    /// 滑块拇指。
    Thumb,
    /// 拖拽分隔手柄。
    Handle,
    /// 表格行。
    Row,
    /// 选中态表格行。
    RowSelected,
    /// 表格单元格。
    Cell,
    /// 表头单元格。
    HeaderCell,
    /// 边栏/行号槽。
    Gutter,
    /// 标签栏列表。
    TabList,
    /// 单个标签项。
    Tab,
    /// 标签内容面板。
    TabPanel,
    /// 折叠/展开箭头。
    Chevron,
    /// 搜索输入框。
    SearchInput,
    /// 分隔线。
    Separator,
}

/// 纯数据单部件样式覆盖指令(`SPEC-V2-03` §4.3)。
///
/// 阴影字段暂用 [`ShadowLevel`](`crate::dlp`),因为 `ShadowToken` 尚未在
/// `forma-design` 定义。
#[derive(Copy, Clone, Debug, Default, PartialEq)]
pub struct PartStyle {
    /// 背景填充色角色。
    pub fill: Option<ColorRole>,
    /// 前景/文本色角色。
    pub foreground: Option<ColorRole>,
    /// 描边色角色。
    pub border_role: Option<ColorRole>,
    /// 描边宽度(dp)。
    pub border_width: Option<f32>,
    /// 圆角半径(dp)。
    pub radius: Option<f32>,
    /// 水平内边距(dp)。
    pub padding_x: Option<f32>,
    /// 垂直内边距(dp)。
    pub padding_y: Option<f32>,
    /// 阴影等级(暂以 `dlp::ShadowLevel` 对齐,待 `ShadowToken` 落地)。
    pub shadow: Option<ShadowLevel>,
}

/// 生成矩形环绕描边(用于 `Ring`/`DoubleRing`/`Glow` 焦点环)。
fn push_outline_rect(items: &mut Vec<SceneItem>, rect: Rect, color: [u8; 4], width: f32) {
    items.push(SceneItem::RoundedRect {
        rect,
        radii: [4.0; 4],
        fill: Paint::Solid([0, 0, 0, 0]),
        border: Some(Stroke { width, color }),
        clip: None,
    });
}

fn push_dashed_focus(items: &mut Vec<SceneItem>, rect: Rect, color: [u8; 4], width: f32) {
    let dash = 5.0_f32;
    let gap = 3.0_f32;
    let step = dash + gap;
    let mut x = rect.x;
    while x < rect.x + rect.width {
        let w = dash.min(rect.x + rect.width - x);
        items.push(SceneItem::Rect {
            rect: Rect {
                x,
                y: rect.y,
                width: w,
                height: width,
            },
            rgba: color,
            clip: None,
        });
        items.push(SceneItem::Rect {
            rect: Rect {
                x,
                y: rect.y + rect.height - width,
                width: w,
                height: width,
            },
            rgba: color,
            clip: None,
        });
        x += step;
    }
    let mut y = rect.y;
    while y < rect.y + rect.height {
        let h = dash.min(rect.y + rect.height - y);
        items.push(SceneItem::Rect {
            rect: Rect {
                x: rect.x,
                y,
                width,
                height: h,
            },
            rgba: color,
            clip: None,
        });
        items.push(SceneItem::Rect {
            rect: Rect {
                x: rect.x + rect.width - width,
                y,
                width,
                height: h,
            },
            rgba: color,
            clip: None,
        });
        y += step;
    }
}

/// 渲染指定类型的焦点环。
pub fn emit_focus_ring(items: &mut Vec<SceneItem>, rect: Rect, spec: FocusRingSpec) {
    let w = spec.width.max(1.0);
    let off = spec.offset.max(0.0);
    let outer = Rect {
        x: rect.x - off,
        y: rect.y - off,
        width: rect.width + 2.0 * off,
        height: rect.height + 2.0 * off,
    };
    match spec.kind {
        FocusKind::Ring => {
            push_outline_rect(items, outer, spec.color, w);
        }
        FocusKind::DoubleRing => {
            let inner = Rect {
                x: rect.x - 1.0,
                y: rect.y - 1.0,
                width: rect.width + 2.0,
                height: rect.height + 2.0,
            };
            let outer2 = Rect {
                x: rect.x - (off + w + 1.0),
                y: rect.y - (off + w + 1.0),
                width: rect.width + 2.0 * (off + w + 1.0),
                height: rect.height + 2.0 * (off + w + 1.0),
            };
            push_outline_rect(items, inner, [255, 255, 255, 255], 1.0);
            push_outline_rect(items, outer2, spec.color, w);
        }
        FocusKind::Glow => {
            let halo_color = [spec.color[0], spec.color[1], spec.color[2], 96];
            let halo = Rect {
                x: outer.x - 2.0,
                y: outer.y - 2.0,
                width: outer.width + 4.0,
                height: outer.height + 4.0,
            };
            push_outline_rect(items, halo, halo_color, w + 2.0);
            push_outline_rect(items, outer, spec.color, w.min(2.0));
        }
        FocusKind::Dashed => {
            push_dashed_focus(items, outer, spec.color, w);
        }
    }
}

/// `EI-01`:强制最小触控/指针命中热区下限(`Coarse >= 48dp`, `Fine >= 24px`)。
#[must_use]
pub fn enforce_hit_target(requested: Size<f32>, pointer: PointerPrecision) -> Size<f32> {
    let floor = pointer.min_hit_px();
    Size {
        width: requested.width.max(floor),
        height: requested.height.max(floor),
    }
}

/// `EI-07`:破坏性意图永远禁止默认 Enter/Space 提交。
#[must_use]
pub const fn allows_default_submit(intent: ActionIntent) -> bool {
    !intent.is_destructive()
}

/// 确保正文与背景/表面之间满足 `|APCA Lc| >= 75.0`(`EI-02`)。
///
/// 若当前正文色不达标,自动切换为纯黑或纯白中对比度更高者。
#[must_use]
pub fn enforce_apca_body_contrast(tokens: ResolvedTokenSet) -> ResolvedTokenSet {
    let bg = tokens.get(ColorRole::Background);
    let surface = tokens.get(ColorRole::Surface);
    let text = tokens.get(ColorRole::Text);
    let lc_bg = apca_lc(text, bg).abs();
    let lc_surface = apca_lc(text, surface).abs();
    if lc_bg >= APCA_BODY_MIN_LC && lc_surface >= APCA_BODY_MIN_LC {
        return tokens;
    }
    let black = [0, 0, 0, 255];
    let white = [255, 255, 255, 255];
    let score = |candidate: [u8; 4]| {
        apca_lc(candidate, bg)
            .abs()
            .min(apca_lc(candidate, surface).abs())
    };
    let chosen = if score(black) >= score(white) {
        black
    } else {
        white
    };
    let mut colors = [[0, 0, 0, 255]; forma_kernel::COLOR_ROLE_COUNT];
    for role in ColorRole::ALL {
        colors[role.index()] = if role == ColorRole::Text {
            chosen
        } else {
            tokens.get(role)
        };
    }
    let mut out = ResolvedTokenSet::from_colors(colors);
    out.surface_border_width = tokens.surface_border_width;
    out
}

/// 辅助:供第三方样式包复用高对比保护。
#[must_use]
pub fn guard_resolved_material(
    role: SurfaceRole,
    color: [u8; 4],
    env: &AdaptiveEnvironment,
) -> ResolvedMaterial {
    if matches!(
        env.contrast_mode,
        ContrastMode::High | ContrastMode::ForcedColors
    ) {
        let hc = crate::dlp::high_contrast_tokens();
        let solid = match role {
            SurfaceRole::Canvas => hc.colors.background,
            SurfaceRole::Elevated => hc.colors.elevated,
            SurfaceRole::Chrome | SurfaceRole::Transient | SurfaceRole::Scrim => hc.colors.surface,
        };
        let border = matches!(role, SurfaceRole::Elevated | SurfaceRole::Transient).then_some([
            hc.colors.border[0],
            hc.colors.border[1],
            hc.colors.border[2],
            255,
        ]);
        return ResolvedMaterial {
            color: [solid[0], solid[1], solid[2], 255],
            border,
        };
    }
    ResolvedMaterial {
        color,
        border: None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn guard_resolved_material_forces_opaque_high_contrast_surface() {
        let env = AdaptiveEnvironment {
            contrast_mode: ContrastMode::ForcedColors,
            ..AdaptiveEnvironment::default()
        };
        let mat = guard_resolved_material(SurfaceRole::Elevated, [10, 20, 30, 80], &env);
        assert_eq!(mat.color[3], 255);
        assert!(mat.border.is_some());
    }

    #[test]
    fn destructive_action_disallows_default_submit() {
        assert!(!allows_default_submit(ActionIntent::Destructive));
        assert!(allows_default_submit(ActionIntent::Primary));
    }
}
