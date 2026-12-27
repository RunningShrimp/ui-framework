//! Win32 表面:实现 [`Surface`] 与 [`PresentTarget`],把 WM_* 消息翻译为
//! [`NativeEvent`]/[`ShellEvent`],并用 `StretchDIBits` 把 CPU 帧贴到窗口。
//!
//! 坐标约定:Win32 客户区原点在左上、y 轴向下,与 UI 一致,无需翻转。

use std::collections::{BTreeMap, VecDeque};
use std::time::Duration;

use forma_kernel::FormaError;
use forma_layout::Size;
use forma_runtime::native::{NativeEvent, NativeKey};
use forma_runtime::{
    PlatformCapabilities, PresentFrame, PresentOutcome, PresentTarget, ShellEvent, Surface,
    WindowId, WindowSpec,
};

use crate::win32::ffi;

/// 每帧轮询间隔(空闲时让出 CPU)。
pub const POLL_INTERVAL: Duration = Duration::from_millis(8);

/// 一个 Win32 窗口。
#[derive(Debug)]
struct Win32Window {
    hwnd: isize,
    title: String,
    width: u32,
    height: u32,
    scale_factor: f32,
    focused: bool,
    open: bool,
}

/// Win32 表面:窗口表 + 事件队列 + 待上屏帧缓冲。
#[derive(Debug, Default)]
pub struct Win32Surface {
    next_id: u64,
    windows: BTreeMap<u64, Win32Window>,
    events: VecDeque<ShellEvent>,
    native: VecDeque<NativeEvent>,
    bgra: Vec<u8>,
}

impl Win32Surface {
    /// 初始化 Win32 后端(首次调用注册窗口类)。
    pub fn new() -> Result<Self, FormaError> {
        ffi::init().map_err(|reason| FormaError::InvalidOperation { reason })?;
        Ok(Self {
            next_id: 1,
            windows: BTreeMap::new(),
            events: VecDeque::new(),
            native: VecDeque::new(),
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
        self.native.drain(..).collect()
    }

    /// 窗口句柄(测试/诊断用)。
    #[must_use]
    pub fn handle(&self, id: WindowId) -> Option<isize> {
        self.windows.get(&id.0).map(|w| w.hwnd)
    }

    fn translate(&mut self, raw: ffi::RawEvent) {
        let Some(window) = self.windows.get_mut(&raw.id) else {
            return;
        };
        let id = WindowId(raw.id);
        match raw.kind {
            ffi::RawKind::Resize { width, height, dpi } => {
                window.width = width;
                window.height = height;
                window.scale_factor = dpi as f32 / 96.0;
                self.events.push_back(ShellEvent::Resized {
                    id,
                    width,
                    height,
                    scale_factor: window.scale_factor,
                });
            }
            ffi::RawKind::Dpi { dpi } => {
                window.scale_factor = dpi as f32 / 96.0;
                self.events.push_back(ShellEvent::ScaleChanged {
                    id,
                    scale_factor: window.scale_factor,
                });
            }
            ffi::RawKind::Focus { focused } => {
                window.focused = focused;
                self.events
                    .push_back(ShellEvent::FocusChanged { id, focused });
            }
            ffi::RawKind::Redraw => self.events.push_back(ShellEvent::RedrawRequested { id }),
            ffi::RawKind::Close => self.events.push_back(ShellEvent::CloseRequested { id }),
            ffi::RawKind::Move { x, y } => {
                self.native
                    .push_back(NativeEvent::PointerMoved { id, x, y });
            }
            ffi::RawKind::Down { x, y } => {
                self.native
                    .push_back(NativeEvent::PointerPressed { id, x, y });
            }
            ffi::RawKind::Up { x, y } => {
                self.native
                    .push_back(NativeEvent::PointerReleased { id, x, y });
            }
            ffi::RawKind::Wheel { x, y, delta_y } => {
                self.native
                    .push_back(NativeEvent::Wheel { id, x, y, delta_y });
            }
            ffi::RawKind::KeyDown { key, shift } => {
                if let Some(key) = map_key(key) {
                    self.native
                        .push_back(NativeEvent::KeyPressed { id, key, shift });
                }
            }
            ffi::RawKind::KeyUp { key, shift } => {
                if let Some(key) = map_key(key) {
                    self.native
                        .push_back(NativeEvent::KeyReleased { id, key, shift });
                }
            }
            ffi::RawKind::Char { ch } => {
                if !ch.is_control() {
                    self.events.push_back(ShellEvent::TextInput {
                        id,
                        text: ch.to_string(),
                    });
                }
            }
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
        let id = self.next_id;
        self.next_id += 1;
        let hwnd = ffi::create_window(&spec.title, spec.width, spec.height, id)
            .map_err(|reason| FormaError::InvalidOperation { reason })?;
        self.windows.insert(
            id,
            Win32Window {
                hwnd,
                title: spec.title.clone(),
                width: spec.width,
                height: spec.height,
                scale_factor: spec.scale_factor,
                focused: false,
                open: true,
            },
        );
        ffi::show(hwnd);
        self.events
            .push_back(ShellEvent::Opened { id: WindowId(id) });
        Ok(WindowId(id))
    }

    fn poll(&mut self) -> Vec<ShellEvent> {
        self.pump_os();
        self.events.drain(..).collect()
    }

    fn close(&mut self, id: WindowId) -> Result<(), FormaError> {
        if let Some(window) = self.windows.get_mut(&id.0)
            && window.open
        {
            window.open = false;
            ffi::destroy(window.hwnd);
        }
        Ok(())
    }

    fn set_title(&mut self, id: WindowId, title: &str) -> Result<(), FormaError> {
        if let Some(window) = self.windows.get_mut(&id.0) {
            window.title = title.to_owned();
            ffi::set_title(window.hwnd, title);
        }
        Ok(())
    }

    fn request_redraw(&mut self, id: WindowId) -> Result<(), FormaError> {
        if let Some(window) = self.windows.get(&id.0) {
            ffi::invalidate(window.hwnd);
        }
        Ok(())
    }

    fn size(&self, id: WindowId) -> Option<Size<f32>> {
        self.windows.get(&id.0).map(|w| Size {
            width: w.width as f32,
            height: w.height as f32,
        })
    }

    fn scale_factor(&self, id: WindowId) -> Option<f32> {
        self.windows.get(&id.0).map(|w| w.scale_factor)
    }

    fn is_open(&self, id: WindowId) -> bool {
        self.windows.get(&id.0).is_some_and(|w| w.open)
    }

    fn capabilities(&self) -> PlatformCapabilities {
        PlatformCapabilities::PRESENT_PIXELS | PlatformCapabilities::MULTI_WINDOW
    }
}

impl PresentTarget for Win32Surface {
    fn size(&self, window: WindowId) -> Option<Size<f32>> {
        self.windows.get(&window.0).map(|w| Size {
            width: w.width as f32,
            height: w.height as f32,
        })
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
        let Some(target) = self.windows.get(&window.0).filter(|w| w.open) else {
            return Err(FormaError::InvalidOperation {
                reason: format!("Win32 窗口 {window:?} 未打开或已关闭"),
            });
        };
        self.bgra.clear();
        self.bgra.reserve(pixels.rgba.len());
        for px in pixels.rgba.as_chunks::<4>().0 {
            self.bgra.extend_from_slice(&[px[2], px[1], px[0], 0xFF]);
        }
        ffi::present_bgra(target.hwnd, &self.bgra, pixels.width, pixels.height)
            .map_err(|reason| FormaError::InvalidOperation { reason })?;
        Ok(PresentOutcome::PresentedFull)
    }
}
