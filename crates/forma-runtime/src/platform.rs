//! 事件驱动平台抽象层(PAL)核心契约(`SPEC-04-R1`)。
//!
//! 职责:
//! - [`PlatformCapabilities`]: 显式能力位,禁止未实现能力假返回 `Ok(())`;
//! - [`PlatformEvent`]: 控制权反转事件模型,由应用层持有 `FrameEngine` 与前端响应宿主回调;
//! - [`BaseWindowTable<H>`][]: 平台壳层共用的窗口状态表。

use std::collections::BTreeMap;

use forma_kernel::{FormaError, Key};
use forma_layout::Size;

use crate::surface::WindowId;

/// 平台适配器能力位(`SPEC-04-R1.2`)。
///
/// 未置位的能力在调用对应方法时 **MUST** 返回 [`FormaError::CapabilityDenied`]。
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub struct PlatformCapabilities(u32);

impl PlatformCapabilities {
    /// 无可用能力(非目标空壳默认值)。
    pub const NONE: Self = Self(0);
    /// 支持 CPU RGBA8 像素呈现。
    pub const PRESENT_PIXELS: Self = Self(1 << 0);
    /// 支持 GPU 原生表面(Metal/DXGI/Vulkan/GL)。
    pub const GPU_SURFACE: Self = Self(1 << 1);
    /// 支持多窗口独立创建与呈现。
    pub const MULTI_WINDOW: Self = Self(1 << 2);
    /// 支持系统输入法预编辑/提交。
    pub const IME: Self = Self(1 << 3);
    /// 支持系统无障碍树桥接(VoiceOver/UIA/AT-SPI2/TalkBack)。
    pub const ACCESSIBILITY: Self = Self(1 << 4);
    /// 支持原生菜单栏同步与命令回调。
    pub const NATIVE_MENU: Self = Self(1 << 5);
    /// 支持系统剪贴板。
    pub const CLIPBOARD: Self = Self(1 << 6);
    /// 支持刘海/折痕/系统栏安全区查询。
    pub const SAFE_AREA: Self = Self(1 << 7);
    /// 支持自定义窗口装饰/标题栏显隐与尺寸限制（主机 ArkTS `@ohos.window` 层能力，如 HarmonyOS PC `2in1`）。
    pub const WINDOW_DECOR: Self = Self(1 << 8);
    /// 支持原生鼠标按键/悬停/滚轮轴事件回调（如 HarmonyOS PC `2in1`）。
    pub const MOUSE_POINTER: Self = Self(1 << 9);
    /// 支持 UDMF 统一拖拽数据载荷原生编解码（如 HarmonyOS PC `2in1`）。
    pub const UDMF_DRAG_DROP: Self = Self(1 << 10);
    /// 支持原生 OS 光标形状同步（`SPEC-V4-04-R1`）。
    pub const CURSOR: Self = Self(1 << 11);
    /// 支持无边框窗口装饰、拖拽区与客户区缩放命中（`SPEC-V4-04-R5`）。
    pub const WINDOW_CHROME: Self = Self(1 << 12);
    /// 支持原生系统托盘图标创建与销毁（`SPEC-V4-04-R5`）。
    pub const SYSTEM_TRAY: Self = Self(1 << 13);
    /// 支持原生全局快捷键注册与注销（`SPEC-V4-04-R5`）。
    pub const GLOBAL_HOTKEY: Self = Self(1 << 14);
    /// 支持原生保存/打开文件对话框（`SPEC-V4-04-R5`）。
    pub const FILE_DIALOG: Self = Self(1 << 15);
    /// 支持原生系统通知发送（`SPEC-V4-04-R5`）。
    pub const NOTIFICATIONS: Self = Self(1 << 16);
    /// 支持原生系统权限查询与请求（`SPEC-V4-04-R5`）。
    pub const PERMISSIONS: Self = Self(1 << 17);
    /// 支持原生弹出窗口/面板（`SPEC-V4-04-R5`）。
    pub const NATIVE_POPUP: Self = Self(1 << 18);

    /// 从原始位值构造。
    #[must_use]
    pub const fn from_bits(bits: u32) -> Self {
        Self(bits)
    }

    /// 返回原始位值。
    #[must_use]
    pub const fn bits(self) -> u32 {
        self.0
    }

    /// 是否为空能力集。
    #[must_use]
    pub const fn is_empty(self) -> bool {
        self.0 == 0
    }

    /// 是否包含指定全部能力位。
    #[must_use]
    pub const fn contains(self, other: Self) -> bool {
        (self.0 & other.0) == other.0
    }

    /// 合并能力位。
    #[must_use]
    pub const fn union(self, other: Self) -> Self {
        Self(self.0 | other.0)
    }
}

impl core::ops::BitOr for PlatformCapabilities {
    type Output = Self;

    fn bitor(self, rhs: Self) -> Self::Output {
        self.union(rhs)
    }
}

impl core::ops::BitOrAssign for PlatformCapabilities {
    fn bitor_assign(&mut self, rhs: Self) {
        self.0 |= rhs.0;
    }
}

/// Required local Windows named-pipe prefix for FormaUI live attach.
pub const WINDOWS_PIPE_PREFIX: &str = r"\\.\pipe\forma-ax-";
/// Maximum Windows named-pipe path length (Win32 API limit).
pub const MAX_WINDOWS_PIPE_PATH_LEN: usize = 256;

/// Validates a strictly local Windows named pipe endpoint (`\\.\pipe\forma-ax-<id>`).
///
/// Rejects remote UNC pipes (`\\server\pipe\...`), embedded NUL, slashes/backslashes in `<id>`,
/// empty `<id>`, `.` / `..`, or length > 256.
///
/// # Errors
/// - Returns [`FormaError::CapabilityDenied`] if `pipe_path` does not start with
///   [`WINDOWS_PIPE_PREFIX`].
/// - Returns [`FormaError::InvalidOperation`] if `pipe_path` exceeds [`MAX_WINDOWS_PIPE_PATH_LEN`]
///   or contains an invalid suffix.
pub fn validate_windows_pipe_name(pipe_path: &str) -> Result<String, FormaError> {
    if pipe_path.len() > MAX_WINDOWS_PIPE_PATH_LEN {
        return Err(FormaError::InvalidOperation {
            reason: format!("named pipe path exceeds {MAX_WINDOWS_PIPE_PATH_LEN} bytes"),
        });
    }
    let Some(suffix) = pipe_path.strip_prefix(WINDOWS_PIPE_PREFIX) else {
        return Err(FormaError::CapabilityDenied {
            extension: "ax".into(),
            reason: format!(
                "named pipe `{pipe_path}` must start with `{WINDOWS_PIPE_PREFIX}` (local only)"
            ),
        });
    };
    if suffix.is_empty()
        || !suffix
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'-' | b'_' | b'.'))
        || suffix == "."
        || suffix == ".."
        || suffix.contains("..")
    {
        return Err(FormaError::InvalidOperation {
            reason: format!("invalid named pipe suffix `{suffix}`"),
        });
    }
    Ok(pipe_path.to_owned())
}

/// 构造统一的 [`FormaError::CapabilityDenied`] 错误。
#[must_use]
pub fn capability_denied(extension: &str, reason: impl Into<String>) -> FormaError {
    FormaError::CapabilityDenied {
        extension: extension.to_owned(),
        reason: reason.into(),
    }
}

/// 键盘修饰键位(`SPEC-04-R1.4`)。
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub struct Modifiers(u8);

impl Modifiers {
    /// 无修饰键。
    pub const NONE: Self = Self(0);
    /// Shift。
    pub const SHIFT: Self = Self(1 << 0);
    /// Control。
    pub const CTRL: Self = Self(1 << 1);
    /// Alt / Option。
    pub const ALT: Self = Self(1 << 2);
    /// Meta / Command / Super。
    pub const META: Self = Self(1 << 3);

    /// 返回原始位值。
    #[must_use]
    pub const fn bits(self) -> u8 {
        self.0
    }

    /// 是否包含指定修饰键。
    #[must_use]
    pub const fn contains(self, other: Self) -> bool {
        (self.0 & other.0) == other.0
    }

    /// 合并修饰键。
    #[must_use]
    pub const fn union(self, other: Self) -> Self {
        Self(self.0 | other.0)
    }
}

impl core::ops::BitOr for Modifiers {
    type Output = Self;

    fn bitor(self, rhs: Self) -> Self::Output {
        self.union(rhs)
    }
}

impl From<forma_kernel::Modifiers> for Modifiers {
    fn from(m: forma_kernel::Modifiers) -> Self {
        let mut out = Self::NONE;
        if m.shift {
            out = out.union(Self::SHIFT);
        }
        if m.ctrl {
            out = out.union(Self::CTRL);
        }
        if m.alt {
            out = out.union(Self::ALT);
        }
        if m.meta {
            out = out.union(Self::META);
        }
        out
    }
}

impl From<Modifiers> for forma_kernel::Modifiers {
    fn from(m: Modifiers) -> Self {
        Self {
            shift: m.contains(Modifiers::SHIFT),
            ctrl: m.contains(Modifiers::CTRL),
            alt: m.contains(Modifiers::ALT),
            meta: m.contains(Modifiers::META),
        }
    }
}

/// 指针事件类别(`SPEC-04-R1.4`)。
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum PointerKind {
    /// 按下。
    Down,
    /// 抬起。
    Up,
    /// 移动或悬停。
    Move,
    /// 系统取消(例如来电/手势中断)。
    Cancel,
}

/// 输入法组合事件(`SPEC-04-R1.4`)。
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum ImeEvent {
    /// 开始组合。
    Begin,
    /// 预编辑文本更新。
    Preedit(String),
    /// 最终提交文本。
    Commit(String),
    /// 取消组合。
    Cancel,
}

/// 窗口生命周期事件(`SPEC-04-R1.4`)。
#[derive(Clone, Debug, PartialEq)]
pub enum WindowEvent {
    /// 尺寸或缩放因子变化。
    Resized {
        /// 逻辑尺寸(dp)。
        logical: Size<f32>,
        /// 物理像素尺寸。
        physical: (u32, u32),
        /// 缩放因子。
        scale: f32,
    },
    /// 焦点获得/失去。
    Focused(bool),
    /// 请求关闭窗口。
    CloseRequested,
    /// 请求重绘一帧。
    Redraw,
    /// 应用进入挂起/后台。
    Suspended,
    /// 应用从挂起恢复。
    Resumed,
}

/// 统一事件驱动平台事件(`SPEC-04-R1.4`)。
#[derive(Clone, Debug, PartialEq)]
pub enum PlatformEvent {
    /// 键盘事件(未知键位 `key` 为 `None`,绝不回退为 `Escape`)。
    Key {
        /// 逻辑键位(未识别按键为 `None`)。
        key: Option<Key>,
        /// 经修饰键/死键解析后的可打印文本。
        text: Option<String>,
        /// 当前修饰键位。
        modifiers: Modifiers,
        /// `true` 为按下,`false` 为抬起。
        pressed: bool,
    },
    /// 指针/触摸事件。
    Pointer {
        /// 指针/触点 ID。
        id: u64,
        /// 事件类别。
        kind: PointerKind,
        /// 按键编号(0 主键/触摸)。
        button: u8,
        /// 逻辑 X。
        x: f32,
        /// 逻辑 Y。
        y: f32,
        /// 当前窗口缩放因子。
        scale: f32,
    },
    /// 滚轮/触控板滚动事件。
    Wheel {
        /// 水平增量(dp)。
        dx: f32,
        /// 垂直增量(dp)。
        dy: f32,
    },
    /// 输入法事件。
    Ime(ImeEvent),
    /// 窗口生命周期事件。
    Window(WindowEvent),
}

/// 平台窗口表项(`SPEC-04-R1.4` 共享基础结构)。
#[derive(Clone, Debug)]
pub struct WindowEntry<H> {
    /// 平台原生句柄/状态。
    pub handle: H,
    /// 标题。
    pub title: String,
    /// 逻辑宽(dp)。
    pub width: u32,
    /// 逻辑高(dp)。
    pub height: u32,
    /// 缩放因子。
    pub scale_factor: f32,
    /// 是否获得焦点。
    pub focused: bool,
    /// 是否仍处于打开态。
    pub open: bool,
}

/// 共享窗口状态表(`SPEC-04-R1.4`),消除各壳层重复的 `BTreeMap` 样板。
#[derive(Clone, Debug)]
pub struct BaseWindowTable<H> {
    next_id: u64,
    windows: BTreeMap<u64, WindowEntry<H>>,
}

impl<H> Default for BaseWindowTable<H> {
    fn default() -> Self {
        Self::new()
    }
}

impl<H> BaseWindowTable<H> {
    /// 创建空窗口表(首个窗口 ID 为 1)。
    #[must_use]
    pub const fn new() -> Self {
        Self {
            next_id: 1,
            windows: BTreeMap::new(),
        }
    }

    /// 插入新窗口并返回分配的 [`WindowId`]。
    pub fn insert(
        &mut self,
        handle: H,
        title: impl Into<String>,
        width: u32,
        height: u32,
        scale_factor: f32,
        focused: bool,
    ) -> WindowId {
        let id = self.next_id;
        self.next_id += 1;
        self.windows.insert(
            id,
            WindowEntry {
                handle,
                title: title.into(),
                width,
                height,
                scale_factor,
                focused,
                open: true,
            },
        );
        WindowId(id)
    }

    /// 按 ID 只读查询窗口。
    #[must_use]
    pub fn get(&self, id: WindowId) -> Option<&WindowEntry<H>> {
        self.windows.get(&id.0)
    }

    /// 按 ID 可变查询窗口。
    pub fn get_mut(&mut self, id: WindowId) -> Option<&mut WindowEntry<H>> {
        self.windows.get_mut(&id.0)
    }

    /// 移除并返回窗口记录。
    pub fn remove(&mut self, id: WindowId) -> Option<WindowEntry<H>> {
        self.windows.remove(&id.0)
    }

    /// 返回首个窗口 ID(单窗后端便利方法)。
    #[must_use]
    pub fn first_id(&self) -> Option<WindowId> {
        self.windows.keys().next().copied().map(WindowId)
    }

    /// 当前窗口数。
    #[must_use]
    pub fn len(&self) -> usize {
        self.windows.len()
    }

    /// 窗口表是否为空。
    #[must_use]
    pub fn is_empty(&self) -> bool {
        self.windows.is_empty()
    }

    /// 查询窗口逻辑尺寸。
    #[must_use]
    pub fn size(&self, id: WindowId) -> Option<Size<f32>> {
        self.windows.get(&id.0).map(|w| Size {
            width: w.width as f32,
            height: w.height as f32,
        })
    }

    /// 查询窗口缩放因子。
    #[must_use]
    pub fn scale_factor(&self, id: WindowId) -> Option<f32> {
        self.windows.get(&id.0).map(|w| w.scale_factor)
    }

    /// 查询窗口是否打开。
    #[must_use]
    pub fn is_open(&self, id: WindowId) -> bool {
        self.windows.get(&id.0).is_some_and(|w| w.open)
    }

    /// 返回全部窗口的 `(WindowId, &WindowEntry<H>)` 迭代器。
    pub fn iter(&self) -> impl Iterator<Item = (WindowId, &WindowEntry<H>)> {
        self.windows
            .iter()
            .map(|(&id, entry)| (WindowId(id), entry))
    }

    /// 返回全部窗口的 `(WindowId, &mut WindowEntry<H>)` 迭代器。
    pub fn iter_mut(&mut self) -> impl Iterator<Item = (WindowId, &mut WindowEntry<H>)> {
        self.windows
            .iter_mut()
            .map(|(&id, entry)| (WindowId(id), entry))
    }
}

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used, clippy::expect_used)]

    use super::*;

    #[test]
    fn capabilities_bitflags_compose_and_query() {
        let caps = PlatformCapabilities::PRESENT_PIXELS | PlatformCapabilities::IME;
        assert!(caps.contains(PlatformCapabilities::PRESENT_PIXELS));
        assert!(caps.contains(PlatformCapabilities::IME));
        assert!(!caps.contains(PlatformCapabilities::GPU_SURFACE));
        assert!(PlatformCapabilities::NONE.is_empty());

        let base_bits = PlatformCapabilities::PRESENT_PIXELS
            | PlatformCapabilities::GPU_SURFACE
            | PlatformCapabilities::MULTI_WINDOW
            | PlatformCapabilities::IME
            | PlatformCapabilities::ACCESSIBILITY
            | PlatformCapabilities::NATIVE_MENU
            | PlatformCapabilities::CLIPBOARD
            | PlatformCapabilities::SAFE_AREA;
        let desktop_caps = [
            PlatformCapabilities::WINDOW_DECOR,
            PlatformCapabilities::MOUSE_POINTER,
            PlatformCapabilities::UDMF_DRAG_DROP,
        ];
        let mut seen = base_bits.bits();
        for cap in desktop_caps {
            assert!(!cap.is_empty());
            assert_eq!(seen & cap.bits(), 0);
            seen |= cap.bits();
        }
    }

    #[test]
    fn base_window_table_manages_entries_and_queries() {
        let mut table = BaseWindowTable::new();
        let id = table.insert(42u32, "main", 800, 600, 2.0, true);
        assert_eq!(id, WindowId(1));
        assert_eq!(table.len(), 1);
        assert_eq!(
            table.size(id),
            Some(Size {
                width: 800.0,
                height: 600.0,
            })
        );
        assert_eq!(table.scale_factor(id), Some(2.0));
        assert!(table.is_open(id));
        table.remove(id);
        assert!(table.is_empty());
        assert!(!table.is_open(id));
    }

    #[test]
    fn validate_windows_pipe_name_enforces_local_forma_ax_prefix() {
        assert_eq!(
            validate_windows_pipe_name(r"\\.\pipe\forma-ax-42").unwrap(),
            r"\\.\pipe\forma-ax-42"
        );
        assert_eq!(
            validate_windows_pipe_name(r"\\.\pipe\forma-ax-my_app.1").unwrap(),
            r"\\.\pipe\forma-ax-my_app.1"
        );

        assert!(matches!(
            validate_windows_pipe_name(r"\\evil\pipe\forma-ax-42"),
            Err(FormaError::CapabilityDenied { .. })
        ));
        assert!(matches!(
            validate_windows_pipe_name(r"\\.\pipe\other"),
            Err(FormaError::CapabilityDenied { .. })
        ));

        for bad in [
            r"\\.\pipe\forma-ax-",
            r"\\.\pipe\forma-ax-a\b",
            r"\\.\pipe\forma-ax-a/b",
            r"\\.\pipe\forma-ax-.",
            r"\\.\pipe\forma-ax-..",
            r"\\.\pipe\forma-ax-a..b",
            "\\\\.\\pipe\\forma-ax-a\0b",
        ] {
            assert!(
                matches!(
                    validate_windows_pipe_name(bad),
                    Err(FormaError::InvalidOperation { .. })
                ),
                "expected InvalidOperation for {bad:?}"
            );
        }

        let overlong = format!(
            "{}{}",
            WINDOWS_PIPE_PREFIX,
            "a".repeat(MAX_WINDOWS_PIPE_PATH_LEN - WINDOWS_PIPE_PREFIX.len() + 1)
        );
        assert!(matches!(
            validate_windows_pipe_name(&overlong),
            Err(FormaError::InvalidOperation { .. })
        ));
    }
}
