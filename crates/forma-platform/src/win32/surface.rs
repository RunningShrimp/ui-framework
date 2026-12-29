//! Win32 表面:实现 [`Surface`] 与 [`PresentTarget`],把 WM_* 消息翻译为
//! [`NativeEvent`]/[`ShellEvent`],并用 `StretchDIBits` 把 CPU 帧贴到窗口。
//!
//! 坐标约定:Win32 客户区原点在左上、y 轴向下,与 UI 一致,无需翻转。

use std::time::Duration;

use forma_kernel::{FileDialogRequest, FormaError, KeyModifiers, PointerButton};
use forma_runtime::native::{NativeEvent, NativeKey};
use forma_runtime::{
    AxAction, ImeCursorRect, ImeEvent, PlatformCapabilities, PresentFrame, PresentOutcome,
    PresentTarget, ShellEvent, Size, Surface, WindowId, WindowSpec,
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
    ime: crate::ImeBridgeState,
    last_modifiers: KeyModifiers,
    last_pointer_button: Option<PointerButton>,
    pending_pointer_buttons: Vec<(WindowId, PointerButton, f32, f32, bool)>,
    pending_key_modifiers: Vec<(WindowId, Option<NativeKey>, KeyModifiers, bool)>,
    pending_ime_events: Vec<ImeEvent>,
    pending_ax_actions: Vec<(u64, AxAction)>,
    clipboard_authorized: bool,
    file_dialog_authorized: bool,
}

impl Win32Surface {
    /// 初始化 Win32 后端(首次调用注册窗口类)。
    pub fn new() -> Result<Self, FormaError> {
        ffi::init().map_err(|reason| FormaError::InvalidOperation { reason })?;
        Ok(Self {
            core: SurfaceCore::new(),
            bgra: Vec::new(),
            ime: crate::ImeBridgeState::new(),
            last_modifiers: KeyModifiers::default(),
            last_pointer_button: None,
            pending_pointer_buttons: Vec::new(),
            pending_key_modifiers: Vec::new(),
            pending_ime_events: Vec::new(),
            pending_ax_actions: Vec::new(),
            clipboard_authorized: true,
            file_dialog_authorized: false,
        })
    }

    /// 更新 Win32 IME 候选窗光标矩形。
    pub fn update_ime_caret_rect(&mut self, rect: ImeCursorRect) {
        self.ime.set_cursor_rect(rect);
        ffi::set_ime_cursor_rect(rect);
    }

    /// 排空 IME 事件队列。
    #[must_use]
    pub fn take_ime_events(&mut self) -> Vec<ImeEvent> {
        core::mem::take(&mut self.pending_ime_events)
    }

    /// 排空 UIA 反向语义动作队列。
    #[must_use]
    pub fn take_semantic_actions(
        &mut self,
        live_nodes: &[u64],
    ) -> Vec<(forma_kernel::NodeId, AxAction)> {
        core::mem::take(&mut self.pending_ax_actions)
            .into_iter()
            .filter_map(|(node_id, action)| {
                crate::resolve_a11y_reverse_action(node_id, live_nodes, action)
            })
            .collect()
    }

    /// 最近一次键盘事件携带的修饰键掩码。
    #[must_use]
    pub const fn last_modifiers(&self) -> KeyModifiers {
        self.last_modifiers
    }

    /// 最近一次指针事件按键。
    #[must_use]
    pub const fn last_pointer_button(&self) -> Option<PointerButton> {
        self.last_pointer_button
    }

    /// 排空逐事件保留的指针按键队列 `(window, button, x, y, pressed)`。
    pub fn take_pointer_button_events(&mut self) -> Vec<(WindowId, PointerButton, f32, f32, bool)> {
        core::mem::take(&mut self.pending_pointer_buttons)
    }

    /// 排空逐事件保留的键盘修饰键队列 `(window, key, modifiers, pressed)`。
    pub fn take_key_modifier_events(
        &mut self,
    ) -> Vec<(WindowId, Option<NativeKey>, KeyModifiers, bool)> {
        core::mem::take(&mut self.pending_key_modifiers)
    }

    /// 读取系统剪贴板文本。
    #[must_use]
    pub fn read_clipboard(&self, id: WindowId) -> Option<String> {
        if !self.clipboard_authorized {
            return None;
        }
        let hwnd = self.handle(id)?;
        ffi::read_clipboard_text(hwnd)
    }

    /// 写入系统剪贴板文本（强制 4 MiB 与授权校验）。
    pub fn write_clipboard(&self, id: WindowId, text: &str) -> Result<(), FormaError> {
        let hwnd = self
            .handle(id)
            .ok_or_else(|| FormaError::InvalidOperation {
                reason: "Win32 window handle not open".to_owned(),
            })?;
        ffi::write_clipboard_text(hwnd, text, self.clipboard_authorized)
    }

    /// 打开 Win32 原生文件对话框（默认拒绝未授权上下文）。
    pub fn open_file_dialog(
        &self,
        id: WindowId,
        req: &FileDialogRequest,
    ) -> Result<Vec<String>, FormaError> {
        crate::guard_file_dialog(self.file_dialog_authorized, req)?;
        let hwnd = self
            .handle(id)
            .ok_or_else(|| FormaError::InvalidOperation {
                reason: "Win32 window handle not open".to_owned(),
            })?;
        ffi::open_file_dialog(hwnd, req)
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
            ffi::RawKind::Down { x, y, button } => {
                self.last_pointer_button = Some(button);
                self.pending_pointer_buttons.push((id, button, x, y, true));
                native_event = Some(NativeEvent::PointerPressed { id, x, y });
            }
            ffi::RawKind::Up { x, y, button } => {
                self.last_pointer_button = Some(button);
                self.pending_pointer_buttons.push((id, button, x, y, false));
                native_event = Some(NativeEvent::PointerReleased { id, x, y });
            }
            ffi::RawKind::Wheel { x, y, delta_y } => {
                native_event = Some(NativeEvent::Wheel { id, x, y, delta_y });
            }
            ffi::RawKind::KeyDown { key, modifiers } => {
                self.last_modifiers = modifiers;
                let mapped = map_key(key);
                self.pending_key_modifiers
                    .push((id, mapped, modifiers, true));
                if let Some(key) = mapped {
                    native_event = Some(NativeEvent::KeyPressed {
                        id,
                        key,
                        shift: modifiers.contains(KeyModifiers::SHIFT),
                    });
                }
            }
            ffi::RawKind::KeyUp { key, modifiers } => {
                self.last_modifiers = modifiers;
                let mapped = map_key(key);
                self.pending_key_modifiers
                    .push((id, mapped, modifiers, false));
                if let Some(key) = mapped {
                    native_event = Some(NativeEvent::KeyReleased {
                        id,
                        key,
                        shift: modifiers.contains(KeyModifiers::SHIFT),
                    });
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
            ffi::RawKind::ImeStart => {
                self.pending_ime_events.push(ImeEvent::Begin);
                shell_event = Some(ShellEvent::CompositionBegan { id });
            }
            ffi::RawKind::ImePreedit { text } => {
                let ev = self
                    .ime
                    .set_preedit(&text, text.encode_utf16().count() as u32);
                self.pending_ime_events.push(ev);
                shell_event = Some(ShellEvent::CompositionUpdated { id, text });
            }
            ffi::RawKind::ImeCommit { text } => {
                let ev = self.ime.commit(&text);
                self.pending_ime_events.push(ev);
                shell_event = Some(ShellEvent::CompositionEnded { id, text });
            }
            ffi::RawKind::ImeEnd => {
                let ev = self.ime.cancel();
                self.pending_ime_events.push(ev);
            }
            ffi::RawKind::SemanticAction { node_id, action } => {
                self.pending_ax_actions.push((node_id, action));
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
        if let Some(window) = self.core.close_window_checked(id, "Win32")? {
            ffi::destroy(window.handle);
        }
        Ok(())
    }

    fn set_title(&mut self, id: WindowId, title: &str) -> Result<(), FormaError> {
        let window = self.core.set_title_checked(id, title, "Win32")?;
        ffi::set_title(window.handle, title);
        Ok(())
    }

    fn request_redraw(&mut self, id: WindowId) -> Result<(), FormaError> {
        let window = self
            .core
            .get(id)
            .ok_or_else(|| FormaError::InvalidOperation {
                reason: "Win32 窗口句柄未知".to_owned(),
            })?;
        ffi::invalidate(window.handle);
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
        PlatformCapabilities::PRESENT_PIXELS
            | PlatformCapabilities::MULTI_WINDOW
            | PlatformCapabilities::IME
            | PlatformCapabilities::CLIPBOARD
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

#[cfg(all(test, windows))]
mod tests {
    #![allow(clippy::unwrap_used, clippy::expect_used)]

    use std::sync::Arc;

    use forma_kernel::{PixelBuffer, RecordedSceneFrame};

    use super::*;

    fn test_frame(width: u32, height: u32) -> PresentFrame {
        PresentFrame::CpuPixels {
            pixels: Arc::new(PixelBuffer {
                width,
                height,
                rgba: vec![0x11; (width * height * 4) as usize],
            }),
            damage: Vec::new(),
        }
    }

    #[test]
    fn win32_surface_capabilities_advertise_supported_flags_only() {
        let surface = Win32Surface::default();
        let caps = surface.capabilities();
        assert!(caps.contains(PlatformCapabilities::PRESENT_PIXELS));
        assert!(caps.contains(PlatformCapabilities::MULTI_WINDOW));
        assert!(caps.contains(PlatformCapabilities::IME));
        assert!(caps.contains(PlatformCapabilities::CLIPBOARD));
        assert!(!caps.contains(PlatformCapabilities::SAFE_AREA));
        assert!(!caps.contains(PlatformCapabilities::GPU_SURFACE));
    }

    #[test]
    fn win32_surface_unknown_window_close_and_query_guards() {
        let mut surface = Win32Surface::default();
        let unknown = WindowId(999);
        assert_eq!(Surface::size(&surface, unknown), None);
        assert_eq!(surface.scale_factor(unknown), None);
        assert_eq!(surface.handle(unknown), None);
        assert!(!surface.is_open(unknown));
        assert!(matches!(
            surface.close(unknown),
            Err(FormaError::InvalidOperation { .. })
        ));
        assert!(matches!(
            surface.set_title(unknown, "x"),
            Err(FormaError::InvalidOperation { .. })
        ));
        assert!(matches!(
            surface.request_redraw(unknown),
            Err(FormaError::InvalidOperation { .. })
        ));
        assert!(matches!(
            surface.write_clipboard(unknown, "hello"),
            Err(FormaError::InvalidOperation { .. })
        ));
        assert_eq!(surface.read_clipboard(unknown), None);
    }

    #[test]
    fn win32_surface_present_frame_rejects_scene_direct_and_unknown_or_zero_size() {
        let mut surface = Win32Surface::default();
        assert!(matches!(
            surface.present_frame(
                WindowId(42),
                PresentFrame::SceneDirect {
                    scene: Arc::new(RecordedSceneFrame {
                        frame_index: 0,
                        items: Vec::new(),
                    }),
                    damage: Vec::new(),
                    viewport: Size {
                        width: 100.0,
                        height: 100.0,
                    },
                    scale_factor: 1.0,
                },
            ),
            Err(FormaError::CapabilityDenied { .. })
        ));
        assert!(matches!(
            surface.present_frame(WindowId(42), test_frame(4, 4)),
            Err(FormaError::InvalidOperation { .. })
        ));
        assert!(matches!(
            surface.present_frame(WindowId(42), test_frame(0, 0)),
            Err(FormaError::InvalidOperation { .. })
        ));
    }

    #[test]
    fn win32_surface_translate_ignores_unknown_window_and_tracks_resize_and_input() {
        let mut surface = Win32Surface::default();
        surface.translate(ffi::RawEvent {
            id: 777,
            kind: ffi::RawKind::Resize {
                width: 640,
                height: 480,
                dpi: 192,
            },
        });
        assert!(surface.core.drain_events().is_empty());

        let spec = WindowSpec::new("win32", 320, 240);
        let id = surface.core.insert_window(0x1234, &spec, false);
        let _ = surface.core.drain_events();

        surface.translate(ffi::RawEvent {
            id: id.0,
            kind: ffi::RawKind::Resize {
                width: 800,
                height: 600,
                dpi: 144,
            },
        });
        surface.translate(ffi::RawEvent {
            id: id.0,
            kind: ffi::RawKind::KeyDown {
                key: 0x0D,
                modifiers: KeyModifiers(KeyModifiers::SHIFT),
            },
        });
        surface.translate(ffi::RawEvent {
            id: id.0,
            kind: ffi::RawKind::Down {
                x: 12.5,
                y: 24.5,
                button: PointerButton::Primary,
            },
        });
        surface.translate(ffi::RawEvent {
            id: id.0,
            kind: ffi::RawKind::Char { ch: '\n' },
        });
        surface.translate(ffi::RawEvent {
            id: id.0,
            kind: ffi::RawKind::Char { ch: 'A' },
        });

        assert_eq!(
            Surface::size(&surface, id),
            Some(Size {
                width: 800.0,
                height: 600.0,
            })
        );
        assert_eq!(surface.scale_factor(id), Some(1.5));
        assert_eq!(surface.last_modifiers(), KeyModifiers(KeyModifiers::SHIFT));
        assert_eq!(surface.last_pointer_button(), Some(PointerButton::Primary));
        assert_eq!(
            surface.take_pointer_button_events(),
            vec![(id, PointerButton::Primary, 12.5, 24.5, true)]
        );
        assert_eq!(
            surface.take_key_modifier_events(),
            vec![(
                id,
                Some(NativeKey::Enter),
                KeyModifiers(KeyModifiers::SHIFT),
                true
            )]
        );
        assert_eq!(
            surface.core.drain_events(),
            vec![
                ShellEvent::Resized {
                    id,
                    width: 800,
                    height: 600,
                    scale_factor: 1.5,
                },
                ShellEvent::TextInput {
                    id,
                    text: "A".to_owned(),
                },
            ]
        );
    }

    #[test]
    fn win32_surface_map_key_and_file_dialog_deny_by_default() {
        assert_eq!(map_key(0x08), Some(NativeKey::Backspace));
        assert_eq!(map_key(0x09), Some(NativeKey::Tab));
        assert_eq!(map_key(0x0D), Some(NativeKey::Enter));
        assert_eq!(map_key(0x1B), Some(NativeKey::Escape));
        assert_eq!(map_key(0x20), Some(NativeKey::Space));
        assert_eq!(map_key(0x23), Some(NativeKey::End));
        assert_eq!(map_key(0x24), Some(NativeKey::Home));
        assert_eq!(map_key(0x25), Some(NativeKey::ArrowLeft));
        assert_eq!(map_key(0x26), Some(NativeKey::ArrowUp));
        assert_eq!(map_key(0x27), Some(NativeKey::ArrowRight));
        assert_eq!(map_key(0x28), Some(NativeKey::ArrowDown));
        assert_eq!(map_key(0x2E), Some(NativeKey::Delete));
        assert_eq!(map_key(0xFF), None);

        let surface = Win32Surface::default();
        let req = FileDialogRequest {
            title: "Open".to_owned(),
            allow_multiple: false,
            extensions: Vec::new(),
        };
        assert!(matches!(
            surface.open_file_dialog(WindowId(1), &req),
            Err(FormaError::CapabilityDenied { .. })
        ));
    }
}
