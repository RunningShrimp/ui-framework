//! `FUIC` v2 / `FUEV` v2 单一真相源线协议模式与编译期穷举编解码表(`SPEC-V2-02` §4.3)。
//!
//! 本模块不依赖 `forma-design`:`TextRole`、`PartId` 与 `IconId` 的只增 `u16`
//! 线鉴别值由本表镜像,并在 L4 `forma-cli codegen-ir --check` 中直接对照
//! `forma-design` 防止漂移。`Role` 字节序严格对齐 `ir.rs` v1 以保持向后兼容。

use forma_kernel::{
    ActionIntent, AxStates, ColorRole, FormaError, Key, RiskTier, Role, SurfaceRole,
};

use crate::engine::OverlayKind;

/// `FUIC` 命令批次魔数。
pub const FUIC_MAGIC: &[u8; 4] = b"FUIC";
/// `FUIC` 协议版本号(线协议版本值保持 `2`)。
pub const FUIC_VERSION: u8 = 2;
/// `FUIC` 保留标志位默认值。
pub const FUIC_FLAGS_DEFAULT: u8 = 0;
/// `FUIC` 固定头字节长度(`magic[4] + version: u8 + flags: u8 + count: u32 LE`)。
pub const FUIC_HEADER_LEN: usize = 10;

/// `FUEV` 事件回传帧魔数。
pub const FUEV_MAGIC: &[u8; 4] = b"FUEV";
/// `FUEV` 协议版本号(线协议版本值保持 `2`)。
pub const FUEV_VERSION: u8 = 2;
/// `FUEV` 保留标志位默认值。
pub const FUEV_FLAGS_DEFAULT: u8 = 0;
/// `FUEV` 固定头字节长度(`magic[4] + version: u8 + flags: u8 + count: u32 LE`)。
pub const FUEV_HEADER_LEN: usize = 10;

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

/// 客户端节点句柄(`UiCommand` IR 内部 ID,执行器映射为活 [`NodeId`])。
#[derive(Copy, Clone, Debug, Eq, PartialEq, Ord, PartialOrd, Hash)]
pub struct CommandNodeId(pub u32);

/// 编译期生成 `#[repr(u8)]` 枚举(可选)、线鉴别值表与穷举编解码函数,消除三份重复表。
macro_rules! wire_enum {
    (
        $(#[$meta:meta])*
        pub enum $name:ident {
            $(
                $(#[$vmeta:meta])*
                $variant:ident = $val:literal
            ),+ $(,)?
        }
        table = $table:ident,
        encode = $encode:ident,
        decode = $decode:ident $(,)?
    ) => {
        $(#[$meta])*
        pub enum $name {
            $(
                $(#[$vmeta])*
                $variant = $val,
            )+
        }

        #[doc = concat!("`", stringify!($name), "` 线字节与名称表。")]
        pub const $table: &[(u8, &str)] = &[$(($val, stringify!($variant)),)+];

        wire_enum!(
            @codec $name, stringify!($name),
            encode = $encode,
            decode = $decode,
            { $($variant = $val,)+ }
        );
    };
    (
        extern $name:ident {
            $($variant:ident = $val:literal),+ $(,)?
        }
        table = $table:ident,
        encode = $encode:ident,
        decode = $decode:ident $(,)?
    ) => {
        #[doc = concat!("`", stringify!($name), "` 线字节与名称表。")]
        pub const $table: &[(u8, &str)] = &[$(($val, stringify!($variant)),)+];

        wire_enum!(
            @codec $name, stringify!($name),
            encode = $encode,
            decode = $decode,
            { $($variant = $val,)+ }
        );
    };
    (
        extern $name:ident {
            $($variant:ident = $val:literal),+ $(,)?
        }
        encode = $encode:ident,
        decode = $decode:ident $(,)?
    ) => {
        wire_enum!(
            @codec $name, stringify!($name),
            encode = $encode,
            decode = $decode,
            { $($variant = $val,)+ }
        );
    };
    (
        @codec $name:ident, $label:expr,
        encode = $encode:ident,
        decode = $decode:ident,
        { $($variant:ident = $val:literal),+ $(,)? }
    ) => {
        #[doc = concat!("编译期穷举编码 `", $label, "` 为 `FUIC` 线字节。")]
        #[must_use]
        pub const fn $encode(value: $name) -> u8 {
            match value {
                $($name::$variant => $val,)+
            }
        }

        #[doc = concat!("从 `FUIC` 线字节解码 `", $label, "`。")]
        pub fn $decode(byte: u8) -> Result<$name, FormaError> {
            match byte {
                $($val => Ok($name::$variant),)+
                _ => Err(invalid_byte($label, u16::from(byte))),
            }
        }
    };
}

fn invalid_byte(kind: &str, value: u16) -> FormaError {
    FormaError::InvalidOperation {
        reason: format!("invalid {kind} wire discriminant {value}"),
    }
}

wire_enum! {
    /// Flex 主轴方向。
    #[derive(Copy, Clone, Debug, Eq, PartialEq)]
    #[repr(u8)]
    pub enum LayoutDirection {
        /// 横排。
        Row = 0,
        /// 纵排。
        Column = 1,
    }
    table = LAYOUT_DIRECTION_DISCRIMINANTS,
    encode = encode_layout_direction,
    decode = decode_layout_direction,
}

/// Maximum grid template tracks per axis accepted on the wire (DoS bound).
pub const MAX_GRID_TRACKS: usize = 64;

wire_enum! {
    /// CSS Grid auto-placement flow (`SPEC-V5-04-R3`, `IC-01`).
    #[derive(Copy, Clone, Debug, Default, Eq, PartialEq)]
    #[repr(u8)]
    pub enum GridAutoFlowMode {
        /// Fill rows sequentially (default).
        #[default]
        Row = 0,
        /// Fill columns sequentially.
        Column = 1,
        /// Fill rows sequentially with dense packing.
        RowDense = 2,
        /// Fill columns sequentially with dense packing.
        ColumnDense = 3,
    }
    table = GRID_AUTO_FLOW_DISCRIMINANTS,
    encode = encode_grid_auto_flow,
    decode = decode_grid_auto_flow,
}

/// Single grid track sizing specification (flat value type, zero `<'a>`).
#[derive(Copy, Clone, Debug, PartialEq)]
pub enum GridTrack {
    /// Fixed length in dp (`>= 0`, finite).
    Px(f32),
    /// Percentage fraction in `0.0..=1.0` scale (matching Taffy `from_percent`).
    Percent(f32),
    /// Flexible grid track weight (`>= 0`, finite).
    Fr(f32),
    /// Automatic track sizing.
    Auto,
    /// Intrinsic minimum content sizing.
    MinContent,
    /// Intrinsic maximum content sizing.
    MaxContent,
}

/// Container specification for `Display::Grid` (`OP_GRID = 0x0F`, `SPEC-V5-04-R3`).
#[derive(Clone, Debug, Default, PartialEq)]
pub struct GridSpec {
    /// Explicit column track definitions (`<= MAX_GRID_TRACKS`).
    pub columns: Vec<GridTrack>,
    /// Explicit row track definitions (`<= MAX_GRID_TRACKS`).
    pub rows: Vec<GridTrack>,
    /// Auto-placement flow mode.
    pub auto_flow: GridAutoFlowMode,
}

wire_enum! {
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
    table = LAYOUT_ALIGN_DISCRIMINANTS,
    encode = encode_layout_align,
    decode = decode_layout_align,
}

wire_enum! {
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
    table = LAYOUT_JUSTIFY_DISCRIMINANTS,
    encode = encode_layout_justify,
    decode = decode_layout_justify,
}

wire_enum! {
    /// `FUIC` 节点种类(`0..=6`)。
    #[derive(Copy, Clone, Debug, Eq, PartialEq, Hash)]
    #[repr(u8)]
    pub enum NodeKind {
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
    table = NODE_KIND_DISCRIMINANTS,
    encode = encode_node_kind,
    decode = decode_node_kind,
}

// Role 字节序严格对齐 ir.rs 历史顺序(0..=26)以保持向后兼容。
wire_enum! {
    extern Role {
        Generic = 0,
        Button = 1,
        TextInput = 2,
        Switch = 3,
        Checkbox = 4,
        Radio = 5,
        Link = 6,
        Slider = 7,
        Tab = 8,
        TabPanel = 9,
        Dialog = 10,
        Image = 11,
        Text = 12,
        Heading = 13,
        List = 14,
        ListItem = 15,
        Navigation = 16,
        ProgressBar = 17,
        Alert = 18,
        Menu = 19,
        MenuItem = 20,
        Tree = 21,
        Grid = 22,
        ComboBox = 23,
        Tooltip = 24,
        TabList = 25,
        Status = 26,
    }
    table = ROLE_DISCRIMINANTS,
    encode = encode_role,
    decode = decode_role,
}

wire_enum! {
    extern ColorRole {
        Background = 0,
        Surface = 1,
        Elevated = 2,
        Text = 3,
        TextMuted = 4,
        Accent = 5,
        OnAccent = 6,
        Danger = 7,
        Border = 8,
        FocusRing = 9,
        Success = 10,
        Warning = 11,
        Info = 12,
    }
    table = COLOR_ROLE_DISCRIMINANTS,
    encode = encode_color_role,
    decode = decode_color_role,
}

wire_enum! {
    extern SurfaceRole {
        Canvas = 0,
        Elevated = 1,
        Chrome = 2,
        Transient = 3,
        Scrim = 4,
    }
    table = SURFACE_ROLE_DISCRIMINANTS,
    encode = encode_surface_role,
    decode = decode_surface_role,
}

wire_enum! {
    extern Key {
        Tab = 0,
        Enter = 1,
        Space = 2,
        Escape = 3,
        ArrowUp = 4,
        ArrowDown = 5,
        ArrowLeft = 6,
        ArrowRight = 7,
        Home = 8,
        End = 9,
        Backspace = 10,
        Delete = 11,
    }
    table = KEY_DISCRIMINANTS,
    encode = encode_key,
    decode = decode_key,
}

wire_enum! {
    extern OverlayKind {
        Modal = 0,
        Popover = 1,
        Sheet = 2,
        Tooltip = 3,
        Toast = 4,
    }
    table = OVERLAY_KIND_DISCRIMINANTS,
    encode = encode_overlay_kind,
    decode = decode_overlay_kind,
}

wire_enum! {
    extern ActionIntent {
        Primary = 0,
        Secondary = 1,
        Destructive = 2,
    }
    encode = encode_action_intent,
    decode = decode_action_intent,
}

wire_enum! {
    extern RiskTier {
        ReadOnly = 0,
        ReversibleMutation = 1,
        Destructive = 2,
    }
    encode = encode_risk_tier,
    decode = decode_risk_tier,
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

/// `FUIC` 命令帧标签表(`0x01..=0x0A`,`SPEC-V2-02` §4.3)。
pub const FUIC_CMD_TAGS: &[(u8, &str)] = &[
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

/// `FUEV` 事件回传帧标签表(`0x01..=0x05`,`SPEC-V2-02` §4.3)。
pub const FUEV_EVENT_TAGS: &[(u8, &str)] = &[
    (0x01, "Command"),
    (0x02, "Callback"),
    (0x03, "Drag"),
    (0x04, "OverlayClosed"),
    (0x05, "KeyShortcut"),
];

/// `ModifierOp` 线标签表(覆盖全部 43 个 `ModifierOp` 变体,`SPEC-V2-02` §4.3 / `SPEC-V5-04-R3`)。
pub const MODIFIER_OP_TAGS: &[(u8, &str)] = &[
    // Layout / Box Model (0x01..=0x0F)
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
    (0x0F, "Grid"),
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
        assert_eq!(FUIC_VERSION, 2);
        assert_eq!(FUIC_FLAGS_DEFAULT, 0);
        assert_eq!(FUIC_HEADER_LEN, 10);
        assert_eq!(FUEV_MAGIC, b"FUEV");
        assert_eq!(FUEV_VERSION, 2);
        assert_eq!(FUEV_FLAGS_DEFAULT, 0);
        assert_eq!(FUEV_HEADER_LEN, 10);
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
        assert_eq!(NODE_KIND_DISCRIMINANTS.len(), 7);
        assert_eq!(OVERLAY_KIND_DISCRIMINANTS.len(), 5);

        assert_unique_u8_tags(FUIC_CMD_TAGS, "FUIC_CMD_TAGS");
        assert_eq!(FUIC_CMD_TAGS.len(), 10);
        assert_unique_u8_tags(FUEV_EVENT_TAGS, "FUEV_EVENT_TAGS");
        assert_eq!(FUEV_EVENT_TAGS.len(), 5);
        assert_unique_u8_tags(MODIFIER_OP_TAGS, "MODIFIER_OP_TAGS");
        assert_eq!(MODIFIER_OP_TAGS.len(), 43);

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
            let kind = decode_node_kind(b).unwrap();
            assert_eq!(encode_node_kind(kind), b);
        }
        assert!(decode_node_kind(7).is_err());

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
