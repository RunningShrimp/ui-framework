//! iOS 表面:实现 [`Surface`] 与 [`PresentTarget`] (零 `unsafe`,全部 FFI 收口 `ffi.rs`)。

use std::time::Duration;

use forma_kernel::FormaError;
use forma_runtime::native::NativeEvent;
use forma_runtime::{
    PlatformCapabilities, PresentFrame, PresentOutcome, PresentTarget, ShellEvent, Size, Surface,
    WindowId, WindowSpec,
};

use crate::common::blit::convert_rgba_to_bgra_opaque;
use crate::common::surface_core::SurfaceCore;
use crate::{OpaqueBufferHandle, OpaqueLayerHandle};

use crate::ios::ffi;
use crate::ios::keymap::map_ios_key;

/// 每帧轮询间隔(空闲时让出 CPU)。
pub const POLL_INTERVAL: Duration = Duration::from_millis(8);

/// iOS 平台表面(`Surface` + `PresentTarget` 的 CoreVideo 实现)。
pub struct IosSurface {
    core: SurfaceCore<OpaqueLayerHandle>,
    active_window: Option<WindowId>,
    pending_layer: Option<OpaqueLayerHandle>,
    /// 呈现缓存:`CVPixelBuffer`(尺寸变化时释放旧缓冲并重建;`Drop` 时释放)。
    pixel_buffer: Option<ffi::OwnedPixelBuffer>,
    buffer_width: u32,
    buffer_height: u32,
    bgra: Vec<u8>,
}

impl std::fmt::Debug for IosSurface {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("IosSurface")
            .field("windows", &self.core.len())
            .field("buffer_width", &self.buffer_width)
            .field("buffer_height", &self.buffer_height)
            .finish_non_exhaustive()
    }
}

impl IosSurface {
    /// 构造表面;`attach_layer` 之后 `open`。
    #[must_use]
    pub fn new() -> Self {
        Self {
            core: SurfaceCore::new(),
            active_window: None,
            pending_layer: None,
            pixel_buffer: None,
            buffer_width: 0,
            buffer_height: 0,
            bgra: Vec::new(),
        }
    }

    /// 挂接宿主 Swift 传入的安全不透明 `CALayer` 句柄;在 `open` 时生效。
    pub fn attach_layer(&mut self, layer: OpaqueLayerHandle) -> Result<(), FormaError> {
        self.pending_layer = Some(layer);
        Ok(())
    }

    /// 宿主投递键盘 HID usage code:未知键返回 `None` 并忽略(严禁误发 `Escape`)。
    pub fn push_hid_key(&mut self, id: WindowId, usage: u32, shift: bool) {
        if let Some(key) = map_ios_key(usage) {
            self.core
                .push_native(NativeEvent::KeyPressed { id, key, shift });
        }
    }

    /// 宿主投递触摸按下事件(`touchesBegan`)。
    pub fn push_touch_began(&mut self, id: WindowId, x: f32, y: f32) {
        self.core
            .push_native(NativeEvent::PointerPressed { id, x, y });
    }

    /// 宿主投递触摸移动事件(`touchesMoved`)。
    pub fn push_touch_moved(&mut self, id: WindowId, x: f32, y: f32) {
        self.core
            .push_native(NativeEvent::PointerMoved { id, x, y });
    }

    /// 宿主投递触摸结束事件(`touchesEnded`)。
    pub fn push_touch_ended(&mut self, id: WindowId, x: f32, y: f32) {
        self.core
            .push_native(NativeEvent::PointerReleased { id, x, y });
    }

    /// 焦点变化(宿主 UIKit 回调时调用):更新状态并推 `FocusChanged`。
    pub fn set_focus(&mut self, id: WindowId, focused: bool) {
        self.core.set_focus(id, focused);
    }

    /// 视口变化(宿主 viewLayoutMargins 回调时调用):释放旧缓冲并推 `Resized`。
    pub fn resize(&mut self, width: u32, height: u32) {
        self.release_buffer();
        if let Some(id) = self.active_window
            && let Some(window) = self.core.get_mut(id)
            && window.open
        {
            window.width = width;
            window.height = height;
            let scale_factor = window.scale_factor;
            self.core.push_event(ShellEvent::Resized {
                id,
                width,
                height,
                scale_factor,
            });
        }
    }

    /// 取走累积的原生事件(引擎 tick 前交给 `tick_with_inputs`)。
    pub fn take_native_events(&mut self) -> Vec<NativeEvent> {
        self.core.drain_native()
    }

    /// 当前呈现缓冲的不透明句柄(`None` = 尚未 present 或已释放)。
    #[must_use]
    pub fn pixel_buffer(&self) -> Option<OpaqueBufferHandle> {
        self.pixel_buffer
            .as_ref()
            .and_then(ffi::OwnedPixelBuffer::as_handle)
    }

    fn release_buffer(&mut self) {
        self.pixel_buffer = None;
        self.buffer_width = 0;
        self.buffer_height = 0;
    }

    /// 确保 `IOSurface`-backed `CVPixelBuffer` 缓存与帧尺寸一致(尺寸变化时释放旧缓冲并重建)。
    fn ensure_buffer(&mut self, width: u32, height: u32) -> Result<(), FormaError> {
        if self.pixel_buffer.is_some() && self.buffer_width == width && self.buffer_height == height
        {
            return Ok(());
        }
        self.release_buffer();
        self.pixel_buffer = Some(ffi::OwnedPixelBuffer::create(width, height)?);
        self.buffer_width = width;
        self.buffer_height = height;
        Ok(())
    }
}

impl Default for IosSurface {
    fn default() -> Self {
        Self::new()
    }
}

impl Surface for IosSurface {
    fn open(&mut self, spec: &WindowSpec) -> Result<WindowId, FormaError> {
        if self.active_window.is_some() {
            return Err(FormaError::CapabilityDenied {
                extension: "platform.ios".to_owned(),
                reason: "iOS single-window surface already has an open window".to_owned(),
            });
        }
        let Some(layer) = self.pending_layer.take() else {
            return Err(FormaError::InvalidOperation {
                reason: "iOS 后端需先 attach_layer(OpaqueLayerHandle)".to_owned(),
            });
        };
        let id = self.core.insert_window(layer, spec, true);
        self.active_window = Some(id);
        Ok(id)
    }

    fn poll(&mut self) -> Vec<ShellEvent> {
        self.core.drain_events()
    }

    fn close(&mut self, id: WindowId) -> Result<(), FormaError> {
        if self.core.close_window_checked(id, "iOS")?.is_some() {
            if self.active_window == Some(id) {
                self.active_window = None;
            }
            self.release_buffer();
        }
        Ok(())
    }

    fn set_title(&mut self, id: WindowId, title: &str) -> Result<(), FormaError> {
        let _ = self.core.set_title_checked(id, title, "iOS")?;
        Ok(())
    }

    fn request_redraw(&mut self, id: WindowId) -> Result<(), FormaError> {
        self.core.request_redraw_checked(id, "iOS")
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
    }
}

impl PresentTarget for IosSurface {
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
                    extension: "platform.ios".to_owned(),
                    reason: "IosSurface does not support SceneDirect".to_owned(),
                });
            }
        };
        if !self.core.get(window).is_some_and(|w| w.open) {
            return Err(FormaError::InvalidOperation {
                reason: format!("iOS 窗口 {window:?} 未打开或已关闭"),
            });
        }
        if self.active_window != Some(window) {
            return Err(FormaError::InvalidOperation {
                reason: format!("iOS 单缓冲目标不匹配窗口 {window:?}"),
            });
        }
        if pixels.width != self.buffer_width || pixels.height != self.buffer_height {
            self.ensure_buffer(pixels.width, pixels.height)?;
        }
        convert_rgba_to_bgra_opaque(&pixels.rgba, &mut self.bgra);
        let buf = self
            .pixel_buffer
            .as_mut()
            .ok_or_else(|| FormaError::InvalidOperation {
                reason: "CVPixelBuffer 未初始化".to_owned(),
            })?;
        buf.blit_bgra(&self.bgra, pixels.width, pixels.height)?;
        Ok(PresentOutcome::PresentedFull)
    }
}

#[cfg(all(test, target_os = "ios"))]
mod tests {
    #![allow(clippy::unwrap_used, clippy::expect_used)]

    use std::sync::Arc;

    use forma_kernel::{PixelBuffer, RecordedSceneFrame};
    use forma_runtime::native::NativeKey;

    use super::*;
    use crate::ios::keymap::HID_USAGE_RETURN_OR_ENTER;

    fn dummy_layer() -> OpaqueLayerHandle {
        OpaqueLayerHandle::from_raw_addr(0x1000).unwrap()
    }

    fn test_frame(width: u32, height: u32) -> PresentFrame {
        let pixels = PixelBuffer {
            width,
            height,
            rgba: vec![0x42; (width * height * 4) as usize],
        };
        PresentFrame::CpuPixels {
            pixels: Arc::new(pixels),
            damage: Vec::new(),
        }
    }

    #[test]
    fn ios_surface_capabilities_only_advertise_present_pixels() {
        let surface = IosSurface::new();
        assert_eq!(surface.capabilities(), PlatformCapabilities::PRESENT_PIXELS);
        assert!(
            !surface
                .capabilities()
                .contains(PlatformCapabilities::MULTI_WINDOW)
        );
        assert!(!surface.capabilities().contains(PlatformCapabilities::IME));
        assert!(
            !surface
                .capabilities()
                .contains(PlatformCapabilities::CLIPBOARD)
        );
        assert!(
            !surface
                .capabilities()
                .contains(PlatformCapabilities::SAFE_AREA)
        );
        assert_eq!(surface.pixel_buffer(), None);
        assert!(format!("{surface:?}").contains("IosSurface"));
    }

    #[test]
    fn ios_surface_open_requires_attached_layer() {
        let mut surface = IosSurface::new();
        assert!(matches!(
            surface.open(&WindowSpec::new("ios", 100, 100)),
            Err(FormaError::InvalidOperation { .. })
        ));
    }

    #[test]
    fn ios_surface_unknown_window_close_and_query_guards() {
        let mut surface = IosSurface::new();
        let unknown = WindowId(999);
        assert_eq!(Surface::size(&surface, unknown), None);
        assert_eq!(surface.scale_factor(unknown), None);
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
        assert_eq!(surface.pixel_buffer(), None);
    }

    #[test]
    fn ios_surface_present_frame_rejects_scene_direct_and_closed_window() {
        let mut surface = IosSurface::new();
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
                        width: 10.0,
                        height: 10.0,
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

        surface.attach_layer(dummy_layer()).unwrap();
        let id = surface.open(&WindowSpec::new("ios", 16, 16)).unwrap();
        surface.close(id).unwrap();
        assert!(!surface.is_open(id));
        // Repeated close on an already-closed known window is idempotent.
        surface.close(id).unwrap();
        assert_eq!(surface.pixel_buffer(), None);
        assert!(matches!(
            surface.present_frame(id, test_frame(4, 4)),
            Err(FormaError::InvalidOperation { .. })
        ));
    }

    #[test]
    fn ios_surface_resize_releases_buffer_and_emits_resized_event() {
        let mut surface = IosSurface::new();
        surface.attach_layer(dummy_layer()).unwrap();
        let id = surface.open(&WindowSpec::new("ios", 4, 4)).unwrap();
        assert_eq!(surface.poll(), vec![ShellEvent::Opened { id }]);

        let outcome = surface.present_frame(id, test_frame(4, 4)).unwrap();
        assert_eq!(outcome, PresentOutcome::PresentedFull);
        assert!(surface.pixel_buffer().is_some());

        surface.resize(8, 6);
        assert_eq!(surface.pixel_buffer(), None);
        let events = surface.poll();
        assert!(matches!(
            events.as_slice(),
            [ShellEvent::Resized {
                id: ev_id,
                width: 8,
                height: 6,
                ..
            }] if *ev_id == id
        ));
        surface.close(id).unwrap();
        assert_eq!(surface.pixel_buffer(), None);
    }

    #[test]
    fn ios_surface_events_push_and_drain_safely() {
        let mut surface = IosSurface::new();
        surface.attach_layer(dummy_layer()).unwrap();
        let id = surface.open(&WindowSpec::new("ios", 32, 32)).unwrap();
        let _ = surface.poll();

        // Unknown HID usage (0xFFFF) must be ignored rather than emitting Escape.
        surface.push_hid_key(id, 0xFFFF, false);
        surface.push_hid_key(id, HID_USAGE_RETURN_OR_ENTER, true);
        surface.push_touch_began(id, 1.0, 2.0);
        surface.push_touch_moved(id, 3.0, 4.0);
        surface.push_touch_ended(id, 5.0, 6.0);
        surface.set_focus(id, false);

        assert_eq!(
            surface.take_native_events(),
            vec![
                NativeEvent::KeyPressed {
                    id,
                    key: NativeKey::Enter,
                    shift: true,
                },
                NativeEvent::PointerPressed { id, x: 1.0, y: 2.0 },
                NativeEvent::PointerMoved { id, x: 3.0, y: 4.0 },
                NativeEvent::PointerReleased { id, x: 5.0, y: 6.0 },
            ]
        );
        assert_eq!(
            surface.poll(),
            vec![ShellEvent::FocusChanged { id, focused: false }]
        );
    }

    #[test]
    fn ios_surface_reopen_after_close_presents_to_new_window() {
        let mut surface = IosSurface::new();
        surface.attach_layer(dummy_layer()).unwrap();
        let first = surface.open(&WindowSpec::new("ios-1", 4, 4)).unwrap();
        surface.close(first).unwrap();
        assert!(!surface.is_open(first));
        assert_eq!(surface.pixel_buffer(), None);

        surface.attach_layer(dummy_layer()).unwrap();
        let second = surface.open(&WindowSpec::new("ios-2", 6, 6)).unwrap();
        assert_ne!(second, first);
        assert!(surface.is_open(second));
        let outcome = surface.present_frame(second, test_frame(6, 6)).unwrap();
        assert_eq!(outcome, PresentOutcome::PresentedFull);
        assert!(surface.pixel_buffer().is_some());
        surface.close(second).unwrap();
    }

    #[test]
    fn ios_surface_rejects_second_open_while_window_is_active() {
        let mut surface = IosSurface::new();
        surface.attach_layer(dummy_layer()).unwrap();
        let first = surface.open(&WindowSpec::new("ios-1", 4, 4)).unwrap();
        let _ = surface.poll();

        surface.attach_layer(dummy_layer()).unwrap();
        assert!(matches!(
            surface.open(&WindowSpec::new("ios-2", 6, 6)),
            Err(FormaError::CapabilityDenied { extension, .. }) if extension == "platform.ios"
        ));
        assert!(surface.is_open(first));

        surface.close(first).unwrap();
        assert!(!surface.is_open(first));

        surface.attach_layer(dummy_layer()).unwrap();
        let second = surface.open(&WindowSpec::new("ios-2", 6, 6)).unwrap();
        assert_ne!(second, first);
        let _ = surface.poll();

        surface.resize(10, 8);
        assert_eq!(
            Surface::size(&surface, first),
            Some(Size {
                width: 4.0,
                height: 4.0,
            })
        );
        assert_eq!(
            Surface::size(&surface, second),
            Some(Size {
                width: 10.0,
                height: 8.0,
            })
        );
        assert!(matches!(
            surface.poll().as_slice(),
            [ShellEvent::Resized {
                id,
                width: 10,
                height: 8,
                ..
            }] if *id == second
        ));

        let outcome = surface.present_frame(second, test_frame(10, 8)).unwrap();
        assert_eq!(outcome, PresentOutcome::PresentedFull);
        assert!(surface.pixel_buffer().is_some());

        surface.close(second).unwrap();
        surface.resize(12, 12);
        assert!(surface.poll().is_empty());
        assert_eq!(
            Surface::size(&surface, second),
            Some(Size {
                width: 10.0,
                height: 8.0,
            })
        );
    }
}
