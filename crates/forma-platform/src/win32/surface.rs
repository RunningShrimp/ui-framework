//! Win32 表面:实现 [`Surface`] 与 [`PresentTarget`],把 WM_* 消息翻译为
//! [`NativeEvent`]/[`ShellEvent`],并用 `StretchDIBits` 把 CPU 帧贴到窗口。
//!
//! 坐标约定:Win32 客户区原点在左上、y 轴向下,与 UI 一致,无需翻转。

use std::collections::BTreeMap;
use std::marker::PhantomData;
use std::time::Duration;

use forma_kernel::{FileDialogRequest, FormaError, KeyModifiers, NativeBackdrop, PointerButton};
use forma_runtime::native::{NativeEvent, NativeKey};
use forma_runtime::{
    AxAction, ImeCursorRect, ImeEvent, PlatformCapabilities, PresentFrame, PresentOutcome,
    PresentTarget, ShellEvent, Size, Surface, WindowId, WindowSpec,
};

use crate::common::blit::convert_rgba_to_bgra_opaque;
use crate::common::surface_core::SurfaceCore;
use crate::win32::decode::{physical_to_logical, scale_from_dpi, take_ime_end_should_cancel};
use crate::win32::ffi;

/// 每帧轮询间隔(空闲时让出 CPU)。
pub const POLL_INTERVAL: Duration = Duration::from_millis(8);

#[derive(Clone, Copy, Debug, Default)]
struct WindowImeState {
    committed: bool,
    cancelled_empty: bool,
}

/// Win32 表面:窗口表 + 事件队列 + 待上屏帧缓冲(`!Send + !Sync`,绑定创建线程消息队列与 `HWND`)。
#[derive(Debug, Default)]
pub struct Win32Surface {
    core: SurfaceCore<isize>,
    bgra: Vec<u8>,
    ime: crate::ImeBridgeState,
    ime_states: BTreeMap<u64, WindowImeState>,
    last_modifiers: KeyModifiers,
    last_pointer_button: Option<PointerButton>,
    pending_pointer_buttons: Vec<(WindowId, PointerButton, f32, f32, bool)>,
    pending_key_modifiers: Vec<(WindowId, Option<NativeKey>, KeyModifiers, bool)>,
    pending_ime_events: Vec<ImeEvent>,
    pending_ax_actions: Vec<(u64, AxAction)>,
    clipboard_authorized: bool,
    file_dialog_authorized: bool,
    _not_send_sync: PhantomData<*const ()>,
}

impl Win32Surface {
    /// 初始化 Win32 后端(首次调用注册窗口类)。
    pub fn new() -> Result<Self, FormaError> {
        ffi::init().map_err(|reason| FormaError::InvalidOperation { reason })?;
        Ok(Self {
            core: SurfaceCore::new(),
            bgra: Vec::new(),
            ime: crate::ImeBridgeState::new(),
            ime_states: BTreeMap::new(),
            last_modifiers: KeyModifiers::default(),
            last_pointer_button: None,
            pending_pointer_buttons: Vec::new(),
            pending_key_modifiers: Vec::new(),
            pending_ime_events: Vec::new(),
            pending_ax_actions: Vec::new(),
            clipboard_authorized: true,
            file_dialog_authorized: false,
            _not_send_sync: PhantomData,
        })
    }

    /// 设置是否允许打开原生文件对话框(默认 `false`)。
    pub fn set_file_dialog_authorized(&mut self, allowed: bool) {
        self.file_dialog_authorized = allowed;
    }

    /// 设置是否允许读写系统剪贴板。
    pub fn set_clipboard_authorized(&mut self, allowed: bool) {
        self.clipboard_authorized = allowed;
    }

    /// 设置 Windows 11 DWM 系统背景材质(`None` / `Mica` / `Acrylic`)。
    ///
    /// # Errors
    /// 窗口未知/已关闭或底层 `DwmSetWindowAttribute` 失败时返回 [`FormaError`]。
    pub fn set_backdrop(
        &self,
        window: WindowId,
        backdrop: NativeBackdrop,
    ) -> Result<(), FormaError> {
        let hwnd = self.core.open_handle(window, "Win32")?;
        ffi::set_backdrop(hwnd, backdrop)
    }

    /// 设置 Windows 11 沉浸式深色标题栏。
    ///
    /// # Errors
    /// 窗口未知/已关闭或底层 `DwmSetWindowAttribute` 失败时返回 [`FormaError`]。
    pub fn set_dark_titlebar(&self, window: WindowId, dark: bool) -> Result<(), FormaError> {
        let hwnd = self.core.open_handle(window, "Win32")?;
        ffi::set_dark_titlebar(hwnd, dark)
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
        let hwnd = self.core.open_handle(id, "Win32").ok()?;
        ffi::read_clipboard_text(hwnd)
    }

    /// 写入系统剪贴板文本（强制 4 MiB 与授权校验）。
    pub fn write_clipboard(&self, id: WindowId, text: &str) -> Result<(), FormaError> {
        let hwnd = self.core.open_handle(id, "Win32")?;
        ffi::write_clipboard_text(hwnd, text, self.clipboard_authorized)
    }

    /// 打开 Win32 原生文件对话框（默认拒绝未授权上下文）。
    pub fn open_file_dialog(
        &self,
        id: WindowId,
        req: &FileDialogRequest,
    ) -> Result<Vec<String>, FormaError> {
        crate::guard_file_dialog(self.file_dialog_authorized, req)?;
        let hwnd = self.core.open_handle(id, "Win32")?;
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
        let ptr_scale = if window.scale_factor.is_finite() && window.scale_factor > 0.0 {
            window.scale_factor
        } else {
            1.0
        };
        match raw.kind {
            ffi::RawKind::Resize { width, height, dpi } => {
                // Guard against minimized 0x0 client rects so logical dimensions are preserved.
                if width == 0 || height == 0 {
                    return;
                }
                let scale = scale_from_dpi(dpi);
                let logical_w = physical_to_logical(width.min(i32::MAX as u32) as i32, dpi)
                    .round()
                    .max(1.0) as u32;
                let logical_h = physical_to_logical(height.min(i32::MAX as u32) as i32, dpi)
                    .round()
                    .max(1.0) as u32;
                window.width = logical_w;
                window.height = logical_h;
                window.scale_factor = scale;
                shell_event = Some(ShellEvent::Resized {
                    id,
                    width: logical_w,
                    height: logical_h,
                    scale_factor: scale,
                });
            }
            ffi::RawKind::Dpi { dpi } => {
                window.scale_factor = scale_from_dpi(dpi);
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
                native_event = Some(NativeEvent::PointerMoved {
                    id,
                    x: x / ptr_scale,
                    y: y / ptr_scale,
                });
            }
            ffi::RawKind::Down { x, y, button } => {
                let (lx, ly) = (x / ptr_scale, y / ptr_scale);
                self.last_pointer_button = Some(button);
                self.pending_pointer_buttons
                    .push((id, button, lx, ly, true));
                native_event = Some(NativeEvent::PointerPressed { id, x: lx, y: ly });
            }
            ffi::RawKind::Up { x, y, button } => {
                let (lx, ly) = (x / ptr_scale, y / ptr_scale);
                self.last_pointer_button = Some(button);
                self.pending_pointer_buttons
                    .push((id, button, lx, ly, false));
                native_event = Some(NativeEvent::PointerReleased { id, x: lx, y: ly });
            }
            ffi::RawKind::Wheel { x, y, delta_y } => {
                native_event = Some(NativeEvent::Wheel {
                    id,
                    x: x / ptr_scale,
                    y: y / ptr_scale,
                    delta_y,
                });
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
                let st = self.ime_states.entry(id.0).or_default();
                st.committed = false;
                st.cancelled_empty = false;
                self.pending_ime_events.push(ImeEvent::Begin);
                shell_event = Some(ShellEvent::CompositionBegan { id });
            }
            ffi::RawKind::ImePreedit { text } => {
                let st = self.ime_states.entry(id.0).or_default();
                if text.is_empty() {
                    st.cancelled_empty = true;
                } else {
                    st.committed = false;
                    st.cancelled_empty = false;
                }
                let ev = self
                    .ime
                    .set_preedit(&text, text.encode_utf16().count() as u32);
                self.pending_ime_events.push(ev);
                shell_event = if text.is_empty() {
                    Some(ShellEvent::CompositionCancelled { id })
                } else {
                    Some(ShellEvent::CompositionUpdated { id, text })
                };
            }
            ffi::RawKind::ImeCommit { text } => {
                let st = self.ime_states.entry(id.0).or_default();
                st.cancelled_empty = false;
                if !text.is_empty() {
                    st.committed = true;
                }
                let ev = self.ime.commit(&text);
                self.pending_ime_events.push(ev);
                shell_event = Some(ShellEvent::CompositionEnded { id, text });
            }
            ffi::RawKind::ImeEnd => {
                let st = self.ime_states.entry(id.0).or_default();
                if st.cancelled_empty {
                    st.committed = false;
                    st.cancelled_empty = false;
                } else if take_ime_end_should_cancel(&mut st.committed) {
                    let ev = self.ime.cancel();
                    self.pending_ime_events.push(ev);
                    shell_event = Some(ShellEvent::CompositionCancelled { id });
                }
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
            let hwnd = window.handle;
            self.ime_states.remove(&id.0);
            ffi::destroy(id.0, hwnd);
        }
        Ok(())
    }

    fn set_title(&mut self, id: WindowId, title: &str) -> Result<(), FormaError> {
        let hwnd = self.core.open_handle(id, "Win32")?;
        let _ = self.core.set_title_checked(id, title, "Win32")?;
        ffi::set_title(hwnd, title);
        Ok(())
    }

    fn request_redraw(&mut self, id: WindowId) -> Result<(), FormaError> {
        let hwnd = self.core.open_handle(id, "Win32")?;
        ffi::invalidate(hwnd);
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
        assert!(matches!(
            surface.set_backdrop(unknown, NativeBackdrop::Mica),
            Err(FormaError::InvalidOperation { .. })
        ));
        assert!(matches!(
            surface.set_dark_titlebar(unknown, true),
            Err(FormaError::InvalidOperation { .. })
        ));
        assert_eq!(surface.read_clipboard(unknown), None);
    }

    #[test]
    fn win32_surface_is_not_send_or_sync() {
        trait AssertNotSend {
            const IS_SEND: bool = false;
        }
        impl<T> AssertNotSend for T {}
        struct SendProbe<T>(PhantomData<T>);
        impl<T: Send> SendProbe<T> {
            const IS_SEND: bool = true;
        }

        trait AssertNotSync {
            const IS_SYNC: bool = false;
        }
        impl<T> AssertNotSync for T {}
        struct SyncProbe<T>(PhantomData<T>);
        impl<T: Sync> SyncProbe<T> {
            const IS_SYNC: bool = true;
        }

        const _: () = {
            assert!(SendProbe::<i32>::IS_SEND);
            assert!(SyncProbe::<i32>::IS_SYNC);
            assert!(!SendProbe::<Win32Surface>::IS_SEND);
            assert!(!SyncProbe::<Win32Surface>::IS_SYNC);
        };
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
                width: 1200,
                height: 900,
                dpi: 144,
            },
        });
        // Minimized 0x0 resize must not clobber logical window dimensions.
        surface.translate(ffi::RawEvent {
            id: id.0,
            kind: ffi::RawKind::Resize {
                width: 0,
                height: 0,
                dpi: 144,
            },
        });
        surface.translate(ffi::RawEvent {
            id: id.0,
            kind: ffi::RawKind::KeyDown {
                key: 0x0D,
                modifiers: KeyModifiers(
                    KeyModifiers::SHIFT
                        | KeyModifiers::CTRL
                        | KeyModifiers::ALT
                        | KeyModifiers::META,
                ),
            },
        });
        surface.translate(ffi::RawEvent {
            id: id.0,
            kind: ffi::RawKind::Down {
                x: 15.0,
                y: 30.0,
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
        let full_mods = KeyModifiers(
            KeyModifiers::SHIFT | KeyModifiers::CTRL | KeyModifiers::ALT | KeyModifiers::META,
        );
        assert_eq!(surface.last_modifiers(), full_mods);
        assert_eq!(surface.last_pointer_button(), Some(PointerButton::Primary));
        assert_eq!(
            surface.take_pointer_button_events(),
            vec![(id, PointerButton::Primary, 10.0, 20.0, true)]
        );
        assert_eq!(
            surface.take_key_modifier_events(),
            vec![(id, Some(NativeKey::Enter), full_mods, true)]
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
    fn win32_surface_ime_commit_suppresses_spurious_cancel_and_empty_preedit_clears() {
        let mut surface = Win32Surface::default();
        let spec = WindowSpec::new("ime", 320, 240);
        let id = surface.core.insert_window(0x1234, &spec, true);
        let _ = surface.core.drain_events();

        // Normal commit followed by WM_IME_ENDCOMPOSITION must NOT emit Cancel.
        surface.translate(ffi::RawEvent {
            id: id.0,
            kind: ffi::RawKind::ImeStart,
        });
        surface.translate(ffi::RawEvent {
            id: id.0,
            kind: ffi::RawKind::ImePreedit {
                text: "zhong".to_owned(),
            },
        });
        surface.translate(ffi::RawEvent {
            id: id.0,
            kind: ffi::RawKind::ImeCommit {
                text: "中".to_owned(),
            },
        });
        surface.translate(ffi::RawEvent {
            id: id.0,
            kind: ffi::RawKind::ImeEnd,
        });
        assert_eq!(
            surface.take_ime_events(),
            vec![
                ImeEvent::Begin,
                ImeEvent::Preedit("zhong".to_owned()),
                ImeEvent::Commit("中".to_owned()),
            ]
        );
        assert_eq!(
            surface.core.drain_events(),
            vec![
                ShellEvent::CompositionBegan { id },
                ShellEvent::CompositionUpdated {
                    id,
                    text: "zhong".to_owned(),
                },
                ShellEvent::CompositionEnded {
                    id,
                    text: "中".to_owned(),
                },
            ]
        );

        // Backspacing the last preedit character clears preedit and emits Cancel.
        surface.translate(ffi::RawEvent {
            id: id.0,
            kind: ffi::RawKind::ImeStart,
        });
        surface.translate(ffi::RawEvent {
            id: id.0,
            kind: ffi::RawKind::ImePreedit {
                text: "a".to_owned(),
            },
        });
        surface.translate(ffi::RawEvent {
            id: id.0,
            kind: ffi::RawKind::ImePreedit {
                text: String::new(),
            },
        });
        assert_eq!(
            surface.take_ime_events(),
            vec![
                ImeEvent::Begin,
                ImeEvent::Preedit("a".to_owned()),
                ImeEvent::Cancel,
            ]
        );
        assert_eq!(
            surface.core.drain_events(),
            vec![
                ShellEvent::CompositionBegan { id },
                ShellEvent::CompositionUpdated {
                    id,
                    text: "a".to_owned(),
                },
                ShellEvent::CompositionCancelled { id },
            ]
        );

        // Uncommitted composition end emits Cancel.
        surface.translate(ffi::RawEvent {
            id: id.0,
            kind: ffi::RawKind::ImeStart,
        });
        surface.translate(ffi::RawEvent {
            id: id.0,
            kind: ffi::RawKind::ImeEnd,
        });
        assert_eq!(
            surface.take_ime_events(),
            vec![ImeEvent::Begin, ImeEvent::Cancel]
        );
    }

    #[test]
    fn win32_surface_ime_state_is_isolated_per_window_and_cleared_on_close() {
        let mut surface = Win32Surface::default();
        let spec = WindowSpec::new("ime-multi", 320, 240);
        let id_a = surface.core.insert_window(0x1001, &spec, true);
        let id_b = surface.core.insert_window(0x1002, &spec, false);
        let _ = surface.core.drain_events();

        // Commit on window A must not suppress Cancel on window B.
        surface.translate(ffi::RawEvent {
            id: id_a.0,
            kind: ffi::RawKind::ImeStart,
        });
        surface.translate(ffi::RawEvent {
            id: id_a.0,
            kind: ffi::RawKind::ImePreedit {
                text: "ni".to_owned(),
            },
        });
        surface.translate(ffi::RawEvent {
            id: id_a.0,
            kind: ffi::RawKind::ImeCommit {
                text: "你".to_owned(),
            },
        });
        surface.translate(ffi::RawEvent {
            id: id_b.0,
            kind: ffi::RawKind::ImeStart,
        });
        surface.translate(ffi::RawEvent {
            id: id_b.0,
            kind: ffi::RawKind::ImeEnd,
        });
        surface.translate(ffi::RawEvent {
            id: id_a.0,
            kind: ffi::RawKind::ImeEnd,
        });

        assert_eq!(
            surface.take_ime_events(),
            vec![
                ImeEvent::Begin,
                ImeEvent::Preedit("ni".to_owned()),
                ImeEvent::Commit("你".to_owned()),
                ImeEvent::Begin,
                ImeEvent::Cancel,
            ]
        );
        assert_eq!(
            surface.core.drain_events(),
            vec![
                ShellEvent::CompositionBegan { id: id_a },
                ShellEvent::CompositionUpdated {
                    id: id_a,
                    text: "ni".to_owned(),
                },
                ShellEvent::CompositionEnded {
                    id: id_a,
                    text: "你".to_owned(),
                },
                ShellEvent::CompositionBegan { id: id_b },
                ShellEvent::CompositionCancelled { id: id_b },
            ]
        );

        assert!(surface.ime_states.contains_key(&id_a.0));
        assert!(surface.close(id_a).is_ok());
        assert!(!surface.ime_states.contains_key(&id_a.0));
        assert!(surface.ime_states.contains_key(&id_b.0));
    }

    #[test]
    fn win32_surface_empty_preedit_followed_by_ime_end_emits_single_cancel() {
        let mut surface = Win32Surface::default();
        let spec = WindowSpec::new("ime-empty", 320, 240);
        let id = surface.core.insert_window(0x2001, &spec, true);
        let _ = surface.core.drain_events();

        surface.translate(ffi::RawEvent {
            id: id.0,
            kind: ffi::RawKind::ImeStart,
        });
        surface.translate(ffi::RawEvent {
            id: id.0,
            kind: ffi::RawKind::ImePreedit {
                text: "a".to_owned(),
            },
        });
        surface.translate(ffi::RawEvent {
            id: id.0,
            kind: ffi::RawKind::ImePreedit {
                text: String::new(),
            },
        });
        surface.translate(ffi::RawEvent {
            id: id.0,
            kind: ffi::RawKind::ImeEnd,
        });

        assert_eq!(
            surface.take_ime_events(),
            vec![
                ImeEvent::Begin,
                ImeEvent::Preedit("a".to_owned()),
                ImeEvent::Cancel,
            ]
        );
        assert_eq!(
            surface.core.drain_events(),
            vec![
                ShellEvent::CompositionBegan { id },
                ShellEvent::CompositionUpdated {
                    id,
                    text: "a".to_owned(),
                },
                ShellEvent::CompositionCancelled { id },
            ]
        );

        // Next composition must still emit Cancel when ended without commit.
        surface.translate(ffi::RawEvent {
            id: id.0,
            kind: ffi::RawKind::ImeStart,
        });
        surface.translate(ffi::RawEvent {
            id: id.0,
            kind: ffi::RawKind::ImeEnd,
        });
        assert_eq!(
            surface.take_ime_events(),
            vec![ImeEvent::Begin, ImeEvent::Cancel]
        );
    }

    #[test]
    fn win32_surface_map_key_and_auth_setters_gate_capabilities() {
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

        let mut surface = Win32Surface::default();
        let req = FileDialogRequest {
            title: "Open".to_owned(),
            allow_multiple: false,
            extensions: Vec::new(),
        };
        assert!(matches!(
            surface.open_file_dialog(WindowId(1), &req),
            Err(FormaError::CapabilityDenied { .. })
        ));
        surface.set_file_dialog_authorized(true);
        assert!(matches!(
            surface.open_file_dialog(WindowId(1), &req),
            Err(FormaError::InvalidOperation { .. })
        ));
        surface.set_file_dialog_authorized(false);
        assert!(matches!(
            surface.open_file_dialog(WindowId(1), &req),
            Err(FormaError::CapabilityDenied { .. })
        ));

        let spec = WindowSpec::new("auth", 320, 240);
        let id = surface.core.insert_window(0x1234, &spec, true);
        surface.set_clipboard_authorized(false);
        assert_eq!(surface.read_clipboard(id), None);
        assert!(matches!(
            surface.write_clipboard(id, "hello"),
            Err(FormaError::CapabilityDenied { .. })
        ));
        surface.set_clipboard_authorized(true);
        // Closed windows must be rejected cleanly by DWM and title/redraw APIs.
        assert!(surface.close(id).is_ok());
        assert!(matches!(
            surface.set_backdrop(id, NativeBackdrop::Acrylic),
            Err(FormaError::InvalidOperation { .. })
        ));
        assert!(matches!(
            surface.set_dark_titlebar(id, false),
            Err(FormaError::InvalidOperation { .. })
        ));
    }
}
