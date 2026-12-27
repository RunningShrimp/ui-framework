//! Linux GTK4 桌面表面:实现 [`Surface`] 与 [`PresentTarget`] (零 `unsafe`,全部 FFI 收口 `ffi.rs`)。

use std::time::Duration;

use forma_kernel::FormaError;
use forma_layout::Size;
use forma_runtime::native::NativeEvent;
use forma_runtime::{
    BaseWindowTable, PlatformCapabilities, PresentFrame, PresentOutcome, PresentTarget, ShellEvent,
    Surface, WindowId, WindowSpec,
};

use crate::OpaqueWindowHandle;

use crate::linux::ffi;
use crate::linux::keymap::{map_linux_key, translate_raw_event};

/// 每帧轮询间隔(空闲时让出 CPU)。
pub const POLL_INTERVAL: Duration = Duration::from_millis(8);

/// Linux 桌面平台表面(`Surface` + `PresentTarget`)。
pub struct LinuxSurface {
    windows: BaseWindowTable<ffi::GtkWindowHandles>,
    events: Vec<ShellEvent>,
    native: Vec<NativeEvent>,
    last_pointer: (f32, f32),
    scale_factor: f32,
    pending_window: Option<OpaqueWindowHandle>,
    initialized: bool,
}

impl std::fmt::Debug for LinuxSurface {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("LinuxSurface")
            .field("windows", &self.windows.len())
            .field("initialized", &self.initialized)
            .finish_non_exhaustive()
    }
}

impl LinuxSurface {
    /// 构造表面;可通过 [`Self::attach_window`] 挂接已有窗口,或直接 [`Surface::open`] 创建 GTK4 窗口。
    #[must_use]
    pub fn new() -> Self {
        Self {
            windows: BaseWindowTable::new(),
            events: Vec::new(),
            native: Vec::new(),
            last_pointer: (0.0, 0.0),
            scale_factor: 1.0,
            pending_window: None,
            initialized: false,
        }
    }

    /// 挂接宿主提供的安全不透明 `GtkWidget` 句柄。
    pub fn attach_window(&mut self, widget: OpaqueWindowHandle) -> Result<(), FormaError> {
        self.pending_window = Some(widget);
        Ok(())
    }

    /// 确保 GTK4 已初始化(幂等)。
    fn ensure_init(&mut self) {
        if !self.initialized {
            ffi::init_gtk();
            self.initialized = true;
        }
    }

    /// 推进一次非阻塞 GLib 事件迭代。
    pub fn pump_os(&mut self) {
        if !self.initialized {
            return;
        }
        ffi::drain_main_context();
        let mut closed = Vec::new();
        for (id, entry) in self.windows.iter_mut() {
            if !entry.open {
                continue;
            }
            for raw in entry.handle.drain_events() {
                if let Some(ev) = translate_raw_event(id, raw, &mut self.last_pointer) {
                    self.native.push(ev);
                }
            }
            if !entry.handle.is_visible() {
                entry.open = false;
                closed.push(id);
                continue;
            }
            let (w, h) = entry.handle.size();
            if w > 0 && h > 0 && (w as u32 != entry.width || h as u32 != entry.height) {
                entry.width = w as u32;
                entry.height = h as u32;
                self.events.push(ShellEvent::Resized {
                    id,
                    width: entry.width,
                    height: entry.height,
                    scale_factor: entry.scale_factor,
                });
            }
        }
        for id in closed {
            self.events.push(ShellEvent::CloseRequested { id });
        }
    }

    /// 宿主投递 GDK 键值:未知键返回 `None` 并安全忽略(严禁误发 `Escape`)。
    pub fn push_keyval(&mut self, id: WindowId, keyval: u32, shift: bool) {
        if let Some(key) = map_linux_key(keyval) {
            self.native.push(NativeEvent::KeyPressed { id, key, shift });
        }
    }

    /// 宿主投递指针按下事件。
    pub fn push_pointer_pressed(&mut self, id: WindowId, x: f32, y: f32) {
        self.native.push(NativeEvent::PointerPressed { id, x, y });
    }

    /// 宿主投递指针抬起事件。
    pub fn push_pointer_released(&mut self, id: WindowId, x: f32, y: f32) {
        self.native.push(NativeEvent::PointerReleased { id, x, y });
    }

    /// 宿主投递指针移动/悬停事件。
    pub fn push_pointer_moved(&mut self, id: WindowId, x: f32, y: f32) {
        self.native.push(NativeEvent::PointerMoved { id, x, y });
    }

    /// 宿主投递滚轮事件。
    pub fn push_wheel(&mut self, id: WindowId, x: f32, y: f32, delta_y: f32) {
        self.native.push(NativeEvent::Wheel { id, x, y, delta_y });
    }

    /// 焦点变化(GTK focus 事件):更新状态并推 `FocusChanged`。
    pub fn set_focus(&mut self, id: WindowId, focused: bool) {
        if let Some(window) = self.windows.get_mut(id) {
            window.focused = focused;
            self.events.push(ShellEvent::FocusChanged { id, focused });
        }
    }

    /// 视口变化(GTK configure 事件):更新尺寸并推 `Resized`。
    pub fn resize(&mut self, width: u32, height: u32) {
        let mut first_id = None;
        for (id, window) in self.windows.iter_mut() {
            if first_id.is_none() {
                first_id = Some(id);
            }
            window.width = width;
            window.height = height;
        }
        if let Some(id) = first_id {
            self.events.push(ShellEvent::Resized {
                id,
                width,
                height,
                scale_factor: self.scale_factor,
            });
        }
    }

    /// 取走累积的原生事件(引擎 tick 前交给 `tick_with_inputs`)。
    pub fn take_native_events(&mut self) -> Vec<NativeEvent> {
        std::mem::take(&mut self.native)
    }
}

impl Default for LinuxSurface {
    fn default() -> Self {
        Self::new()
    }
}

impl Surface for LinuxSurface {
    fn open(&mut self, spec: &WindowSpec) -> Result<WindowId, FormaError> {
        self.ensure_init();
        let handles = ffi::GtkWindowHandles::open(
            self.pending_window.take(),
            &spec.title,
            spec.width,
            spec.height,
        )?;
        self.scale_factor = spec.scale_factor;
        let id = self.windows.insert(
            handles,
            spec.title.clone(),
            spec.width,
            spec.height,
            spec.scale_factor,
            true,
        );
        self.events.push(ShellEvent::Opened { id });
        Ok(id)
    }

    fn poll(&mut self) -> Vec<ShellEvent> {
        self.pump_os();
        std::mem::take(&mut self.events)
    }

    fn close(&mut self, id: WindowId) -> Result<(), FormaError> {
        if let Some(window) = self.windows.get_mut(id)
            && window.open
        {
            window.open = false;
            window.handle.destroy();
        }
        Ok(())
    }

    fn set_title(&mut self, id: WindowId, title: &str) -> Result<(), FormaError> {
        let window = self
            .windows
            .get_mut(id)
            .ok_or_else(|| FormaError::InvalidOperation {
                reason: "Linux 窗口句柄未知".to_owned(),
            })?;
        window.title = title.to_owned();
        window.handle.set_title(title);
        Ok(())
    }

    fn request_redraw(&mut self, id: WindowId) -> Result<(), FormaError> {
        let _ = self
            .windows
            .get(id)
            .ok_or_else(|| FormaError::InvalidOperation {
                reason: "Linux 窗口句柄未知".to_owned(),
            })?;
        self.events.push(ShellEvent::RedrawRequested { id });
        Ok(())
    }

    fn size(&self, id: WindowId) -> Option<Size<f32>> {
        self.windows.size(id)
    }

    fn scale_factor(&self, id: WindowId) -> Option<f32> {
        self.windows.scale_factor(id)
    }

    fn is_open(&self, id: WindowId) -> bool {
        self.windows.is_open(id)
    }

    fn capabilities(&self) -> PlatformCapabilities {
        PlatformCapabilities::PRESENT_PIXELS | PlatformCapabilities::MULTI_WINDOW
    }
}

impl PresentTarget for LinuxSurface {
    fn size(&self, window: WindowId) -> Option<Size<f32>> {
        self.windows.size(window)
    }

    fn present_frame(
        &mut self,
        window: WindowId,
        frame: PresentFrame,
    ) -> Result<PresentOutcome, FormaError> {
        let pixels = match frame {
            PresentFrame::CpuPixels { pixels, .. } => pixels,
            PresentFrame::SceneDirect { .. } => {
                return Err(FormaError::CapabilityDenied {
                    extension: "platform.linux".to_owned(),
                    reason: "LinuxSurface does not support SceneDirect".to_owned(),
                });
            }
        };
        let target = self.windows.get(window).filter(|w| w.open).ok_or_else(|| {
            FormaError::InvalidOperation {
                reason: format!("Linux 窗口 {window:?} 未打开或已关闭"),
            }
        })?;
        let stride =
            (pixels.width as usize)
                .checked_mul(4)
                .ok_or_else(|| FormaError::InvalidOperation {
                    reason: "Linux 帧 stride 溢出".to_owned(),
                })?;
        let expected = stride.checked_mul(pixels.height as usize).ok_or_else(|| {
            FormaError::InvalidOperation {
                reason: "Linux 帧尺寸溢出".to_owned(),
            }
        })?;
        if pixels.width == 0 || pixels.height == 0 || pixels.rgba.len() < expected {
            return Err(FormaError::InvalidOperation {
                reason: "Linux 帧缓冲尺寸不匹配".to_owned(),
            });
        }
        target
            .handle
            .present_rgba(&pixels.rgba, pixels.width, pixels.height, stride, expected)?;
        Ok(PresentOutcome::PresentedFull)
    }
}
