//! 三档品牌策略、不可突破人体工学护栏与控件外观代理(`SPEC-03-R3.3`–`R3.6`)。
//!
//! 交互控件拆为两层:
//! 1. 无头行为层(`crate::state` 状态机,拥有相位、键盘语义与 AX 状态);
//! 2. 外观代理层([`ControlStyleDelegate`],输出 `SceneItem` 绘制指令、建议尺寸与焦点环)。
//!
//! 无论采用何种 [`BrandStrategy`],[`resolve_with_brand`] 均强制执行:
//! - `EI-01`: 触控热区下限(`Coarse >= 48dp`, `Fine >= 24px`);
//! - `EI-02`: `ForcedColors`/`HighContrast` 零透明、描边 `>= 2px` 与正文 `|APCA Lc| >= 75`;
//! - `EI-05`: `reduced_motion` 归零空间动效;
//! - `EI-07`: 破坏性动作禁止默认 Enter/Space 提交。

use alloc::sync::Arc;
use alloc::vec::Vec;

use forma_kernel::{
    ActionIntent, AdaptiveEnvironment, ColorRole, ColorScheme, ContrastMode, DesignLanguagePack,
    FocusKind, FocusRingSpec, MotionPhysicsTable, Paint, PointerPrecision, Rect, ResolvedMaterial,
    ResolvedTokenSet, SceneItem, Size, Stroke, SurfaceRole,
};

use crate::dlp::{
    Anatomy, CornerRadii, ExtendedColors, FocusStyle, MaterialSpec, PackSpec, ShadowLevel,
    ShadowScale, SlotDirective, SpacingScale, Tokens, TypeScale, VisualState,
};
use crate::icons::{IconId, IconRegistry};
use crate::primitives::{MaterialTier, PrimitiveKind, TriggerIntent};
use crate::resolution::{
    enforce_level3, material_tier, tokens_to_resolved, tokens_to_resolved_with_ext,
};

/// EI-02 正文最小 APCA 对比度阈值(`|Lc| >= 75`)。
pub const APCA_BODY_MIN_LC: f32 = 75.0;

/// sRGB 通道转线性亮度(APCA-W3 2.4 次幂近似,仅 `core`/`std` 通用)。
fn srgb_to_y_apca(rgba: [u8; 4]) -> f32 {
    let ch = |v: u8| -> f32 {
        let s = f32::from(v) / 255.0;
        crate::math::powf_f32(s, 2.4)
    };
    0.212_672_9 * ch(rgba[0]) + 0.715_152_2 * ch(rgba[1]) + 0.072_175_0 * ch(rgba[2])
}

/// APCA-W3 0.0.98G-4g 亮度对比度(`Lc`,范围约 `-108..+106`;正值=深字浅底,负值=浅字深底)。
///
/// 判定正文可读性时取绝对值 `|Lc| >= 75.0`(`SPEC-03-R3.4` / `EI-02`)。
#[must_use]
pub fn apca_lc(text: [u8; 4], bg: [u8; 4]) -> f32 {
    const NORM_BG: f32 = 0.56;
    const NORM_TXT: f32 = 0.57;
    const REV_TXT: f32 = 0.62;
    const REV_BG: f32 = 0.65;
    const SCALE_BOW: f32 = 1.14;
    const SCALE_WOB: f32 = 1.14;
    const LO_CLIP: f32 = 0.1;
    const LO_OFFSET: f32 = 0.027;
    const BLK_THRS: f32 = 0.022;
    const BLK_CLAMP: f32 = 1.414;

    let soft_clamp = |y: f32| -> f32 {
        if y < BLK_THRS {
            y + crate::math::powf_f32(BLK_THRS - y, BLK_CLAMP)
        } else {
            y
        }
    };

    let y_txt = soft_clamp(srgb_to_y_apca(text));
    let y_bg = soft_clamp(srgb_to_y_apca(bg));
    if (y_bg - y_txt).abs() < 0.0005 {
        return 0.0;
    }
    let sapc = if y_bg > y_txt {
        (crate::math::powf_f32(y_bg, NORM_BG) - crate::math::powf_f32(y_txt, NORM_TXT)) * SCALE_BOW
    } else {
        (crate::math::powf_f32(y_bg, REV_BG) - crate::math::powf_f32(y_txt, REV_TXT)) * SCALE_WOB
    };
    if sapc.abs() < LO_CLIP {
        0.0
    } else if sapc > 0.0 {
        (sapc - LO_OFFSET) * 100.0
    } else {
        (sapc + LO_OFFSET) * 100.0
    }
}

/// 控件种类(外观代理分发输入)。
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

/// 绘制/解析期由活跃 `ResolvedBrand` 注入的只读令牌快照(`SPEC-V2-03` §4.1)。
#[derive(Copy, Clone, Debug)]
pub struct PaintTokens {
    /// 已解析颜色与边框令牌。
    pub tokens: ResolvedTokenSet,
    /// 圆角阶梯。
    pub radii: CornerRadii,
    /// 阴影阶梯。
    pub shadows: ShadowScale,
    /// 焦点外观。
    pub focus_style: FocusStyle,
    /// 七档字阶。
    pub type_scale: TypeScale,
    /// 间距阶梯。
    pub spacing: SpacingScale,
    /// 平台解剖规则。
    pub anatomy: Anatomy,
    /// 材质档位。
    pub material_tier: MaterialTier,
    /// 是否强制高对比描边。
    pub forced_high_contrast: bool,
    /// 生效触控热区下限(dp)。
    pub min_hit_target_dp: f32,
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

/// 控件子部件外观代理扩展(`SPEC-V2-03` §4.3)。
pub trait PartStyleDelegate: ControlStyleDelegate {
    /// 解析指定复合控件子部件的可选样式覆盖;默认返回 `None`。
    fn resolve_part(
        &self,
        control: ControlKind,
        part: PartId,
        state: ControlVisualState,
        tokens: &ResolvedTokenSet,
    ) -> Option<PartStyle> {
        let _ = (control, part, state, tokens);
        None
    }
}

impl PartStyleDelegate for DefaultStyleDelegate {}

/// 控件外观代理(对标 Qt Quick Controls 2 Style Delegates;SPEC-03-R3.5)。
///
/// 仅负责将 `(control_kind, visual_state, tokens, rect)` 投影为 `Vec<SceneItem>`,
/// 不持有任何控件状态机、事件或 AX 语义。
pub trait ControlStyleDelegate: Send + Sync {
    /// 生成控件的绘制指令列表(坐标与 `rect` 同系)。
    fn paint_control(
        &self,
        kind: ControlKind,
        state: ControlVisualState,
        tokens: &ResolvedTokenSet,
        rect: Rect,
    ) -> Vec<SceneItem>;

    /// 控件建议固有尺寸 `(width, height)`(dp)。
    fn suggested_size(&self, kind: ControlKind) -> (f32, f32);

    /// 当前主题的焦点环绘制规格。
    fn focus_ring_spec(&self, tokens: &ResolvedTokenSet) -> FocusRingSpec;

    /// 控件建议圆角(dp)。
    fn corner_radius(&self, kind: ControlKind) -> f32;
}

/// 默认外观代理:使用 Wave 3A `RoundedRect`/`BoxShadow`/`Stroke`/`Path` 绘制
/// 视觉清晰可区分的现代控件(Checkbox 方框+勾, Radio 圆环+内点, Switch 胶囊+滑块)。
#[derive(Copy, Clone, Debug)]
pub struct DefaultStyleDelegate {
    /// 基础圆角阶梯。
    pub radii: CornerRadii,
    /// 焦点环样式。
    pub focus_kind: FocusKind,
    /// 焦点环宽(dp)。
    pub focus_width: f32,
    /// 焦点环外扩(dp)。
    pub focus_offset: f32,
}

impl Default for DefaultStyleDelegate {
    fn default() -> Self {
        Self {
            radii: CornerRadii::default(),
            focus_kind: FocusKind::Ring,
            focus_width: 2.0,
            focus_offset: 2.0,
        }
    }
}

impl DefaultStyleDelegate {
    /// 从 [`PackSpec`] 构造匹配的默认代理。
    #[must_use]
    pub fn from_spec(spec: &PackSpec) -> Self {
        Self {
            radii: spec.radii,
            focus_kind: spec.focus_style.kind,
            focus_width: f32::from(spec.focus_style.width),
            focus_offset: f32::from(spec.focus_style.offset),
        }
    }
}

/// 生成矩形环绕的 4 条边线(用于 `DoubleRing`/`Dashed` 焦点环)。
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

impl ControlStyleDelegate for DefaultStyleDelegate {
    fn paint_control(
        &self,
        kind: ControlKind,
        state: ControlVisualState,
        tokens: &ResolvedTokenSet,
        rect: Rect,
    ) -> Vec<SceneItem> {
        let mut items = Vec::new();
        let accent = tokens.get(ColorRole::Accent);
        let on_accent = tokens.get(ColorRole::OnAccent);
        let surface = tokens.get(ColorRole::Surface);
        let border = tokens.get(ColorRole::Border);
        let danger = tokens.get(ColorRole::Danger);
        let text = tokens.get(ColorRole::Text);
        let muted = tokens.get(ColorRole::TextMuted);
        let focus_color = tokens.focus_ring_color_for(Some(surface));
        let disabled = state.visual == VisualState::Disabled;
        let forced_border_w = f32::from(tokens.surface_border_width.max(1));

        match kind {
            ControlKind::Button(intent) => {
                let r = self.corner_radius(kind);
                let (base_fill, stroke) = match intent {
                    TriggerIntent::Primary => (
                        state_tint(accent, state.visual),
                        (tokens.surface_border_width > 0).then_some(Stroke {
                            width: forced_border_w,
                            color: border,
                        }),
                    ),
                    TriggerIntent::Destructive => (
                        state_tint(danger, state.visual),
                        (tokens.surface_border_width > 0).then_some(Stroke {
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
                        state_tint(tokens.get(ColorRole::Background), state.visual),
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
                let r = self.corner_radius(kind);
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
                    if let Some(check) = IconRegistry::with_builtins().to_scene_item(
                        IconId::Check,
                        rect,
                        on_accent,
                        None,
                    ) {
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
                } else {
                    if tokens.surface_border_width > 0 {
                        border
                    } else {
                        muted
                    }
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
            }
            ControlKind::Slider { ratio } => {
                let t = ratio.clamp(0.0, 1.0);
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
                let r = self.corner_radius(kind);
                let stroke_color = if state.error {
                    danger
                } else if focused || state.focused {
                    accent
                } else {
                    border
                };
                let stroke_w = if focused || state.focused || state.error {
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
            ControlKind::Tab { selected } => {
                if selected {
                    let bar_h = 2.5_f32;
                    items.push(SceneItem::RoundedRect {
                        rect,
                        radii: [self.radii.sm; 4],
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
                        radii: [self.radii.sm; 4],
                        fill: Paint::Solid([text[0], text[1], text[2], 14]),
                        border: None,
                        clip: None,
                    });
                }
            }
            ControlKind::FocusRing { kind: ring_kind } => {
                emit_focus_ring(
                    &mut items,
                    rect,
                    FocusRingSpec {
                        kind: ring_kind,
                        width: self.focus_width,
                        offset: self.focus_offset,
                        color: focus_color,
                    },
                );
            }
        }

        if state.focused && !matches!(kind, ControlKind::FocusRing { .. }) {
            emit_focus_ring(&mut items, rect, self.focus_ring_spec(tokens));
        }

        items
    }

    fn suggested_size(&self, kind: ControlKind) -> (f32, f32) {
        match kind {
            ControlKind::Button(_) => (88.0, 36.0),
            ControlKind::Checkbox { .. } => (16.0, 16.0),
            ControlKind::Radio { .. } => (16.0, 16.0),
            ControlKind::Switch { .. } => (36.0, 20.0),
            ControlKind::Slider { .. } => (160.0, 24.0),
            ControlKind::TextInput { .. } => (200.0, 36.0),
            ControlKind::Tab { .. } => (80.0, 32.0),
            ControlKind::FocusRing { .. } => (0.0, 0.0),
        }
    }

    fn focus_ring_spec(&self, tokens: &ResolvedTokenSet) -> FocusRingSpec {
        FocusRingSpec {
            kind: self.focus_kind,
            width: self.focus_width.max(f32::from(tokens.surface_border_width)),
            offset: self.focus_offset,
            color: tokens.get(ColorRole::FocusRing),
        }
    }

    fn corner_radius(&self, kind: ControlKind) -> f32 {
        match kind {
            ControlKind::Button(_) => self.radii.md,
            ControlKind::Checkbox { .. } => self.radii.sm.clamp(2.0, 6.0),
            ControlKind::Radio { .. } => self.radii.pill,
            ControlKind::Switch { .. } => self.radii.pill,
            ControlKind::Slider { .. } => self.radii.pill,
            ControlKind::TextInput { .. } => self.radii.sm,
            ControlKind::Tab { .. } => self.radii.sm,
            ControlKind::FocusRing { .. } => self.radii.sm,
        }
    }
}

/// 完整样式包契约(扩展 [`DesignLanguagePack`];支持三档 [`BrandStrategy`] 与控件代理)。
pub trait StylePackage: DesignLanguagePack + Send + Sync {
    /// 按配色方案取完整设计令牌。
    fn tokens_for(&self, scheme: ColorScheme) -> Tokens;
    /// 按配色方案取扩展语义色。
    fn extended_colors(&self, scheme: ColorScheme) -> ExtendedColors;
    /// 圆角阶梯。
    fn radii(&self) -> CornerRadii;
    /// 阴影阶梯。
    fn shadows(&self) -> ShadowScale;
    /// 焦点外观。
    fn focus_style(&self) -> FocusStyle;
    /// 平台解剖规则。
    fn anatomy(&self) -> Anatomy;
    /// 原语视觉槽位指令。
    fn directive(
        &self,
        kind: PrimitiveKind,
        state: VisualState,
        intent: Option<TriggerIntent>,
    ) -> SlotDirective;
    /// 表面材质解析。
    fn material(&self, role: SurfaceRole, tier: MaterialTier) -> MaterialSpec;
    /// 控件外观代理。
    fn delegate(&self) -> &dyn PartStyleDelegate;
    /// 底层数据规范(若来自 [`PackSpec`])。
    fn pack_spec(&self) -> Option<&PackSpec> {
        None
    }
}

/// 品牌覆盖层(`BrandStrategy::BrandAdaptive` 的输入;SPEC-03-R3.3)。
///
/// 允许品牌方覆盖色板、圆角、字阶,同时完整保留宿主 OS 的平台解剖、焦点环样式与交互契约。
#[derive(Clone, Debug, Default)]
pub struct BrandOverlay {
    /// 可选品牌标识。
    pub name: Option<alloc::string::String>,
    /// 背景色覆盖。
    pub background: Option<[u8; 4]>,
    /// 常规表面色覆盖。
    pub surface: Option<[u8; 4]>,
    /// 抬升表面色覆盖。
    pub elevated: Option<[u8; 4]>,
    /// 正文色覆盖。
    pub text: Option<[u8; 4]>,
    /// 次要文本色覆盖。
    pub text_muted: Option<[u8; 4]>,
    /// 主强调色覆盖。
    pub accent: Option<[u8; 4]>,
    /// 强调色前景覆盖。
    pub on_accent: Option<[u8; 4]>,
    /// 危险色覆盖。
    pub danger: Option<[u8; 4]>,
    /// 描边色覆盖。
    pub border: Option<[u8; 4]>,
    /// 焦点环色覆盖。
    pub focus_ring: Option<[u8; 4]>,
    /// 成功反馈色覆盖。
    pub success: Option<[u8; 4]>,
    /// 警告反馈色覆盖。
    pub warning: Option<[u8; 4]>,
    /// 信息反馈色覆盖。
    pub info: Option<[u8; 4]>,
    /// 圆角覆盖。
    pub corner_radii: Option<CornerRadii>,
    /// 字阶覆盖。
    pub type_scale: Option<TypeScale>,
}

/// 三档品牌策略(SPEC-03-R3.3)。
#[derive(Clone)]
pub enum BrandStrategy {
    /// 继承宿主 OS 平台包、强调色、字体、材质与解剖。
    NativeFirst,
    /// 覆写品牌色阶/圆角/字阶,保留平台交互/焦点/导航解剖。
    BrandAdaptive(BrandOverlay),
    /// 第三方完整接管控件几何、绘制、焦点环与弹簧动效。
    CustomStyle(Arc<dyn StylePackage>),
}

impl core::fmt::Debug for BrandStrategy {
    fn fmt(&self, f: &mut core::fmt::Formatter<'_>) -> core::fmt::Result {
        match self {
            Self::NativeFirst => f.write_str("BrandStrategy::NativeFirst"),
            Self::BrandAdaptive(o) => f
                .debug_tuple("BrandStrategy::BrandAdaptive")
                .field(o)
                .finish(),
            Self::CustomStyle(pkg) => f
                .debug_tuple("BrandStrategy::CustomStyle")
                .field(&pkg.id())
                .finish(),
        }
    }
}

/// 经三档品牌策略 + 不可突破人体工学护栏裁决后的最终主题快照。
pub struct ResolvedBrand {
    /// 最终解析令牌集(已强制 `EI-02` 高对比与 `APCA Lc >= 75`)。
    pub tokens: ResolvedTokenSet,
    /// 生效圆角阶梯。
    pub radii: CornerRadii,
    /// 生效焦点外观。
    pub focus_style: FocusStyle,
    /// 生效平台解剖(在 `NativeFirst`/`BrandAdaptive` 下源自宿主平台包)。
    pub anatomy: Anatomy,
    /// 生效材质档位。
    pub material_tier: MaterialTier,
    /// 生效动效时长(ms;`reduced_motion` 下强制为 `0`)。
    pub motion_ms: u32,
    /// 生效触控热区下限(dp;`EI-01`)。
    pub min_hit_target_dp: f32,
    /// 是否强制高对比描边。
    pub forced_high_contrast: bool,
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

fn apply_overlay(base: &Tokens, overlay: &BrandOverlay) -> Tokens {
    let mut t = *base;
    if let Some(v) = overlay.background {
        t.colors.background = v;
    }
    if let Some(v) = overlay.surface {
        t.colors.surface = v;
    }
    if let Some(v) = overlay.elevated {
        t.colors.elevated = v;
    }
    if let Some(v) = overlay.text {
        t.colors.text = v;
    }
    if let Some(v) = overlay.text_muted {
        t.colors.text_muted = v;
    }
    if let Some(v) = overlay.accent {
        t.colors.accent = v;
    }
    if let Some(v) = overlay.on_accent {
        t.colors.on_accent = v;
    }
    if let Some(v) = overlay.danger {
        t.colors.danger = v;
    }
    if let Some(v) = overlay.border {
        t.colors.border = v;
    }
    if let Some(v) = overlay.focus_ring {
        t.colors.focus_ring = v;
    }
    if let Some(ts) = overlay.type_scale {
        t.type_scale = ts;
    }
    if let Some(radii) = overlay.corner_radii {
        t.corner_radius = crate::math::round_f32(radii.md).clamp(0.0, f32::from(u16::MAX)) as u16;
    }
    t
}

fn apply_ext_overlay(mut base: ExtendedColors, overlay: &BrandOverlay) -> ExtendedColors {
    if let Some(v) = overlay.success {
        base.success = v;
    }
    if let Some(v) = overlay.warning {
        base.warning = v;
    }
    if let Some(v) = overlay.info {
        base.info = v;
    }
    base
}

fn motion_ms_for(table: MotionPhysicsTable, reduced_motion: bool) -> u32 {
    if reduced_motion {
        0
    } else {
        u32::from(crate::motion::duration_ms(table.spatial.default))
    }
}

/// 按三档品牌策略 + 环境裁决最终主题,并强制全部不可突破人体工学护栏(`SPEC-03-R3.3`–`R3.4`)。
#[must_use]
pub fn resolve_with_brand(
    host_base: &dyn StylePackage,
    strategy: &BrandStrategy,
    env: &AdaptiveEnvironment,
) -> ResolvedBrand {
    let tier = material_tier(env);
    let forced_hc = matches!(
        env.contrast_mode,
        ContrastMode::High | ContrastMode::ForcedColors
    );

    let (raw_tokens, mut radii, focus_style, anatomy, motion_ms) = match strategy {
        BrandStrategy::NativeFirst => {
            let t = host_base.tokens_for(env.color_scheme);
            let ext = host_base.extended_colors(env.color_scheme);
            let m = motion_ms_for(host_base.motion_table(env), env.reduced_motion);
            (
                tokens_to_resolved_with_ext(&t, &ext),
                host_base.radii(),
                host_base.focus_style(),
                host_base.anatomy(),
                m,
            )
        }
        BrandStrategy::BrandAdaptive(overlay) => {
            let base_t = host_base.tokens_for(env.color_scheme);
            let merged = apply_overlay(&base_t, overlay);
            let ext = apply_ext_overlay(host_base.extended_colors(env.color_scheme), overlay);
            let m = motion_ms_for(host_base.motion_table(env), env.reduced_motion);
            (
                tokens_to_resolved_with_ext(&merged, &ext),
                overlay.corner_radii.unwrap_or_else(|| host_base.radii()),
                // BrandAdaptive preserves host OS focus style and anatomy.
                host_base.focus_style(),
                host_base.anatomy(),
                m,
            )
        }
        BrandStrategy::CustomStyle(custom) => {
            let t = custom.tokens_for(env.color_scheme);
            let ext = custom.extended_colors(env.color_scheme);
            let m = motion_ms_for(custom.motion_table(env), env.reduced_motion);
            (
                tokens_to_resolved_with_ext(&t, &ext),
                custom.radii(),
                custom.focus_style(),
                custom.anatomy(),
                m,
            )
        }
    };

    let mut tokens = if forced_hc {
        let hc = crate::dlp::high_contrast_tokens();
        let mut enforced = tokens_to_resolved(&hc);
        enforced.surface_border_width = hc.border_width.max(2);
        radii = radii.min_border_safe();
        enforce_level3(enforced)
    } else if tier == MaterialTier::Solid {
        let mut colors = [[0, 0, 0, 255]; forma_kernel::COLOR_ROLE_COUNT];
        for role in ColorRole::ALL {
            let mut rgba = raw_tokens.get(role);
            if matches!(
                role,
                ColorRole::Background | ColorRole::Surface | ColorRole::Elevated
            ) {
                rgba[3] = 255;
            }
            colors[role.index()] = rgba;
        }
        ResolvedTokenSet::from_colors(colors)
    } else {
        raw_tokens
    };

    // Always enforce APCA Lc >= 75 on body text regardless of brand strategy.
    tokens = enforce_apca_body_contrast(tokens);

    let effective_focus = if forced_hc {
        FocusStyle {
            width: focus_style.width.max(2),
            color: tokens.get(ColorRole::FocusRing),
            ..focus_style
        }
    } else {
        focus_style
    };

    let effective_motion = if env.reduced_motion { 0 } else { motion_ms };

    ResolvedBrand {
        tokens,
        radii,
        focus_style: effective_focus,
        anatomy,
        material_tier: tier,
        motion_ms: effective_motion,
        min_hit_target_dp: env.primary_pointer.min_hit_px(),
        forced_high_contrast: forced_hc,
    }
}

/// 便捷解析:从注册包直接构建默认控件委托。
#[must_use]
pub fn default_delegate_for(spec: &PackSpec) -> DefaultStyleDelegate {
    DefaultStyleDelegate::from_spec(spec)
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
    #![allow(clippy::unwrap_used, clippy::expect_used)]

    use super::*;
    use crate::icons::{IconId, IconRegistry};

    #[test]
    fn part_style_delegate_default_returns_none_and_checkbox_uses_icon_registry() {
        let delegate = DefaultStyleDelegate::default();
        let tokens =
            ResolvedTokenSet::from_colors([[128, 128, 128, 255]; forma_kernel::COLOR_ROLE_COUNT]);
        let kind = ControlKind::Checkbox {
            checked: true,
            indeterminate: false,
        };
        let state = ControlVisualState::rest();
        assert_eq!(
            PartStyleDelegate::resolve_part(&delegate, kind, PartId::Indicator, state, &tokens),
            None
        );

        let rect = Rect {
            x: 10.0,
            y: 20.0,
            width: 16.0,
            height: 16.0,
        };
        let painted = delegate.paint_control(kind, state, &tokens, rect);
        let expected_check = IconRegistry::with_builtins()
            .to_scene_item(IconId::Check, rect, tokens.get(ColorRole::OnAccent), None)
            .expect("IconId::Check must exist in builtins");
        assert!(
            painted.iter().any(|item| item == &expected_check),
            "checkbox checkmark must match IconRegistry::to_scene_item(IconId::Check, ...)"
        );
    }

    #[cfg(feature = "std")]
    #[test]
    fn style_package_delegate_exposes_part_style_resolution() {
        let pkg = crate::dlp::pack_spec("default").unwrap();
        let d: &dyn PartStyleDelegate = pkg.delegate();
        let tokens = pkg.resolve_tokens(&AdaptiveEnvironment::default());
        let resolved: Option<PartStyle> = d.resolve_part(
            ControlKind::Button(TriggerIntent::Primary),
            PartId::Root,
            ControlVisualState::rest(),
            &tokens,
        );
        assert_eq!(resolved, None);
    }
}
