//! Android 表面:实现 [`Surface`] 与 [`PresentTarget`] (零 `unsafe`,全部 FFI 收口 `ffi.rs`)。
//!
//! 关键修复(`SPEC-04-R2`):
//! - `pump_os()` 改用 `AInputQueue_getEvent` + `AInputQueue_finishEvent`,彻底消除强转 `out_data` 的 UB;
//! - `present_frame()`(`present_rows` 内部 blit 路径)传递合法 `in_out_dirty` 矩形,并严格校验 `stride_bytes >= row_bytes` 与
//!   `y1 * stride_bytes <= capacity`;
//! - 公有安全 API 使用 [`OpaqueWindowHandle`] / [`OpaqueInputQueueHandle`],零裸指针。

use std::time::Duration;

use forma_kernel::{FormaError, PixelBuffer};
use forma_runtime::native::NativeEvent;
use forma_runtime::{
    PlatformCapabilities, PresentFrame, PresentOutcome, PresentTarget, ShellEvent, Size, Surface,
    WindowId, WindowSpec,
};

use crate::common::blit::convert_rgba_opaque;
use crate::common::surface_core::SurfaceCore;
use crate::{OpaqueInputQueueHandle, OpaqueWindowHandle};

use crate::android::damage::rows_for_damage;
use crate::android::ffi;
use crate::android::keymap::map_android_key;

/// 每帧轮询间隔(空闲时让出 CPU)。
pub const POLL_INTERVAL: Duration = Duration::from_millis(8);

/// `AInputQueue` 挂到 looper 时使用的 ident(避开 `LOOPER_ID_MAIN = 1`)。
const IDENT_INPUT: i32 = 2;

/// Android 平台表面(`Surface` + `PresentTarget` 的 NDK 实现)。
pub struct AndroidSurface {
    core: SurfaceCore<OpaqueWindowHandle>,
    looper: Option<ffi::LooperHandle>,
    queue: Option<OpaqueInputQueueHandle>,
    pending_window: Option<OpaqueWindowHandle>,
    rgba: Vec<u8>,
}

impl std::fmt::Debug for AndroidSurface {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("AndroidSurface")
            .field("windows", &self.core.len())
            .finish_non_exhaustive()
    }
}

impl AndroidSurface {
    /// 构造表面:取本线程 looper。`attach_window` 之后再 `open`。
    #[must_use]
    pub fn new() -> Self {
        Self {
            core: SurfaceCore::new(),
            looper: ffi::LooperHandle::prepare(),
            queue: None,
            pending_window: None,
            rgba: Vec::new(),
        }
    }

    /// 挂接宿主提供的安全不透明 `ANativeWindow` 句柄(获取引用计数的独占持有权)。
    pub fn attach_window(&mut self, window: OpaqueWindowHandle) -> Result<(), FormaError> {
        ffi::acquire_window(window);
        if let Some(prev) = self.pending_window.replace(window) {
            ffi::release_window(prev);
        }
        Ok(())
    }

    fn detach_input_queue(&mut self) {
        if let Some(queue) = self.queue.take()
            && self.looper.is_some()
        {
            ffi::LooperHandle::detach_input_queue(queue);
        }
    }

    /// 挂接输入队列(NativeActivity 的 `AInputQueue`);重绑前先分离旧队列。
    pub fn attach_input_queue(&mut self, queue: OpaqueInputQueueHandle) -> Result<(), FormaError> {
        self.detach_input_queue();
        self.queue = Some(queue);
        if let Some(looper) = &self.looper {
            looper.attach_input_queue(queue, IDENT_INPUT);
        }
        Ok(())
    }

    /// 把 looper 与 `AInputQueue` 中累积的输入事件安全翻译进 `native`。
    pub fn pump_os(&mut self) {
        let Some(looper) = &self.looper else {
            return;
        };
        loop {
            let ident = looper.poll_once();
            if ident < 0 {
                break;
            }
            if ident == IDENT_INPUT
                && let Some(queue) = self.queue
            {
                let Some(id) = self.core.first_id() else {
                    continue;
                };
                ffi::drain_input_queue(queue, id, map_android_key, self.core.native_mut());
            }
        }
    }

    /// 取走累积的原生事件(引擎 tick 前交给 `tick_with_inputs`)。
    pub fn take_native_events(&mut self) -> Vec<NativeEvent> {
        self.core.drain_native()
    }

    /// 焦点变化:更新状态并推 `FocusChanged`。
    pub fn set_focus(&mut self, id: WindowId, focused: bool) {
        self.core.set_focus(id, focused);
    }

    /// 窗口几何变化:更新视口并推 `Resized`。
    pub fn resize(&mut self, width: u32, height: u32) {
        self.core.resize_all(width, height, |handle| {
            let _ = ffi::set_buffers_geometry(*handle, width, height);
        });
    }

    fn present_rows(
        &mut self,
        window: WindowId,
        frame: &PixelBuffer,
        y0: u32,
        y1: u32,
    ) -> Result<(), FormaError> {
        let handle = self.core.open_handle(window, "Android")?;
        convert_rgba_opaque(&frame.rgba, &mut self.rgba);
        ffi::blit_rows(handle, &self.rgba, frame.width, frame.height, y0, y1)
    }
}

impl Drop for AndroidSurface {
    fn drop(&mut self) {
        self.detach_input_queue();
        if let Some(pending) = self.pending_window.take() {
            ffi::release_window(pending);
        }
        for (_, entry) in self.core.iter_mut() {
            if entry.open {
                entry.open = false;
                ffi::release_window(entry.handle);
            }
        }
    }
}

impl Default for AndroidSurface {
    fn default() -> Self {
        Self::new()
    }
}

impl Surface for AndroidSurface {
    fn open(&mut self, spec: &WindowSpec) -> Result<WindowId, FormaError> {
        let Some(window) = self.pending_window.take() else {
            return Err(FormaError::InvalidOperation {
                reason: "Android 后端需先 attach_window(OpaqueWindowHandle)".to_owned(),
            });
        };
        let status = ffi::set_buffers_geometry(window, spec.width, spec.height);
        if status != 0 {
            ffi::release_window(window);
            return Err(FormaError::InvalidOperation {
                reason: format!("ANativeWindow_setBuffersGeometry 失败({status})"),
            });
        }
        Ok(self.core.insert_window(window, spec, true))
    }

    fn poll(&mut self) -> Vec<ShellEvent> {
        self.core.drain_events()
    }

    fn close(&mut self, id: WindowId) -> Result<(), FormaError> {
        if let Some(window) = self.core.close_window_checked(id, "Android")? {
            ffi::release_window(window.handle);
            let any_open = self.core.iter_mut().any(|(_, w)| w.open);
            if !any_open {
                self.detach_input_queue();
            }
        }
        Ok(())
    }

    fn set_title(&mut self, id: WindowId, title: &str) -> Result<(), FormaError> {
        let _ = self.core.set_title_checked(id, title, "Android")?;
        Ok(())
    }

    fn request_redraw(&mut self, id: WindowId) -> Result<(), FormaError> {
        self.core.request_redraw_checked(id, "Android")?;
        if let Some(looper) = &self.looper {
            looper.wake();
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
        PlatformCapabilities::PRESENT_PIXELS
    }
}

impl PresentTarget for AndroidSurface {
    fn size(&self, window: WindowId) -> Option<Size<f32>> {
        self.core.size(window)
    }

    fn present_frame(
        &mut self,
        window: WindowId,
        frame: PresentFrame,
    ) -> Result<PresentOutcome, FormaError> {
        let (pixels, damage) = match frame {
            PresentFrame::CpuPixels { pixels, damage } => (pixels, damage),
            PresentFrame::SceneDirect { .. } => {
                return Err(FormaError::CapabilityDenied {
                    extension: "platform.android".to_owned(),
                    reason: "AndroidSurface does not support SceneDirect".to_owned(),
                });
            }
        };
        if damage.is_empty() {
            self.present_rows(window, &pixels, 0, pixels.height)?;
            return Ok(PresentOutcome::PresentedFull);
        }
        match rows_for_damage(&damage, pixels.height) {
            Some((y0, y1)) => {
                self.present_rows(window, &pixels, y0, y1)?;
                Ok(PresentOutcome::PresentedPartial {
                    rects: u32::try_from(damage.len()).unwrap_or(u32::MAX),
                })
            }
            None => Ok(PresentOutcome::SkippedStatic),
        }
    }
}

#[cfg(all(test, target_os = "android"))]
mod tests {
    #![allow(clippy::unwrap_used, clippy::expect_used)]

    use std::sync::Arc;

    use forma_kernel::RecordedSceneFrame;

    use super::*;

    #[test]
    fn android_surface_ident_input_avoids_looper_id_main_collision() {
        assert_ne!(IDENT_INPUT, ffi::LOOPER_ID_MAIN);
        assert_eq!(IDENT_INPUT, ffi::LOOPER_ID_INPUT);
    }

    #[test]
    fn android_surface_capabilities_only_advertise_present_pixels() {
        let surface = AndroidSurface::new();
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
    }

    #[test]
    fn android_surface_rejects_unknown_window_close_and_scene_direct() {
        let mut surface = AndroidSurface::new();
        let unknown = WindowId(999);
        assert!(matches!(
            surface.close(unknown),
            Err(FormaError::InvalidOperation { .. })
        ));
        assert!(matches!(
            surface.open(&WindowSpec::new("android", 100, 100)),
            Err(FormaError::InvalidOperation { .. })
        ));
        assert!(matches!(
            surface.present_frame(
                unknown,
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
    }
}
