//! `FUIC` v2 / `FUEV` v2 单一真相源线协议模式与编译期穷举编解码表(`SPEC-V2-02` §4.3)。
//!
//! 本模块不依赖 `forma-design`:`TextRole`、`PartId` 与 `IconId` 的只增 `u16`
//! 线鉴别值由本表镜像,并在 L4 `forma-cli codegen-ir --check` 中直接对照
//! `forma-design` 防止漂移。`Role` 字节序严格对齐 `ir.rs` v1 以保持向后兼容。

use forma_kernel::{
    ActionIntent, AxStates, ColorRole, FormaError, Key, RiskTier, Role, SurfaceRole,
};

use crate::engine::OverlayKind;

/// `FUIC` v2 命令批次魔数。
pub const FUIC_MAGIC: &[u8; 4] = b"FUIC";
/// `FUIC` v2 协议版本号。
pub const FUIC_VERSION_V2: u8 = 2;
/// `FUIC` v2 保留标志位默认值。
pub const FUIC_V2_FLAGS_DEFAULT: u8 = 0;
/// `FUIC` v2 固定头字节长度(`magic[4] + version: u8 + flags: u8 + count: u32 LE`)。
pub const FUIC_V2_HEADER_LEN: usize = 10;

/// `FUEV` v2 事件回传帧魔数。
pub const FUEV_MAGIC: &[u8; 4] = b"FUEV";
/// `FUEV` v2 协议版本号。
pub const FUEV_VERSION_V2: u8 = 2;
/// `FUEV` v2 保留标志位默认值。
pub const FUEV_V2_FLAGS_DEFAULT: u8 = 0;
/// `FUEV` v2 固定头字节长度(`magic[4] + version: u8 + flags: u8 + count: u32 LE`)。
pub const FUEV_V2_HEADER_LEN: usize = 10;

/// 内核全部 14 个 `AxStates` 语义位掩码(`0..=13`)。
pub const ALL_AX_STATES_MASK: u16 = 0x3FFF;
/// `ModifierOp::WhenState` 最大嵌套深度(`SPEC-V2-02` §4.3)。
pub const MAX_WHEN_STATE_DEPTH: usize = 2;
/// `IconId::Custom(u32)` 在 `u16` 线表中的保留扩展标记。
pub const ICON_CUSTOM_TAG: u16 = 0xFFFF;

/// 内核全部 14 个 `AxStates` 位与名称映射(用于代码生成与位校验)。
pub const AX_STATE_BITS: &[(u8, &str)] = &[
    (0, "FOCUSED"),
    (1, "DISABLED"),
    (2, "CHECKED"),
    (3, "EXPANDED"),
    (4, "SELECTED"),
    (5, "REQUIRED"),
    (6, "READONLY"),
    (7, "MULTISELECTABLE"),
    (8, "INVALID"),
    (9, "BUSY"),
    (10, "PRESSED"),
    (11, "INDETERMINATE"),
    (12, "HAS_POPUP"),
    (13, "MODAL"),
];

const ALL_AX_STATE_FLAGS: [AxStates; 14] = [
    AxStates::FOCUSED,
    AxStates::DISABLED,
    AxStates::CHECKED,
    AxStates::EXPANDED,
    AxStates::SELECTED,
    AxStates::REQUIRED,
    AxStates::READONLY,
    AxStates::MULTISELECTABLE,
    AxStates::INVALID,
    AxStates::BUSY,
    AxStates::PRESSED,
    AxStates::INDETERMINATE,
    AxStates::HAS_POPUP,
    AxStates::MODAL,
];

// 编译期断言:14 个内核 AxStates 常量恰好覆盖 0x3FFF 且无遗漏或越界。
const _: () = {
    let mut mask = 0u16;
    let mut i = 0usize;
    while i < ALL_AX_STATE_FLAGS.len() {
        mask |= ALL_AX_STATE_FLAGS[i].bits();
        i += 1;
    }
    assert!(mask == ALL_AX_STATES_MASK);
};

/// 客户端节点句柄(`UiCommandV2` IR 内部 ID,执行器映射为活 [`NodeId`])。
#[derive(Copy, Clone, Debug, Eq, PartialEq, Ord, PartialOrd, Hash)]
pub struct CommandNodeId(pub u32);

/// Flex 主轴方向。
#[derive(Copy, Clone, Debug, Eq, PartialEq)]
#[repr(u8)]
pub enum LayoutDirection {
    /// 横排。
    Row = 0,
    /// 纵排。
    Column = 1,
}

/// Flex 交叉轴对齐。
#[derive(Copy, Clone, Debug, Eq, PartialEq)]
#[repr(u8)]
pub enum LayoutAlign {
    /// 拉伸(默认)。
    Stretch = 0,
    /// 起点。
    Start = 1,
    /// 居中。
    Center = 2,
    /// 终点。
    End = 3,
}

/// Flex 主轴对齐。
#[derive(Copy, Clone, Debug, Eq, PartialEq)]
#[repr(u8)]
pub enum LayoutJustify {
    /// 起点(默认)。
    Start = 0,
    /// 居中。
    Center = 1,
    /// 终点。
    End = 2,
    /// 两端对齐。
    SpaceBetween = 3,
    /// 环绕均分对齐。
    SpaceAround = 4,
}

/// `LayoutDirection` 线字节与名称表(`0..=1`)。
pub const LAYOUT_DIRECTION_DISCRIMINANTS: &[(u8, &str)] = &[(0, "Row"), (1, "Column")];

/// `LayoutAlign` 线字节与名称表(`0..=3`)。
pub const LAYOUT_ALIGN_DISCRIMINANTS: &[(u8, &str)] =
    &[(0, "Stretch"), (1, "Start"), (2, "Center"), (3, "End")];

/// `LayoutJustify` 线字节与名称表(`0..=4`)。
pub const LAYOUT_JUSTIFY_DISCRIMINANTS: &[(u8, &str)] = &[
    (0, "Start"),
    (1, "Center"),
    (2, "End"),
    (3, "SpaceBetween"),
    (4, "SpaceAround"),
];

/// 编译期穷举编码 `LayoutDirection` 为 `FUIC` 线字节。
#[must_use]
pub const fn encode_layout_direction(dir: LayoutDirection) -> u8 {
    match dir {
        LayoutDirection::Row => 0,
        LayoutDirection::Column => 1,
    }
}

/// 从 `FUIC` 线字节解码 `LayoutDirection`。
pub fn decode_layout_direction(byte: u8) -> Result<LayoutDirection, FormaError> {
    match byte {
        0 => Ok(LayoutDirection::Row),
        1 => Ok(LayoutDirection::Column),
        _ => Err(invalid_byte("LayoutDirection", u16::from(byte))),
    }
}

/// 编译期穷举编码 `LayoutAlign` 为 `FUIC` 线字节。
#[must_use]
pub const fn encode_layout_align(align: LayoutAlign) -> u8 {
    match align {
        LayoutAlign::Stretch => 0,
        LayoutAlign::Start => 1,
        LayoutAlign::Center => 2,
        LayoutAlign::End => 3,
    }
}

/// 从 `FUIC` 线字节解码 `LayoutAlign`。
pub fn decode_layout_align(byte: u8) -> Result<LayoutAlign, FormaError> {
    match byte {
        0 => Ok(LayoutAlign::Stretch),
        1 => Ok(LayoutAlign::Start),
        2 => Ok(LayoutAlign::Center),
        3 => Ok(LayoutAlign::End),
        _ => Err(invalid_byte("LayoutAlign", u16::from(byte))),
    }
}

/// 编译期穷举编码 `LayoutJustify` 为 `FUIC` 线字节。
#[must_use]
pub const fn encode_layout_justify(justify: LayoutJustify) -> u8 {
    match justify {
        LayoutJustify::Start => 0,
        LayoutJustify::Center => 1,
        LayoutJustify::End => 2,
        LayoutJustify::SpaceBetween => 3,
        LayoutJustify::SpaceAround => 4,
    }
}

/// 从 `FUIC` 线字节解码 `LayoutJustify`。
pub fn decode_layout_justify(byte: u8) -> Result<LayoutJustify, FormaError> {
    match byte {
        0 => Ok(LayoutJustify::Start),
        1 => Ok(LayoutJustify::Center),
        2 => Ok(LayoutJustify::End),
        3 => Ok(LayoutJustify::SpaceBetween),
        4 => Ok(LayoutJustify::SpaceAround),
        _ => Err(invalid_byte("LayoutJustify", u16::from(byte))),
    }
}

/// `NodeKindV2` 线字节与名称表(`0..=6`)。
pub const NODE_KIND_V2_DISCRIMINANTS: &[(u8, &str)] = &[
    (0, "View"),
    (1, "Text"),
    (2, "Button"),
    (3, "Input"),
    (4, "Checkbox"),
    (5, "Radio"),
    (6, "Overlay"),
];

/// `Role` 线字节与名称表(`0..=26`,对齐 `ir.rs` 历史顺序)。
pub const ROLE_DISCRIMINANTS: &[(u8, &str)] = &[
    (0, "Generic"),
    (1, "Button"),
    (2, "TextInput"),
    (3, "Switch"),
    (4, "Checkbox"),
    (5, "Radio"),
    (6, "Link"),
    (7, "Slider"),
    (8, "Tab"),
    (9, "TabPanel"),
    (10, "Dialog"),
    (11, "Image"),
    (12, "Text"),
    (13, "Heading"),
    (14, "List"),
    (15, "ListItem"),
    (16, "Navigation"),
    (17, "ProgressBar"),
    (18, "Alert"),
    (19, "Menu"),
    (20, "MenuItem"),
    (21, "Tree"),
    (22, "Grid"),
    (23, "ComboBox"),
    (24, "Tooltip"),
    (25, "TabList"),
    (26, "Status"),
];

/// `ColorRole` 线字节与名称表(`0..=12`)。
pub const COLOR_ROLE_DISCRIMINANTS: &[(u8, &str)] = &[
    (0, "Background"),
    (1, "Surface"),
    (2, "Elevated"),
    (3, "Text"),
    (4, "TextMuted"),
    (5, "Accent"),
    (6, "OnAccent"),
    (7, "Danger"),
    (8, "Border"),
    (9, "FocusRing"),
    (10, "Success"),
    (11, "Warning"),
    (12, "Info"),
];

/// `SurfaceRole` 线字节与名称表(`0..=4`)。
pub const SURFACE_ROLE_DISCRIMINANTS: &[(u8, &str)] = &[
    (0, "Canvas"),
    (1, "Elevated"),
    (2, "Chrome"),
    (3, "Transient"),
    (4, "Scrim"),
];

/// `Key` 线字节与名称表(`0..=11`)。
pub const KEY_DISCRIMINANTS: &[(u8, &str)] = &[
    (0, "Tab"),
    (1, "Enter"),
    (2, "Space"),
    (3, "Escape"),
    (4, "ArrowUp"),
    (5, "ArrowDown"),
    (6, "ArrowLeft"),
    (7, "ArrowRight"),
    (8, "Home"),
    (9, "End"),
    (10, "Backspace"),
    (11, "Delete"),
];

/// `OverlayKind` 线字节与名称表(`0..=4`)。
pub const OVERLAY_KIND_DISCRIMINANTS: &[(u8, &str)] = &[
    (0, "Modal"),
    (1, "Popover"),
    (2, "Sheet"),
    (3, "Tooltip"),
    (4, "Toast"),
];

/// `TextRole` 只增 `u16` 线鉴别值表(镜像 `forma-design::TextRole`)。
pub const TEXT_ROLE_DISCRIMINANTS: &[(u16, &str)] = &[
    (0, "Display"),
    (1, "Headline"),
    (2, "Title"),
    (3, "Body"),
    (4, "Label"),
    (5, "Caption"),
    (6, "Mono"),
];

/// `PartId` 只增 `u16` 线鉴别值表(镜像 `forma-design::PartId` 声明序)。
pub const PART_ID_DISCRIMINANTS: &[(u16, &str)] = &[
    (0, "Root"),
    (1, "Header"),
    (2, "Title"),
    (3, "Subtitle"),
    (4, "Body"),
    (5, "Footer"),
    (6, "Leading"),
    (7, "Trailing"),
    (8, "Trigger"),
    (9, "Indicator"),
    (10, "CloseButton"),
    (11, "Popup"),
    (12, "Scrim"),
    (13, "Item"),
    (14, "ItemActive"),
    (15, "Empty"),
    (16, "Track"),
    (17, "BufferTrack"),
    (18, "FillTrack"),
    (19, "Thumb"),
    (20, "Handle"),
    (21, "Row"),
    (22, "RowSelected"),
    (23, "Cell"),
    (24, "HeaderCell"),
    (25, "Gutter"),
    (26, "TabList"),
    (27, "Tab"),
    (28, "TabPanel"),
    (29, "Chevron"),
    (30, "SearchInput"),
    (31, "Separator"),
];

/// `IconId` 只增 `u16` 线鉴别值表(镜像 `forma-design::IconId` 25 个内置图标)。
pub const ICON_ID_DISCRIMINANTS: &[(u16, &str)] = &[
    (0, "Check"),
    (1, "Minus"),
    (2, "Plus"),
    (3, "Close"),
    (4, "ChevronUp"),
    (5, "ChevronDown"),
    (6, "ChevronLeft"),
    (7, "ChevronRight"),
    (8, "ArrowUp"),
    (9, "ArrowDown"),
    (10, "Search"),
    (11, "MoreHorizontal"),
    (12, "MoreVertical"),
    (13, "Info"),
    (14, "Warning"),
    (15, "Error"),
    (16, "Success"),
    (17, "Calendar"),
    (18, "Folder"),
    (19, "FolderOpen"),
    (20, "File"),
    (21, "Copy"),
    (22, "Trash"),
    (23, "Settings"),
    (24, "Globe"),
];

/// `FUIC` v2 命令帧标签表(`0x01..=0x0A`,`SPEC-V2-02` §4.3)。
pub const FUIC_V2_CMD_TAGS: &[(u8, &str)] = &[
    (0x01, "CreateNode"),
    (0x02, "SetModifiers"),
    (0x03, "SetText"),
    (0x04, "InsertChild"),
    (0x05, "RemoveSubtree"),
    (0x06, "OverlayOp"),
    (0x07, "DragOp"),
    (0x08, "SetEnv"),
    (0x09, "BindCommand"),
    (0x0A, "Commit"),
];

/// `FUEV` v2 事件回传帧标签表(`0x01..=0x05`,`SPEC-V2-02` §4.3)。
pub const FUEV_V2_EVENT_TAGS: &[(u8, &str)] = &[
    (0x01, "Command"),
    (0x02, "Callback"),
    (0x03, "Drag"),
    (0x04, "OverlayClosed"),
    (0x05, "KeyShortcut"),
];

/// `ModifierOp` 线标签表(覆盖全部 42 个 `ModifierOp` 变体,`SPEC-V2-02` §4.3)。
pub const MODIFIER_OP_TAGS: &[(u8, &str)] = &[
    // Layout / Box Model (0x01..=0x0E)
    (0x01, "Width"),
    (0x02, "Height"),
    (0x03, "MinSize"),
    (0x04, "MaxSize"),
    (0x05, "AspectRatio"),
    (0x06, "Padding"),
    (0x07, "Margin"),
    (0x08, "Gap"),
    (0x09, "Direction"),
    (0x0A, "Flex"),
    (0x0B, "Align"),
    (0x0C, "Scroll"),
    (0x0D, "ZIndex"),
    (0x0E, "ContentClamp"),
    // Visual / Surface (0x10..=0x17)
    (0x10, "Background"),
    (0x11, "Foreground"),
    (0x12, "Surface"),
    (0x13, "Border"),
    (0x14, "CornerRadius"),
    (0x15, "Shadow"),
    (0x16, "Opacity"),
    (0x17, "Clip"),
    // State (0x20)
    (0x20, "WhenState"),
    // Input / Command / Gesture / Shortcut (0x30..=0x38)
    (0x30, "Command"),
    (0x31, "BindCallback"),
    (0x32, "Drag"),
    (0x33, "Gesture"),
    (0x34, "Shortcut"),
    (0x35, "ActionIntent"),
    (0x36, "AgentAction"),
    (0x37, "Cursor"),
    (0x38, "HitSlop"),
    // Motion (0x40)
    (0x40, "Transition"),
    // AX (0x50..=0x56)
    (0x50, "AxRole"),
    (0x51, "AxName"),
    (0x52, "AxStates"),
    (0x53, "AxLive"),
    (0x54, "FocusOrder"),
    (0x55, "Focusable"),
    (0x56, "FocusTrap"),
    // Env (0x60)
    (0x60, "EnvOverride"),
    // Paint (0x70)
    (0x70, "CustomPaint"),
];

/// `FUIC` v2 节点种类(`0..=6`)。
#[derive(Copy, Clone, Debug, Eq, PartialEq, Hash)]
#[repr(u8)]
pub enum NodeKindV2 {
    /// 通用容器。
    View = 0,
    /// 文本叶子。
    Text = 1,
    /// 按钮控件。
    Button = 2,
    /// 文本输入框。
    Input = 3,
    /// 复选框。
    Checkbox = 4,
    /// 单选框。
    Radio = 5,
    /// 浮层门户节点。
    Overlay = 6,
}

fn invalid_byte(kind: &str, value: u16) -> FormaError {
    FormaError::InvalidOperation {
        reason: format!("invalid {kind} wire discriminant {value}"),
    }
}

/// 编译期穷举编码 `Role` 为 `FUIC` 线字节(对齐 `ir.rs` 历史编号)。
#[must_use]
pub const fn encode_role(role: Role) -> u8 {
    match role {
        Role::Generic => 0,
        Role::Button => 1,
        Role::TextInput => 2,
        Role::Switch => 3,
        Role::Checkbox => 4,
        Role::Radio => 5,
        Role::Link => 6,
        Role::Slider => 7,
        Role::Tab => 8,
        Role::TabPanel => 9,
        Role::Dialog => 10,
        Role::Image => 11,
        Role::Text => 12,
        Role::Heading => 13,
        Role::List => 14,
        Role::ListItem => 15,
        Role::Navigation => 16,
        Role::ProgressBar => 17,
        Role::Alert => 18,
        Role::Menu => 19,
        Role::MenuItem => 20,
        Role::Tree => 21,
        Role::Grid => 22,
        Role::ComboBox => 23,
        Role::Tooltip => 24,
        Role::TabList => 25,
        Role::Status => 26,
    }
}

/// 从 `FUIC` 线字节解码 `Role`。
pub fn decode_role(byte: u8) -> Result<Role, FormaError> {
    match byte {
        0 => Ok(Role::Generic),
        1 => Ok(Role::Button),
        2 => Ok(Role::TextInput),
        3 => Ok(Role::Switch),
        4 => Ok(Role::Checkbox),
        5 => Ok(Role::Radio),
        6 => Ok(Role::Link),
        7 => Ok(Role::Slider),
        8 => Ok(Role::Tab),
        9 => Ok(Role::TabPanel),
        10 => Ok(Role::Dialog),
        11 => Ok(Role::Image),
        12 => Ok(Role::Text),
        13 => Ok(Role::Heading),
        14 => Ok(Role::List),
        15 => Ok(Role::ListItem),
        16 => Ok(Role::Navigation),
        17 => Ok(Role::ProgressBar),
        18 => Ok(Role::Alert),
        19 => Ok(Role::Menu),
        20 => Ok(Role::MenuItem),
        21 => Ok(Role::Tree),
        22 => Ok(Role::Grid),
        23 => Ok(Role::ComboBox),
        24 => Ok(Role::Tooltip),
        25 => Ok(Role::TabList),
        26 => Ok(Role::Status),
        _ => Err(invalid_byte("Role", u16::from(byte))),
    }
}

/// 编译期穷举编码 `ColorRole` 为 `FUIC` 线字节。
#[must_use]
pub const fn encode_color_role(role: ColorRole) -> u8 {
    match role {
        ColorRole::Background => 0,
        ColorRole::Surface => 1,
        ColorRole::Elevated => 2,
        ColorRole::Text => 3,
        ColorRole::TextMuted => 4,
        ColorRole::Accent => 5,
        ColorRole::OnAccent => 6,
        ColorRole::Danger => 7,
        ColorRole::Border => 8,
        ColorRole::FocusRing => 9,
        ColorRole::Success => 10,
        ColorRole::Warning => 11,
        ColorRole::Info => 12,
    }
}

/// 从 `FUIC` 线字节解码 `ColorRole`。
pub fn decode_color_role(byte: u8) -> Result<ColorRole, FormaError> {
    match byte {
        0 => Ok(ColorRole::Background),
        1 => Ok(ColorRole::Surface),
        2 => Ok(ColorRole::Elevated),
        3 => Ok(ColorRole::Text),
        4 => Ok(ColorRole::TextMuted),
        5 => Ok(ColorRole::Accent),
        6 => Ok(ColorRole::OnAccent),
        7 => Ok(ColorRole::Danger),
        8 => Ok(ColorRole::Border),
        9 => Ok(ColorRole::FocusRing),
        10 => Ok(ColorRole::Success),
        11 => Ok(ColorRole::Warning),
        12 => Ok(ColorRole::Info),
        _ => Err(invalid_byte("ColorRole", u16::from(byte))),
    }
}

/// 编译期穷举编码 `SurfaceRole` 为 `FUIC` 线字节。
#[must_use]
pub const fn encode_surface_role(role: SurfaceRole) -> u8 {
    match role {
        SurfaceRole::Canvas => 0,
        SurfaceRole::Elevated => 1,
        SurfaceRole::Chrome => 2,
        SurfaceRole::Transient => 3,
        SurfaceRole::Scrim => 4,
    }
}

/// 从 `FUIC` 线字节解码 `SurfaceRole`。
pub fn decode_surface_role(byte: u8) -> Result<SurfaceRole, FormaError> {
    match byte {
        0 => Ok(SurfaceRole::Canvas),
        1 => Ok(SurfaceRole::Elevated),
        2 => Ok(SurfaceRole::Chrome),
        3 => Ok(SurfaceRole::Transient),
        4 => Ok(SurfaceRole::Scrim),
        _ => Err(invalid_byte("SurfaceRole", u16::from(byte))),
    }
}

/// 编码 `AxStates` 为 `u16` 位掩码。
#[must_use]
pub const fn encode_ax_states(states: AxStates) -> u16 {
    states.bits()
}

/// 从 `u16` 位掩码解码 `AxStates`,拒绝 `0x3FFF` 之外的任何保留位。
pub fn decode_ax_states(bits: u16) -> Result<AxStates, FormaError> {
    if bits & !ALL_AX_STATES_MASK != 0 {
        return Err(FormaError::InvalidOperation {
            reason: format!("invalid AxStates reserved bits in 0x{bits:04X}"),
        });
    }
    let mut out = AxStates::default();
    for flag in ALL_AX_STATE_FLAGS {
        if bits & flag.bits() != 0 {
            out = out.union(flag);
        }
    }
    Ok(out)
}

/// 编译期穷举编码 `Key` 为 `FUIC` 线字节。
#[must_use]
pub const fn encode_key(key: Key) -> u8 {
    match key {
        Key::Tab => 0,
        Key::Enter => 1,
        Key::Space => 2,
        Key::Escape => 3,
        Key::ArrowUp => 4,
        Key::ArrowDown => 5,
        Key::ArrowLeft => 6,
        Key::ArrowRight => 7,
        Key::Home => 8,
        Key::End => 9,
        Key::Backspace => 10,
        Key::Delete => 11,
    }
}

/// 从 `FUIC` 线字节解码 `Key`。
pub fn decode_key(byte: u8) -> Result<Key, FormaError> {
    match byte {
        0 => Ok(Key::Tab),
        1 => Ok(Key::Enter),
        2 => Ok(Key::Space),
        3 => Ok(Key::Escape),
        4 => Ok(Key::ArrowUp),
        5 => Ok(Key::ArrowDown),
        6 => Ok(Key::ArrowLeft),
        7 => Ok(Key::ArrowRight),
        8 => Ok(Key::Home),
        9 => Ok(Key::End),
        10 => Ok(Key::Backspace),
        11 => Ok(Key::Delete),
        _ => Err(invalid_byte("Key", u16::from(byte))),
    }
}

/// 编译期穷举编码 `NodeKindV2` 为 `FUIC` 线字节。
#[must_use]
pub const fn encode_node_kind_v2(kind: NodeKindV2) -> u8 {
    match kind {
        NodeKindV2::View => 0,
        NodeKindV2::Text => 1,
        NodeKindV2::Button => 2,
        NodeKindV2::Input => 3,
        NodeKindV2::Checkbox => 4,
        NodeKindV2::Radio => 5,
        NodeKindV2::Overlay => 6,
    }
}

/// 从 `FUIC` 线字节解码 `NodeKindV2`。
pub fn decode_node_kind_v2(byte: u8) -> Result<NodeKindV2, FormaError> {
    match byte {
        0 => Ok(NodeKindV2::View),
        1 => Ok(NodeKindV2::Text),
        2 => Ok(NodeKindV2::Button),
        3 => Ok(NodeKindV2::Input),
        4 => Ok(NodeKindV2::Checkbox),
        5 => Ok(NodeKindV2::Radio),
        6 => Ok(NodeKindV2::Overlay),
        _ => Err(invalid_byte("NodeKindV2", u16::from(byte))),
    }
}

/// 编译期穷举编码 `OverlayKind` 为 `FUIC` 线字节。
#[must_use]
pub const fn encode_overlay_kind(kind: OverlayKind) -> u8 {
    match kind {
        OverlayKind::Modal => 0,
        OverlayKind::Popover => 1,
        OverlayKind::Sheet => 2,
        OverlayKind::Tooltip => 3,
        OverlayKind::Toast => 4,
    }
}

/// 从 `FUIC` 线字节解码 `OverlayKind`。
pub fn decode_overlay_kind(byte: u8) -> Result<OverlayKind, FormaError> {
    match byte {
        0 => Ok(OverlayKind::Modal),
        1 => Ok(OverlayKind::Popover),
        2 => Ok(OverlayKind::Sheet),
        3 => Ok(OverlayKind::Tooltip),
        4 => Ok(OverlayKind::Toast),
        _ => Err(invalid_byte("OverlayKind", u16::from(byte))),
    }
}

/// 编译期穷举编码 `ActionIntent` 为 `FUIC` 线字节。
#[must_use]
pub const fn encode_action_intent(intent: ActionIntent) -> u8 {
    match intent {
        ActionIntent::Primary => 0,
        ActionIntent::Secondary => 1,
        ActionIntent::Destructive => 2,
    }
}

/// 从 `FUIC` 线字节解码 `ActionIntent`。
pub fn decode_action_intent(byte: u8) -> Result<ActionIntent, FormaError> {
    match byte {
        0 => Ok(ActionIntent::Primary),
        1 => Ok(ActionIntent::Secondary),
        2 => Ok(ActionIntent::Destructive),
        _ => Err(invalid_byte("ActionIntent", u16::from(byte))),
    }
}

/// 编译期穷举编码 `RiskTier` 为 `FUIC` 线字节。
#[must_use]
pub const fn encode_risk_tier(tier: RiskTier) -> u8 {
    match tier {
        RiskTier::ReadOnly => 0,
        RiskTier::ReversibleMutation => 1,
        RiskTier::Destructive => 2,
    }
}

/// 从 `FUIC` 线字节解码 `RiskTier`。
pub fn decode_risk_tier(byte: u8) -> Result<RiskTier, FormaError> {
    match byte {
        0 => Ok(RiskTier::ReadOnly),
        1 => Ok(RiskTier::ReversibleMutation),
        2 => Ok(RiskTier::Destructive),
        _ => Err(invalid_byte("RiskTier", u16::from(byte))),
    }
}

#[cfg(test)]
#[allow(clippy::unwrap_used, clippy::expect_used)]
mod tests {
    use std::collections::BTreeSet;

    use super::*;

    fn assert_unique_u8_tags(table: &[(u8, &str)], name: &str) {
        let mut tags = BTreeSet::new();
        let mut labels = BTreeSet::new();
        for (tag, label) in table {
            assert!(tags.insert(*tag), "duplicate tag 0x{tag:02X} in {name}");
            assert!(labels.insert(*label), "duplicate label {label} in {name}");
        }
    }

    fn assert_contiguous_u16_table(table: &[(u16, &str)], expected_len: usize, name: &str) {
        assert_eq!(table.len(), expected_len, "{name} len mismatch");
        for (idx, (tag, _)) in table.iter().enumerate() {
            assert_eq!(
                usize::from(*tag),
                idx,
                "{name} must be contiguous append-only at index {idx}"
            );
        }
    }

    #[test]
    fn ir_schema_covers_all_kernel_enums_and_rejects_invalid_bytes() {
        assert_eq!(FUIC_MAGIC, b"FUIC");
        assert_eq!(FUIC_VERSION_V2, 2);
        assert_eq!(FUIC_V2_FLAGS_DEFAULT, 0);
        assert_eq!(FUIC_V2_HEADER_LEN, 10);
        assert_eq!(FUEV_MAGIC, b"FUEV");
        assert_eq!(FUEV_VERSION_V2, 2);
        assert_eq!(FUEV_V2_FLAGS_DEFAULT, 0);
        assert_eq!(FUEV_V2_HEADER_LEN, 10);
        assert_eq!(ALL_AX_STATES_MASK, 0x3FFF);
        assert_eq!(MAX_WHEN_STATE_DEPTH, 2);
        assert_eq!(ICON_CUSTOM_TAG, 0xFFFF);

        assert_contiguous_u16_table(TEXT_ROLE_DISCRIMINANTS, 7, "TEXT_ROLE_DISCRIMINANTS");
        assert_contiguous_u16_table(PART_ID_DISCRIMINANTS, 32, "PART_ID_DISCRIMINANTS");
        assert_contiguous_u16_table(ICON_ID_DISCRIMINANTS, 25, "ICON_ID_DISCRIMINANTS");
        assert_eq!(AX_STATE_BITS.len(), 14);
        assert_eq!(ROLE_DISCRIMINANTS.len(), 27);
        assert_eq!(COLOR_ROLE_DISCRIMINANTS.len(), 13);
        assert_eq!(SURFACE_ROLE_DISCRIMINANTS.len(), 5);
        assert_eq!(KEY_DISCRIMINANTS.len(), 12);
        assert_eq!(NODE_KIND_V2_DISCRIMINANTS.len(), 7);
        assert_eq!(OVERLAY_KIND_DISCRIMINANTS.len(), 5);

        assert_unique_u8_tags(FUIC_V2_CMD_TAGS, "FUIC_V2_CMD_TAGS");
        assert_eq!(FUIC_V2_CMD_TAGS.len(), 10);
        assert_unique_u8_tags(FUEV_V2_EVENT_TAGS, "FUEV_V2_EVENT_TAGS");
        assert_eq!(FUEV_V2_EVENT_TAGS.len(), 5);
        assert_unique_u8_tags(MODIFIER_OP_TAGS, "MODIFIER_OP_TAGS");
        assert_eq!(MODIFIER_OP_TAGS.len(), 42);

        for b in 0u8..=26 {
            let role = decode_role(b).unwrap();
            assert_eq!(encode_role(role), b);
        }
        assert!(decode_role(27).is_err());

        for b in 0u8..=12 {
            let role = decode_color_role(b).unwrap();
            assert_eq!(encode_color_role(role), b);
        }
        assert!(decode_color_role(13).is_err());

        for b in 0u8..=4 {
            let role = decode_surface_role(b).unwrap();
            assert_eq!(encode_surface_role(role), b);
        }
        assert!(decode_surface_role(5).is_err());

        for b in 0u8..=11 {
            let key = decode_key(b).unwrap();
            assert_eq!(encode_key(key), b);
        }
        assert!(decode_key(12).is_err());

        for b in 0u8..=6 {
            let kind = decode_node_kind_v2(b).unwrap();
            assert_eq!(encode_node_kind_v2(kind), b);
        }
        assert!(decode_node_kind_v2(7).is_err());

        for b in 0u8..=4 {
            let kind = decode_overlay_kind(b).unwrap();
            assert_eq!(encode_overlay_kind(kind), b);
        }
        assert!(decode_overlay_kind(5).is_err());

        for b in 0u8..=2 {
            let intent = decode_action_intent(b).unwrap();
            assert_eq!(encode_action_intent(intent), b);
            let tier = decode_risk_tier(b).unwrap();
            assert_eq!(encode_risk_tier(tier), b);
        }
        assert!(decode_action_intent(3).is_err());
        assert!(decode_risk_tier(3).is_err());

        let states = decode_ax_states(0x3FFF).unwrap();
        assert_eq!(encode_ax_states(states), 0x3FFF);
        for bit in 0u16..14 {
            let single = 1u16 << bit;
            assert_eq!(encode_ax_states(decode_ax_states(single).unwrap()), single);
        }
        assert!(decode_ax_states(1 << 14).is_err());
        assert!(decode_ax_states(1 << 15).is_err());
    }

    #[test]
    fn ir_schema_role_bytes_match_v1_ir_backward_order() {
        assert_eq!(encode_role(Role::Generic), 0);
        assert_eq!(encode_role(Role::Button), 1);
        assert_eq!(encode_role(Role::TextInput), 2);
        assert_eq!(encode_role(Role::Switch), 3);
        assert_eq!(encode_role(Role::Checkbox), 4);
        assert_eq!(encode_role(Role::Radio), 5);
        assert_eq!(encode_role(Role::Link), 6);
        assert_eq!(encode_role(Role::Slider), 7);
        assert_eq!(encode_role(Role::Tab), 8);
        assert_eq!(encode_role(Role::TabPanel), 9);
        assert_eq!(encode_role(Role::Dialog), 10);
        assert_eq!(encode_role(Role::Image), 11);
        assert_eq!(encode_role(Role::Text), 12);
        assert_eq!(encode_role(Role::Heading), 13);
        assert_eq!(encode_role(Role::List), 14);
        assert_eq!(encode_role(Role::ListItem), 15);
        assert_eq!(encode_role(Role::Navigation), 16);
        assert_eq!(encode_role(Role::ProgressBar), 17);
        assert_eq!(encode_role(Role::Alert), 18);
        assert_eq!(encode_role(Role::Menu), 19);
        assert_eq!(encode_role(Role::MenuItem), 20);
        assert_eq!(encode_role(Role::Tree), 21);
        assert_eq!(encode_role(Role::Grid), 22);
        assert_eq!(encode_role(Role::ComboBox), 23);
        assert_eq!(encode_role(Role::Tooltip), 24);
        assert_eq!(encode_role(Role::TabList), 25);
        assert_eq!(encode_role(Role::Status), 26);
    }

    #[test]
    fn ir_schema_layout_discriminants_roundtrip_and_reject_invalid() {
        assert_eq!(LAYOUT_DIRECTION_DISCRIMINANTS.len(), 2);
        assert_eq!(LAYOUT_ALIGN_DISCRIMINANTS.len(), 4);
        assert_eq!(LAYOUT_JUSTIFY_DISCRIMINANTS.len(), 5);
        for b in 0u8..=1 {
            assert_eq!(
                encode_layout_direction(decode_layout_direction(b).unwrap()),
                b
            );
        }
        assert!(decode_layout_direction(2).is_err());
        for b in 0u8..=3 {
            assert_eq!(encode_layout_align(decode_layout_align(b).unwrap()), b);
        }
        assert!(decode_layout_align(4).is_err());
        for b in 0u8..=4 {
            assert_eq!(encode_layout_justify(decode_layout_justify(b).unwrap()), b);
        }
        assert!(decode_layout_justify(5).is_err());
    }
}
