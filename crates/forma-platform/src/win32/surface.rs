//! Win32 表面:实现 [`Surface`] 与 [`PresentTarget`],把 WM_* 消息翻译为
//! [`NativeEvent`]/[`ShellEvent`],并用 `StretchDIBits` 把 CPU 帧贴到窗口。
//!
//! 坐标约定:Win32 客户区原点在左上、y 轴向下,与 UI 一致,无需翻转。

use std::time::Duration;

use forma_kernel::FormaError;
use forma_layout::Size;
use forma_runtime::native::{NativeEvent, NativeKey};
use forma_runtime::{
    PlatformCapabilities, PresentFrame, PresentOutcome, PresentTarget, ShellEvent, Surface,
    WindowId, WindowSpec,
};

use crate::common::blit::convert_rgba_to_bgra_opaque;
use crate::common::surface_core::SurfaceCore;
use crate::win32::ffi;

/// 每帧轮询间隔(空闲时让出 CPU)。
pub const POLL_INTERVAL: Duration = Duration::from_millis(8);

/// Win32 表面:窗口表 + 事件队列 + 待上屏帧缓冲。
#[derive(Debug, Default)]
pub struct Win32Surface {
    core: SurfaceCore<isize>,
    bgra: Vec<u8>,
}

impl Win32Surface {
    /// 初始化 Win32 后端(首次调用注册窗口类)。
    pub fn new() -> Result<Self, FormaError> {
        ffi::init().map_err(|reason| FormaError::InvalidOperation { reason })?;
        Ok(Self {
            core: SurfaceCore::new(),
            bgra: Vec::new(),
        })
    }

    /// 排空平台层消息,完成翻译并缓存。
    pub fn pump_os(&mut self) {
        for raw in ffi::pump() {
            self.translate(raw);
        }
    }

    /// 取走自上次调用以来的平台事件(供宿主转换成 `EngineInput`)。
    pub fn take_native(&mut self) -> Vec<NativeEvent> {
        self.core.drain_native()
    }

    /// 窗口句柄(测试/诊断用)。
    #[must_use]
    pub fn handle(&self, id: WindowId) -> Option<isize> {
        self.core.get(id).map(|w| w.handle)
    }

    fn translate(&mut self, raw: ffi::RawEvent) {
        let id = WindowId(raw.id);
        let Some(window) = self.core.get_mut(id) else {
            return;
        };
        let mut shell_event = None;
        let mut native_event = None;
        match raw.kind {
            ffi::RawKind::Resize { width, height, dpi } => {
                window.width = width;
                window.height = height;
                window.scale_factor = dpi as f32 / 96.0;
                shell_event = Some(ShellEvent::Resized {
                    id,
                    width,
                    height,
                    scale_factor: window.scale_factor,
                });
            }
            ffi::RawKind::Dpi { dpi } => {
                window.scale_factor = dpi as f32 / 96.0;
                shell_event = Some(ShellEvent::ScaleChanged {
                    id,
                    scale_factor: window.scale_factor,
                });
            }
            ffi::RawKind::Focus { focused } => {
                window.focused = focused;
                shell_event = Some(ShellEvent::FocusChanged { id, focused });
            }
            ffi::RawKind::Redraw => shell_event = Some(ShellEvent::RedrawRequested { id }),
            ffi::RawKind::Close => shell_event = Some(ShellEvent::CloseRequested { id }),
            ffi::RawKind::Move { x, y } => {
                native_event = Some(NativeEvent::PointerMoved { id, x, y });
            }
            ffi::RawKind::Down { x, y } => {
                native_event = Some(NativeEvent::PointerPressed { id, x, y });
            }
            ffi::RawKind::Up { x, y } => {
                native_event = Some(NativeEvent::PointerReleased { id, x, y });
            }
            ffi::RawKind::Wheel { x, y, delta_y } => {
                native_event = Some(NativeEvent::Wheel { id, x, y, delta_y });
            }
            ffi::RawKind::KeyDown { key, shift } => {
                if let Some(key) = map_key(key) {
                    native_event = Some(NativeEvent::KeyPressed { id, key, shift });
                }
            }
            ffi::RawKind::KeyUp { key, shift } => {
                if let Some(key) = map_key(key) {
                    native_event = Some(NativeEvent::KeyReleased { id, key, shift });
                }
            }
            ffi::RawKind::Char { ch } => {
                if !ch.is_control() {
                    shell_event = Some(ShellEvent::TextInput {
                        id,
                        text: ch.to_string(),
                    });
                }
            }
        }
        if let Some(ev) = shell_event {
            self.core.push_event(ev);
        }
        if let Some(ev) = native_event {
            self.core.push_native(ev);
        }
    }
}

/// 虚拟键码 → 内核键位(仅焦点/编辑所需键)。
fn map_key(vk: u32) -> Option<NativeKey> {
    match vk {
        0x08 => Some(NativeKey::Backspace),
        0x09 => Some(NativeKey::Tab),
        0x0D => Some(NativeKey::Enter),
        0x1B => Some(NativeKey::Escape),
        0x20 => Some(NativeKey::Space),
        0x23 => Some(NativeKey::End),
        0x24 => Some(NativeKey::Home),
        0x25 => Some(NativeKey::ArrowLeft),
        0x26 => Some(NativeKey::ArrowUp),
        0x27 => Some(NativeKey::ArrowRight),
        0x28 => Some(NativeKey::ArrowDown),
        0x2E => Some(NativeKey::Delete),
        _ => None,
    }
}

impl Surface for Win32Surface {
    fn open(&mut self, spec: &WindowSpec) -> Result<WindowId, FormaError> {
        let id = self.core.insert_window_with(0, spec, false, |id| {
            ffi::create_window(&spec.title, spec.width, spec.height, id.0)
                .map_err(|reason| FormaError::InvalidOperation { reason })
        })?;
        if let Some(window) = self.core.get(id) {
            ffi::show(window.handle);
        }
        Ok(id)
    }

    fn poll(&mut self) -> Vec<ShellEvent> {
        self.pump_os();
        self.core.drain_events()
    }

    fn close(&mut self, id: WindowId) -> Result<(), FormaError> {
        if let Some(window) = self.core.close_window(id) {
            ffi::destroy(window.handle);
        }
        Ok(())
    }

    fn set_title(&mut self, id: WindowId, title: &str) -> Result<(), FormaError> {
        if let Some(window) = self.core.get_mut(id) {
            window.title = title.to_owned();
            ffi::set_title(window.handle, title);
        }
        Ok(())
    }

    fn request_redraw(&mut self, id: WindowId) -> Result<(), FormaError> {
        if let Some(window) = self.core.get(id) {
            ffi::invalidate(window.handle);
        }
        Ok(())
    }

    fn size(&self, id: WindowId) -> Option<Size<f32>> {
        self.core.size(id)
    }

    fn scale_factor(&self, id: WindowId) -> Option<f32> {
        self.core.scale_factor(id)
    }

    fn is_open(&self, id: WindowId) -> bool {
        self.core.is_open(id)
    }

    fn capabilities(&self) -> PlatformCapabilities {
        PlatformCapabilities::PRESENT_PIXELS | PlatformCapabilities::MULTI_WINDOW
    }
}

impl PresentTarget for Win32Surface {
    fn size(&self, window: WindowId) -> Option<Size<f32>> {
        self.core.size(window)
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
                    extension: "platform.win32".to_owned(),
                    reason: "Win32Surface does not support SceneDirect".to_owned(),
                });
            }
        };
        let Some(target) = self.core.get(window).filter(|w| w.open) else {
            return Err(FormaError::InvalidOperation {
                reason: format!("Win32 窗口 {window:?} 未打开或已关闭"),
            });
        };
        convert_rgba_to_bgra_opaque(&pixels.rgba, &mut self.bgra);
        ffi::present_bgra(target.handle, &self.bgra, pixels.width, pixels.height)
            .map_err(|reason| FormaError::InvalidOperation { reason })?;
        Ok(PresentOutcome::PresentedFull)
    }
}
