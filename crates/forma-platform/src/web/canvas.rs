//! Canvas2D 呈现后端(`wasm32` 目标)。
//!
//! 把 [`PixelBuffer`] 以 `ImageData` 提交到页面 `<canvas>` 的 2D 上下文。
//! 平台栈(web-sys)只在本文件、且仅在 wasm32 目标编译;宿主构建不引入。

use std::cell::RefCell;
use std::rc::Rc;

use forma_kernel::{FormaError, PixelBuffer};
use forma_runtime::present::{PresentFrame, PresentOutcome, PresentTarget};
use forma_runtime::{Size, WindowId};
use wasm_bindgen::closure::Closure;
use wasm_bindgen::{Clamped, JsCast, JsValue};
use web_sys::{CanvasRenderingContext2d, EventTarget, HtmlCanvasElement, WebGlContextEvent};

type EventClosure = Closure<dyn FnMut(web_sys::Event)>;
type ListenerEntry = (EventTarget, &'static str, EventClosure);

fn register_listener(
    listeners: &mut Vec<ListenerEntry>,
    target: &EventTarget,
    name: &'static str,
    mut handler: impl FnMut(web_sys::Event) + 'static,
) -> Result<(), JsValue> {
    let callback: EventClosure = Closure::wrap(Box::new(move |event: web_sys::Event| {
        handler(event);
    }));
    target.add_event_listener_with_callback(name, callback.as_ref().unchecked_ref())?;
    listeners.push((target.clone(), name, callback));
    Ok(())
}

/// Web Canvas2D 呈现目标。
///
/// 用法:`CanvasTarget::attach("view")?` 绑定页面中 `id="view"` 的画布,
/// 由宿主按 `backing_size` 设置后备尺寸,再经 `UnifiedHostLoop` 的 `PresentTarget`
/// 通路接入浏览器 `requestAnimationFrame` 循环。
pub struct CanvasTarget {
    canvas: HtmlCanvasElement,
    ctx: CanvasRenderingContext2d,
    window: Option<WindowId>,
    context_loss: Rc<RefCell<crate::web::ContextLossState>>,
    listeners: Vec<ListenerEntry>,
}

impl Drop for CanvasTarget {
    fn drop(&mut self) {
        for (target, name, closure) in self.listeners.drain(..) {
            let _ =
                target.remove_event_listener_with_callback(name, closure.as_ref().unchecked_ref());
        }
    }
}

impl CanvasTarget {
    /// 绑定页面中的画布元素(`id` 必须在文档中且为 `<canvas>`)。
    ///
    /// 同时挂载 `webglcontextlost`（调用 `prevent_default()`）与 `webglcontextrestored`
    /// 监听器（标准 Canvas2D `contextlost`/`contextrestored` 为独立事件，不在本钩子范围内）。
    ///
    /// # Errors
    /// 无 `window`/`document`、找不到元素、元素不是画布、拿不到 2D 上下文或监听器注册失败时返回 `JsValue` 错误。
    pub fn attach(canvas_id: &str) -> Result<Self, JsValue> {
        let window = web_sys::window().ok_or_else(|| JsValue::from_str("no window"))?;
        let document = window
            .document()
            .ok_or_else(|| JsValue::from_str("no document"))?;
        let element = document
            .get_element_by_id(canvas_id)
            .ok_or_else(|| JsValue::from_str("canvas not found"))?;
        let canvas = element
            .dyn_into::<HtmlCanvasElement>()
            .map_err(|_| JsValue::from_str("element is not a canvas"))?;
        let ctx = canvas
            .get_context("2d")
            .map_err(|_| JsValue::from_str("get_context failed"))?
            .ok_or_else(|| JsValue::from_str("no 2d context"))?
            .dyn_into::<CanvasRenderingContext2d>()
            .map_err(|_| JsValue::from_str("context is not CanvasRenderingContext2d"))?;
        let context_loss = Rc::new(RefCell::new(crate::web::ContextLossState::default()));
        let mut listeners: Vec<ListenerEntry> = Vec::new();
        let target: &EventTarget = canvas.as_ref();
        let attach_res: Result<(), JsValue> = (|| {
            register_listener(&mut listeners, target, "webglcontextlost", {
                let state = Rc::clone(&context_loss);
                move |event: web_sys::Event| {
                    event.prevent_default();
                    let msg = event
                        .dyn_ref::<WebGlContextEvent>()
                        .map(WebGlContextEvent::status_message);
                    state.borrow_mut().on_context_lost(msg);
                }
            })?;
            register_listener(&mut listeners, target, "webglcontextrestored", {
                let state = Rc::clone(&context_loss);
                move |_event: web_sys::Event| {
                    state.borrow_mut().on_context_restored();
                }
            })?;
            Ok(())
        })();
        if let Err(err) = attach_res {
            for (target, name, closure) in listeners.drain(..) {
                let _ = target
                    .remove_event_listener_with_callback(name, closure.as_ref().unchecked_ref());
            }
            return Err(err);
        }
        Ok(Self {
            canvas,
            ctx,
            window: None,
            context_loss,
            listeners,
        })
    }

    /// 当前画布是否处于 `webglcontextlost` 丢失状态。
    #[must_use]
    pub fn is_context_lost(&self) -> bool {
        self.context_loss.borrow().is_lost()
    }

    /// 累计收到的 `webglcontextrestored` 恢复次数。
    #[must_use]
    pub fn context_restored_count(&self) -> u32 {
        self.context_loss.borrow().restored_count()
    }

    /// 读取并清除待处理的上下文恢复标记。
    #[must_use]
    pub fn take_context_restored(&self) -> bool {
        self.context_loss.borrow_mut().take_restored()
    }

    /// 最近一次 `webglcontextlost` 事件上报的状态消息（普通 `Event` 为空串）。
    #[must_use]
    pub fn last_context_loss_message(&self) -> String {
        self.context_loss.borrow().last_message()
    }

    /// 绑定画布所属窗口;此后不同 `WindowId` 的提交将被显式拒绝。
    #[must_use]
    pub fn with_window(mut self, window: WindowId) -> Self {
        self.window = Some(window);
        self
    }

    fn validate_window_and_size(
        &self,
        window: WindowId,
        frame: &PixelBuffer,
    ) -> Result<(), FormaError> {
        if let Some(bound) = self.window
            && bound != window
        {
            return Err(FormaError::InvalidOperation {
                reason: format!("CanvasTarget 已绑定窗口 {bound:?},拒绝向不同窗口 {window:?} 提交"),
            });
        }
        if self.canvas.width() != frame.width || self.canvas.height() != frame.height {
            return Err(FormaError::CapabilityDenied {
                extension: String::from("forma-shell-web"),
                reason: format!(
                    "canvas {}x{} != frame {}x{}",
                    self.canvas.width(),
                    self.canvas.height(),
                    frame.width,
                    frame.height
                ),
            });
        }
        Ok(())
    }

    /// 设置画布后备尺寸(设备像素;至少 1)。
    pub fn set_backing_size(&self, width: u32, height: u32) {
        self.canvas.set_width(width.max(1));
        self.canvas.set_height(height.max(1));
    }

    /// 底层画布元素(宿主可自行挂事件监听)。
    pub fn canvas(&self) -> &HtmlCanvasElement {
        &self.canvas
    }
}

impl PresentTarget for CanvasTarget {
    fn size(&self, window: WindowId) -> Option<Size<f32>> {
        if let Some(bound) = self.window
            && bound != window
        {
            return None;
        }
        let width = self.canvas.width().clamp(1, u32::from(u16::MAX)) as f32;
        let height = self.canvas.height().clamp(1, u32::from(u16::MAX)) as f32;
        Some(Size { width, height })
    }

    fn present_frame(
        &mut self,
        window: WindowId,
        frame: PresentFrame,
    ) -> Result<PresentOutcome, FormaError> {
        if self.is_context_lost() {
            return Err(FormaError::CapabilityDenied {
                extension: "platform.web".to_owned(),
                reason: "canvas graphics context lost".to_owned(),
            });
        }
        let (pixels, damage) = match frame {
            PresentFrame::CpuPixels { pixels, damage } => (pixels, damage),
            PresentFrame::SceneDirect { .. } => {
                return Err(FormaError::CapabilityDenied {
                    extension: "platform.web".to_owned(),
                    reason: "CanvasTarget does not support SceneDirect".to_owned(),
                });
            }
        };
        self.validate_window_and_size(window, &pixels)?;
        let expected = usize::try_from(pixels.width)
            .ok()
            .and_then(|w| {
                usize::try_from(pixels.height)
                    .ok()
                    .and_then(|h| w.checked_mul(h))
            })
            .and_then(|n| n.checked_mul(4))
            .ok_or_else(|| FormaError::InvalidOperation {
                reason: String::from("帧像素尺寸溢出"),
            })?;
        if pixels.rgba.len() != expected {
            return Err(FormaError::InvalidOperation {
                reason: format!("帧像素缓冲长度不匹配({} != {expected})", pixels.rgba.len()),
            });
        }
        self.window = Some(window);
        if damage.is_empty() {
            let image = web_sys::ImageData::new_with_u8_clamped_array_and_sh(
                Clamped(pixels.rgba.as_slice()),
                pixels.width,
                pixels.height,
            )
            .map_err(|_| FormaError::InvalidOperation {
                reason: String::from("ImageData 创建失败:rgba 长度须为 width*height*4"),
            })?;
            self.ctx.put_image_data(&image, 0.0, 0.0).map_err(|_| {
                FormaError::InvalidOperation {
                    reason: String::from("putImageData 失败"),
                }
            })?;
            return Ok(PresentOutcome::PresentedFull);
        }
        let width = usize::try_from(pixels.width).unwrap_or(0);
        for rect in &damage {
            let Some((x0, y0, x1, y1)) =
                crate::common::blit::clamp_damage_rect(Some(*rect), pixels.width, pixels.height)
            else {
                continue;
            };
            let rw = x1 - x0;
            let rh = y1 - y0;
            let region_bytes = rw
                .checked_mul(rh)
                .and_then(|n| n.checked_mul(4))
                .ok_or_else(|| FormaError::InvalidOperation {
                    reason: String::from("脏区像素尺寸溢出"),
                })?;
            let mut region = Vec::with_capacity(region_bytes);
            for y in y0..y1 {
                let row = y
                    .checked_mul(width)
                    .ok_or_else(|| FormaError::InvalidOperation {
                        reason: String::from("脏区行偏移溢出"),
                    })?;
                let start = row
                    .checked_add(x0)
                    .and_then(|p| p.checked_mul(4))
                    .ok_or_else(|| FormaError::InvalidOperation {
                        reason: String::from("脏区起始偏移溢出"),
                    })?;
                let end = row
                    .checked_add(x1)
                    .and_then(|p| p.checked_mul(4))
                    .ok_or_else(|| FormaError::InvalidOperation {
                        reason: String::from("脏区结束偏移溢出"),
                    })?;
                region.extend_from_slice(&pixels.rgba[start..end]);
            }
            let image = web_sys::ImageData::new_with_u8_clamped_array_and_sh(
                Clamped(region.as_slice()),
                rw as u32,
                rh as u32,
            )
            .map_err(|_| FormaError::InvalidOperation {
                reason: String::from("ImageData 创建失败(脏区)"),
            })?;
            self.ctx
                .put_image_data(&image, x0 as f64, y0 as f64)
                .map_err(|_| FormaError::InvalidOperation {
                    reason: String::from("putImageData(脏区)失败"),
                })?;
        }
        Ok(PresentOutcome::PresentedPartial {
            rects: u32::try_from(damage.len()).unwrap_or(u32::MAX),
        })
    }
}

/// 同步探测浏览器是否存在 `navigator.gpu`（绝不触发未捕获 Promise 拒绝）。
#[must_use]
pub fn probe_webgpu_available() -> bool {
    let Some(window) = web_sys::window() else {
        return false;
    };
    let Ok(navigator) = js_sys::Reflect::get(&window, &JsValue::from_str("navigator")) else {
        return false;
    };
    if navigator.is_null() || navigator.is_undefined() {
        return false;
    }
    let Ok(gpu) = js_sys::Reflect::get(&navigator, &JsValue::from_str("gpu")) else {
        return false;
    };
    !gpu.is_null() && !gpu.is_undefined()
}

/// WebGPU 探测包装目标：探测 `navigator.gpu` 并暴露 [`Self::webgpu_detected`]；
/// 在原生 `wgpu` WebGPU 呈现管线接入前（`pending-hardware`），[`Self::active_backend`] 如实报告
/// [`WebRenderBackendKind::Canvas2d`] 并无感回退至 [`CanvasTarget`] 2D。
pub struct WebGpuCanvasTarget {
    webgpu_detected: bool,
    active_backend: crate::web::WebRenderBackendKind,
    fallback: CanvasTarget,
}

impl WebGpuCanvasTarget {
    /// 绑定画布并探测 WebGPU 可用性；当前始终回退 Canvas2D 以保证零白屏与零未捕获 Promise 异常。
    ///
    /// # Errors
    /// Canvas2D 回退上下文亦无法创建时返回 `JsValue` 错误。
    pub fn attach(canvas_id: &str) -> Result<Self, JsValue> {
        let webgpu_detected = probe_webgpu_available();
        let fallback = CanvasTarget::attach(canvas_id)?;
        Ok(Self {
            webgpu_detected,
            // Honest status until real wgpu WebGPU surface/pipeline rendering is wired (pending-hardware).
            active_backend: crate::web::WebRenderBackendKind::Canvas2d,
            fallback,
        })
    }

    /// 浏览器是否同步探测到了 `navigator.gpu`。
    #[must_use]
    pub const fn webgpu_detected(&self) -> bool {
        self.webgpu_detected
    }

    /// 当前实际用于呈现的渲染后端类别（目前恒为 `Canvas2d`）。
    #[must_use]
    pub const fn active_backend(&self) -> crate::web::WebRenderBackendKind {
        self.active_backend
    }

    /// 设置后备画布像素尺寸。
    pub fn set_backing_size(&self, width: u32, height: u32) {
        self.fallback.set_backing_size(width, height);
    }

    /// 获取底层 `<canvas>` 引用。
    #[must_use]
    pub fn canvas(&self) -> &HtmlCanvasElement {
        self.fallback.canvas()
    }

    /// 当前画布是否处于 `webglcontextlost` 丢失状态。
    #[must_use]
    pub fn is_context_lost(&self) -> bool {
        self.fallback.is_context_lost()
    }

    /// 累计收到的 `webglcontextrestored` 恢复次数。
    #[must_use]
    pub fn context_restored_count(&self) -> u32 {
        self.fallback.context_restored_count()
    }

    /// 读取并清除待处理的上下文恢复标记。
    #[must_use]
    pub fn take_context_restored(&self) -> bool {
        self.fallback.take_context_restored()
    }

    /// 最近一次 `webglcontextlost` 事件上报的状态消息（普通 `Event` 为空串）。
    #[must_use]
    pub fn last_context_loss_message(&self) -> String {
        self.fallback.last_context_loss_message()
    }
}

impl PresentTarget for WebGpuCanvasTarget {
    fn size(&self, window: WindowId) -> Option<Size<f32>> {
        self.fallback.size(window)
    }

    fn present_frame(
        &mut self,
        window: WindowId,
        frame: PresentFrame,
    ) -> Result<PresentOutcome, FormaError> {
        // 无原生 wgpu WebGPU 管线时统一无感退回 Canvas2D，确保零白屏与零未捕获 Promise 异常。
        self.fallback.present_frame(window, frame)
    }
}
