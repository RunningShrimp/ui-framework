//! Linux 桌面表面:实现 [`Surface`] 与 [`PresentTarget`]。
//!
//! - 事件/生命周期:宿主(main loop 线程)把 GTK 回调转给本层 `attach_window` /
//!   `set_focus` / `resize`;引擎每 tick 经 `take_native_events` 取走输入、`poll`
//!   取走壳层事件。
//! - 呈现:GTK4 的 CPU 呈现需 `GdkMemoryTexture` 管线(枚举值文档未核实),
//!   [`PresentTarget::present`] 显式返回错误,接入留 E4/E7 运行级;本层完成
//!   事件/生命周期/标题等类型级面。
//!
//! 坐标约定:X11 输入坐标左上原点、y 轴向下,与 UI 一致,无需翻转。

use std::collections::BTreeMap;
use std::ffi::c_void;
use std::ptr;
use std::time::Duration;

use forma_kernel::{FormaError, PixelBuffer};
use forma_layout::Size;
use forma_shell::{PresentTarget, ShellEvent, Surface, WindowId, WindowSpec};
use forma_shell_native::NativeEvent;

use crate::ffi;
use crate::keymap::map_linux_key;

/// 每帧轮询间隔(空闲时让出 CPU)。
pub const POLL_INTERVAL: Duration = Duration::from_millis(8);

/// 一个 Linux 桌面窗口(GTK `GtkWidget` + 视口状态)。
#[derive(Debug)]
struct LinuxWindow {
    #[allow(dead_code)] // 宿主侧 gtk_window_new 产物;呈现管线接入(E4/E7)前无读点
    widget: *mut ffi::GtkWidget,
    title: String,
    width: u32,
    height: u32,
    scale_factor: f32,
    focused: bool,
    open: bool,
}

/// Linux 桌面平台表面(`Surface` + `PresentTarget`)。
pub struct LinuxSurface {
    windows: BTreeMap<u64, LinuxWindow>,
    next_id: u64,
    events: Vec<ShellEvent>,
    native: Vec<NativeEvent>,
    size: Option<Size<f32>>,
    scale_factor: f32,
    pending_window: *mut ffi::GtkWidget,
}

impl std::fmt::Debug for LinuxSurface {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("LinuxSurface")
            .field("windows", &self.windows.len())
            .field("size", &self.size)
            .finish_non_exhaustive()
    }
}

impl LinuxSurface {
    /// 构造表面;`attach_window` 之后 `open`。
    #[must_use]
    pub fn new() -> Self {
        Self {
            windows: BTreeMap::new(),
            next_id: 0,
            events: Vec::new(),
            native: Vec::new(),
            size: None,
            scale_factor: 1.0,
            pending_window: ptr::null_mut(),
        }
    }

    /// 挂接宿主 `gtk_window_new` 产物(`GtkWidget*`;`open` 时生效)。
    pub fn attach_window(&mut self, widget: *mut c_void) {
        self.pending_window = widget;
    }

    /// 宿主把键值交给本层:翻译并累积按键事件。
    pub fn push_keyval(&mut self, id: WindowId, keyval: u32, shift: bool) {
        let key = map_linux_key(keyval);
        self.native.push(NativeEvent::KeyPressed { id, key, shift });
    }

    /// 焦点变化(GTK focus 事件):更新状态并推 `FocusChanged`。
    pub fn set_focus(&mut self, id: WindowId, focused: bool) {
        if let Some(window) = self.windows.get_mut(&id.0) {
            window.focused = focused;
            self.events.push(ShellEvent::FocusChanged { id, focused });
        }
    }

    /// 视口变化(GTK configure 事件):更新尺寸并推 `Resized`。
    pub fn resize(&mut self, width: u32, height: u32) {
        self.size = Some(Size {
            width: width as f32,
            height: height as f32,
        });
        for window in self.windows.values_mut() {
            window.width = width;
            window.height = height;
        }
        if let Some((&id, _)) = self.windows.iter().next() {
            self.events.push(ShellEvent::Resized {
                id: WindowId(id),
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

    fn window(&mut self, id: WindowId) -> Result<&mut LinuxWindow, FormaError> {
        self.windows
            .get_mut(&id.0)
            .ok_or(FormaError::InvalidOperation {
                reason: "Linux 窗口句柄未知".to_owned(),
            })
    }
}

impl Default for LinuxSurface {
    fn default() -> Self {
        Self::new()
    }
}

impl Surface for LinuxSurface {
    fn open(&mut self, spec: &WindowSpec) -> Result<WindowId, FormaError> {
        if self.pending_window.is_null() {
            return Err(FormaError::InvalidOperation {
                reason: "Linux 后端需先 attach_window(GtkWidget)".to_owned(),
            });
        }
        self.next_id += 1;
        let id = WindowId(self.next_id);
        self.size = Some(Size {
            width: spec.width as f32,
            height: spec.height as f32,
        });
        self.scale_factor = spec.scale_factor;
        self.windows.insert(
            id.0,
            LinuxWindow {
                widget: self.pending_window,
                title: spec.title.clone(),
                width: spec.width,
                height: spec.height,
                scale_factor: spec.scale_factor,
                focused: true,
                open: true,
            },
        );
        self.events.push(ShellEvent::Opened { id });
        Ok(id)
    }

    fn poll(&mut self) -> Vec<ShellEvent> {
        std::mem::take(&mut self.events)
    }

    fn close(&mut self, id: WindowId) -> Result<(), FormaError> {
        if let Some(window) = self.windows.get_mut(&id.0) {
            window.open = false;
        }
        Ok(())
    }

    fn set_title(&mut self, id: WindowId, title: &str) -> Result<(), FormaError> {
        let window = self.window(id)?;
        window.title = title.to_owned();
        Ok(())
    }

    fn request_redraw(&mut self, id: WindowId) -> Result<(), FormaError> {
        let _ = self.window(id)?;
        self.events.push(ShellEvent::RedrawRequested { id });
        Ok(())
    }

    fn size(&self, id: WindowId) -> Option<Size<f32>> {
        self.windows.get(&id.0).map(|window| Size {
            width: window.width as f32,
            height: window.height as f32,
        })
    }

    fn scale_factor(&self, id: WindowId) -> Option<f32> {
        self.windows.get(&id.0).map(|window| window.scale_factor)
    }

    fn is_open(&self, id: WindowId) -> bool {
        self.windows.get(&id.0).is_some_and(|window| window.open)
    }
}

impl PresentTarget for LinuxSurface {
    fn size(&self) -> (u16, u16) {
        self.size
            .map_or((0, 0), |size| (size.width as u16, size.height as u16))
    }

    fn present(&mut self, _frame: &PixelBuffer) -> Result<(), FormaError> {
        // GTK4 CPU 呈现需 GdkMemoryTexture 管线(枚举值未核实),显式不接入;
        // 运行级呈现(E4/E7)完成纹理上传与 paintable 显示。
        Err(FormaError::InvalidOperation {
            reason: "GTK 呈现管线未接入(GdkMemoryTexture 待 E4/E7)".to_owned(),
        })
    }

    // 局部重绘暂用 trait 默认整帧回退(行区间贴图属运行级,M7.7 §7)。
}
