//! 事件驱动平台抽象层(PAL)核心契约(`SPEC-04-R1`)。
//!
//! 职责:
//! - [`PlatformCapabilities`]: 显式能力位,禁止未实现能力假返回 `Ok(())`;
//! - [`PlatformEvent`] / [`AppHandler`] / [`AppRunner`]: 控制权反转接口,
//!   由应用层持有 `FrameEngine` 与前端,响应宿主事件回调;
//! - [`BaseWindowTable<H>`][]: 平台壳层共用的窗口状态表;
//! - [`OpaqueWindowHandle`] / [`OpaqueLayerHandle`] / [`OpaqueInputQueueHandle`] /
//!   [`OpaqueBufferHandle`]: 安全不透明句柄,避免在公有安全 `pub fn` 暴露裸指针。

use std::collections::BTreeMap;
use std::num::NonZeroUsize;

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

/// 事件驱动应用回调(`SPEC-04-R1.1`)。
///
/// 由上层应用(持有 `FrameEngine` 与前端)实现;平台壳层只在 OS 回调时调用,
/// 不再私吞 `FrameEngine` 或自建轮询 `sleep` 循环。
pub trait AppHandler {
    /// 处理单条平台事件;返回 `true` 请求退出事件循环。
    fn on_event(&mut self, window: WindowId, event: PlatformEvent) -> bool;

    /// 响应窗口重绘请求。
    ///
    /// # Errors
    /// 引擎 tick、布局或呈现失败时透传 [`FormaError`]。
    fn on_redraw(&mut self, window: WindowId) -> Result<(), FormaError>;
}

/// 控制权反转运行器(`SPEC-04-R1.1`)。
///
/// 持有应用处理器 [`AppHandler`],将平台投递的 [`PlatformEvent`] 派发至应用。
#[derive(Debug)]
#[deprecated(note = "use UnifiedHostLoop (Wave 11B/11E)")]
pub struct AppRunner<H> {
    handler: H,
}

#[allow(deprecated)]
impl<H: AppHandler> AppRunner<H> {
    /// 以应用处理器构造运行器。
    #[must_use]
    pub fn new(handler: H) -> Self {
        Self { handler }
    }

    /// 访问内部处理器(只读)。
    #[must_use]
    pub fn handler(&self) -> &H {
        &self.handler
    }

    /// 访问内部处理器(可变)。
    pub fn handler_mut(&mut self) -> &mut H {
        &mut self.handler
    }

    /// 消费运行器并取回处理器。
    #[must_use]
    pub fn into_handler(self) -> H {
        self.handler
    }

    /// 派发单条平台事件;遇到 [`WindowEvent::Redraw`] 时自动触发 [`AppHandler::on_redraw`]。
    ///
    /// 返回 `Ok(true)` 表示应用请求退出事件循环。
    ///
    /// # Errors
    /// 重绘失败时透传 [`FormaError`]。
    pub fn dispatch(&mut self, window: WindowId, event: PlatformEvent) -> Result<bool, FormaError> {
        let is_redraw = matches!(event, PlatformEvent::Window(WindowEvent::Redraw));
        let exit = self.handler.on_event(window, event);
        if is_redraw && !exit {
            self.handler.on_redraw(window)?;
        }
        Ok(exit)
    }

    /// 顺序派发一批平台事件,遇到退出请求立即停止。
    ///
    /// # Errors
    /// 任一重绘失败时透传 [`FormaError`]。
    pub fn run_events(
        &mut self,
        events: impl IntoIterator<Item = (WindowId, PlatformEvent)>,
    ) -> Result<bool, FormaError> {
        for (window, event) in events {
            if self.dispatch(window, event)? {
                return Ok(true);
            }
        }
        Ok(false)
    }

    /// 驱动六阶段反应器一轮并将合并后的平台事件派发给 [`AppHandler`]。
    ///
    /// 返回 `(本轮统计, 是否请求退出事件循环)`。
    ///
    /// # Errors
    /// 任一重绘失败时透传 [`FormaError`]。
    pub fn run_reactor_step<W: crate::reactor::ReactorWaiter>(
        &mut self,
        reactor: &mut crate::reactor::Reactor<W>,
        now_ns: u64,
    ) -> Result<(crate::reactor::ReactorTickStats, bool), FormaError> {
        let (stats, events) = reactor.run_once_collecting(now_ns, 0, None);
        let exited = self.run_events(events)?;
        Ok((stats, exited))
    }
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

/// 安全的非空不透明原生窗口句柄(替代公有安全 API 中的裸 `*mut c_void`)。
///
/// 平台后端的 `ffi.rs` 可提供 `unsafe fn from_raw(ptr)` 完成与原生指针的转换。
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct OpaqueWindowHandle(NonZeroUsize);

impl OpaqueWindowHandle {
    /// 从非零地址构造不透明窗口句柄(0 返回 `None`)。
    #[must_use]
    pub const fn from_addr(addr: usize) -> Option<Self> {
        match NonZeroUsize::new(addr) {
            Some(nz) => Some(Self(nz)),
            None => None,
        }
    }

    /// 获取底层非零地址(仅供平台 `ffi.rs` 还原原生指针)。
    #[must_use]
    pub const fn addr(self) -> usize {
        self.0.get()
    }
}

/// 安全的非空不透明原生层句柄(如 `CALayer`)。
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct OpaqueLayerHandle(NonZeroUsize);

impl OpaqueLayerHandle {
    /// 从非零地址构造不透明层句柄(0 返回 `None`)。
    #[must_use]
    pub const fn from_addr(addr: usize) -> Option<Self> {
        match NonZeroUsize::new(addr) {
            Some(nz) => Some(Self(nz)),
            None => None,
        }
    }

    /// 获取底层非零地址(仅供平台 `ffi.rs` 还原原生指针)。
    #[must_use]
    pub const fn addr(self) -> usize {
        self.0.get()
    }
}

/// 安全的非空不透明原生输入队列句柄(如 `AInputQueue`)。
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct OpaqueInputQueueHandle(NonZeroUsize);

impl OpaqueInputQueueHandle {
    /// 从非零地址构造不透明输入队列句柄(0 返回 `None`)。
    #[must_use]
    pub const fn from_addr(addr: usize) -> Option<Self> {
        match NonZeroUsize::new(addr) {
            Some(nz) => Some(Self(nz)),
            None => None,
        }
    }

    /// 获取底层非零地址(仅供平台 `ffi.rs` 还原原生指针)。
    #[must_use]
    pub const fn addr(self) -> usize {
        self.0.get()
    }
}

/// 安全的非空不透明原生帧缓冲句柄(如 `CVPixelBuffer`)。
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct OpaqueBufferHandle(NonZeroUsize);

impl OpaqueBufferHandle {
    /// 从非零地址构造不透明缓冲句柄(0 返回 `None`)。
    #[must_use]
    pub const fn from_addr(addr: usize) -> Option<Self> {
        match NonZeroUsize::new(addr) {
            Some(nz) => Some(Self(nz)),
            None => None,
        }
    }

    /// 获取底层非零地址(仅供平台 `ffi.rs` 还原原生指针)。
    #[must_use]
    pub const fn addr(self) -> usize {
        self.0.get()
    }
}

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used, clippy::expect_used, deprecated)]

    use super::*;

    struct RecordingHandler {
        events: Vec<(WindowId, PlatformEvent)>,
        redraws: Vec<WindowId>,
        exit_on_close: bool,
    }

    impl AppHandler for RecordingHandler {
        fn on_event(&mut self, window: WindowId, event: PlatformEvent) -> bool {
            let should_exit = self.exit_on_close
                && matches!(event, PlatformEvent::Window(WindowEvent::CloseRequested));
            self.events.push((window, event));
            should_exit
        }

        fn on_redraw(&mut self, window: WindowId) -> Result<(), FormaError> {
            self.redraws.push(window);
            Ok(())
        }
    }

    #[test]
    fn capabilities_bitflags_compose_and_query() {
        let caps = PlatformCapabilities::PRESENT_PIXELS | PlatformCapabilities::IME;
        assert!(caps.contains(PlatformCapabilities::PRESENT_PIXELS));
        assert!(caps.contains(PlatformCapabilities::IME));
        assert!(!caps.contains(PlatformCapabilities::GPU_SURFACE));
        assert!(PlatformCapabilities::NONE.is_empty());
    }

    #[test]
    fn app_runner_dispatches_events_and_invokes_redraw() {
        let handler = RecordingHandler {
            events: Vec::new(),
            redraws: Vec::new(),
            exit_on_close: true,
        };
        let mut runner = AppRunner::new(handler);
        let exited = runner
            .run_events([
                (WindowId(1), PlatformEvent::Window(WindowEvent::Redraw)),
                (
                    WindowId(1),
                    PlatformEvent::Key {
                        key: None,
                        text: Some("a".to_owned()),
                        modifiers: Modifiers::SHIFT,
                        pressed: true,
                    },
                ),
                (
                    WindowId(1),
                    PlatformEvent::Window(WindowEvent::CloseRequested),
                ),
            ])
            .unwrap();
        assert!(exited);
        assert_eq!(runner.handler().redraws, vec![WindowId(1)]);
        assert_eq!(runner.handler().events.len(), 3);
    }

    #[test]
    fn opaque_handles_reject_zero_address() {
        assert!(OpaqueWindowHandle::from_addr(0).is_none());
        assert!(OpaqueLayerHandle::from_addr(0).is_none());
        assert!(OpaqueInputQueueHandle::from_addr(0).is_none());
        assert!(OpaqueBufferHandle::from_addr(0).is_none());
        assert_eq!(
            OpaqueWindowHandle::from_addr(0x1000).unwrap().addr(),
            0x1000
        );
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
    fn app_runner_drives_reactor_step_with_coalesced_pointer_moves_and_redraw() {
        use crate::reactor::{Reactor, ReactorConfig, VirtualWaiter};

        let mut reactor = Reactor::new(VirtualWaiter::new(0), ReactorConfig::default());
        for i in 0..5 {
            reactor.coalescer_mut().push(
                WindowId(1),
                PlatformEvent::Pointer {
                    id: 1,
                    kind: PointerKind::Move,
                    button: 0,
                    x: i as f32 * 10.0,
                    y: 20.0,
                    scale: 1.0,
                },
            );
        }
        reactor
            .coalescer_mut()
            .push(WindowId(1), PlatformEvent::Window(WindowEvent::Redraw));

        let mut runner = AppRunner::new(RecordingHandler {
            events: Vec::new(),
            redraws: Vec::new(),
            exit_on_close: true,
        });
        let (stats, exited) = runner.run_reactor_step(&mut reactor, 0).unwrap();
        assert!(!exited);
        assert_eq!(stats.events_in, 6);
        assert_eq!(stats.events_after_coalesce, 2);
        assert_eq!(runner.handler().events.len(), 2);
        assert_eq!(runner.handler().redraws, vec![WindowId(1)]);
    }
}
