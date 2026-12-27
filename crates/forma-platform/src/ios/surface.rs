//! iOS 表面:实现 [`Surface`] 与 [`PresentTarget`] (零 `unsafe`,全部 FFI 收口 `ffi.rs`)。

use std::time::Duration;

use forma_kernel::{FormaError, PixelBuffer};
use forma_layout::Size;
use forma_runtime::native::NativeEvent;
use forma_runtime::{
    BaseWindowTable, OpaqueBufferHandle, OpaqueLayerHandle, PlatformCapabilities, PresentFrame,
    PresentOutcome, PresentTarget, ShellEvent, Surface, WindowId, WindowSpec,
};

use crate::ios::ffi;
use crate::ios::keymap::map_ios_key;

/// 每帧轮询间隔(空闲时让出 CPU)。
pub const POLL_INTERVAL: Duration = Duration::from_millis(8);

/// iOS 平台表面(`Surface` + `PresentTarget` 的 CoreVideo 实现)。
pub struct IosSurface {
    windows: BaseWindowTable<OpaqueLayerHandle>,
    events: Vec<ShellEvent>,
    native: Vec<NativeEvent>,
    scale_factor: f32,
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
            .field("windows", &self.windows.len())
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
            windows: BaseWindowTable::new(),
            events: Vec::new(),
            native: Vec::new(),
            scale_factor: 1.0,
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
            self.native.push(NativeEvent::KeyPressed { id, key, shift });
        }
    }

    /// 宿主投递触摸按下事件(`touchesBegan`)。
    pub fn push_touch_began(&mut self, id: WindowId, x: f32, y: f32) {
        self.native.push(NativeEvent::PointerPressed { id, x, y });
    }

    /// 宿主投递触摸移动事件(`touchesMoved`)。
    pub fn push_touch_moved(&mut self, id: WindowId, x: f32, y: f32) {
        self.native.push(NativeEvent::PointerMoved { id, x, y });
    }

    /// 宿主投递触摸结束事件(`touchesEnded`)。
    pub fn push_touch_ended(&mut self, id: WindowId, x: f32, y: f32) {
        self.native.push(NativeEvent::PointerReleased { id, x, y });
    }

    /// 焦点变化(宿主 UIKit 回调时调用):更新状态并推 `FocusChanged`。
    pub fn set_focus(&mut self, id: WindowId, focused: bool) {
        if let Some(window) = self.windows.get_mut(id) {
            window.focused = focused;
            self.events.push(ShellEvent::FocusChanged { id, focused });
        }
    }

    /// 视口变化(宿主 viewLayoutMargins 回调时调用):释放旧缓冲并推 `Resized`。
    pub fn resize(&mut self, width: u32, height: u32) {
        self.release_buffer();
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
        let Some(layer) = self.pending_layer.take() else {
            return Err(FormaError::InvalidOperation {
                reason: "iOS 后端需先 attach_layer(OpaqueLayerHandle)".to_owned(),
            });
        };
        self.scale_factor = spec.scale_factor;
        let id = self.windows.insert(
            layer,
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
        std::mem::take(&mut self.events)
    }

    fn close(&mut self, id: WindowId) -> Result<(), FormaError> {
        if let Some(window) = self.windows.get_mut(id) {
            window.open = false;
        }
        self.release_buffer();
        Ok(())
    }

    fn set_title(&mut self, id: WindowId, title: &str) -> Result<(), FormaError> {
        let window = self
            .windows
            .get_mut(id)
            .ok_or_else(|| FormaError::InvalidOperation {
                reason: "iOS 窗口句柄未知".to_owned(),
            })?;
        window.title = title.to_owned();
        Ok(())
    }

    fn request_redraw(&mut self, id: WindowId) -> Result<(), FormaError> {
        let _ = self
            .windows
            .get(id)
            .ok_or_else(|| FormaError::InvalidOperation {
                reason: "iOS 窗口句柄未知".to_owned(),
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
        PlatformCapabilities::PRESENT_PIXELS | PlatformCapabilities::SAFE_AREA
    }
}

impl PresentTarget for IosSurface {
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
                    extension: "platform.ios".to_owned(),
                    reason: "IosSurface does not support SceneDirect".to_owned(),
                });
            }
        };
        if !self.windows.get(window).is_some_and(|w| w.open) {
            return Err(FormaError::InvalidOperation {
                reason: format!("iOS 窗口 {window:?} 未打开或已关闭"),
            });
        }
        if self.windows.first_id() != Some(window) {
            return Err(FormaError::InvalidOperation {
                reason: format!("iOS 单缓冲目标不匹配窗口 {window:?}"),
            });
        }
        if pixels.width != self.buffer_width || pixels.height != self.buffer_height {
            self.ensure_buffer(pixels.width, pixels.height)?;
        }
        self.bgra.clear();
        self.bgra.reserve(pixels.rgba.len());
        for px in pixels.rgba.as_chunks::<4>().0 {
            self.bgra.extend_from_slice(&[px[2], px[1], px[0], 0xFF]);
        }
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
