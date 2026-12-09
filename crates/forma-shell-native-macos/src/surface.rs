//! Cocoa 表面:实现 [`Surface`](forma_shell::Surface) 与
//! [`PresentTarget`](forma_shell::PresentTarget),把 NSWindow 事件翻译为
//! [`NativeEvent`](forma_shell_native::NativeEvent),并用 NSImageView 承载 CPU 帧。
//!
//! 坐标约定:AppKit 窗口坐标原点在左下,y 轴向上;安全层沿用 UI 的左上原点,
//! 因此在翻译时翻转 y(§NativeEvent 契约)。

use std::collections::{BTreeMap, VecDeque};
use std::time::Duration;

use forma_kernel::{FormaError, PixelBuffer};
use forma_layout::Size;
use forma_render::encode_png;
use forma_shell::{PresentTarget, ShellEvent, Surface, WindowId, WindowSpec};
use forma_shell_native::{NativeEvent, NativeKey};
use objc2::MainThreadMarker;
use objc2::rc::Retained;
use objc2_app_kit::{NSApplication, NSEventType, NSImageView, NSWindow};

use crate::ffi;

/// 一个 Cocoa 窗口。
struct MacWindow {
    window: Retained<NSWindow>,
    view: Retained<NSImageView>,
    width: f32,
    height: f32,
    scale: f32,
    open: bool,
}

/// macOS 表面:单进程多窗口,主线程驱动。
pub struct MacSurface {
    mtm: MainThreadMarker,
    app: Retained<NSApplication>,
    windows: BTreeMap<u64, MacWindow>,
    next_id: u64,
    pending_shell: VecDeque<ShellEvent>,
    pending_native: Vec<NativeEvent>,
    active: Option<WindowId>,
}

impl MacSurface {
    /// 初始化 AppKit 应用(常规激活策略 + 完成启动)。
    ///
    /// # Errors
    /// 非主线程调用返回 [`FormaError::InvalidOperation`](FormaError::InvalidOperation)。
    pub fn new(mtm: MainThreadMarker) -> Self {
        let app = ffi::make_app(mtm);
        Self {
            mtm,
            app,
            windows: BTreeMap::new(),
            next_id: 1,
            pending_shell: VecDeque::new(),
            pending_native: Vec::new(),
            active: None,
        }
    }

    /// 取走自上次调用以来翻译出的输入事件(指针/滚轮/键盘)。
    #[must_use]
    pub fn take_native(&mut self) -> Vec<NativeEvent> {
        core::mem::take(&mut self.pending_native)
    }

    /// 轮询 OS 事件队列,翻译为 ShellEvent(入待发队列)与输入事件。
    fn pump_os(&mut self) {
        // 每帧最多 200 个事件,避免事件风暴拖死帧循环。
        for _ in 0..200 {
            let Some(event) = ffi::next_event(&self.app, 0.002) else {
                break;
            };
            ffi::send_event(&self.app, &event);
            self.translate(&event);
        }
        self.detect_window_changes();
    }

    fn translate(&mut self, event: &objc2_app_kit::NSEvent) {
        let Some(id) = self.active else {
            return;
        };
        let Some(window) = self.windows.get_mut(&id.0) else {
            return;
        };
        let height = window.height;
        let (x, y_up) = ffi::event_point(event);
        let y = height - y_up;
        let native = match ffi::event_type(event) {
            NSEventType::LeftMouseDown => Some(NativeEvent::PointerPressed { id, x, y }),
            NSEventType::LeftMouseUp => Some(NativeEvent::PointerReleased { id, x, y }),
            NSEventType::LeftMouseDragged => Some(NativeEvent::PointerMoved { id, x, y }),
            NSEventType::ScrollWheel => Some(NativeEvent::Wheel {
                id,
                x,
                y,
                delta_y: ffi::event_scroll_y(event),
            }),
            NSEventType::KeyDown => {
                if let Some(key) = map_key(event) {
                    Some(NativeEvent::KeyPressed {
                        id,
                        key,
                        shift: ffi::event_shift(event),
                    })
                } else {
                    // 可打印字符(文本 M8.6):单字符键入作为壳事件进入编辑模型。
                    let chars = ffi::event_key_chars(event).unwrap_or_default();
                    if chars.chars().count() == 1 && chars != " " {
                        self.pending_shell
                            .push_back(ShellEvent::TextInput { id, text: chars });
                    }
                    None
                }
            }
            NSEventType::KeyUp => map_key(event).map(|key| NativeEvent::KeyReleased {
                id,
                key,
                shift: ffi::event_shift(event),
            }),
            _ => None,
        };
        if let Some(native) = native {
            self.pending_native.push(native);
        }
    }

    /// 检测窗口可见性/尺寸变化,生成 CloseRequested / Resized。
    fn detect_window_changes(&mut self) {
        for (raw, window) in &mut self.windows {
            if !window.open {
                continue;
            }
            let id = WindowId(*raw);
            if !ffi::window_visible(&window.window) {
                window.open = false;
                self.pending_shell
                    .push_back(ShellEvent::CloseRequested { id });
                continue;
            }
            let frame = window.window.frame();
            let content = window.window.contentRectForFrameRect(frame);
            let width = content.size.width as f32;
            let height = content.size.height as f32;
            if (width - window.width).abs() > 0.5 || (height - window.height).abs() > 0.5 {
                window.width = width;
                window.height = height;
                self.pending_shell.push_back(ShellEvent::Resized {
                    id,
                    width: width as u32,
                    height: height as u32,
                    scale_factor: window.scale,
                });
            }
        }
    }

    /// 把一帧提交到当前活动窗口(内部 `present` 的实体)。
    fn blit(&mut self, id: WindowId, frame: &PixelBuffer) -> Result<(), FormaError> {
        let window = self
            .windows
            .get_mut(&id.0)
            .ok_or_else(|| FormaError::InvalidOperation {
                reason: "窗口未打开".to_owned(),
            })?;
        let png = encode_png(frame)?;
        ffi::show_png(&window.view, &window.window, &png)
    }
}

impl Surface for MacSurface {
    fn open(&mut self, spec: &WindowSpec) -> Result<WindowId, FormaError> {
        let (window, view) =
            ffi::make_window(self.mtm, &spec.title, spec.width as f32, spec.height as f32)?;
        let id = self.next_id;
        self.next_id += 1;
        self.windows.insert(
            id,
            MacWindow {
                window,
                view,
                width: spec.width as f32,
                height: spec.height as f32,
                scale: spec.scale_factor,
                open: true,
            },
        );
        let window_id = WindowId(id);
        self.active = Some(window_id);
        self.pending_shell
            .push_back(ShellEvent::Opened { id: window_id });
        Ok(window_id)
    }

    fn poll(&mut self) -> Vec<ShellEvent> {
        self.pump_os();
        self.pending_shell.drain(..).collect()
    }

    fn close(&mut self, id: WindowId) -> Result<(), FormaError> {
        if let Some(window) = self.windows.get_mut(&id.0) {
            if window.open {
                ffi::window_close(&window.window);
                window.open = false;
            }
            self.pending_shell
                .push_back(ShellEvent::CloseRequested { id });
        }
        Ok(())
    }

    fn set_title(&mut self, id: WindowId, title: &str) -> Result<(), FormaError> {
        let window = self
            .windows
            .get(&id.0)
            .ok_or_else(|| FormaError::InvalidOperation {
                reason: "窗口未打开".to_owned(),
            })?;
        ffi::window_set_title(&window.window, title);
        Ok(())
    }

    fn request_redraw(&mut self, id: WindowId) -> Result<(), FormaError> {
        self.pending_shell
            .push_back(ShellEvent::RedrawRequested { id });
        Ok(())
    }

    fn size(&self, id: WindowId) -> Option<Size<f32>> {
        self.windows.get(&id.0).map(|w| Size {
            width: w.width,
            height: w.height,
        })
    }

    fn scale_factor(&self, id: WindowId) -> Option<f32> {
        self.windows.get(&id.0).map(|w| w.scale)
    }

    fn is_open(&self, id: WindowId) -> bool {
        self.windows.get(&id.0).is_some_and(|w| w.open)
    }
}

impl PresentTarget for MacSurface {
    fn size(&self) -> (u16, u16) {
        self.active
            .and_then(|id| self.windows.get(&id.0))
            .map_or((0, 0), |w| (w.width as u16, w.height as u16))
    }

    fn present(&mut self, frame: &PixelBuffer) -> Result<(), FormaError> {
        let id = self.active.ok_or_else(|| FormaError::InvalidOperation {
            reason: "无活动窗口".to_owned(),
        })?;
        self.blit(id, frame)
    }

    /// NSImageView 只能整图替换,无法按子矩形贴图;空脏区(规划器判定无需上屏)直接跳过,
    /// 非空时退回整帧 blit——语义正确,平台侧无增量拷贝收益。
    fn present_damaged(
        &mut self,
        frame: &PixelBuffer,
        damage: &[forma_kernel::Rect],
    ) -> Result<(), FormaError> {
        if damage.is_empty() {
            return Ok(());
        }
        self.present(frame)
    }
}

/// NSEvent → 内核键位。
fn map_key(event: &objc2_app_kit::NSEvent) -> Option<NativeKey> {
    match ffi::event_key_chars(event).as_deref() {
        Some("\t") => return Some(NativeKey::Tab),
        Some("\r") | Some("\n") => return Some(NativeKey::Enter),
        Some(" ") => return Some(NativeKey::Space),
        Some("\u{1b}") => return Some(NativeKey::Escape),
        _ => {}
    }
    match ffi::event_key_code(event) {
        123 => Some(NativeKey::ArrowLeft),
        124 => Some(NativeKey::ArrowRight),
        125 => Some(NativeKey::ArrowDown),
        126 => Some(NativeKey::ArrowUp),
        36 => Some(NativeKey::Enter),
        48 => Some(NativeKey::Tab),
        49 => Some(NativeKey::Space),
        53 => Some(NativeKey::Escape),
        _ => None,
    }
}

/// 轮询间隔(秒):无事件时的等待上限。
pub const POLL_INTERVAL: Duration = Duration::from_millis(2);
