//! iOS 表面:实现 [`Surface`] 与 [`PresentTarget`]。
//!
//! - 事件/生命周期:Swift 宿主把 UIKit 回调转给本层的 `attach_layer` / `set_focus` /
//!   `resize`,引擎每 tick 经 `take_native_events` 取走输入、`poll` 取走壳层事件。
//! - 呈现:`present` 用 CoreVideo `CVPixelBuffer` 做 CPU 帧缓冲:RGBA→BGRA 逐行拷贝
//!   (尊重 `bytesPerRow` stride);宿主经 [`IosSurface::pixel_buffer`] 把缓冲交给
//!   `CALayer.contents`(iOS 13+ 支持把 `CVPixelBuffer` 直接作为 layer 内容)。
//!
//! 坐标约定:iOS 输入坐标为左上原点、y 轴向下,与 UI 一致,无需翻转。
//!
//! 验证边界:本文件只做类型检查(ios 目标),运行语义需 Xcode + 真机/模拟器
//! (见 PHASE-5-SHELL-M7.7-E3-THREE-SHELLS §6/§7)。

use std::collections::BTreeMap;
use std::ffi::c_void;
use std::ptr;
use std::time::Duration;

use forma_kernel::{FormaError, PixelBuffer};
use forma_layout::Size;
use forma_shell::{PresentTarget, ShellEvent, Surface, WindowId, WindowSpec};
use forma_shell_native::NativeEvent;

use crate::ffi;
use crate::keymap::map_ios_key;

/// 每帧轮询间隔(空闲时让出 CPU)。
pub const POLL_INTERVAL: Duration = Duration::from_millis(8);

/// 一个 iOS 原生窗口(宿主 `CALayer` 不透明句柄 + 视口状态)。
#[derive(Debug)]
struct IosWindow {
    #[allow(dead_code)] // 宿主 Swift 侧经 pixel_buffer()/CALayer 使用;本层暂无读点
    layer: *mut c_void,
    title: String,
    width: u32,
    height: u32,
    scale_factor: f32,
    focused: bool,
    open: bool,
}

/// iOS 平台表面(`Surface` + `PresentTarget` 的 CoreVideo 实现)。
pub struct IosSurface {
    windows: BTreeMap<u64, IosWindow>,
    next_id: u64,
    events: Vec<ShellEvent>,
    native: Vec<NativeEvent>,
    size: Option<Size<f32>>,
    scale_factor: f32,
    pending_layer: *mut c_void,
    /// 呈现缓存:`CVPixelBuffer`(尺寸变化时重建)。
    pixel_buffer: *mut ffi::CVPixelBuffer,
    /// 像素宽高(与缓存缓冲对应;0 = 未建)。
    buffer_width: u32,
    buffer_height: u32,
    /// RGBA→BGRA 转换缓冲(复用,避免每帧分配)。
    bgra: Vec<u8>,
}

impl std::fmt::Debug for IosSurface {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("IosSurface")
            .field("windows", &self.windows.len())
            .field("size", &self.size)
            .finish_non_exhaustive()
    }
}

impl IosSurface {
    /// 构造表面;`attach_layer` 之后 `open`。
    #[must_use]
    pub fn new() -> Self {
        Self {
            windows: BTreeMap::new(),
            next_id: 0,
            events: Vec::new(),
            native: Vec::new(),
            size: None,
            scale_factor: 1.0,
            pending_layer: ptr::null_mut(),
            pixel_buffer: ptr::null_mut(),
            buffer_width: 0,
            buffer_height: 0,
            bgra: Vec::new(),
        }
    }

    /// 挂接宿主 Swift 传入的 `CALayer`(不透明指针);在 `open` 时生效。
    pub fn attach_layer(&mut self, layer: *mut c_void) {
        self.pending_layer = layer;
    }

    /// 宿主把键盘 HID usage code 交给本层(UIKit 键回调):翻译并累积。
    pub fn push_hid_key(&mut self, id: WindowId, usage: u32, shift: bool) {
        let key = map_ios_key(usage);
        self.native.push(NativeEvent::KeyPressed { id, key, shift });
    }

    /// 焦点变化(宿主 UIKit 回调时调用):更新状态并推 `FocusChanged`。
    pub fn set_focus(&mut self, id: WindowId, focused: bool) {
        if let Some(window) = self.windows.get_mut(&id.0) {
            window.focused = focused;
            self.events.push(ShellEvent::FocusChanged { id, focused });
        }
    }

    /// 视口变化(宿主 viewLayoutMargins 回调时调用):更新尺寸并推 `Resized`。
    pub fn resize(&mut self, width: u32, height: u32) {
        self.size = Some(Size {
            width: width as f32,
            height: height as f32,
        });
        self.buffer_width = 0; // 尺寸变化后旧缓冲作废,present 时重建。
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

    /// 当前呈现缓冲(宿主把它交给 `CALayer.contents`;null = 尚未 present)。
    #[must_use]
    pub fn pixel_buffer(&self) -> *mut c_void {
        self.pixel_buffer
    }

    /// 确保 `CVPixelBuffer` 缓存与帧尺寸一致(尺寸变化时重建)。
    fn ensure_buffer(&mut self, width: u32, height: u32) -> Result<(), FormaError> {
        if !self.pixel_buffer.is_null()
            && self.buffer_width == width
            && self.buffer_height == height
        {
            return Ok(());
        }
        let mut buffer: *mut ffi::CVPixelBuffer = ptr::null_mut();
        // SAFETY: out 指针是本栈局部;创建失败时保持 null 并返回错误。
        let status = unsafe {
            ffi::CVPixelBufferCreate(
                ptr::null(),
                width as usize,
                height as usize,
                ffi::K_CVPIXEL_FORMAT_32BGRA,
                ptr::null(),
                &mut buffer,
            )
        };
        if status != ffi::K_CVRETURN_SUCCESS || buffer.is_null() {
            return Err(FormaError::InvalidOperation {
                reason: format!("CVPixelBufferCreate 失败({status})"),
            });
        }
        self.pixel_buffer = buffer;
        self.buffer_width = width;
        self.buffer_height = height;
        Ok(())
    }

    fn window(&mut self, id: WindowId) -> Result<&mut IosWindow, FormaError> {
        self.windows
            .get_mut(&id.0)
            .ok_or(FormaError::InvalidOperation {
                reason: "iOS 窗口句柄未知".to_owned(),
            })
    }
}

impl Default for IosSurface {
    fn default() -> Self {
        Self::new()
    }
}

impl Surface for IosSurface {
    fn open(&mut self, spec: &WindowSpec) -> Result<WindowId, FormaError> {
        if self.pending_layer.is_null() {
            return Err(FormaError::InvalidOperation {
                reason: "iOS 后端需先 attach_layer(CALayer)".to_owned(),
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
            IosWindow {
                layer: self.pending_layer,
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

impl PresentTarget for IosSurface {
    fn size(&self) -> (u16, u16) {
        self.size
            .map_or((0, 0), |size| (size.width as u16, size.height as u16))
    }

    fn present(&mut self, frame: &PixelBuffer) -> Result<(), FormaError> {
        if frame.width != self.buffer_width || frame.height != self.buffer_height {
            self.ensure_buffer(frame.width, frame.height)?;
        }
        self.bgra.clear();
        self.bgra.reserve(frame.rgba.len());
        for px in frame.rgba.as_chunks::<4>().0 {
            self.bgra.extend_from_slice(&[px[2], px[1], px[0], 0xFF]);
        }
        blit(self.pixel_buffer, &self.bgra, frame.width, frame.height)
    }

    // 局部重绘暂用 trait 默认整帧回退(行区间贴图属运行级,M7.7 §7)。
}

/// 把整帧 BGRA 缓冲写进 `CVPixelBuffer`(逐行、尊重 `bytesPerRow` stride)。
fn blit(
    buffer: *mut ffi::CVPixelBuffer,
    bgra: &[u8],
    width: u32,
    height: u32,
) -> Result<(), FormaError> {
    // SAFETY: buffer 由 CVPixelBufferCreate 创建,非空。
    let status =
        unsafe { ffi::CVPixelBufferLockBaseAddress(buffer, ffi::K_CVPIXELBUFFER_LOCK_NONE) };
    if status != ffi::K_CVRETURN_SUCCESS {
        return Err(FormaError::InvalidOperation {
            reason: format!("CVPixelBufferLockBaseAddress 失败({status})"),
        });
    }
    // SAFETY: lock 成功后 base address 与 bytesPerRow 有效。
    let (base, stride_bytes) = unsafe {
        (
            ffi::CVPixelBufferGetBaseAddress(buffer),
            ffi::CVPixelBufferGetBytesPerRow(buffer),
        )
    };
    let row_bytes = width as usize * 4;
    let target = base.cast::<u8>();
    if !target.is_null() && stride_bytes >= row_bytes {
        for y in 0..height as usize {
            let source_start = y * row_bytes;
            let source_end = source_start + row_bytes;
            if source_end > bgra.len() {
                break;
            }
            let destination = target.wrapping_add(y * stride_bytes);
            // SAFETY: 行区间在 lock 返回的缓冲内;stride ≥ width 由 CoreVideo 保证。
            unsafe {
                std::ptr::copy_nonoverlapping(
                    bgra[source_start..source_end].as_ptr(),
                    destination,
                    row_bytes,
                );
            }
        }
    }
    // SAFETY: lock 成功后必须 unlock。
    let status =
        unsafe { ffi::CVPixelBufferUnlockBaseAddress(buffer, ffi::K_CVPIXELBUFFER_LOCK_NONE) };
    if status != ffi::K_CVRETURN_SUCCESS {
        return Err(FormaError::InvalidOperation {
            reason: format!("CVPixelBufferUnlockBaseAddress 失败({status})"),
        });
    }
    Ok(())
}
