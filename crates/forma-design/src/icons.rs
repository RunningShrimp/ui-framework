//! 零外部依赖内置矢量图标注册表(24×24 viewBox,闭合实心轮廓)。
//!
//! `forma-render` 对 `SceneItem::Path` 执行仅填充(`fill_path`)光栅化，因此全部
//! 25 个内置图标均为 `filled: true` 的闭合轮廓；通过 [`IconRegistry::register`]
//! 注册的 `filled: false` 自定义描边路径会在 [`IconRegistry::to_scene_item`] 中
//! 将线段展开为宽度为 `stroke_width` 的闭合实心四边形。

use alloc::borrow::Cow;
use alloc::collections::BTreeMap;

use forma_kernel::{Path, Rect, SceneItem};

use crate::math::sqrt_f32;

/// 图标语义标识(`#[non_exhaustive]`，保留扩展槽位)。
#[non_exhaustive]
#[derive(Copy, Clone, Debug, Eq, PartialEq, Hash, Ord, PartialOrd)]
pub enum IconId {
    /// 勾选。
    Check,
    /// 减号。
    Minus,
    /// 加号。
    Plus,
    /// 关闭。
    Close,
    /// 向上折叠箭头。
    ChevronUp,
    /// 向下折叠箭头。
    ChevronDown,
    /// 向左折叠箭头。
    ChevronLeft,
    /// 向右折叠箭头。
    ChevronRight,
    /// 向上箭头。
    ArrowUp,
    /// 向下箭头。
    ArrowDown,
    /// 搜索放大镜。
    Search,
    /// 水平省略号。
    MoreHorizontal,
    /// 垂直省略号。
    MoreVertical,
    /// 信息。
    Info,
    /// 警告。
    Warning,
    /// 错误。
    Error,
    /// 成功。
    Success,
    /// 日历。
    Calendar,
    /// 文件夹(闭合)。
    Folder,
    /// 文件夹(展开)。
    FolderOpen,
    /// 文件。
    File,
    /// 复制。
    Copy,
    /// 删除。
    Trash,
    /// 设置。
    Settings,
    /// 全球/语言。
    Globe,
    /// 自定义图标 ID。
    Custom(u32),
}

impl IconId {
    /// 全部 25 个内置图标枚举值。
    pub const BUILTINS: [Self; 25] = [
        Self::Check,
        Self::Minus,
        Self::Plus,
        Self::Close,
        Self::ChevronUp,
        Self::ChevronDown,
        Self::ChevronLeft,
        Self::ChevronRight,
        Self::ArrowUp,
        Self::ArrowDown,
        Self::Search,
        Self::MoreHorizontal,
        Self::MoreVertical,
        Self::Info,
        Self::Warning,
        Self::Error,
        Self::Success,
        Self::Calendar,
        Self::Folder,
        Self::FolderOpen,
        Self::File,
        Self::Copy,
        Self::Trash,
        Self::Settings,
        Self::Globe,
    ];
}

/// 图标路径单条命令(viewBox 局部坐标)。
#[derive(Copy, Clone, Debug, PartialEq)]
pub enum IconCmd {
    /// 移动到起点。
    MoveTo(f32, f32),
    /// 直线段。
    LineTo(f32, f32),
    /// 二次贝塞尔曲线。
    QuadTo(f32, f32, f32, f32),
    /// 三次贝塞尔曲线。
    CubicTo(f32, f32, f32, f32, f32, f32),
    /// 闭合当前子路径。
    Close,
}

/// 图标几何定义。
#[derive(Clone, Debug, PartialEq)]
pub struct IconPath {
    /// 逻辑视口尺寸(内置图标统一为 `24.0`)。
    pub view_box: f32,
    /// 命令序列(内置图标借用 `'static` 常量切片)。
    pub commands: Cow<'static, [IconCmd]>,
    /// `true` 为闭合实心轮廓;`false` 为开放描边(展开为四边形)。
    pub filled: bool,
    /// `filled == false` 时的描边宽度(viewBox 单位)。
    pub stroke_width: f32,
}

// 4-segment cubic Bezier circle magic constant (4/3 * (sqrt(2) - 1)).
const K: f32 = 0.552_284_8;

// Normalized checkmark_polygon contour from style.rs scaled to 24x24.
const CHECK_CMDS: &[IconCmd] = &[
    IconCmd::MoveTo(4.8, 12.48),
    IconCmd::LineTo(10.08, 17.76),
    IconCmd::LineTo(19.68, 7.2),
    IconCmd::LineTo(17.52, 5.04),
    IconCmd::LineTo(10.08, 13.44),
    IconCmd::LineTo(6.96, 10.32),
    IconCmd::Close,
];

const MINUS_CMDS: &[IconCmd] = &[
    IconCmd::MoveTo(4.0, 11.0),
    IconCmd::LineTo(20.0, 11.0),
    IconCmd::LineTo(20.0, 13.0),
    IconCmd::LineTo(4.0, 13.0),
    IconCmd::Close,
];

const PLUS_CMDS: &[IconCmd] = &[
    IconCmd::MoveTo(11.0, 4.0),
    IconCmd::LineTo(13.0, 4.0),
    IconCmd::LineTo(13.0, 11.0),
    IconCmd::LineTo(20.0, 11.0),
    IconCmd::LineTo(20.0, 13.0),
    IconCmd::LineTo(13.0, 13.0),
    IconCmd::LineTo(13.0, 20.0),
    IconCmd::LineTo(11.0, 20.0),
    IconCmd::LineTo(11.0, 13.0),
    IconCmd::LineTo(4.0, 13.0),
    IconCmd::LineTo(4.0, 11.0),
    IconCmd::LineTo(11.0, 11.0),
    IconCmd::Close,
];

const CLOSE_CMDS: &[IconCmd] = &[
    IconCmd::MoveTo(6.4, 5.0),
    IconCmd::LineTo(19.0, 17.6),
    IconCmd::LineTo(17.6, 19.0),
    IconCmd::LineTo(5.0, 6.4),
    IconCmd::Close,
    IconCmd::MoveTo(17.6, 5.0),
    IconCmd::LineTo(19.0, 6.4),
    IconCmd::LineTo(6.4, 19.0),
    IconCmd::LineTo(5.0, 17.6),
    IconCmd::Close,
];

const CHEVRON_UP_CMDS: &[IconCmd] = &[
    IconCmd::MoveTo(5.0, 15.0),
    IconCmd::LineTo(12.0, 8.0),
    IconCmd::LineTo(19.0, 15.0),
    IconCmd::LineTo(17.5, 16.5),
    IconCmd::LineTo(12.0, 11.0),
    IconCmd::LineTo(6.5, 16.5),
    IconCmd::Close,
];

const CHEVRON_DOWN_CMDS: &[IconCmd] = &[
    IconCmd::MoveTo(5.0, 9.0),
    IconCmd::LineTo(6.5, 7.5),
    IconCmd::LineTo(12.0, 13.0),
    IconCmd::LineTo(17.5, 7.5),
    IconCmd::LineTo(19.0, 9.0),
    IconCmd::LineTo(12.0, 16.0),
    IconCmd::Close,
];

const CHEVRON_LEFT_CMDS: &[IconCmd] = &[
    IconCmd::MoveTo(15.0, 5.0),
    IconCmd::LineTo(16.5, 6.5),
    IconCmd::LineTo(11.0, 12.0),
    IconCmd::LineTo(16.5, 17.5),
    IconCmd::LineTo(15.0, 19.0),
    IconCmd::LineTo(8.0, 12.0),
    IconCmd::Close,
];

const CHEVRON_RIGHT_CMDS: &[IconCmd] = &[
    IconCmd::MoveTo(9.0, 5.0),
    IconCmd::LineTo(16.0, 12.0),
    IconCmd::LineTo(9.0, 19.0),
    IconCmd::LineTo(7.5, 17.5),
    IconCmd::LineTo(13.0, 12.0),
    IconCmd::LineTo(7.5, 6.5),
    IconCmd::Close,
];

const ARROW_UP_CMDS: &[IconCmd] = &[
    IconCmd::MoveTo(12.0, 4.0),
    IconCmd::LineTo(19.0, 11.0),
    IconCmd::LineTo(17.5, 12.5),
    IconCmd::LineTo(13.0, 8.0),
    IconCmd::LineTo(13.0, 20.0),
    IconCmd::LineTo(11.0, 20.0),
    IconCmd::LineTo(11.0, 8.0),
    IconCmd::LineTo(6.5, 12.5),
    IconCmd::LineTo(5.0, 11.0),
    IconCmd::Close,
];

const ARROW_DOWN_CMDS: &[IconCmd] = &[
    IconCmd::MoveTo(11.0, 4.0),
    IconCmd::LineTo(13.0, 4.0),
    IconCmd::LineTo(13.0, 16.0),
    IconCmd::LineTo(17.5, 11.5),
    IconCmd::LineTo(19.0, 13.0),
    IconCmd::LineTo(12.0, 20.0),
    IconCmd::LineTo(5.0, 13.0),
    IconCmd::LineTo(6.5, 11.5),
    IconCmd::LineTo(11.0, 16.0),
    IconCmd::Close,
];

// Outer circle CW (center 10.5, 10.5, r=7), inner hole CCW (r=5), plus handle quad.
const SEARCH_CMDS: &[IconCmd] = &[
    IconCmd::MoveTo(10.5, 3.5),
    IconCmd::CubicTo(10.5 + 7.0 * K, 3.5, 17.5, 10.5 - 7.0 * K, 17.5, 10.5),
    IconCmd::CubicTo(17.5, 10.5 + 7.0 * K, 10.5 + 7.0 * K, 17.5, 10.5, 17.5),
    IconCmd::CubicTo(10.5 - 7.0 * K, 17.5, 3.5, 10.5 + 7.0 * K, 3.5, 10.5),
    IconCmd::CubicTo(3.5, 10.5 - 7.0 * K, 10.5 - 7.0 * K, 3.5, 10.5, 3.5),
    IconCmd::Close,
    IconCmd::MoveTo(10.5, 5.5),
    IconCmd::CubicTo(10.5 - 5.0 * K, 5.5, 5.5, 10.5 - 5.0 * K, 5.5, 10.5),
    IconCmd::CubicTo(5.5, 10.5 + 5.0 * K, 10.5 - 5.0 * K, 15.5, 10.5, 15.5),
    IconCmd::CubicTo(10.5 + 5.0 * K, 15.5, 15.5, 10.5 + 5.0 * K, 15.5, 10.5),
    IconCmd::CubicTo(15.5, 10.5 - 5.0 * K, 10.5 + 5.0 * K, 5.5, 10.5, 5.5),
    IconCmd::Close,
    IconCmd::MoveTo(16.0, 14.6),
    IconCmd::LineTo(20.6, 19.2),
    IconCmd::LineTo(19.2, 20.6),
    IconCmd::LineTo(14.6, 16.0),
    IconCmd::Close,
];

const MORE_HORIZONTAL_CMDS: &[IconCmd] = &[
    IconCmd::MoveTo(5.0, 10.0),
    IconCmd::CubicTo(5.0 + 2.0 * K, 10.0, 7.0, 12.0 - 2.0 * K, 7.0, 12.0),
    IconCmd::CubicTo(7.0, 12.0 + 2.0 * K, 5.0 + 2.0 * K, 14.0, 5.0, 14.0),
    IconCmd::CubicTo(5.0 - 2.0 * K, 14.0, 3.0, 12.0 + 2.0 * K, 3.0, 12.0),
    IconCmd::CubicTo(3.0, 12.0 - 2.0 * K, 5.0 - 2.0 * K, 10.0, 5.0, 10.0),
    IconCmd::Close,
    IconCmd::MoveTo(12.0, 10.0),
    IconCmd::CubicTo(12.0 + 2.0 * K, 10.0, 14.0, 12.0 - 2.0 * K, 14.0, 12.0),
    IconCmd::CubicTo(14.0, 12.0 + 2.0 * K, 12.0 + 2.0 * K, 14.0, 12.0, 14.0),
    IconCmd::CubicTo(12.0 - 2.0 * K, 14.0, 10.0, 12.0 + 2.0 * K, 10.0, 12.0),
    IconCmd::CubicTo(10.0, 12.0 - 2.0 * K, 12.0 - 2.0 * K, 10.0, 12.0, 10.0),
    IconCmd::Close,
    IconCmd::MoveTo(19.0, 10.0),
    IconCmd::CubicTo(19.0 + 2.0 * K, 10.0, 21.0, 12.0 - 2.0 * K, 21.0, 12.0),
    IconCmd::CubicTo(21.0, 12.0 + 2.0 * K, 19.0 + 2.0 * K, 14.0, 19.0, 14.0),
    IconCmd::CubicTo(19.0 - 2.0 * K, 14.0, 17.0, 12.0 + 2.0 * K, 17.0, 12.0),
    IconCmd::CubicTo(17.0, 12.0 - 2.0 * K, 19.0 - 2.0 * K, 10.0, 19.0, 10.0),
    IconCmd::Close,
];

const MORE_VERTICAL_CMDS: &[IconCmd] = &[
    IconCmd::MoveTo(12.0, 3.0),
    IconCmd::CubicTo(12.0 + 2.0 * K, 3.0, 14.0, 5.0 - 2.0 * K, 14.0, 5.0),
    IconCmd::CubicTo(14.0, 5.0 + 2.0 * K, 12.0 + 2.0 * K, 7.0, 12.0, 7.0),
    IconCmd::CubicTo(12.0 - 2.0 * K, 7.0, 10.0, 5.0 + 2.0 * K, 10.0, 5.0),
    IconCmd::CubicTo(10.0, 5.0 - 2.0 * K, 12.0 - 2.0 * K, 3.0, 12.0, 3.0),
    IconCmd::Close,
    IconCmd::MoveTo(12.0, 10.0),
    IconCmd::CubicTo(12.0 + 2.0 * K, 10.0, 14.0, 12.0 - 2.0 * K, 14.0, 12.0),
    IconCmd::CubicTo(14.0, 12.0 + 2.0 * K, 12.0 + 2.0 * K, 14.0, 12.0, 14.0),
    IconCmd::CubicTo(12.0 - 2.0 * K, 14.0, 10.0, 12.0 + 2.0 * K, 10.0, 12.0),
    IconCmd::CubicTo(10.0, 12.0 - 2.0 * K, 12.0 - 2.0 * K, 10.0, 12.0, 10.0),
    IconCmd::Close,
    IconCmd::MoveTo(12.0, 17.0),
    IconCmd::CubicTo(12.0 + 2.0 * K, 17.0, 14.0, 19.0 - 2.0 * K, 14.0, 19.0),
    IconCmd::CubicTo(14.0, 19.0 + 2.0 * K, 12.0 + 2.0 * K, 21.0, 12.0, 21.0),
    IconCmd::CubicTo(12.0 - 2.0 * K, 21.0, 10.0, 19.0 + 2.0 * K, 10.0, 19.0),
    IconCmd::CubicTo(10.0, 19.0 - 2.0 * K, 12.0 - 2.0 * K, 17.0, 12.0, 17.0),
    IconCmd::Close,
];

const INFO_CMDS: &[IconCmd] = &[
    IconCmd::MoveTo(12.0, 2.0),
    IconCmd::CubicTo(12.0 + 10.0 * K, 2.0, 22.0, 12.0 - 10.0 * K, 22.0, 12.0),
    IconCmd::CubicTo(22.0, 12.0 + 10.0 * K, 12.0 + 10.0 * K, 22.0, 12.0, 22.0),
    IconCmd::CubicTo(12.0 - 10.0 * K, 22.0, 2.0, 12.0 + 10.0 * K, 2.0, 12.0),
    IconCmd::CubicTo(2.0, 12.0 - 10.0 * K, 12.0 - 10.0 * K, 2.0, 12.0, 2.0),
    IconCmd::Close,
    IconCmd::MoveTo(12.0, 4.0),
    IconCmd::CubicTo(12.0 - 8.0 * K, 4.0, 4.0, 12.0 - 8.0 * K, 4.0, 12.0),
    IconCmd::CubicTo(4.0, 12.0 + 8.0 * K, 12.0 - 8.0 * K, 20.0, 12.0, 20.0),
    IconCmd::CubicTo(12.0 + 8.0 * K, 20.0, 20.0, 12.0 + 8.0 * K, 20.0, 12.0),
    IconCmd::CubicTo(20.0, 12.0 - 8.0 * K, 12.0 + 8.0 * K, 4.0, 12.0, 4.0),
    IconCmd::Close,
    IconCmd::MoveTo(11.0, 7.0),
    IconCmd::LineTo(13.0, 7.0),
    IconCmd::LineTo(13.0, 9.0),
    IconCmd::LineTo(11.0, 9.0),
    IconCmd::Close,
    IconCmd::MoveTo(11.0, 11.0),
    IconCmd::LineTo(13.0, 11.0),
    IconCmd::LineTo(13.0, 17.0),
    IconCmd::LineTo(11.0, 17.0),
    IconCmd::Close,
];

const WARNING_CMDS: &[IconCmd] = &[
    // Outer triangle CW
    IconCmd::MoveTo(12.0, 2.5),
    IconCmd::LineTo(22.0, 20.5),
    IconCmd::LineTo(2.0, 20.5),
    IconCmd::Close,
    // Inner cutout CCW
    IconCmd::MoveTo(12.0, 6.2),
    IconCmd::LineTo(5.2, 18.5),
    IconCmd::LineTo(18.8, 18.5),
    IconCmd::Close,
    // Exclamation stem & dot
    IconCmd::MoveTo(11.0, 9.5),
    IconCmd::LineTo(13.0, 9.5),
    IconCmd::LineTo(13.0, 14.2),
    IconCmd::LineTo(11.0, 14.2),
    IconCmd::Close,
    IconCmd::MoveTo(11.0, 15.6),
    IconCmd::LineTo(13.0, 15.6),
    IconCmd::LineTo(13.0, 17.4),
    IconCmd::LineTo(11.0, 17.4),
    IconCmd::Close,
];

const ERROR_CMDS: &[IconCmd] = &[
    IconCmd::MoveTo(12.0, 2.0),
    IconCmd::CubicTo(12.0 + 10.0 * K, 2.0, 22.0, 12.0 - 10.0 * K, 22.0, 12.0),
    IconCmd::CubicTo(22.0, 12.0 + 10.0 * K, 12.0 + 10.0 * K, 22.0, 12.0, 22.0),
    IconCmd::CubicTo(12.0 - 10.0 * K, 22.0, 2.0, 12.0 + 10.0 * K, 2.0, 12.0),
    IconCmd::CubicTo(2.0, 12.0 - 10.0 * K, 12.0 - 10.0 * K, 2.0, 12.0, 2.0),
    IconCmd::Close,
    IconCmd::MoveTo(12.0, 4.0),
    IconCmd::CubicTo(12.0 - 8.0 * K, 4.0, 4.0, 12.0 - 8.0 * K, 4.0, 12.0),
    IconCmd::CubicTo(4.0, 12.0 + 8.0 * K, 12.0 - 8.0 * K, 20.0, 12.0, 20.0),
    IconCmd::CubicTo(12.0 + 8.0 * K, 20.0, 20.0, 12.0 + 8.0 * K, 20.0, 12.0),
    IconCmd::CubicTo(20.0, 12.0 - 8.0 * K, 12.0 + 8.0 * K, 4.0, 12.0, 4.0),
    IconCmd::Close,
    IconCmd::MoveTo(8.8, 7.6),
    IconCmd::LineTo(16.4, 15.2),
    IconCmd::LineTo(15.2, 16.4),
    IconCmd::LineTo(7.6, 8.8),
    IconCmd::Close,
    IconCmd::MoveTo(15.2, 7.6),
    IconCmd::LineTo(16.4, 8.8),
    IconCmd::LineTo(8.8, 16.4),
    IconCmd::LineTo(7.6, 15.2),
    IconCmd::Close,
];

const SUCCESS_CMDS: &[IconCmd] = &[
    IconCmd::MoveTo(12.0, 2.0),
    IconCmd::CubicTo(12.0 + 10.0 * K, 2.0, 22.0, 12.0 - 10.0 * K, 22.0, 12.0),
    IconCmd::CubicTo(22.0, 12.0 + 10.0 * K, 12.0 + 10.0 * K, 22.0, 12.0, 22.0),
    IconCmd::CubicTo(12.0 - 10.0 * K, 22.0, 2.0, 12.0 + 10.0 * K, 2.0, 12.0),
    IconCmd::CubicTo(2.0, 12.0 - 10.0 * K, 12.0 - 10.0 * K, 2.0, 12.0, 2.0),
    IconCmd::Close,
    IconCmd::MoveTo(12.0, 4.0),
    IconCmd::CubicTo(12.0 - 8.0 * K, 4.0, 4.0, 12.0 - 8.0 * K, 4.0, 12.0),
    IconCmd::CubicTo(4.0, 12.0 + 8.0 * K, 12.0 - 8.0 * K, 20.0, 12.0, 20.0),
    IconCmd::CubicTo(12.0 + 8.0 * K, 20.0, 20.0, 12.0 + 8.0 * K, 20.0, 12.0),
    IconCmd::CubicTo(20.0, 12.0 - 8.0 * K, 12.0 + 8.0 * K, 4.0, 12.0, 4.0),
    IconCmd::Close,
    IconCmd::MoveTo(7.4, 12.2),
    IconCmd::LineTo(10.6, 15.4),
    IconCmd::LineTo(16.8, 8.8),
    IconCmd::LineTo(15.4, 7.4),
    IconCmd::LineTo(10.6, 12.6),
    IconCmd::LineTo(8.8, 10.8),
    IconCmd::Close,
];

const CALENDAR_CMDS: &[IconCmd] = &[
    // Outer frame CW
    IconCmd::MoveTo(3.0, 5.0),
    IconCmd::LineTo(21.0, 5.0),
    IconCmd::LineTo(21.0, 21.0),
    IconCmd::LineTo(3.0, 21.0),
    IconCmd::Close,
    // Inner cutout CCW below header bar
    IconCmd::MoveTo(5.0, 10.0),
    IconCmd::LineTo(5.0, 19.0),
    IconCmd::LineTo(19.0, 19.0),
    IconCmd::LineTo(19.0, 10.0),
    IconCmd::Close,
    // Top rings
    IconCmd::MoveTo(7.0, 2.5),
    IconCmd::LineTo(9.0, 2.5),
    IconCmd::LineTo(9.0, 5.5),
    IconCmd::LineTo(7.0, 5.5),
    IconCmd::Close,
    IconCmd::MoveTo(15.0, 2.5),
    IconCmd::LineTo(17.0, 2.5),
    IconCmd::LineTo(17.0, 5.5),
    IconCmd::LineTo(15.0, 5.5),
    IconCmd::Close,
];

const FOLDER_CMDS: &[IconCmd] = &[
    IconCmd::MoveTo(2.0, 5.0),
    IconCmd::LineTo(9.5, 5.0),
    IconCmd::LineTo(11.5, 7.5),
    IconCmd::LineTo(22.0, 7.5),
    IconCmd::LineTo(22.0, 19.5),
    IconCmd::LineTo(2.0, 19.5),
    IconCmd::Close,
];

const FOLDER_OPEN_CMDS: &[IconCmd] = &[
    // Back tab/wall
    IconCmd::MoveTo(2.0, 5.0),
    IconCmd::LineTo(9.5, 5.0),
    IconCmd::LineTo(11.5, 7.5),
    IconCmd::LineTo(20.0, 7.5),
    IconCmd::LineTo(20.0, 10.0),
    IconCmd::LineTo(4.0, 10.0),
    IconCmd::LineTo(2.0, 18.0),
    IconCmd::Close,
    // Open front flap
    IconCmd::MoveTo(5.0, 11.5),
    IconCmd::LineTo(22.5, 11.5),
    IconCmd::LineTo(20.0, 19.5),
    IconCmd::LineTo(2.5, 19.5),
    IconCmd::Close,
];

const FILE_CMDS: &[IconCmd] = &[
    // Outer sheet CW
    IconCmd::MoveTo(5.0, 2.0),
    IconCmd::LineTo(14.5, 2.0),
    IconCmd::LineTo(19.5, 7.0),
    IconCmd::LineTo(19.5, 22.0),
    IconCmd::LineTo(5.0, 22.0),
    IconCmd::Close,
    // Inner cutout CCW
    IconCmd::MoveTo(7.0, 4.0),
    IconCmd::LineTo(7.0, 20.0),
    IconCmd::LineTo(17.5, 20.0),
    IconCmd::LineTo(17.5, 8.0),
    IconCmd::LineTo(13.5, 8.0),
    IconCmd::LineTo(13.5, 4.0),
    IconCmd::Close,
];

const COPY_CMDS: &[IconCmd] = &[
    // Rear L-frame
    IconCmd::MoveTo(3.0, 3.0),
    IconCmd::LineTo(15.0, 3.0),
    IconCmd::LineTo(15.0, 5.0),
    IconCmd::LineTo(5.0, 5.0),
    IconCmd::LineTo(5.0, 15.0),
    IconCmd::LineTo(3.0, 15.0),
    IconCmd::Close,
    // Front frame CW + inner CCW
    IconCmd::MoveTo(8.0, 8.0),
    IconCmd::LineTo(21.0, 8.0),
    IconCmd::LineTo(21.0, 21.0),
    IconCmd::LineTo(8.0, 21.0),
    IconCmd::Close,
    IconCmd::MoveTo(10.0, 10.0),
    IconCmd::LineTo(10.0, 19.0),
    IconCmd::LineTo(19.0, 19.0),
    IconCmd::LineTo(19.0, 10.0),
    IconCmd::Close,
];

const TRASH_CMDS: &[IconCmd] = &[
    // Lid bar
    IconCmd::MoveTo(3.0, 5.5),
    IconCmd::LineTo(8.5, 5.5),
    IconCmd::LineTo(9.5, 3.0),
    IconCmd::LineTo(14.5, 3.0),
    IconCmd::LineTo(15.5, 5.5),
    IconCmd::LineTo(21.0, 5.5),
    IconCmd::LineTo(21.0, 7.5),
    IconCmd::LineTo(3.0, 7.5),
    IconCmd::Close,
    // Bin body CW
    IconCmd::MoveTo(5.0, 9.0),
    IconCmd::LineTo(19.0, 9.0),
    IconCmd::LineTo(17.5, 21.0),
    IconCmd::LineTo(6.5, 21.0),
    IconCmd::Close,
    // Inner cutout CCW
    IconCmd::MoveTo(7.2, 11.0),
    IconCmd::LineTo(8.3, 19.0),
    IconCmd::LineTo(15.7, 19.0),
    IconCmd::LineTo(16.8, 11.0),
    IconCmd::Close,
    // Inner slats
    IconCmd::MoveTo(10.0, 12.2),
    IconCmd::LineTo(11.3, 12.2),
    IconCmd::LineTo(11.3, 17.8),
    IconCmd::LineTo(10.0, 17.8),
    IconCmd::Close,
    IconCmd::MoveTo(12.7, 12.2),
    IconCmd::LineTo(14.0, 12.2),
    IconCmd::LineTo(14.0, 17.8),
    IconCmd::LineTo(12.7, 17.8),
    IconCmd::Close,
];

// 8-tooth gear outer polygon (CW) + central bore (CCW).
const SETTINGS_CMDS: &[IconCmd] = &[
    IconCmd::MoveTo(10.0, 2.0),
    IconCmd::LineTo(14.0, 2.0),
    IconCmd::LineTo(14.6, 5.2),
    IconCmd::LineTo(17.4, 3.8),
    IconCmd::LineTo(20.2, 6.6),
    IconCmd::LineTo(18.8, 9.4),
    IconCmd::LineTo(22.0, 10.0),
    IconCmd::LineTo(22.0, 14.0),
    IconCmd::LineTo(18.8, 14.6),
    IconCmd::LineTo(20.2, 17.4),
    IconCmd::LineTo(17.4, 20.2),
    IconCmd::LineTo(14.6, 18.8),
    IconCmd::LineTo(14.0, 22.0),
    IconCmd::LineTo(10.0, 22.0),
    IconCmd::LineTo(9.4, 18.8),
    IconCmd::LineTo(6.6, 20.2),
    IconCmd::LineTo(3.8, 17.4),
    IconCmd::LineTo(5.2, 14.6),
    IconCmd::LineTo(2.0, 14.0),
    IconCmd::LineTo(2.0, 10.0),
    IconCmd::LineTo(5.2, 9.4),
    IconCmd::LineTo(3.8, 6.6),
    IconCmd::LineTo(6.6, 3.8),
    IconCmd::LineTo(9.4, 5.2),
    IconCmd::Close,
    // Center hole CCW (r=3.5)
    IconCmd::MoveTo(12.0, 8.5),
    IconCmd::CubicTo(12.0 - 3.5 * K, 8.5, 8.5, 12.0 - 3.5 * K, 8.5, 12.0),
    IconCmd::CubicTo(8.5, 12.0 + 3.5 * K, 12.0 - 3.5 * K, 15.5, 12.0, 15.5),
    IconCmd::CubicTo(12.0 + 3.5 * K, 15.5, 15.5, 12.0 + 3.5 * K, 15.5, 12.0),
    IconCmd::CubicTo(15.5, 12.0 - 3.5 * K, 12.0 + 3.5 * K, 8.5, 12.0, 8.5),
    IconCmd::Close,
];

const GLOBE_CMDS: &[IconCmd] = &[
    // Outer ring CW (r=10) + inner hole CCW (r=8)
    IconCmd::MoveTo(12.0, 2.0),
    IconCmd::CubicTo(12.0 + 10.0 * K, 2.0, 22.0, 12.0 - 10.0 * K, 22.0, 12.0),
    IconCmd::CubicTo(22.0, 12.0 + 10.0 * K, 12.0 + 10.0 * K, 22.0, 12.0, 22.0),
    IconCmd::CubicTo(12.0 - 10.0 * K, 22.0, 2.0, 12.0 + 10.0 * K, 2.0, 12.0),
    IconCmd::CubicTo(2.0, 12.0 - 10.0 * K, 12.0 - 10.0 * K, 2.0, 12.0, 2.0),
    IconCmd::Close,
    IconCmd::MoveTo(12.0, 4.0),
    IconCmd::CubicTo(12.0 - 8.0 * K, 4.0, 4.0, 12.0 - 8.0 * K, 4.0, 12.0),
    IconCmd::CubicTo(4.0, 12.0 + 8.0 * K, 12.0 - 8.0 * K, 20.0, 12.0, 20.0),
    IconCmd::CubicTo(12.0 + 8.0 * K, 20.0, 20.0, 12.0 + 8.0 * K, 20.0, 12.0),
    IconCmd::CubicTo(20.0, 12.0 - 8.0 * K, 12.0 + 8.0 * K, 4.0, 12.0, 4.0),
    IconCmd::Close,
    // Equator bar
    IconCmd::MoveTo(3.5, 11.2),
    IconCmd::LineTo(20.5, 11.2),
    IconCmd::LineTo(20.5, 12.8),
    IconCmd::LineTo(3.5, 12.8),
    IconCmd::Close,
    // Central meridian ring (rx=4.5, ry=9 outer; rx=3.0, ry=8.5 inner)
    IconCmd::MoveTo(12.0, 3.0),
    IconCmd::CubicTo(12.0 + 4.5 * K, 3.0, 16.5, 12.0 - 9.0 * K, 16.5, 12.0),
    IconCmd::CubicTo(16.5, 12.0 + 9.0 * K, 12.0 + 4.5 * K, 21.0, 12.0, 21.0),
    IconCmd::CubicTo(12.0 - 4.5 * K, 21.0, 7.5, 12.0 + 9.0 * K, 7.5, 12.0),
    IconCmd::CubicTo(7.5, 12.0 - 9.0 * K, 12.0 - 4.5 * K, 3.0, 12.0, 3.0),
    IconCmd::Close,
    IconCmd::MoveTo(12.0, 4.2),
    IconCmd::CubicTo(12.0 - 3.0 * K, 4.2, 9.0, 12.0 - 7.8 * K, 9.0, 12.0),
    IconCmd::CubicTo(9.0, 12.0 + 7.8 * K, 12.0 - 3.0 * K, 19.8, 12.0, 19.8),
    IconCmd::CubicTo(12.0 + 3.0 * K, 19.8, 15.0, 12.0 + 7.8 * K, 15.0, 12.0),
    IconCmd::CubicTo(15.0, 12.0 - 7.8 * K, 12.0 + 3.0 * K, 4.2, 12.0, 4.2),
    IconCmd::Close,
];

fn builtin_icon(id: IconId) -> Option<IconPath> {
    let cmds: &'static [IconCmd] = match id {
        IconId::Check => CHECK_CMDS,
        IconId::Minus => MINUS_CMDS,
        IconId::Plus => PLUS_CMDS,
        IconId::Close => CLOSE_CMDS,
        IconId::ChevronUp => CHEVRON_UP_CMDS,
        IconId::ChevronDown => CHEVRON_DOWN_CMDS,
        IconId::ChevronLeft => CHEVRON_LEFT_CMDS,
        IconId::ChevronRight => CHEVRON_RIGHT_CMDS,
        IconId::ArrowUp => ARROW_UP_CMDS,
        IconId::ArrowDown => ARROW_DOWN_CMDS,
        IconId::Search => SEARCH_CMDS,
        IconId::MoreHorizontal => MORE_HORIZONTAL_CMDS,
        IconId::MoreVertical => MORE_VERTICAL_CMDS,
        IconId::Info => INFO_CMDS,
        IconId::Warning => WARNING_CMDS,
        IconId::Error => ERROR_CMDS,
        IconId::Success => SUCCESS_CMDS,
        IconId::Calendar => CALENDAR_CMDS,
        IconId::Folder => FOLDER_CMDS,
        IconId::FolderOpen => FOLDER_OPEN_CMDS,
        IconId::File => FILE_CMDS,
        IconId::Copy => COPY_CMDS,
        IconId::Trash => TRASH_CMDS,
        IconId::Settings => SETTINGS_CMDS,
        IconId::Globe => GLOBE_CMDS,
        IconId::Custom(_) => return None,
    };
    Some(IconPath {
        view_box: 24.0,
        commands: Cow::Borrowed(cmds),
        filled: true,
        stroke_width: 0.0,
    })
}

fn push_stroke_quad(path: &mut Path, p0: (f32, f32), p1: (f32, f32), half_w: f32) {
    let dx = p1.0 - p0.0;
    let dy = p1.1 - p0.1;
    let len = sqrt_f32(dx * dx + dy * dy);
    if len <= 1e-6 || half_w <= 0.0 {
        return;
    }
    let nx = -dy / len * half_w;
    let ny = dx / len * half_w;
    path.move_to(p0.0 + nx, p0.1 + ny);
    path.line_to(p1.0 + nx, p1.1 + ny);
    path.line_to(p1.0 - nx, p1.1 - ny);
    path.line_to(p0.0 - nx, p0.1 - ny);
    path.close();
}

/// 内置 + 自定义图标注册表。
#[derive(Clone, Debug, Default)]
pub struct IconRegistry {
    custom: BTreeMap<u32, IconPath>,
}

impl IconRegistry {
    /// 创建包含全部 25 个内置图标的注册表。
    #[must_use]
    pub fn with_builtins() -> Self {
        Self::default()
    }

    /// 注册或覆盖自定义图标(`IconId::Custom(id)`)。
    pub fn register(&mut self, id: u32, path: IconPath) {
        self.custom.insert(id, path);
    }

    /// 查询图标定义(无借用生命周期返回)。
    #[must_use]
    pub fn get(&self, id: IconId) -> Option<IconPath> {
        match id {
            IconId::Custom(cid) => self.custom.get(&cid).cloned(),
            other => builtin_icon(other),
        }
    }

    /// 将图标投影到目标矩形并产出 `SceneItem::Path`。
    #[must_use]
    pub fn to_scene_item(
        &self,
        id: IconId,
        rect: Rect,
        rgba: [u8; 4],
        clip: Option<Rect>,
    ) -> Option<SceneItem> {
        let icon = self.get(id)?;
        if !icon.view_box.is_finite() || icon.view_box <= 0.0 {
            return None;
        }
        let s = rect.width.min(rect.height);
        if !s.is_finite() || s <= 0.0 {
            return None;
        }
        let ox = rect.x + (rect.width - s) * 0.5;
        let oy = rect.y + (rect.height - s) * 0.5;
        let scale = s / icon.view_box;
        let pt = |x: f32, y: f32| (ox + x * scale, oy + y * scale);

        let mut path = Path::new();
        if icon.filled {
            for cmd in icon.commands.iter() {
                match *cmd {
                    IconCmd::MoveTo(x, y) => {
                        let (tx, ty) = pt(x, y);
                        path.move_to(tx, ty);
                    }
                    IconCmd::LineTo(x, y) => {
                        let (tx, ty) = pt(x, y);
                        path.line_to(tx, ty);
                    }
                    IconCmd::QuadTo(cx, cy, x, y) => {
                        let (tcx, tcy) = pt(cx, cy);
                        let (tx, ty) = pt(x, y);
                        path.quad_to(tcx, tcy, tx, ty);
                    }
                    IconCmd::CubicTo(c1x, c1y, c2x, c2y, x, y) => {
                        let (t1x, t1y) = pt(c1x, c1y);
                        let (t2x, t2y) = pt(c2x, c2y);
                        let (tx, ty) = pt(x, y);
                        path.cubic_to(t1x, t1y, t2x, t2y, tx, ty);
                    }
                    IconCmd::Close => path.close(),
                }
            }
        } else {
            let half_w = (icon.stroke_width * 0.5 * scale).max(0.5);
            let mut cur = (ox, oy);
            let mut start = (ox, oy);
            for cmd in icon.commands.iter() {
                match *cmd {
                    IconCmd::MoveTo(x, y) => {
                        let p = pt(x, y);
                        cur = p;
                        start = p;
                    }
                    IconCmd::LineTo(x, y) => {
                        let p = pt(x, y);
                        push_stroke_quad(&mut path, cur, p, half_w);
                        cur = p;
                    }
                    IconCmd::QuadTo(cx, cy, x, y) => {
                        let c = pt(cx, cy);
                        let end = pt(x, y);
                        let p0 = cur;
                        for step in 1..=6 {
                            let t = step as f32 / 6.0;
                            let mt = 1.0 - t;
                            let nx = mt * mt * p0.0 + 2.0 * mt * t * c.0 + t * t * end.0;
                            let ny = mt * mt * p0.1 + 2.0 * mt * t * c.1 + t * t * end.1;
                            push_stroke_quad(&mut path, cur, (nx, ny), half_w);
                            cur = (nx, ny);
                        }
                    }
                    IconCmd::CubicTo(c1x, c1y, c2x, c2y, x, y) => {
                        let c1 = pt(c1x, c1y);
                        let c2 = pt(c2x, c2y);
                        let end = pt(x, y);
                        let p0 = cur;
                        for step in 1..=8 {
                            let t = step as f32 / 8.0;
                            let mt = 1.0 - t;
                            let nx = mt * mt * mt * p0.0
                                + 3.0 * mt * mt * t * c1.0
                                + 3.0 * mt * t * t * c2.0
                                + t * t * t * end.0;
                            let ny = mt * mt * mt * p0.1
                                + 3.0 * mt * mt * t * c1.1
                                + 3.0 * mt * t * t * c2.1
                                + t * t * t * end.1;
                            push_stroke_quad(&mut path, cur, (nx, ny), half_w);
                            cur = (nx, ny);
                        }
                    }
                    IconCmd::Close => {
                        push_stroke_quad(&mut path, cur, start, half_w);
                        cur = start;
                    }
                }
            }
        }
        Some(SceneItem::Path { path, rgba, clip })
    }
}

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used, clippy::expect_used)]

    use alloc::vec;

    use forma_kernel::PathCommand;

    use super::*;

    fn signed_area(commands: &[PathCommand]) -> f32 {
        let mut area = 0.0_f32;
        let mut start = (0.0_f32, 0.0_f32);
        let mut cur = (0.0_f32, 0.0_f32);
        for cmd in commands {
            match *cmd {
                PathCommand::MoveTo(x, y) => {
                    start = (x, y);
                    cur = (x, y);
                }
                PathCommand::LineTo(x, y) => {
                    area += cur.0 * y - x * cur.1;
                    cur = (x, y);
                }
                PathCommand::QuadTo(_, _, x, y) | PathCommand::CubicTo(_, _, _, _, x, y) => {
                    area += cur.0 * y - x * cur.1;
                    cur = (x, y);
                }
                PathCommand::Close => {
                    area += cur.0 * start.1 - start.0 * cur.1;
                    cur = start;
                }
            }
        }
        area.abs() * 0.5
    }

    #[test]
    fn icon_registry_builtins_and_custom_project_to_scene_item() {
        let mut reg = IconRegistry::with_builtins();
        let rect = Rect {
            x: 10.0,
            y: 20.0,
            width: 24.0,
            height: 24.0,
        };
        let color = [255, 255, 255, 255];

        for id in IconId::BUILTINS {
            let icon = reg
                .get(id)
                .unwrap_or_else(|| panic!("missing builtin icon {id:?}"));
            assert!(icon.filled, "builtin {id:?} must be filled: true");
            let item = reg
                .to_scene_item(id, rect, color, None)
                .unwrap_or_else(|| panic!("failed to project {id:?}"));
            match item {
                SceneItem::Path { path, rgba, clip } => {
                    assert!(!path.is_empty(), "empty path for {id:?}");
                    assert!(
                        path.commands.contains(&PathCommand::Close),
                        "builtin {id:?} must be closed"
                    );
                    assert_eq!(rgba, color);
                    assert_eq!(clip, None);
                }
                other => panic!("expected SceneItem::Path, got {other:?}"),
            }
        }

        // Verify IconId::Check matches checkmark_polygon normalized to 24x24.
        let check = reg.get(IconId::Check).unwrap();
        assert_eq!(
            check.commands.as_ref(),
            &[
                IconCmd::MoveTo(4.8, 12.48),
                IconCmd::LineTo(10.08, 17.76),
                IconCmd::LineTo(19.68, 7.2),
                IconCmd::LineTo(17.52, 5.04),
                IconCmd::LineTo(10.08, 13.44),
                IconCmd::LineTo(6.96, 10.32),
                IconCmd::Close,
            ]
        );

        let custom = IconPath {
            view_box: 24.0,
            commands: Cow::Owned(vec![
                IconCmd::MoveTo(4.0, 12.0),
                IconCmd::LineTo(20.0, 12.0),
            ]),
            filled: false,
            stroke_width: 2.0,
        };
        reg.register(7, custom);
        assert!(reg.get(IconId::Custom(7)).is_some());
        let item = reg
            .to_scene_item(IconId::Custom(7), rect, color, None)
            .expect("custom line icon should project");
        match item {
            SceneItem::Path { path, .. } => {
                assert!(
                    path.commands.contains(&PathCommand::Close),
                    "open stroke must expand to closed quad outline"
                );
                assert!(
                    signed_area(&path.commands) > 10.0,
                    "expanded stroke quad must have positive area"
                );
            }
            other => panic!("expected SceneItem::Path, got {other:?}"),
        }
    }
}
