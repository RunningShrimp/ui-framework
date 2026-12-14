//! Android 表面:实现 [`Surface`] 与 [`PresentTarget`],把 NDK 事件翻译为
//! [`NativeEvent`] / [`ShellEvent`],并用 `ANativeWindow_lock` 逐行贴 CPU 帧。
//!
//! 坐标约定:Android 输入坐标为左上原点、y 轴向下,与 UI 一致,无需翻转。
//!
//! 验证边界:本文件只做类型检查(android 目标),运行语义需 NDK + 真机验证
//! (见 PHASE-5-SHELL-M7.6-ANDROID-MINIMAL-LAYER §5)。

use std::collections::BTreeMap;
use std::ffi::c_void;
use std::ptr;
use std::time::Duration;

use forma_kernel::{FormaError, PixelBuffer, Rect};
use forma_layout::Size;
use forma_shell::{PresentTarget, ShellEvent, Surface, WindowId, WindowSpec};
use forma_shell_native::NativeEvent;

use crate::damage::rows_for_damage;
use crate::ffi;
use crate::keymap::map_android_key;

/// 每帧轮询间隔(空闲时让出 CPU)。
pub const POLL_INTERVAL: Duration = Duration::from_millis(8);

/// AInputQueue 挂到 looper 时使用的 ident。
const IDENT_INPUT: i32 = 1;

/// 一个 Android 原生窗口。
#[derive(Debug)]
struct AndroidWindow {
    window: *mut ffi::ANativeWindow,
    title: String,
    width: u32,
    height: u32,
    scale_factor: f32,
    focused: bool,
    open: bool,
}

/// Android 平台表面(`Surface` + `PresentTarget` 的 NDK 实现)。
pub struct AndroidSurface {
    windows: BTreeMap<u64, AndroidWindow>,
    next_id: u64,
    events: Vec<ShellEvent>,
    native: Vec<NativeEvent>,
    size: Option<Size<f32>>,
    scale_factor: f32,
    looper: *mut ffi::ALooper,
    queue: *mut ffi::AInputQueue,
    pending_window: *mut c_void,
    /// 上屏行缓冲(复用,避免每帧分配;内容与帧同序 RGBA,直写不互换)。
    rgba: Vec<u8>,
}

impl std::fmt::Debug for AndroidSurface {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("AndroidSurface")
            .field("windows", &self.windows.len())
            .field("size", &self.size)
            .finish_non_exhaustive()
    }
}

impl AndroidSurface {
    /// 构造表面:取本线程 looper。`attach_window` 之后再 `open`。
    #[must_use]
    pub fn new() -> Self {
        // SAFETY: ALooper_prepare 只读当前线程 TLS,不触及其他全局状态。
        let looper = unsafe { ffi::ALooper_prepare(0) };
        Self {
            windows: BTreeMap::new(),
            next_id: 0,
            events: Vec::new(),
            native: Vec::new(),
            size: None,
            scale_factor: 1.0,
            looper,
            queue: ptr::null_mut(),
            pending_window: ptr::null_mut(),
            rgba: Vec::new(),
        }
    }

    /// 挂接宿主(NativeActivity/JNI)传入的 `ANativeWindow`;在 `open` 时生效。
    pub fn attach_window(&mut self, window: *mut c_void) {
        self.pending_window = window;
    }

    /// 挂接输入队列(NativeActivity 的 `AInputQueue`);之后由 `pump_os` 排空。
    pub fn attach_input_queue(&mut self, queue: *mut c_void) {
        self.queue = queue.cast();
        if !self.queue.is_null() && !self.looper.is_null() {
            // SAFETY: 两个指针均来自宿主且非空;回调只在 pollOnce 内被调用。
            unsafe {
                ffi::AInputQueue_attachLooper(
                    self.queue,
                    self.looper,
                    IDENT_INPUT,
                    None,
                    ptr::null_mut(),
                );
            }
        }
    }

    /// 把 looper 里累积的输入事件翻译进 `native`。
    pub fn pump_os(&mut self) {
        if self.looper.is_null() {
            return;
        }
        loop {
            let mut out_data: *mut c_void = ptr::null_mut();
            let mut out_fd: i32 = 0;
            let mut out_events: i32 = 0;
            // SAFETY: 超时 0 = 非阻塞;out 参数均为本栈局部。
            let ident =
                unsafe { ffi::ALooper_pollOnce(0, &mut out_fd, &mut out_events, &mut out_data) };
            if ident < 0 {
                break;
            }
            if ident == IDENT_INPUT && !out_data.is_null() {
                if let Some(id) = self.windows.keys().next().copied() {
                    if let Some(event) = translate_event(out_data.cast(), WindowId(id)) {
                        self.native.push(event);
                    }
                }
            }
        }
    }

    /// 取走累积的原生事件(引擎 tick 前交给 `tick_with_inputs`)。
    pub fn take_native_events(&mut self) -> Vec<NativeEvent> {
        std::mem::take(&mut self.native)
    }

    /// 焦点变化(宿主 focusChanged 时调用):更新状态并推 `FocusChanged`。
    pub fn set_focus(&mut self, id: WindowId, focused: bool) {
        if let Some(window) = self.windows.get_mut(&id.0) {
            window.focused = focused;
            self.events.push(ShellEvent::FocusChanged { id, focused });
        }
    }

    /// 窗口几何变化(宿主 surfaceChanged 时调用):更新视口并推 `Resized`。
    pub fn resize(&mut self, width: u32, height: u32) {
        self.size = Some(Size {
            width: width as f32,
            height: height as f32,
        });
        for window in self.windows.values_mut() {
            window.width = width;
            window.height = height;
            // SAFETY: 非空窗口句柄来自宿主。
            unsafe {
                ffi::ANativeWindow_setBuffersGeometry(
                    window.window,
                    width as i32,
                    height as i32,
                    ffi::WINDOW_FORMAT_RGBA_8888,
                );
            }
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

    /// 贴 `y0..y1` 行(逐行直写 RGBA,不做通道互换)。
    fn present_rows(&mut self, frame: &PixelBuffer, y0: u32, y1: u32) -> Result<(), FormaError> {
        let Some(window) = self.windows.values_mut().next() else {
            return Err(FormaError::InvalidOperation {
                reason: "没有窗口可上屏".to_owned(),
            });
        };
        self.rgba.clear();
        self.rgba.reserve(frame.rgba.len());
        for px in frame.rgba.as_chunks::<4>().0 {
            // WINDOW_FORMAT_RGBA_8888 = 内存序 R,G,B,A(NDK 像素按低地址在前);
            // 直接写 RGBA。E4 实机证据:蓝按钮 [59,130,246] 若做 R/B 互换会渲染为橙色。
            self.rgba.extend_from_slice(&[px[0], px[1], px[2], 0xFF]);
        }
        blit(window.window, &self.rgba, frame.width, frame.height, y0, y1)
    }

    fn window(&mut self, id: WindowId) -> Result<&mut AndroidWindow, FormaError> {
        self.windows
            .get_mut(&id.0)
            .ok_or(FormaError::InvalidOperation {
                reason: "Android 窗口句柄未知".to_owned(),
            })
    }
}

impl Default for AndroidSurface {
    fn default() -> Self {
        Self::new()
    }
}

impl Surface for AndroidSurface {
    fn open(&mut self, spec: &WindowSpec) -> Result<WindowId, FormaError> {
        if self.pending_window.is_null() {
            return Err(FormaError::InvalidOperation {
                reason: "Android 后端需先 attach_window(ANativeWindow)".to_owned(),
            });
        }
        self.next_id += 1;
        let id = WindowId(self.next_id);
        let window = self.pending_window.cast();
        // SAFETY: 句柄来自宿主;设置 RGBA_8888 几何是幂等配置。
        let status = unsafe {
            ffi::ANativeWindow_setBuffersGeometry(
                window,
                spec.width as i32,
                spec.height as i32,
                ffi::WINDOW_FORMAT_RGBA_8888,
            )
        };
        if status != 0 {
            return Err(FormaError::InvalidOperation {
                reason: format!("ANativeWindow_setBuffersGeometry 失败({status})"),
            });
        }
        self.size = Some(Size {
            width: spec.width as f32,
            height: spec.height as f32,
        });
        self.scale_factor = spec.scale_factor;
        self.windows.insert(
            id.0,
            AndroidWindow {
                window,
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
        if !self.looper.is_null() {
            // SAFETY: looper 来自 ALooper_prepare,非空即有效。
            unsafe { ffi::ALooper_wake(self.looper) };
        }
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

impl PresentTarget for AndroidSurface {
    fn size(&self) -> (u16, u16) {
        self.size
            .map_or((0, 0), |size| (size.width as u16, size.height as u16))
    }

    fn present(&mut self, frame: &PixelBuffer) -> Result<(), FormaError> {
        self.present_rows(frame, 0, frame.height)
    }

    /// 按脏矩形行区间贴图(Android 一次 lock 只能写连续行,行区间由 `rows_for_damage` 归并)。
    fn present_damaged(&mut self, frame: &PixelBuffer, damage: &[Rect]) -> Result<(), FormaError> {
        match rows_for_damage(damage, frame.height) {
            Some((y0, y1)) => self.present_rows(frame, y0, y1),
            None => Ok(()),
        }
    }
}

/// 逐行把 RGBA 行缓冲写进窗口(`y0..y1` 行区间,便于按脏行局部贴图)。
fn blit(
    window: *mut ffi::ANativeWindow,
    rgba: &[u8],
    width: u32,
    height: u32,
    y0: u32,
    y1: u32,
) -> Result<(), FormaError> {
    let mut buffer = ffi::ANativeWindowBuffer {
        width: 0,
        height: 0,
        stride: 0,
        format: 0,
        bits: ptr::null_mut(),
        reserved: [0; 6],
    };
    // SAFETY: window 非空来自宿主;buffer 是本栈结构,lock 后 bits 指向系统缓冲。
    let status = unsafe { ffi::ANativeWindow_lock(window, &mut buffer, ptr::null_mut()) };
    if status != 0 {
        return Err(FormaError::InvalidOperation {
            reason: format!("ANativeWindow_lock 失败({status})"),
        });
    }
    let y0 = y0.min(height);
    let y1 = y1.min(height);
    let row_bytes = width as usize * 4;
    let stride_bytes = buffer.stride.max(0) as usize * 4;
    let capacity = stride_bytes
        .checked_mul(buffer.height.max(0) as usize)
        .unwrap_or(0);
    let target = buffer.bits.cast::<u8>();
    if !target.is_null() && capacity >= row_bytes {
        for y in y0..y1 {
            let source_start = y as usize * row_bytes;
            let source_end = source_start + row_bytes;
            if source_end > rgba.len() {
                break;
            }
            let destination = target.wrapping_add(y as usize * stride_bytes);
            // SAFETY: 行区间在 lock 返回的缓冲内;stride ≥ width 已由 NDK 保证。
            unsafe {
                std::ptr::copy_nonoverlapping(
                    rgba[source_start..source_end].as_ptr(),
                    destination,
                    row_bytes,
                );
            }
        }
    }
    // SAFETY: lock 成功后必须 unlockAndPost 才会呈现。
    let status = unsafe { ffi::ANativeWindow_unlockAndPost(window) };
    if status != 0 {
        return Err(FormaError::InvalidOperation {
            reason: format!("ANativeWindow_unlockAndPost 失败({status})"),
        });
    }
    Ok(())
}

/// 把一个 `AInputEvent` 翻译为 [`NativeEvent`]。
fn translate_event(event: *const ffi::AInputEvent, id: WindowId) -> Option<NativeEvent> {
    if event.is_null() {
        return None;
    }
    // SAFETY: event 非空;getType/getAxisValue 只读事件。
    unsafe {
        let event_type = ffi::AInputEvent_getType(event);
        if event_type == ffi::AINPUT_EVENT_TYPE_MOTION {
            let action = ffi::AMotionEvent_getAction(event) & ffi::AMOTION_EVENT_ACTION_MASK;
            let x = ffi::AMotionEvent_getAxisValue(event, ffi::AMOTION_EVENT_AXIS_X, 0);
            let y = ffi::AMotionEvent_getAxisValue(event, ffi::AMOTION_EVENT_AXIS_Y, 0);
            match action {
                ffi::AMOTION_EVENT_ACTION_DOWN => Some(NativeEvent::PointerPressed { id, x, y }),
                ffi::AMOTION_EVENT_ACTION_MOVE => Some(NativeEvent::PointerMoved { id, x, y }),
                ffi::AMOTION_EVENT_ACTION_UP => Some(NativeEvent::PointerReleased { id, x, y }),
                _ => None,
            }
        } else if event_type == ffi::AINPUT_EVENT_TYPE_KEY {
            let action = ffi::AKeyEvent_getAction(event);
            if action == ffi::AKEY_EVENT_ACTION_DOWN {
                let key = map_android_key(ffi::AKeyEvent_getKeyCode(event));
                Some(NativeEvent::KeyPressed {
                    id,
                    key,
                    shift: false,
                })
            } else {
                None
            }
        } else {
            None
        }
    }
}
