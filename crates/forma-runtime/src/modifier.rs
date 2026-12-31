//! 正交值语义 `Modifier` 管线(`SPEC-V2-02` §4.2)。
//!
//! 将布局、视觉、状态覆盖、输入/命令/手势/快捷键、动效、无障碍、子树环境覆盖与
//! 自定义绘制统一为有序、纯数据、无借用生命周期的 [`ModifierOp`] 流,并在
//! [`fold_modifiers`] 中执行左到右(由外向内)折算与不可绕过的 `EI-01..08` 守卫。

use forma_design::{BoxShadowSpec, SpringSpec};
use forma_kernel::{
    ActionIntent, AxStates, ColorRole, ColorScheme, CommandId, ContrastMode, Density, FormaError,
    Key, KeyChord, NodeId, RiskTier, Role, SceneItem, SurfaceRole,
};

use crate::input::{Edge, GestureAxis};
use crate::ir_schema::{
    GridSpec, GridTrack, LayoutAlign, LayoutDirection, LayoutJustify, MAX_GRID_TRACKS,
    MAX_WHEN_STATE_DEPTH,
};

/// 过渡属性掩码:位移(空间属性,受 `EI-05` reduced motion 抑制)。
pub const TRANSITION_TRANSLATE: u16 = 1 << 0;
/// 过渡属性掩码:缩放(空间属性,受 `EI-05` reduced motion 抑制)。
pub const TRANSITION_SCALE: u16 = 1 << 1;
/// 过渡属性掩码:透明度(非空间属性)。
pub const TRANSITION_OPACITY: u16 = 1 << 2;
/// 过渡属性掩码:全部空间位集合(`EI-05`)。
pub const TRANSITION_SPATIAL_MASK: u16 = TRANSITION_TRANSLATE | TRANSITION_SCALE;

/// 宿主局部回调表键(纯值句柄,线协议只传 ID 不传闭包)。
#[derive(Copy, Clone, Debug, Eq, PartialEq, Ord, PartialOrd, Hash)]
pub struct CallbackId(pub u32);

/// 回调事件类别。
#[derive(Copy, Clone, Debug, Eq, PartialEq, Hash)]
pub enum CallbackEvent {
    /// 单击激活。
    Click,
    /// 双击激活。
    DoubleClick,
    /// 长按触发。
    LongPress,
    /// 文本输入变更。
    Input,
    /// 表单/输入提交。
    Submit,
    /// 获得焦点。
    Focus,
    /// 失去焦点。
    Blur,
    /// 指针进入。
    HoverEnter,
    /// 指针离开。
    HoverLeave,
    /// 拖拽事件。
    Drag,
}

/// 尺寸规格。
#[derive(Copy, Clone, Debug, PartialEq)]
pub enum SizeSpec {
    /// 固定像素/dp 值。
    Fixed(f32),
    /// 相对父容器百分比。
    Percent(f32),
    /// 自动尺寸。
    Auto,
}

/// 四边间距(dp)。
#[derive(Copy, Clone, Debug, Default, PartialEq)]
pub struct Insets {
    /// 上边。
    pub top: f32,
    /// 右边。
    pub right: f32,
    /// 下边。
    pub bottom: f32,
    /// 左边。
    pub left: f32,
}

impl Insets {
    /// 四边等值构造函数。
    #[must_use]
    pub const fn all(v: f32) -> Self {
        Self {
            top: v,
            right: v,
            bottom: v,
            left: v,
        }
    }

    /// 零间距构造函数。
    #[must_use]
    pub const fn zero() -> Self {
        Self::all(0.0)
    }

    /// 水平/垂直对称构造。
    #[must_use]
    pub const fn symmetric(horizontal: f32, vertical: f32) -> Self {
        Self {
            top: vertical,
            right: horizontal,
            bottom: vertical,
            left: horizontal,
        }
    }
}

impl core::ops::Add for Insets {
    type Output = Self;

    fn add(self, other: Self) -> Self {
        Self {
            top: self.top + other.top,
            right: self.right + other.right,
            bottom: self.bottom + other.bottom,
            left: self.left + other.left,
        }
    }
}

/// `FUIC` 颜色规格。
#[derive(Copy, Clone, Debug, Eq, PartialEq)]
pub enum ColorSpec {
    /// 字面非预乘 RGBA8。
    Literal([u8; 4]),
    /// 语义颜色角色及可选回退 RGBA8。
    Role {
        /// 语义角色。
        role: ColorRole,
        /// 可选回退颜色。
        fallback: Option<[u8; 4]>,
    },
}

/// 描边规格(`SPEC-V2-02` §4.2)。
#[derive(Copy, Clone, Debug, PartialEq)]
pub struct BorderSpec {
    /// 描边宽度(dp)。
    pub width: f32,
    /// 描边颜色。
    pub color: ColorSpec,
}

impl BorderSpec {
    /// 语义角色描边快捷构造。
    #[must_use]
    pub const fn role(width: f32, role: ColorRole) -> Self {
        Self {
            width,
            color: ColorSpec::Role {
                role,
                fallback: None,
            },
        }
    }

    /// 字面色描边快捷构造。
    #[must_use]
    pub const fn literal(width: f32, rgba: [u8; 4]) -> Self {
        Self {
            width,
            color: ColorSpec::Literal(rgba),
        }
    }
}

/// 圆角规格。
#[derive(Copy, Clone, Debug, PartialEq)]
pub enum RadiusSpec {
    /// 显式四角半径 `[左上, 右上, 右下, 左下]`。
    Explicit([f32; 4]),
    /// 同心圆角(`EI-06`:`max(min_radius, R_outer - inset)`)。
    Concentric {
        /// 最小圆角下限(dp)。
        min_radius: f32,
    },
}

/// 裁剪形状。
#[derive(Copy, Clone, Debug, Eq, PartialEq, Hash)]
pub enum ClipShape {
    /// 不裁剪。
    None,
    /// 矩形裁剪。
    Rect,
    /// 圆角矩形裁剪。
    RoundedRect,
    /// 圆形/胶囊裁剪。
    Circle,
}

/// 滚动轴向。
#[derive(Copy, Clone, Debug, Eq, PartialEq, Hash)]
pub enum ScrollAxis {
    /// 不滚动。
    None,
    /// 垂直滚动。
    Vertical,
    /// 水平滚动。
    Horizontal,
    /// 双向滚动。
    Both,
}

/// 手势类型描述(复用 `crate::input::{GestureAxis, Edge}`)。
#[derive(Copy, Clone, Debug, PartialEq)]
pub enum GestureKind {
    /// 单击。
    Tap,
    /// 双击。
    DoubleTap,
    /// 长按。
    LongPress,
    /// 拖拽。
    Drag {
        /// 拖拽轴向。
        axis: GestureAxis,
        /// 激活阈值(dp)。
        threshold_dp: f32,
    },
    /// 边缘滑动。
    EdgeSwipe {
        /// 触发边缘。
        edge: Edge,
        /// 边缘热区宽度(dp)。
        zone_dp: f32,
    },
    /// 捏合缩放。
    Pinch,
    /// 平移。
    Pan,
}

/// 指针光标形状（单源见 [`forma_kernel::CursorIcon`]，ADR-017）。
pub use forma_kernel::CursorIcon as CursorKind;

/// 无障碍实时播报级别（单源见 [`forma_kernel::LiveRegion`]，ADR-017）。
pub use forma_kernel::LiveRegion;

/// 交互视觉状态选择器。
#[derive(Copy, Clone, Debug, Eq, PartialEq, Hash)]
pub enum VisualStateSelector {
    /// 指针悬停。
    Hovered,
    /// 指针按下。
    Pressed,
    /// 键盘聚焦。
    Focused,
    /// 禁用态。
    Disabled,
    /// 错误/校验失败态。
    Error,
    /// 选中态。
    Selected,
    /// 勾选态。
    Checked,
}

/// 子树环境覆盖项。
#[derive(Clone, Debug, PartialEq)]
pub enum EnvOverride {
    /// 配色方案(浅色/深色)。
    ColorScheme(ColorScheme),
    /// 对比度模式。
    ContrastMode(ContrastMode),
    /// 排版密度。
    Density(Density),
    /// 样式包标识。
    StylePackageId(String),
    /// 字号缩放倍率(必须 > 0)。
    TextScale(f32),
    /// 语言区域标签。
    Locale(String),
    /// 自定义键值覆盖。
    Custom {
        /// 键名。
        key: String,
        /// 值文本。
        value: String,
    },
}

/// `Modifier` 中的声明式过渡规格(避免与 `motion::TransitionSpec` 重名)。
#[derive(Copy, Clone, Debug, Eq, PartialEq, Hash)]
pub enum ModifierTransition {
    /// 基于内核物理参数的弹簧过渡。
    Spring {
        /// 属性位掩码(`TRANSITION_*`)。
        property_mask: u16,
        /// 弹簧物理参数。
        spec: SpringSpec,
    },
    /// 线性时长过渡。
    LinearMs {
        /// 属性位掩码(`TRANSITION_*`)。
        property_mask: u16,
        /// 时长(毫秒)。
        duration_ms: u16,
    },
}

/// 自定义绘制载荷(纯数据,动态绘制以 `CallbackId` 引用宿主表)。
#[derive(Clone, Debug, PartialEq)]
pub enum CustomPaintSpec {
    /// 可线化的静态绘制指令。
    Static(Vec<SceneItem>),
    /// 指向宿主动态绘制回调的稳定 ID。
    DynamicRef(CallbackId),
}

/// 单条正交修饰操作(8 大类别,`SPEC-V2-02` §4.2)。
#[derive(Clone, Debug, PartialEq)]
pub enum ModifierOp {
    // ── 1. 布局 / 盒模型 ────────────────────────────────────────────────────
    /// 固定/百分比/自动宽度。
    Width(SizeSpec),
    /// 固定/百分比/自动高度。
    Height(SizeSpec),
    /// 最小尺寸约束。
    MinSize {
        /// 最小宽。
        width: SizeSpec,
        /// 最小高。
        height: SizeSpec,
    },
    /// 最大尺寸约束。
    MaxSize {
        /// 最大宽。
        width: SizeSpec,
        /// 最大高。
        height: SizeSpec,
    },
    /// 宽高比(`width / height`,有限且 > 0)。
    AspectRatio(f32),
    /// 内边距(推进 `paint_inset` 与 `layout_inset`)。
    Padding(Insets),
    /// 外边距(仅作用于外层布局框)。
    Margin(Insets),
    /// 子项间距(dp)。
    Gap(f32),
    /// 主轴方向。
    Direction(LayoutDirection),
    /// Flex 布局属性。
    Flex {
        /// 拉伸系数。
        grow: Option<f32>,
        /// 收缩系数。
        shrink: Option<f32>,
        /// 初始主轴基准尺寸。
        basis: Option<SizeSpec>,
        /// 是否换行。
        wrap: Option<bool>,
    },
    /// 对齐属性。
    Align {
        /// 交叉轴对齐。
        items: Option<LayoutAlign>,
        /// 主轴对齐。
        justify: Option<LayoutJustify>,
        /// 单节点交叉轴覆盖对齐。
        align_self: Option<LayoutAlign>,
    },
    /// 滚动容器与偏移。
    Scroll {
        /// 滚动轴。
        axis: ScrollAxis,
        /// 滚动偏移(dp)。
        offset: Option<f32>,
    },
    /// 绘制层级 Z 序号。
    ZIndex(i16),
    /// 行宽保护(`EI-03`,字符数)。
    ContentClamp {
        /// 最大行宽字符数。
        max_ch: u16,
    },
    /// CSS Grid 容器模板(`Display::Grid`, `OP_GRID = 0x0F`, `SPEC-V5-04-R3`).
    Grid(GridSpec),
    // ── 2. 表面 / 视觉 ──────────────────────────────────────────────────────
    /// 背景色。
    Background(ColorSpec),
    /// 前景/文本色。
    Foreground(ColorSpec),
    /// 表面材质角色。
    Surface(SurfaceRole),
    /// 描边。
    Border(BorderSpec),
    /// 圆角半径。
    CornerRadius(RadiusSpec),
    /// 盒阴影。
    Shadow(BoxShadowSpec),
    /// 不透明度(`0.0..=1.0`)。
    Opacity(f32),
    /// 裁剪形状。
    Clip(ClipShape),
    // ── 3. 状态覆盖 ─────────────────────────────────────────────────────────
    /// 仅在节点处于 `state` 时生效的嵌套修饰流。
    WhenState {
        /// 状态选择器。
        state: VisualStateSelector,
        /// 覆盖操作列表。
        ops: Vec<ModifierOp>,
    },
    // ── 4. 输入 / 命令 / 手势 / 快捷键 ──────────────────────────────────────
    /// 绑定类型化命令 ID。
    Command(CommandId),
    /// 绑定宿主回调 ID。
    BindCallback {
        /// 事件类型。
        event: CallbackEvent,
        /// 宿主回调键。
        id: CallbackId,
    },
    /// 拖拽交互绑定。
    Drag {
        /// 拖拽轴向。
        axis: GestureAxis,
        /// 拖拽激活阈值(dp)。
        threshold_dp: f32,
        /// 可选命令绑定。
        command: Option<CommandId>,
        /// 可选回调绑定。
        callback: Option<CallbackId>,
    },
    /// 通用手势绑定。
    Gesture {
        /// 手势类型。
        kind: GestureKind,
        /// 宿主回调键。
        callback: CallbackId,
    },
    /// 键盘快捷键绑定。
    Shortcut {
        /// 按键组合。
        chord: KeyChord,
        /// 目标命令 ID。
        command: CommandId,
    },
    /// 操作意图(破坏性意图受 `EI-07` 守卫)。
    ActionIntent(ActionIntent),
    /// 暴露给 Agent 的工具动作元数据。
    AgentAction {
        /// 工具名。
        name: String,
        /// 描述。
        description: String,
        /// 风险等级。
        risk: RiskTier,
    },
    /// 指针光标。
    Cursor(CursorKind),
    /// 附加点击热区扩展(不低于 `EI-01` 下限)。
    HitSlop(Insets),
    // ── 5. 动效 ─────────────────────────────────────────────────────────────
    /// 声明式过渡规格。
    Transition(ModifierTransition),
    // ── 6. 无障碍 ───────────────────────────────────────────────────────────
    /// 无障碍角色。
    AxRole(Role),
    /// 无障碍名称。
    AxName(String),
    /// 无障碍状态位增减掩码。
    AxStates {
        /// 置位掩码。
        set: AxStates,
        /// 清零掩码。
        clear: AxStates,
    },
    /// 实时播报区域策略。
    AxLive(LiveRegion),
    /// Tab 焦点顺序权重。
    FocusOrder(i16),
    /// 是否可聚焦。
    Focusable(bool),
    /// 是否启用焦点陷阱。
    FocusTrap(bool),
    // ── 7. 环境覆盖 ─────────────────────────────────────────────────────────
    /// 子树环境覆盖。
    EnvOverride(EnvOverride),
    // ── 8. 自定义绘制逃生舱 ─────────────────────────────────────────────────
    /// 自定义绘制载荷。
    CustomPaint(CustomPaintSpec),
}

/// 有序、值语义修饰链(零借用生命周期,纯数据)。
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Modifier {
    /// 声明顺序保存的操作序列。
    pub ops: Vec<ModifierOp>,
}

macro_rules! modifier_builders {
    (
        $(
            $(#[$meta:meta])*
            fn $method:ident($($arg:ident: $ty:ty),* $(,)?) => $variant:ident;
        )*
    ) => {
        $(
            $(#[$meta])*
            #[must_use]
            pub fn $method(self, $($arg: $ty),*) -> Self {
                self.push(ModifierOp::$variant($($arg),*))
            }
        )*
    };
}

macro_rules! modifier_struct_builders {
    (
        $(
            $(#[$meta:meta])*
            fn $method:ident($($arg:ident: $ty:ty),* $(,)?) => $variant:ident;
        )*
    ) => {
        $(
            $(#[$meta])*
            #[must_use]
            pub fn $method(self, $($arg: $ty),*) -> Self {
                self.push(ModifierOp::$variant { $($arg),* })
            }
        )*
    };
}

impl Modifier {
    /// 创建空修饰链(无堆分配)。
    #[must_use]
    pub const fn new() -> Self {
        Self { ops: Vec::new() }
    }

    /// 追加单条修饰操作。
    #[must_use]
    pub fn push(mut self, op: ModifierOp) -> Self {
        self.ops.push(op);
        self
    }

    /// 按顺序拼接另一条修饰链。
    #[must_use]
    pub fn then(mut self, other: Modifier) -> Self {
        self.ops.extend(other.ops);
        self
    }

    modifier_builders! {
        // ── 1. 布局 / 盒模型构建器 ──────────────────────────────────────────
        /// 设置宽度。
        fn width(spec: SizeSpec) => Width;
        /// 设置高度。
        fn height(spec: SizeSpec) => Height;
        /// 设置宽高比(`width / height`)。
        fn aspect_ratio(ratio: f32) => AspectRatio;
        /// 设置内边距。
        fn padding(insets: Insets) => Padding;
        /// 设置外边距。
        fn margin(insets: Insets) => Margin;
        /// 设置子项间距。
        fn gap(dp: f32) => Gap;
        /// 设置主轴方向。
        fn direction(direction: LayoutDirection) => Direction;
        /// 设置绘制 Z 层级。
        fn z_index(z: i16) => ZIndex;
        /// 切换容器为 CSS Grid(`Display::Grid`)并指定轨道与自动流。
        fn grid(spec: GridSpec) => Grid;

        // ── 2. 表面 / 视觉构建器 ────────────────────────────────────────────
        /// 设置背景色。
        fn background(color: ColorSpec) => Background;
        /// 设置前景色。
        fn foreground(color: ColorSpec) => Foreground;
        /// 设置表面角色。
        fn surface(role: SurfaceRole) => Surface;
        /// 设置描边。
        fn border(spec: BorderSpec) => Border;
        /// 设置圆角。
        fn corner_radius(radius: RadiusSpec) => CornerRadius;
        /// 设置盒阴影。
        fn shadow(spec: BoxShadowSpec) => Shadow;
        /// 设置不透明度(`0.0..=1.0`)。
        fn opacity(value: f32) => Opacity;
        /// 设置裁剪形状。
        fn clip(shape: ClipShape) => Clip;

        // ── 4. 输入 / 命令 / 意图 / 光标 / 热区构建器 ───────────────────────
        /// 绑定类型化命令 ID。
        fn command(id: CommandId) => Command;
        /// 设置操作意图。
        fn action_intent(intent: ActionIntent) => ActionIntent;
        /// 设置指针光标形状。
        fn cursor(kind: CursorKind) => Cursor;
        /// 设置热区扩展。
        fn hit_slop(insets: Insets) => HitSlop;

        // ── 5. 动效构建器 ───────────────────────────────────────────────────
        /// 追加声明式过渡规格。
        fn transition(spec: ModifierTransition) => Transition;

        // ── 6. 无障碍构建器 ─────────────────────────────────────────────────
        /// 设置无障碍角色。
        fn ax_role(role: Role) => AxRole;
        /// 设置实时播报级别。
        fn ax_live(region: LiveRegion) => AxLive;
        /// 设置焦点顺序权重。
        fn focus_order(order: i16) => FocusOrder;
        /// 设置是否可聚焦。
        fn focusable(focusable: bool) => Focusable;
        /// 设置是否启用焦点陷阱。
        fn focus_trap(trap: bool) => FocusTrap;

        // ── 7. 环境覆盖构建器 ───────────────────────────────────────────────
        /// 追加子树环境覆盖。
        fn env(override_item: EnvOverride) => EnvOverride;

        // ── 8. 自定义绘制逃生舱构建器 ───────────────────────────────────────
        /// 追加自定义绘制载荷。
        fn custom_paint(spec: CustomPaintSpec) => CustomPaint;
    }

    modifier_struct_builders! {
        /// 设置最小尺寸。
        fn min_size(width: SizeSpec, height: SizeSpec) => MinSize;
        /// 设置最大尺寸。
        fn max_size(width: SizeSpec, height: SizeSpec) => MaxSize;
        /// 设置 Flex 属性。
        fn flex(
            grow: Option<f32>,
            shrink: Option<f32>,
            basis: Option<SizeSpec>,
            wrap: Option<bool>,
        ) => Flex;
        /// 设置对齐方式。
        fn align(
            items: Option<LayoutAlign>,
            justify: Option<LayoutJustify>,
            align_self: Option<LayoutAlign>,
        ) => Align;
        /// 设置滚动轴与偏移。
        fn scroll(axis: ScrollAxis, offset: Option<f32>) => Scroll;
        /// 设置最大行宽字符数(`EI-03`)。
        fn content_clamp(max_ch: u16) => ContentClamp;
        /// 绑定宿主回调。
        fn bind_callback(event: CallbackEvent, id: CallbackId) => BindCallback;
        /// 绑定拖拽交互。
        fn drag(
            axis: GestureAxis,
            threshold_dp: f32,
            command: Option<CommandId>,
            callback: Option<CallbackId>,
        ) => Drag;
        /// 绑定手势识别器。
        fn gesture(kind: GestureKind, callback: CallbackId) => Gesture;
        /// 绑定快捷键。
        fn shortcut(chord: KeyChord, command: CommandId) => Shortcut;
        /// 设置无障碍状态位增减。
        fn ax_states(set: AxStates, clear: AxStates) => AxStates;
    }

    // ── 含泛型参数的特殊构建器 ──────────────────────────────────────────────
    /// 追加指定状态下的嵌套修饰。
    #[must_use]
    pub fn when_state(
        self,
        state: VisualStateSelector,
        build: impl FnOnce(Modifier) -> Modifier,
    ) -> Self {
        let nested = build(Self::new());
        self.push(ModifierOp::WhenState {
            state,
            ops: nested.ops,
        })
    }

    /// 声明 Agent 工具动作元数据。
    #[must_use]
    pub fn agent_action(
        self,
        name: impl Into<String>,
        description: impl Into<String>,
        risk: RiskTier,
    ) -> Self {
        self.push(ModifierOp::AgentAction {
            name: name.into(),
            description: description.into(),
            risk,
        })
    }

    /// 设置无障碍名称。
    #[must_use]
    pub fn ax_name(self, name: impl Into<String>) -> Self {
        self.push(ModifierOp::AxName(name.into()))
    }
}

/// 绘制层载荷类别。
#[derive(Clone, Debug, PartialEq)]
pub enum PaintLayerKind {
    /// 背景填充层。
    Background(ColorSpec),
    /// 表面材质层。
    Surface(SurfaceRole),
    /// 描边层。
    Border(BorderSpec),
    /// 盒阴影层。
    Shadow(BoxShadowSpec),
    /// 裁剪层。
    Clip(ClipShape),
    /// 自定义绘制层。
    CustomPaint(CustomPaintSpec),
}

/// 折算后的单个绘制层(锚定在当前累计 `inset`)。
#[derive(Clone, Debug, PartialEq)]
pub struct PaintLayer {
    /// 相对节点外框的累计内缩。
    pub inset: Insets,
    /// 当前层有效四角圆角。
    pub radii: [f32; 4],
    /// 绘制层语义载荷。
    pub kind: PaintLayerKind,
}

/// 折算期游标状态(由外向内累计内缩与有效圆角)。
#[derive(Copy, Clone, Debug, Default, PartialEq)]
pub struct LayerCursor {
    /// 当前累计绘制内缩。
    pub paint_inset: Insets,
    /// 当前累计布局内缩。
    pub layout_inset: Insets,
    /// 当前生效圆角 `[TL, TR, BR, BL]`。
    pub active_radii: [f32; 4],
}

/// [`fold_modifiers`] 的折算结果。
#[derive(Clone, Debug, PartialEq)]
pub struct FoldedNode {
    /// 宽度规格。
    pub width: Option<SizeSpec>,
    /// 高度规格。
    pub height: Option<SizeSpec>,
    /// 最小宽。
    pub min_width: Option<SizeSpec>,
    /// 最小高。
    pub min_height: Option<SizeSpec>,
    /// 最大宽。
    pub max_width: Option<SizeSpec>,
    /// 最大高。
    pub max_height: Option<SizeSpec>,
    /// 宽高比。
    pub aspect_ratio: Option<f32>,
    /// 外边距(独立于绘制层)。
    pub margin: Insets,
    /// 累计内边距。
    pub padding: Insets,
    /// 子项间距。
    pub gap: Option<f32>,
    /// 主轴方向。
    pub direction: Option<LayoutDirection>,
    /// Flex 拉伸系数。
    pub flex_grow: Option<f32>,
    /// Flex 收缩系数。
    pub flex_shrink: Option<f32>,
    /// Flex 基准尺寸。
    pub flex_basis: Option<SizeSpec>,
    /// Flex 换行标志。
    pub flex_wrap: Option<bool>,
    /// 交叉轴对齐。
    pub align_items: Option<LayoutAlign>,
    /// 主轴对齐。
    pub justify_content: Option<LayoutJustify>,
    /// 单节点交叉轴对齐。
    pub align_self: Option<LayoutAlign>,
    /// 滚动轴。
    pub scroll_axis: Option<ScrollAxis>,
    /// 滚动偏移。
    pub scroll_offset: Option<f32>,
    /// Z 层级。
    pub z_index: Option<i16>,
    /// 行宽字符上限。
    pub content_clamp_ch: Option<u16>,
    /// CSS Grid 容器模板(`Display::Grid`, `SPEC-V5-04-R3`).
    pub grid: Option<GridSpec>,
    /// 前景/文本色。
    pub foreground: Option<ColorSpec>,
    /// 整体不透明度。
    pub opacity: f32,
    /// 解析后的最终圆角。
    pub resolved_radii: [f32; 4],
    /// 按声明序记录的绘制层。
    pub paint_layers: Vec<PaintLayer>,
    /// 是否命中零包装快路径(`paint_layers.len() <= 1` 且内缩为零)。
    pub uses_fast_path: bool,
    /// 条件状态覆盖列表。
    pub when_state: Vec<(VisualStateSelector, Vec<ModifierOp>)>,
    /// 绑定命令 ID 列表。
    pub commands: Vec<CommandId>,
    /// 绑定回调列表。
    pub callbacks: Vec<(CallbackEvent, CallbackId)>,
    /// 拖拽绑定列表。
    pub drags: Vec<(GestureAxis, f32, Option<CommandId>, Option<CallbackId>)>,
    /// 通用手势绑定列表。
    pub gestures: Vec<(GestureKind, CallbackId)>,
    /// 快捷键绑定列表。
    pub shortcuts: Vec<(KeyChord, CommandId)>,
    /// 操作意图。
    pub action_intent: Option<ActionIntent>,
    /// Agent 工具动作列表。
    pub agent_actions: Vec<(String, String, RiskTier)>,
    /// 光标形状。
    pub cursor: Option<CursorKind>,
    /// 有效附加点击热区扩展。
    pub effective_hit_slop: Insets,
    /// 不可降低的最小点击目标下限(px,`EI-01`)。
    pub min_hit_floor_px: f32,
    /// 声明式过渡列表(已按 `EI-05` 处理 reduced motion)。
    pub transitions: Vec<ModifierTransition>,
    /// 无障碍角色。
    pub ax_role: Option<Role>,
    /// 无障碍名称。
    pub ax_name: Option<String>,
    /// 无障碍置位掩码。
    pub ax_states_set: AxStates,
    /// 无障碍清零掩码。
    pub ax_states_clear: AxStates,
    /// 无障碍实时播报策略。
    pub ax_live: Option<LiveRegion>,
    /// Tab 焦点顺序权重。
    pub focus_order: Option<i16>,
    /// 是否可聚焦。
    pub focusable: Option<bool>,
    /// 是否启用焦点陷阱。
    pub focus_trap: bool,
    /// 子树环境覆盖项。
    pub env_overrides: Vec<EnvOverride>,
}

impl Default for FoldedNode {
    fn default() -> Self {
        Self {
            width: None,
            height: None,
            min_width: None,
            min_height: None,
            max_width: None,
            max_height: None,
            aspect_ratio: None,
            margin: Insets::zero(),
            padding: Insets::zero(),
            gap: None,
            direction: None,
            flex_grow: None,
            flex_shrink: None,
            flex_basis: None,
            flex_wrap: None,
            align_items: None,
            justify_content: None,
            align_self: None,
            scroll_axis: None,
            scroll_offset: None,
            z_index: None,
            content_clamp_ch: None,
            grid: None,
            foreground: None,
            opacity: 1.0,
            resolved_radii: [0.0; 4],
            paint_layers: Vec::new(),
            uses_fast_path: true,
            when_state: Vec::new(),
            commands: Vec::new(),
            callbacks: Vec::new(),
            drags: Vec::new(),
            gestures: Vec::new(),
            shortcuts: Vec::new(),
            action_intent: None,
            agent_actions: Vec::new(),
            cursor: None,
            effective_hit_slop: Insets::zero(),
            min_hit_floor_px: 0.0,
            transitions: Vec::new(),
            ax_role: None,
            ax_name: None,
            ax_states_set: AxStates::default(),
            ax_states_clear: AxStates::default(),
            ax_live: None,
            focus_order: None,
            focusable: None,
            focus_trap: false,
            env_overrides: Vec::new(),
        }
    }
}

fn invalid_mod(reason: impl Into<String>) -> FormaError {
    FormaError::InvalidOperation {
        reason: reason.into(),
    }
}

pub(crate) fn require_non_neg_finite(value: f32, field: &str) -> Result<f32, FormaError> {
    if !value.is_finite() || value < 0.0 {
        return Err(invalid_mod(format!(
            "{field} must be finite and non-negative, got {value}"
        )));
    }
    Ok(value)
}

pub(crate) fn require_pos_finite(value: f32, field: &str) -> Result<f32, FormaError> {
    if !value.is_finite() || value <= 0.0 {
        return Err(invalid_mod(format!(
            "{field} must be finite and positive, got {value}"
        )));
    }
    Ok(value)
}

fn validate_insets(insets: Insets, field: &str) -> Result<Insets, FormaError> {
    require_non_neg_finite(insets.top, field)?;
    require_non_neg_finite(insets.right, field)?;
    require_non_neg_finite(insets.bottom, field)?;
    require_non_neg_finite(insets.left, field)?;
    Ok(insets)
}

fn validate_size_spec(spec: SizeSpec, field: &str) -> Result<SizeSpec, FormaError> {
    match spec {
        SizeSpec::Fixed(v) => {
            require_non_neg_finite(v, field)?;
        }
        SizeSpec::Percent(v) => {
            require_non_neg_finite(v, field)?;
        }
        SizeSpec::Auto => {}
    }
    Ok(spec)
}

fn compute_concentric_radii(outer: [f32; 4], inset: Insets, min_radius: f32) -> [f32; 4] {
    let edges = [
        inset.top.max(inset.left),
        inset.top.max(inset.right),
        inset.bottom.max(inset.right),
        inset.bottom.max(inset.left),
    ];
    [
        (outer[0] - edges[0]).max(min_radius).max(0.0),
        (outer[1] - edges[1]).max(min_radius).max(0.0),
        (outer[2] - edges[2]).max(min_radius).max(0.0),
        (outer[3] - edges[3]).max(min_radius).max(0.0),
    ]
}

fn validate_op_recursive(op: &ModifierOp, depth: usize) -> Result<(), FormaError> {
    match op {
        ModifierOp::Width(s) => {
            validate_size_spec(*s, "width")?;
        }
        ModifierOp::Height(s) => {
            validate_size_spec(*s, "height")?;
        }
        ModifierOp::MinSize { width, height } => {
            validate_size_spec(*width, "min_width")?;
            validate_size_spec(*height, "min_height")?;
        }
        ModifierOp::MaxSize { width, height } => {
            validate_size_spec(*width, "max_width")?;
            validate_size_spec(*height, "max_height")?;
        }
        ModifierOp::AspectRatio(r) => {
            require_pos_finite(*r, "aspect_ratio")?;
        }
        ModifierOp::Padding(p) => {
            validate_insets(*p, "padding")?;
        }
        ModifierOp::Margin(m) => {
            validate_insets(*m, "margin")?;
        }
        ModifierOp::Gap(g) => {
            require_non_neg_finite(*g, "gap")?;
        }
        ModifierOp::Grid(spec) => {
            if spec.columns.len() > MAX_GRID_TRACKS {
                return Err(invalid_mod(format!(
                    "grid.columns len {} exceeds MAX_GRID_TRACKS ({MAX_GRID_TRACKS})",
                    spec.columns.len()
                )));
            }
            if spec.rows.len() > MAX_GRID_TRACKS {
                return Err(invalid_mod(format!(
                    "grid.rows len {} exceeds MAX_GRID_TRACKS ({MAX_GRID_TRACKS})",
                    spec.rows.len()
                )));
            }
            for track in spec.columns.iter().chain(spec.rows.iter()) {
                match *track {
                    GridTrack::Px(v) => {
                        require_non_neg_finite(v, "grid.track.px")?;
                    }
                    GridTrack::Percent(v) => {
                        require_non_neg_finite(v, "grid.track.percent")?;
                    }
                    GridTrack::Fr(v) => {
                        require_non_neg_finite(v, "grid.track.fr")?;
                    }
                    GridTrack::Auto | GridTrack::MinContent | GridTrack::MaxContent => {}
                }
            }
        }
        ModifierOp::Flex {
            grow,
            shrink,
            basis,
            ..
        } => {
            if let Some(g) = grow {
                require_non_neg_finite(*g, "flex_grow")?;
            }
            if let Some(s) = shrink {
                require_non_neg_finite(*s, "flex_shrink")?;
            }
            if let Some(b) = basis {
                validate_size_spec(*b, "flex_basis")?;
            }
        }
        ModifierOp::Scroll {
            offset: Some(off), ..
        } => {
            if !off.is_finite() {
                return Err(invalid_mod("scroll_offset must be finite"));
            }
        }
        ModifierOp::Border(spec) => {
            require_non_neg_finite(spec.width, "border.width")?;
        }
        ModifierOp::CornerRadius(RadiusSpec::Explicit(radii)) => {
            for r in radii {
                require_non_neg_finite(*r, "corner_radius")?;
            }
        }
        ModifierOp::CornerRadius(RadiusSpec::Concentric { min_radius }) => {
            require_non_neg_finite(*min_radius, "concentric.min_radius")?;
        }
        ModifierOp::Shadow(spec) => {
            require_non_neg_finite(spec.blur, "shadow.blur")?;
            require_non_neg_finite(spec.spread, "shadow.spread")?;
            if !spec.offset.0.is_finite() || !spec.offset.1.is_finite() {
                return Err(invalid_mod("shadow.offset must be finite"));
            }
        }
        ModifierOp::Opacity(v) => {
            if !v.is_finite() || !(0.0..=1.0).contains(v) {
                return Err(invalid_mod(format!(
                    "opacity must be in 0.0..=1.0, got {v}"
                )));
            }
        }
        ModifierOp::Drag { threshold_dp, .. } => {
            require_non_neg_finite(*threshold_dp, "drag.threshold_dp")?;
        }
        ModifierOp::Gesture {
            kind: GestureKind::Drag { threshold_dp, .. },
            ..
        } => {
            require_non_neg_finite(*threshold_dp, "gesture.drag.threshold_dp")?;
        }
        ModifierOp::Gesture {
            kind: GestureKind::EdgeSwipe { zone_dp, .. },
            ..
        } => {
            require_non_neg_finite(*zone_dp, "gesture.edge_swipe.zone_dp")?;
        }
        ModifierOp::HitSlop(insets) => {
            validate_insets(*insets, "hit_slop")?;
        }
        ModifierOp::EnvOverride(EnvOverride::TextScale(scale)) => {
            require_pos_finite(*scale, "env.text_scale")?;
        }
        ModifierOp::WhenState { ops, .. } => {
            let next_depth = depth + 1;
            if next_depth > MAX_WHEN_STATE_DEPTH {
                return Err(invalid_mod(format!(
                    "WhenState nesting depth {next_depth} exceeds MAX_WHEN_STATE_DEPTH ({MAX_WHEN_STATE_DEPTH})"
                )));
            }
            for inner in ops {
                validate_op_recursive(inner, next_depth)?;
            }
        }
        _ => {}
    }
    Ok(())
}

fn collapse_transition(
    spec: ModifierTransition,
    reduced_motion: bool,
) -> Option<ModifierTransition> {
    if !reduced_motion {
        return Some(spec);
    }
    match spec {
        ModifierTransition::Spring {
            property_mask,
            spec,
        } => {
            let kept = property_mask & !TRANSITION_SPATIAL_MASK;
            (kept != 0).then_some(ModifierTransition::Spring {
                property_mask: kept,
                spec,
            })
        }
        ModifierTransition::LinearMs {
            property_mask,
            duration_ms,
        } => {
            let kept = property_mask & !TRANSITION_SPATIAL_MASK;
            (kept != 0).then_some(ModifierTransition::LinearMs {
                property_mask: kept,
                duration_ms,
            })
        }
    }
}

fn collapse_when_state_ops(ops: &[ModifierOp], reduced_motion: bool) -> Vec<ModifierOp> {
    let mut out = Vec::with_capacity(ops.len());
    for op in ops {
        match op {
            ModifierOp::Transition(spec) => {
                if let Some(kept) = collapse_transition(*spec, reduced_motion) {
                    out.push(ModifierOp::Transition(kept));
                }
            }
            ModifierOp::WhenState { state, ops: inner } => {
                out.push(ModifierOp::WhenState {
                    state: *state,
                    ops: collapse_when_state_ops(inner, reduced_motion),
                });
            }
            other => out.push(other.clone()),
        }
    }
    out
}

fn validate_when_state_invariants(
    node: NodeId,
    ops: &[ModifierOp],
    inherited_intent: Option<ActionIntent>,
    inherited_confirm_shortcut: bool,
    inherited_role: Option<Role>,
    inherited_name: Option<&str>,
) -> Result<(), FormaError> {
    let mut intent = inherited_intent;
    let mut confirm_shortcut = inherited_confirm_shortcut;
    let mut role = inherited_role;
    let mut name = inherited_name;
    let mut nested = Vec::new();

    for op in ops {
        match op {
            ModifierOp::ActionIntent(next) => intent = Some(*next),
            ModifierOp::Shortcut { chord, .. } if matches!(chord.key, Key::Enter | Key::Space) => {
                confirm_shortcut = true;
            }
            ModifierOp::AxRole(next) => role = Some(*next),
            ModifierOp::AxName(next) => name = Some(next.as_str()),
            ModifierOp::WhenState { ops: inner, .. } => nested.push(inner.as_slice()),
            _ => {}
        }
    }

    if intent == Some(ActionIntent::Destructive) && confirm_shortcut {
        return Err(invalid_mod(
            "destructive ActionIntent cannot bind Enter or Space shortcut inside WhenState (EI-07)",
        ));
    }
    if role.is_some_and(Role::is_interactive) && name.is_some_and(|n| n.trim().is_empty()) {
        return Err(FormaError::MissingAccessibleName { node });
    }

    for inner in nested {
        validate_when_state_invariants(node, inner, intent, confirm_shortcut, role, name)?;
    }
    Ok(())
}

/// 按声明序(左到右,由外向内)折算 [`Modifier`] 并强制校验 `EI-01..08` 不变式。
///
/// `node` 用于在 `EI-08` 违规时携带真实节点句柄返回
/// `FormaError::MissingAccessibleName { node }`。
pub fn fold_modifiers(
    node: NodeId,
    modifier: &Modifier,
    outer_radii: [f32; 4],
    min_hit_px: f32,
    reduced_motion: bool,
) -> Result<FoldedNode, FormaError> {
    fold_modifier_ops(node, &modifier.ops, outer_radii, min_hit_px, reduced_motion)
}

pub(crate) fn fold_modifier_ops(
    node: NodeId,
    ops: &[ModifierOp],
    outer_radii: [f32; 4],
    min_hit_px: f32,
    reduced_motion: bool,
) -> Result<FoldedNode, FormaError> {
    for r in outer_radii {
        require_non_neg_finite(r, "outer_radii")?;
    }
    let min_hit_floor_px = require_non_neg_finite(min_hit_px, "min_hit_px")?;

    let mut out = FoldedNode {
        min_hit_floor_px,
        resolved_radii: outer_radii,
        ..FoldedNode::default()
    };
    let mut cursor = LayerCursor {
        paint_inset: Insets::zero(),
        layout_inset: Insets::zero(),
        active_radii: outer_radii,
    };

    for op in ops {
        validate_op_recursive(op, 0)?;
        match op {
            ModifierOp::Width(s) => out.width = Some(*s),
            ModifierOp::Height(s) => out.height = Some(*s),
            ModifierOp::MinSize { width, height } => {
                out.min_width = Some(*width);
                out.min_height = Some(*height);
            }
            ModifierOp::MaxSize { width, height } => {
                out.max_width = Some(*width);
                out.max_height = Some(*height);
            }
            ModifierOp::AspectRatio(r) => out.aspect_ratio = Some(*r),
            ModifierOp::Padding(p) => {
                cursor.paint_inset = cursor.paint_inset + *p;
                cursor.layout_inset = cursor.layout_inset + *p;
                out.padding = cursor.layout_inset;
            }
            ModifierOp::Margin(m) => {
                // 外边距处于不可绘制的盒外空间,不推进 paint_inset。
                out.margin = out.margin + *m;
            }
            ModifierOp::Gap(g) => out.gap = Some(*g),
            ModifierOp::Direction(d) => out.direction = Some(*d),
            ModifierOp::Flex {
                grow,
                shrink,
                basis,
                wrap,
            } => {
                if grow.is_some() {
                    out.flex_grow = *grow;
                }
                if shrink.is_some() {
                    out.flex_shrink = *shrink;
                }
                if basis.is_some() {
                    out.flex_basis = *basis;
                }
                if wrap.is_some() {
                    out.flex_wrap = *wrap;
                }
            }
            ModifierOp::Align {
                items,
                justify,
                align_self,
            } => {
                if items.is_some() {
                    out.align_items = *items;
                }
                if justify.is_some() {
                    out.justify_content = *justify;
                }
                if align_self.is_some() {
                    out.align_self = *align_self;
                }
            }
            ModifierOp::Scroll { axis, offset } => {
                out.scroll_axis = Some(*axis);
                if offset.is_some() {
                    out.scroll_offset = *offset;
                }
            }
            ModifierOp::ZIndex(z) => out.z_index = Some(*z),
            ModifierOp::ContentClamp { max_ch } => out.content_clamp_ch = Some(*max_ch),
            ModifierOp::Grid(spec) => out.grid = Some(spec.clone()),
            ModifierOp::Background(color) => out.paint_layers.push(PaintLayer {
                inset: cursor.paint_inset,
                radii: cursor.active_radii,
                kind: PaintLayerKind::Background(*color),
            }),
            ModifierOp::Foreground(color) => out.foreground = Some(*color),
            ModifierOp::Surface(role) => out.paint_layers.push(PaintLayer {
                inset: cursor.paint_inset,
                radii: cursor.active_radii,
                kind: PaintLayerKind::Surface(*role),
            }),
            ModifierOp::Border(spec) => out.paint_layers.push(PaintLayer {
                inset: cursor.paint_inset,
                radii: cursor.active_radii,
                kind: PaintLayerKind::Border(*spec),
            }),
            ModifierOp::CornerRadius(RadiusSpec::Explicit(radii)) => {
                cursor.active_radii = *radii;
                out.resolved_radii = *radii;
            }
            ModifierOp::CornerRadius(RadiusSpec::Concentric { min_radius }) => {
                let resolved =
                    compute_concentric_radii(outer_radii, cursor.paint_inset, *min_radius);
                cursor.active_radii = resolved;
                out.resolved_radii = resolved;
            }
            ModifierOp::Shadow(spec) => out.paint_layers.push(PaintLayer {
                inset: cursor.paint_inset,
                radii: cursor.active_radii,
                kind: PaintLayerKind::Shadow(*spec),
            }),
            ModifierOp::Opacity(v) => out.opacity = *v,
            ModifierOp::Clip(shape) => out.paint_layers.push(PaintLayer {
                inset: cursor.paint_inset,
                radii: cursor.active_radii,
                kind: PaintLayerKind::Clip(*shape),
            }),
            ModifierOp::WhenState { state, ops } => {
                out.when_state
                    .push((*state, collapse_when_state_ops(ops, reduced_motion)));
            }
            ModifierOp::Command(id) => out.commands.push(*id),
            ModifierOp::BindCallback { event, id } => out.callbacks.push((*event, *id)),
            ModifierOp::Drag {
                axis,
                threshold_dp,
                command,
                callback,
            } => out.drags.push((*axis, *threshold_dp, *command, *callback)),
            ModifierOp::Gesture { kind, callback } => out.gestures.push((*kind, *callback)),
            ModifierOp::Shortcut { chord, command } => out.shortcuts.push((*chord, *command)),
            ModifierOp::ActionIntent(intent) => out.action_intent = Some(*intent),
            ModifierOp::AgentAction {
                name,
                description,
                risk,
            } => out
                .agent_actions
                .push((name.clone(), description.clone(), *risk)),
            ModifierOp::Cursor(kind) => out.cursor = Some(*kind),
            ModifierOp::HitSlop(insets) => out.effective_hit_slop = *insets,
            ModifierOp::Transition(spec) => {
                if let Some(kept) = collapse_transition(*spec, reduced_motion) {
                    out.transitions.push(kept);
                }
            }
            ModifierOp::AxRole(role) => out.ax_role = Some(*role),
            ModifierOp::AxName(name) => out.ax_name = Some(name.clone()),
            ModifierOp::AxStates { set, clear } => {
                // `clear` wins deterministically on any overlapping bits.
                let effective_set = set.minus(*clear);
                out.ax_states_set = out.ax_states_set.union(effective_set).minus(*clear);
                out.ax_states_clear = out.ax_states_clear.union(*clear).minus(effective_set);
            }
            ModifierOp::AxLive(region) => out.ax_live = Some(*region),
            ModifierOp::FocusOrder(order) => out.focus_order = Some(*order),
            ModifierOp::Focusable(focusable) => out.focusable = Some(*focusable),
            ModifierOp::FocusTrap(trap) => out.focus_trap = *trap,
            ModifierOp::EnvOverride(item) => out.env_overrides.push(item.clone()),
            ModifierOp::CustomPaint(spec) => out.paint_layers.push(PaintLayer {
                inset: cursor.paint_inset,
                radii: cursor.active_radii,
                kind: PaintLayerKind::CustomPaint(spec.clone()),
            }),
        }
    }

    // EI-07:破坏性意图禁止绑定 Enter / Space 快捷键(防误触确认)。
    let top_confirm_shortcut = out
        .shortcuts
        .iter()
        .any(|(chord, _)| matches!(chord.key, Key::Enter | Key::Space));
    if out.action_intent == Some(ActionIntent::Destructive) && top_confirm_shortcut {
        return Err(invalid_mod(
            "destructive ActionIntent cannot bind Enter or Space shortcut (EI-07)",
        ));
    }

    // EI-08:交互角色显式设置了空名称或纯空白名称时直接拒绝。
    if let Some(role) = out.ax_role
        && role.is_interactive()
        && out.ax_name.as_deref().is_some_and(|n| n.trim().is_empty())
    {
        return Err(FormaError::MissingAccessibleName { node });
    }

    // WhenState 内外组合均须满足 EI-07 与 EI-08。
    for (_, ops) in &out.when_state {
        validate_when_state_invariants(
            node,
            ops,
            out.action_intent,
            top_confirm_shortcut,
            out.ax_role,
            out.ax_name.as_deref(),
        )?;
    }

    // 零包装快路径:至多 1 层绘制层且内缩为零。
    out.uses_fast_path =
        out.paint_layers.len() <= 1 && out.paint_layers.iter().all(|l| l.inset == Insets::zero());

    Ok(out)
}

#[cfg(test)]
#[allow(clippy::unwrap_used, clippy::expect_used)]
mod tests {
    use super::*;

    fn test_node() -> NodeId {
        NodeId {
            index: 1,
            generation: 0,
        }
    }

    #[test]
    fn modifier_padding_background_order_semantics() {
        let a = Modifier::new()
            .padding(Insets::all(16.0))
            .background(ColorSpec::Literal([255, 0, 0, 255]));
        let b = Modifier::new()
            .background(ColorSpec::Literal([255, 0, 0, 255]))
            .padding(Insets::all(16.0));
        let fa = fold_modifiers(test_node(), &a, [0.0; 4], 44.0, false).unwrap();
        let fb = fold_modifiers(test_node(), &b, [0.0; 4], 44.0, false).unwrap();
        assert_eq!(fa.paint_layers[0].inset, Insets::all(16.0));
        assert!(!fa.uses_fast_path);
        assert_eq!(fb.paint_layers[0].inset, Insets::zero());
        assert!(
            fb.uses_fast_path,
            "single paint layer at zero inset uses fast path"
        );
    }

    #[test]
    fn modifier_concentric_radius_and_hit_slop_invariants() {
        let node = test_node();
        let m = Modifier::new()
            .padding(Insets::all(8.0))
            .corner_radius(RadiusSpec::Concentric { min_radius: 4.0 })
            .ax_role(Role::Button)
            .ax_name("Tap")
            .hit_slop(Insets::zero());
        let f = fold_modifiers(node, &m, [20.0; 4], 44.0, false).unwrap();
        assert_eq!(f.resolved_radii, [12.0; 4]);
        assert!(f.min_hit_floor_px >= 44.0);

        // Empty AxName on interactive role MUST fail (EI-08), regardless of order.
        let bad = Modifier::new().ax_role(Role::Button).ax_name("");
        assert!(matches!(
            fold_modifiers(node, &bad, [0.0; 4], 44.0, false),
            Err(FormaError::MissingAccessibleName { node: err_node }) if err_node == node
        ));
        let bad_rev = Modifier::new().ax_name("").ax_role(Role::Button);
        assert!(matches!(
            fold_modifiers(node, &bad_rev, [0.0; 4], 44.0, false),
            Err(FormaError::MissingAccessibleName { node: err_node }) if err_node == node
        ));

        // Destructive intent rejects Enter and Space shortcuts (EI-07), regardless of order.
        for key in [Key::Enter, Key::Space] {
            let chord = KeyChord {
                primary: false,
                shift: false,
                alt: false,
                key,
            };
            let dest = Modifier::new()
                .action_intent(ActionIntent::Destructive)
                .shortcut(chord, CommandId::from_name("del"));
            assert!(fold_modifiers(node, &dest, [0.0; 4], 44.0, false).is_err());

            let dest_rev = Modifier::new()
                .shortcut(chord, CommandId::from_name("del"))
                .action_intent(ActionIntent::Destructive);
            assert!(fold_modifiers(node, &dest_rev, [0.0; 4], 44.0, false).is_err());
        }
    }

    #[test]
    fn modifier_margin_does_not_inset_paint_and_multiple_layers_exit_fast_path() {
        let m = Modifier::new()
            .margin(Insets::all(20.0))
            .surface(SurfaceRole::Elevated)
            .border(BorderSpec::role(1.0, ColorRole::Border))
            .padding(Insets::all(12.0));
        let f = fold_modifiers(test_node(), &m, [0.0; 4], 44.0, false).unwrap();
        assert_eq!(f.margin, Insets::all(20.0));
        assert_eq!(f.padding, Insets::all(12.0));
        assert_eq!(f.paint_layers.len(), 2);
        assert_eq!(f.paint_layers[0].inset, Insets::zero());
        assert_eq!(f.paint_layers[1].inset, Insets::zero());
        assert!(!f.uses_fast_path);
    }

    #[test]
    fn modifier_reduced_motion_collapses_spatial_transitions_only() {
        let spatial_only = ModifierTransition::Spring {
            property_mask: TRANSITION_TRANSLATE | TRANSITION_SCALE,
            spec: SpringSpec::from_milli(840, 300),
        };
        let mixed = ModifierTransition::LinearMs {
            property_mask: TRANSITION_TRANSLATE | TRANSITION_OPACITY,
            duration_ms: 200,
        };
        let m = Modifier::new().transition(spatial_only).transition(mixed);

        let full = fold_modifiers(test_node(), &m, [0.0; 4], 44.0, false).unwrap();
        assert_eq!(full.transitions.len(), 2);

        let reduced = fold_modifiers(test_node(), &m, [0.0; 4], 44.0, true).unwrap();
        assert_eq!(
            reduced.transitions,
            vec![ModifierTransition::LinearMs {
                property_mask: TRANSITION_OPACITY,
                duration_ms: 200,
            }]
        );
    }

    #[test]
    fn modifier_rejects_invalid_dimensions_and_deep_when_state() {
        let node = test_node();
        for bad in [
            Modifier::new().width(SizeSpec::Fixed(-1.0)),
            Modifier::new().height(SizeSpec::Fixed(f32::NAN)),
            Modifier::new().aspect_ratio(0.0),
            Modifier::new().aspect_ratio(-1.0),
            Modifier::new().padding(Insets::all(-2.0)),
            Modifier::new().border(BorderSpec::literal(-0.5, [0, 0, 0, 255])),
            Modifier::new().opacity(1.5),
            Modifier::new().env(EnvOverride::TextScale(0.0)),
            Modifier::new().when_state(VisualStateSelector::Hovered, |m| {
                m.when_state(VisualStateSelector::Focused, |m| {
                    m.when_state(VisualStateSelector::Pressed, |m| m.opacity(0.5))
                })
            }),
        ] {
            assert!(
                fold_modifiers(node, &bad, [0.0; 4], 44.0, false).is_err(),
                "expected invalid modifier to fail: {bad:?}"
            );
        }

        // Depth 2 is allowed.
        let ok_depth2 = Modifier::new().when_state(VisualStateSelector::Hovered, |m| {
            m.when_state(VisualStateSelector::Focused, |m| m.opacity(0.8))
        });
        assert!(fold_modifiers(node, &ok_depth2, [0.0; 4], 44.0, false).is_ok());
    }

    #[test]
    fn modifier_when_state_closes_ei05_ei07_and_ei08_gaps() {
        let node = test_node();

        // EI-05: reduced_motion collapses spatial transitions inside WhenState (including depth 2).
        let spatial_only = ModifierTransition::Spring {
            property_mask: TRANSITION_TRANSLATE | TRANSITION_SCALE,
            spec: SpringSpec::from_milli(840, 300),
        };
        let mixed = ModifierTransition::LinearMs {
            property_mask: TRANSITION_SCALE | TRANSITION_OPACITY,
            duration_ms: 150,
        };
        let m_motion = Modifier::new().when_state(VisualStateSelector::Hovered, |m| {
            m.transition(spatial_only)
                .transition(mixed)
                .when_state(VisualStateSelector::Focused, |inner| {
                    inner.transition(spatial_only)
                })
        });
        let reduced = fold_modifiers(node, &m_motion, [0.0; 4], 44.0, true).unwrap();
        let (_, hovered_ops) = &reduced.when_state[0];
        assert_eq!(hovered_ops.len(), 2);
        assert_eq!(
            hovered_ops[0],
            ModifierOp::Transition(ModifierTransition::LinearMs {
                property_mask: TRANSITION_OPACITY,
                duration_ms: 150,
            })
        );
        match &hovered_ops[1] {
            ModifierOp::WhenState { ops, .. } => assert!(
                ops.is_empty(),
                "depth-2 spatial transition must collapse under reduced_motion"
            ),
            other => panic!("expected nested WhenState, got {other:?}"),
        }

        // EI-07: destructive ActionIntent + Enter/Space shortcut inside WhenState and cross-scope.
        for key in [Key::Enter, Key::Space] {
            let chord = KeyChord {
                primary: false,
                shift: false,
                alt: false,
                key,
            };
            let cmd = CommandId::from_name("danger");
            let both_inner = Modifier::new().when_state(VisualStateSelector::Hovered, |m| {
                m.action_intent(ActionIntent::Destructive)
                    .shortcut(chord, cmd)
            });
            assert!(
                fold_modifiers(node, &both_inner, [0.0; 4], 44.0, false).is_err(),
                "EI-07 must reject destructive + {key:?} inside WhenState"
            );
            let outer_intent = Modifier::new()
                .action_intent(ActionIntent::Destructive)
                .when_state(VisualStateSelector::Focused, |m| m.shortcut(chord, cmd));
            assert!(
                fold_modifiers(node, &outer_intent, [0.0; 4], 44.0, false).is_err(),
                "EI-07 must reject outer destructive + inner {key:?}"
            );
            let outer_shortcut = Modifier::new()
                .shortcut(chord, cmd)
                .when_state(VisualStateSelector::Pressed, |m| {
                    m.action_intent(ActionIntent::Destructive)
                });
            assert!(
                fold_modifiers(node, &outer_shortcut, [0.0; 4], 44.0, false).is_err(),
                "EI-07 must reject outer {key:?} + inner destructive"
            );
        }

        // EI-08: whitespace-only AxName on interactive role (top-level, inner, and cross-scope).
        for bad in [
            Modifier::new().ax_role(Role::Button).ax_name("   \t\n"),
            Modifier::new().when_state(VisualStateSelector::Hovered, |m| {
                m.ax_role(Role::Button).ax_name("   ")
            }),
            Modifier::new()
                .ax_role(Role::Button)
                .when_state(VisualStateSelector::Focused, |m| m.ax_name("  ")),
            Modifier::new()
                .ax_name("\t ")
                .when_state(VisualStateSelector::Pressed, |m| m.ax_role(Role::Link)),
            Modifier::new().when_state(VisualStateSelector::Hovered, |m| {
                m.ax_role(Role::Button)
                    .when_state(VisualStateSelector::Focused, |inner| inner.ax_name(""))
            }),
        ] {
            assert!(
                matches!(
                    fold_modifiers(node, &bad, [0.0; 4], 44.0, false),
                    Err(FormaError::MissingAccessibleName { node: err_node }) if err_node == node
                ),
                "EI-08 must reject empty/whitespace AxName: {bad:?}"
            );
        }
    }

    #[test]
    fn modifier_ax_states_overlap_clear_wins() {
        let node = test_node();
        let m = Modifier::new().ax_states(
            AxStates::FOCUSED.union(AxStates::DISABLED),
            AxStates::DISABLED,
        );
        let folded = fold_modifiers(node, &m, [0.0; 4], 44.0, false).unwrap();
        assert_eq!(folded.ax_states_set, AxStates::FOCUSED);
        assert_eq!(folded.ax_states_clear, AxStates::DISABLED);

        // Prior set bit is also overridden by a later overlapping clear.
        let m2 = Modifier::new()
            .ax_states(AxStates::CHECKED, AxStates::default())
            .ax_states(AxStates::CHECKED, AxStates::CHECKED);
        let folded2 = fold_modifiers(node, &m2, [0.0; 4], 44.0, false).unwrap();
        assert_eq!(folded2.ax_states_set, AxStates::default());
        assert_eq!(folded2.ax_states_clear, AxStates::CHECKED);
    }
}
