//! Web 画布呈现后端(`wasm32` 目标，`SPEC-V4-03-R3`)。
//!
//! 提供两类呈现目标：
//! - [`CanvasTarget`]：`CanvasRenderingContext2d` 像素提交（全帧/脏区 `ImageData`）；
//! - [`WebGpuCanvasTarget`]：延迟获取上下文并按 `WebGPU` → `WebGL2` → `Canvas2d`
//!   顺序完成真实协商与全屏纹理呈现（零 `web_sys_unstable_apis` 依赖）。
//!
//! 平台栈(`web-sys`/`js-sys`)仅在本文件且仅在 `wasm32` 目标编译。

use std::cell::RefCell;
use std::future::Future;
use std::pin::Pin;
use std::rc::Rc;
use std::task::{Context, Poll, Waker};

use forma_kernel::{FormaError, PixelBuffer, Rect};
use forma_runtime::present::{PresentFrame, PresentOutcome, PresentTarget};
use forma_runtime::{Size, WindowId};
use wasm_bindgen::closure::Closure;
use wasm_bindgen::{Clamped, JsCast, JsValue};
use web_sys::{
    CanvasRenderingContext2d, EventTarget, HtmlCanvasElement, WebGl2RenderingContext,
    WebGlContextEvent, WebGlProgram, WebGlShader, WebGlTexture, WebGlUniformLocation,
    WebGlVertexArrayObject,
};

type EventClosure = Closure<dyn FnMut(web_sys::Event)>;
type ListenerEntry = (EventTarget, &'static str, EventClosure);

/// W3C WebGPU `GPUTextureUsage.COPY_DST`。
const GPU_TEXTURE_USAGE_COPY_DST: u32 = 0x02;
/// W3C WebGPU `GPUTextureUsage.TEXTURE_BINDING`。
const GPU_TEXTURE_USAGE_TEXTURE_BINDING: u32 = 0x04;
/// W3C WebGPU `GPUShaderStage.FRAGMENT`。
const GPU_SHADER_STAGE_FRAGMENT: u32 = 0x02;

/// 与 `forma-render/src/gpu_window.rs` `PRESENT_BLIT_WGSL` 一致的顶左原点 UV 翻转着色器。
/// 输入纹理为 `CpuBackend::readback_rgba` 产出的非预乘(straight) RGBA8，片元阶段预乘以匹配
/// `alphaMode: "premultiplied"` 合成契约。
const WEBGPU_PRESENT_WGSL: &str = r#"
struct VsOut {
    @builtin(position) pos: vec4<f32>,
    @location(0) uv: vec2<f32>,
};

@vertex
fn vs_main(@builtin(vertex_index) idx: u32) -> VsOut {
    var out: VsOut;
    let x = f32((idx << 1u) & 2u) * 2.0 - 1.0;
    let y = f32(idx & 2u) * 2.0 - 1.0;
    out.pos = vec4<f32>(x, y, 0.0, 1.0);
    out.uv = vec2<f32>(x * 0.5 + 0.5, 1.0 - (y * 0.5 + 0.5));
    return out;
}

@group(0) @binding(0) var u_tex: texture_2d<f32>;
@group(0) @binding(1) var u_sampler: sampler;

@fragment
fn fs_main(in: VsOut) -> @location(0) vec4<f32> {
    let c = textureSample(u_tex, u_sampler, in.uv);
    return vec4<f32>(c.rgb * c.a, c.a);
}
"#;

/// 与 `WEBGPU_PRESENT_WGSL` 语义等价的 GLSL ES 3.00 顶点着色器（零 VBO）。
const WEBGL2_VERT_GLSL: &str = r#"#version 300 es
out vec2 v_uv;
void main() {
    float x = float((gl_VertexID << 1) & 2) * 2.0 - 1.0;
    float y = float(gl_VertexID & 2) * 2.0 - 1.0;
    gl_Position = vec4(x, y, 0.0, 1.0);
    v_uv = vec2(x * 0.5 + 0.5, 1.0 - (y * 0.5 + 0.5));
}
"#;

/// 与 `WEBGPU_PRESENT_WGSL` 语义等价的 GLSL ES 3.00 片元着色器（输出预乘 RGBA8）。
const WEBGL2_FRAG_GLSL: &str = r#"#version 300 es
precision mediump float;
in vec2 v_uv;
uniform sampler2D u_tex;
out vec4 outColor;
void main() {
    vec4 c = texture(u_tex, v_uv);
    outColor = vec4(c.rgb * c.a, c.a);
}
"#;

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

fn remove_listeners(listeners: &mut Vec<ListenerEntry>) {
    for (target, name, closure) in listeners.drain(..) {
        let _ = target.remove_event_listener_with_callback(name, closure.as_ref().unchecked_ref());
    }
}

fn attach_context_loss_listeners(
    canvas: &HtmlCanvasElement,
    context_loss: &Rc<RefCell<crate::web::ContextLossState>>,
) -> Result<Vec<ListenerEntry>, JsValue> {
    let mut listeners: Vec<ListenerEntry> = Vec::new();
    let target: &EventTarget = canvas.as_ref();
    let attach_res: Result<(), JsValue> = (|| {
        register_listener(&mut listeners, target, "webglcontextlost", {
            let state = Rc::clone(context_loss);
            move |event: web_sys::Event| {
                event.prevent_default();
                let msg = event
                    .dyn_ref::<WebGlContextEvent>()
                    .map(WebGlContextEvent::status_message);
                if let Ok(mut st) = state.try_borrow_mut() {
                    st.on_context_lost(msg);
                }
            }
        })?;
        register_listener(&mut listeners, target, "webglcontextrestored", {
            let state = Rc::clone(context_loss);
            move |_event: web_sys::Event| {
                if let Ok(mut st) = state.try_borrow_mut() {
                    st.on_context_restored();
                }
            }
        })?;
        Ok(())
    })();
    if let Err(err) = attach_res {
        remove_listeners(&mut listeners);
        return Err(err);
    }
    Ok(listeners)
}

fn find_canvas(canvas_id: &str) -> Result<HtmlCanvasElement, JsValue> {
    let window = web_sys::window().ok_or_else(|| JsValue::from_str("no window"))?;
    let document = window
        .document()
        .ok_or_else(|| JsValue::from_str("no document"))?;
    let element = document
        .get_element_by_id(canvas_id)
        .ok_or_else(|| JsValue::from_str("canvas not found"))?;
    element
        .dyn_into::<HtmlCanvasElement>()
        .map_err(|_| JsValue::from_str("element is not a canvas"))
}

fn acquire_canvas_2d(canvas: &HtmlCanvasElement) -> Result<CanvasRenderingContext2d, JsValue> {
    canvas
        .get_context("2d")
        .map_err(|_| JsValue::from_str("get_context failed"))?
        .ok_or_else(|| JsValue::from_str("no 2d context"))?
        .dyn_into::<CanvasRenderingContext2d>()
        .map_err(|_| JsValue::from_str("context is not CanvasRenderingContext2d"))
}

fn validate_frame_input(
    bound_window: Option<WindowId>,
    window: WindowId,
    canvas: &HtmlCanvasElement,
    frame: &PixelBuffer,
) -> Result<(), FormaError> {
    if let Some(bound) = bound_window
        && bound != window
    {
        return Err(FormaError::InvalidOperation {
            reason: format!("CanvasTarget 已绑定窗口 {bound:?},拒绝向不同窗口 {window:?} 提交"),
        });
    }
    if canvas.width() != frame.width || canvas.height() != frame.height {
        return Err(FormaError::CapabilityDenied {
            extension: String::from("forma-shell-web"),
            reason: format!(
                "canvas {}x{} != frame {}x{}",
                canvas.width(),
                canvas.height(),
                frame.width,
                frame.height
            ),
        });
    }
    let expected = usize::try_from(frame.width)
        .ok()
        .and_then(|w| {
            usize::try_from(frame.height)
                .ok()
                .and_then(|h| w.checked_mul(h))
        })
        .and_then(|n| n.checked_mul(4))
        .ok_or_else(|| FormaError::InvalidOperation {
            reason: String::from("帧像素尺寸溢出"),
        })?;
    if frame.rgba.len() != expected {
        return Err(FormaError::InvalidOperation {
            reason: format!("帧像素缓冲长度不匹配({} != {expected})", frame.rgba.len()),
        });
    }
    Ok(())
}

type PackedDamageRegion = (usize, usize, usize, usize, Vec<u8>);

fn pack_damage_region(
    pixels: &PixelBuffer,
    rect: Rect,
) -> Result<Option<PackedDamageRegion>, FormaError> {
    let Some((x0, y0, x1, y1)) =
        crate::common::blit::clamp_damage_rect(Some(rect), pixels.width, pixels.height)
    else {
        return Ok(None);
    };
    let width = usize::try_from(pixels.width).map_err(|_| FormaError::InvalidOperation {
        reason: String::from("帧宽度溢出"),
    })?;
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
    Ok(Some((x0, y0, x1, y1, region)))
}

fn present_canvas2d(
    ctx: &CanvasRenderingContext2d,
    pixels: &PixelBuffer,
    damage: &[Rect],
) -> Result<PresentOutcome, FormaError> {
    if damage.is_empty() {
        let image = web_sys::ImageData::new_with_u8_clamped_array_and_sh(
            Clamped(pixels.rgba.as_slice()),
            pixels.width,
            pixels.height,
        )
        .map_err(|_| FormaError::InvalidOperation {
            reason: String::from("ImageData 创建失败:rgba 长度须为 width*height*4"),
        })?;
        ctx.put_image_data(&image, 0.0, 0.0)
            .map_err(|_| FormaError::InvalidOperation {
                reason: String::from("putImageData 失败"),
            })?;
        return Ok(PresentOutcome::PresentedFull);
    }
    for rect in damage {
        let Some((x0, y0, x1, y1, region)) = pack_damage_region(pixels, *rect)? else {
            continue;
        };
        let image = web_sys::ImageData::new_with_u8_clamped_array_and_sh(
            Clamped(region.as_slice()),
            (x1 - x0) as u32,
            (y1 - y0) as u32,
        )
        .map_err(|_| FormaError::InvalidOperation {
            reason: String::from("ImageData 创建失败(脏区)"),
        })?;
        ctx.put_image_data(&image, x0 as f64, y0 as f64)
            .map_err(|_| FormaError::InvalidOperation {
                reason: String::from("putImageData(脏区)失败"),
            })?;
    }
    Ok(PresentOutcome::PresentedPartial {
        rects: u32::try_from(damage.len()).unwrap_or(u32::MAX),
    })
}

fn canvas_size_for_window(
    bound_window: Option<WindowId>,
    window: WindowId,
    canvas: &HtmlCanvasElement,
) -> Option<Size<f32>> {
    if let Some(bound) = bound_window
        && bound != window
    {
        return None;
    }
    let width = canvas.width().clamp(1, u32::from(u16::MAX)) as f32;
    let height = canvas.height().clamp(1, u32::from(u16::MAX)) as f32;
    Some(Size { width, height })
}

fn js_value_string(val: &JsValue) -> String {
    val.as_string()
        .or_else(|| {
            js_sys::Reflect::get(val, &JsValue::from_str("message"))
                .ok()
                .and_then(|m| m.as_string())
        })
        .unwrap_or_else(|| format!("{val:?}"))
}

fn js_get(target: &JsValue, key: &str) -> Result<JsValue, JsValue> {
    js_sys::Reflect::get(target, &JsValue::from_str(key))
}

fn js_set(target: &JsValue, key: &str, value: &JsValue) -> Result<(), JsValue> {
    let _ = js_sys::Reflect::set(target, &JsValue::from_str(key), value)?;
    Ok(())
}

fn js_fn(target: &JsValue, method: &str) -> Result<js_sys::Function, JsValue> {
    js_get(target, method)?
        .dyn_into::<js_sys::Function>()
        .map_err(|_| JsValue::from_str(&format!("missing JS method: {method}")))
}

fn js_call0(target: &JsValue, method: &str) -> Result<JsValue, JsValue> {
    js_fn(target, method)?.call0(target)
}

fn js_call1(target: &JsValue, method: &str, a: &JsValue) -> Result<JsValue, JsValue> {
    js_fn(target, method)?.call1(target, a)
}

fn js_call2(target: &JsValue, method: &str, a: &JsValue, b: &JsValue) -> Result<JsValue, JsValue> {
    js_fn(target, method)?.call2(target, a, b)
}

fn js_call4(
    target: &JsValue,
    method: &str,
    a: &JsValue,
    b: &JsValue,
    c: &JsValue,
    d: &JsValue,
) -> Result<JsValue, JsValue> {
    let args = js_sys::Array::new();
    args.push(a);
    args.push(b);
    args.push(c);
    args.push(d);
    js_fn(target, method)?.apply(target, &args)
}

fn js_obj(fields: &[(&str, JsValue)]) -> Result<JsValue, JsValue> {
    let obj = js_sys::Object::new();
    for (key, value) in fields {
        js_set(&obj, key, value)?;
    }
    Ok(obj.into())
}

fn gpu_err(stage: &str, err: &JsValue) -> FormaError {
    FormaError::CapabilityDenied {
        extension: String::from("platform.web"),
        reason: format!("{stage}: {}", js_value_string(err)),
    }
}

struct PromiseState {
    result: Option<Result<JsValue, JsValue>>,
    waker: Option<Waker>,
}

/// 零外部依赖 `Promise` Future（避免引入 `wasm-bindgen-futures`）。
///
/// 因为 `Promise::then2` 仅触发 resolve 或 reject 之一，未触发分支的
/// `Closure::once_into_js` 会残留约 1 个极小 JS 闭包；仅在一次性协商/`device.lost`
/// 路径使用（每张画布生命周期 ≤3 次，绝不发生在每帧热路径）。
struct JsPromiseFuture {
    state: Rc<RefCell<PromiseState>>,
}

impl JsPromiseFuture {
    fn new(promise: js_sys::Promise) -> Self {
        let state = Rc::new(RefCell::new(PromiseState {
            result: None,
            waker: None,
        }));
        let ok_state = Rc::clone(&state);
        let on_resolve = Closure::once_into_js(move |value: JsValue| {
            if let Ok(mut st) = ok_state.try_borrow_mut() {
                st.result = Some(Ok(value));
                if let Some(waker) = st.waker.take() {
                    waker.wake();
                }
            }
        });
        let err_state = Rc::clone(&state);
        let on_reject = Closure::once_into_js(move |err: JsValue| {
            if let Ok(mut st) = err_state.try_borrow_mut() {
                st.result = Some(Err(err));
                if let Some(waker) = st.waker.take() {
                    waker.wake();
                }
            }
        });
        if js_call2(&promise, "then", &on_resolve, &on_reject).is_err()
            && let Ok(mut st) = state.try_borrow_mut()
        {
            st.result = Some(Err(JsValue::from_str("Promise.then invocation failed")));
        }
        Self { state }
    }
}

impl Future for JsPromiseFuture {
    type Output = Result<JsValue, JsValue>;

    fn poll(self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<Self::Output> {
        let Ok(mut st) = self.state.try_borrow_mut() else {
            return Poll::Pending;
        };
        if let Some(result) = st.result.take() {
            Poll::Ready(result)
        } else {
            st.waker = Some(cx.waker().clone());
            Poll::Pending
        }
    }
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
        remove_listeners(&mut self.listeners);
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
        let canvas = find_canvas(canvas_id)?;
        let ctx = acquire_canvas_2d(&canvas)?;
        let context_loss = Rc::new(RefCell::new(crate::web::ContextLossState::default()));
        let listeners = attach_context_loss_listeners(&canvas, &context_loss)?;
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
        canvas_size_for_window(self.window, window, &self.canvas)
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
        validate_frame_input(self.window, window, &self.canvas, &pixels)?;
        self.window = Some(window);
        present_canvas2d(&self.ctx, &pixels, &damage)
    }
}

struct WebGpuPresenter {
    device: JsValue,
    queue: JsValue,
    context: JsValue,
    pipeline: JsValue,
    bind_group_layout: JsValue,
    sampler: JsValue,
    texture: Option<JsValue>,
    bind_group: Option<JsValue>,
    tex_size: (u32, u32),
}

impl Drop for WebGpuPresenter {
    fn drop(&mut self) {
        if let Some(tex) = self.texture.take() {
            let _ = js_call0(&tex, "destroy");
        }
        let _ = js_call0(&self.context, "unconfigure");
        let _ = js_call0(&self.device, "destroy");
    }
}

impl WebGpuPresenter {
    fn build_pipeline(
        device: &JsValue,
        format: &str,
    ) -> Result<(JsValue, JsValue, JsValue), JsValue> {
        let shader_desc = js_obj(&[("code", JsValue::from_str(WEBGPU_PRESENT_WGSL))])?;
        let shader = js_call1(device, "createShaderModule", &shader_desc)?;
        let sampler_desc = js_obj(&[
            ("magFilter", JsValue::from_str("nearest")),
            ("minFilter", JsValue::from_str("nearest")),
            ("addressModeU", JsValue::from_str("clamp-to-edge")),
            ("addressModeV", JsValue::from_str("clamp-to-edge")),
        ])?;
        let sampler = js_call1(device, "createSampler", &sampler_desc)?;

        let bgl_entry_tex = js_obj(&[
            ("binding", JsValue::from_f64(0.0)),
            (
                "visibility",
                JsValue::from_f64(f64::from(GPU_SHADER_STAGE_FRAGMENT)),
            ),
            (
                "texture",
                js_obj(&[("sampleType", JsValue::from_str("float"))])?,
            ),
        ])?;
        let bgl_entry_smp = js_obj(&[
            ("binding", JsValue::from_f64(1.0)),
            (
                "visibility",
                JsValue::from_f64(f64::from(GPU_SHADER_STAGE_FRAGMENT)),
            ),
            (
                "sampler",
                js_obj(&[("type", JsValue::from_str("filtering"))])?,
            ),
        ])?;
        let bgl_desc = js_obj(&[(
            "entries",
            js_sys::Array::of2(&bgl_entry_tex, &bgl_entry_smp).into(),
        )])?;
        let bind_group_layout = js_call1(device, "createBindGroupLayout", &bgl_desc)?;

        let pipeline_layout_desc = js_obj(&[(
            "bindGroupLayouts",
            js_sys::Array::of1(&bind_group_layout).into(),
        )])?;
        let pipeline_layout = js_call1(device, "createPipelineLayout", &pipeline_layout_desc)?;

        // Per the WebGPU spec, `fragment.targets[0]` accepts `{ format }` here;
        // `alphaMode: "premultiplied"` belongs on `ctx.configure(...)`, not `fragment.targets[0]`.
        let target0 = js_obj(&[("format", JsValue::from_str(format))])?;
        let vertex = js_obj(&[
            ("module", shader.clone()),
            ("entryPoint", JsValue::from_str("vs_main")),
        ])?;
        let fragment = js_obj(&[
            ("module", shader),
            ("entryPoint", JsValue::from_str("fs_main")),
            ("targets", js_sys::Array::of1(&target0).into()),
        ])?;
        let primitive = js_obj(&[("topology", JsValue::from_str("triangle-list"))])?;
        let pipeline_desc = js_obj(&[
            ("layout", pipeline_layout),
            ("vertex", vertex),
            ("fragment", fragment),
            ("primitive", primitive),
        ])?;
        let pipeline = js_call1(device, "createRenderPipeline", &pipeline_desc)?;
        Ok((pipeline, bind_group_layout, sampler))
    }

    fn hook_device_lost(
        device: &JsValue,
        context_loss: &Rc<RefCell<crate::web::ContextLossState>>,
    ) {
        let Ok(lost_val) = js_get(device, "lost") else {
            return;
        };
        let Ok(lost_promise) = lost_val.dyn_into::<js_sys::Promise>() else {
            return;
        };
        let state = Rc::clone(context_loss);
        let on_lost = Closure::once_into_js(move |info: JsValue| {
            let msg = js_get(&info, "message").ok().and_then(|v| v.as_string());
            if let Ok(mut st) = state.try_borrow_mut() {
                st.on_context_lost(msg);
            }
        });
        let on_err = Closure::once_into_js(move |_err: JsValue| {});
        let _ = js_call2(&lost_promise, "then", &on_lost, &on_err);
    }

    async fn negotiate(
        canvas: &HtmlCanvasElement,
        context_loss: &Rc<RefCell<crate::web::ContextLossState>>,
    ) -> Result<Option<Self>, JsValue> {
        let Some(window) = web_sys::window() else {
            return Ok(None);
        };
        let Ok(navigator) = js_get(&window, "navigator") else {
            return Ok(None);
        };
        let Ok(gpu) = js_get(&navigator, "gpu") else {
            return Ok(None);
        };
        if gpu.is_null() || gpu.is_undefined() {
            return Ok(None);
        }

        let adapter_promise =
            match js_call0(&gpu, "requestAdapter").and_then(|v| v.dyn_into::<js_sys::Promise>()) {
                Ok(p) => p,
                Err(_) => return Ok(None),
            };
        let adapter = match JsPromiseFuture::new(adapter_promise).await {
            Ok(a) if !a.is_null() && !a.is_undefined() => a,
            _ => return Ok(None),
        };

        let device_promise = match js_call0(&adapter, "requestDevice")
            .and_then(|v| v.dyn_into::<js_sys::Promise>())
        {
            Ok(p) => p,
            Err(_) => return Ok(None),
        };
        let device = match JsPromiseFuture::new(device_promise).await {
            Ok(d) if !d.is_null() && !d.is_undefined() => d,
            _ => return Ok(None),
        };

        let format = js_call0(&gpu, "getPreferredCanvasFormat")
            .ok()
            .and_then(|v| v.as_string())
            .filter(|s| !s.is_empty())
            .unwrap_or_else(|| String::from("bgra8unorm"));

        let queue = match js_get(&device, "queue") {
            Ok(q) if !q.is_null() && !q.is_undefined() => q,
            _ => {
                let _ = js_call0(&device, "destroy");
                return Ok(None);
            }
        };
        let (pipeline, bind_group_layout, sampler) = match Self::build_pipeline(&device, &format) {
            Ok(built) => built,
            Err(_) => {
                let _ = js_call0(&device, "destroy");
                return Ok(None);
            }
        };

        // Acquire `"webgpu"` context ONLY after adapter/device/pipeline succeed so `<canvas>`
        // remains unlocked for WebGL2/Canvas2d fallback when WebGPU is unavailable.
        let context: JsValue = match canvas.get_context("webgpu") {
            Ok(Some(ctx)) => ctx.into(),
            _ => {
                let _ = js_call0(&device, "destroy");
                return Ok(None);
            }
        };
        let cfg = js_obj(&[
            ("device", device.clone()),
            ("format", JsValue::from_str(&format)),
            ("alphaMode", JsValue::from_str("premultiplied")),
        ])?;
        if let Err(err) = js_call1(&context, "configure", &cfg) {
            let _ = js_call0(&device, "destroy");
            return Err(err);
        }

        Self::hook_device_lost(&device, context_loss);
        Ok(Some(Self {
            device,
            queue,
            context,
            pipeline,
            bind_group_layout,
            sampler,
            texture: None,
            bind_group: None,
            tex_size: (0, 0),
        }))
    }

    fn ensure_texture(&mut self, width: u32, height: u32) -> Result<bool, FormaError> {
        if self.tex_size == (width, height) && self.texture.is_some() && self.bind_group.is_some() {
            return Ok(false);
        }
        if let Some(old) = self.texture.take() {
            let _ = js_call0(&old, "destroy");
        }
        self.bind_group = None;
        let size = js_sys::Array::of3(
            &JsValue::from_f64(f64::from(width)),
            &JsValue::from_f64(f64::from(height)),
            &JsValue::from_f64(1.0),
        );
        let tex_desc = js_obj(&[
            ("size", size.into()),
            ("format", JsValue::from_str("rgba8unorm")),
            (
                "usage",
                JsValue::from_f64(f64::from(
                    GPU_TEXTURE_USAGE_TEXTURE_BINDING | GPU_TEXTURE_USAGE_COPY_DST,
                )),
            ),
        ])
        .map_err(|e| gpu_err("webgpu texture desc", &e))?;
        let texture = js_call1(&self.device, "createTexture", &tex_desc)
            .map_err(|e| gpu_err("webgpu createTexture", &e))?;
        let view = js_call0(&texture, "createView")
            .map_err(|e| gpu_err("webgpu texture createView", &e))?;
        let entry0 = js_obj(&[("binding", JsValue::from_f64(0.0)), ("resource", view)])
            .map_err(|e| gpu_err("webgpu bind entry 0", &e))?;
        let entry1 = js_obj(&[
            ("binding", JsValue::from_f64(1.0)),
            ("resource", self.sampler.clone()),
        ])
        .map_err(|e| gpu_err("webgpu bind entry 1", &e))?;
        let bg_desc = js_obj(&[
            ("layout", self.bind_group_layout.clone()),
            ("entries", js_sys::Array::of2(&entry0, &entry1).into()),
        ])
        .map_err(|e| gpu_err("webgpu bindGroup desc", &e))?;
        let bind_group = js_call1(&self.device, "createBindGroup", &bg_desc)
            .map_err(|e| gpu_err("webgpu createBindGroup", &e))?;
        self.texture = Some(texture);
        self.bind_group = Some(bind_group);
        self.tex_size = (width, height);
        Ok(true)
    }

    fn write_rect(
        &self,
        texture: &JsValue,
        x: u32,
        y: u32,
        width: u32,
        height: u32,
        rgba: &[u8],
    ) -> Result<(), FormaError> {
        let origin = js_obj(&[
            ("x", JsValue::from_f64(f64::from(x))),
            ("y", JsValue::from_f64(f64::from(y))),
            ("z", JsValue::from_f64(0.0)),
        ])
        .map_err(|e| gpu_err("webgpu write origin", &e))?;
        let dest = js_obj(&[("texture", texture.clone()), ("origin", origin)])
            .map_err(|e| gpu_err("webgpu write dest", &e))?;
        let data = js_sys::Uint8Array::from(rgba);
        let bytes_per_row = width
            .checked_mul(4)
            .ok_or_else(|| FormaError::InvalidOperation {
                reason: String::from("webgpu bytesPerRow 溢出"),
            })?;
        let layout = js_obj(&[
            ("offset", JsValue::from_f64(0.0)),
            ("bytesPerRow", JsValue::from_f64(f64::from(bytes_per_row))),
            ("rowsPerImage", JsValue::from_f64(f64::from(height))),
        ])
        .map_err(|e| gpu_err("webgpu write layout", &e))?;
        let extent = js_obj(&[
            ("width", JsValue::from_f64(f64::from(width))),
            ("height", JsValue::from_f64(f64::from(height))),
            ("depthOrArrayLayers", JsValue::from_f64(1.0)),
        ])
        .map_err(|e| gpu_err("webgpu write size", &e))?;
        js_call4(&self.queue, "writeTexture", &dest, &data, &layout, &extent)
            .map_err(|e| gpu_err("webgpu writeTexture", &e))?;
        Ok(())
    }

    fn present(
        &mut self,
        pixels: &PixelBuffer,
        damage: &[Rect],
    ) -> Result<PresentOutcome, FormaError> {
        let recreated = self.ensure_texture(pixels.width, pixels.height)?;
        let texture =
            self.texture
                .as_ref()
                .cloned()
                .ok_or_else(|| FormaError::CapabilityDenied {
                    extension: String::from("platform.web"),
                    reason: String::from("webgpu texture unavailable"),
                })?;
        let bind_group =
            self.bind_group
                .as_ref()
                .cloned()
                .ok_or_else(|| FormaError::CapabilityDenied {
                    extension: String::from("platform.web"),
                    reason: String::from("webgpu bindGroup unavailable"),
                })?;

        let full_upload = recreated || damage.is_empty();
        if full_upload {
            self.write_rect(&texture, 0, 0, pixels.width, pixels.height, &pixels.rgba)?;
        } else {
            for rect in damage {
                let Some((x0, y0, x1, y1, region)) = pack_damage_region(pixels, *rect)? else {
                    continue;
                };
                self.write_rect(
                    &texture,
                    x0 as u32,
                    y0 as u32,
                    (x1 - x0) as u32,
                    (y1 - y0) as u32,
                    &region,
                )?;
            }
        }

        let current_tex = js_call0(&self.context, "getCurrentTexture")
            .map_err(|e| gpu_err("webgpu getCurrentTexture", &e))?;
        let target_view = js_call0(&current_tex, "createView")
            .map_err(|e| gpu_err("webgpu current createView", &e))?;
        let clear = js_obj(&[
            ("r", JsValue::from_f64(0.0)),
            ("g", JsValue::from_f64(0.0)),
            ("b", JsValue::from_f64(0.0)),
            ("a", JsValue::from_f64(0.0)),
        ])
        .map_err(|e| gpu_err("webgpu clearValue", &e))?;
        let attachment = js_obj(&[
            ("view", target_view),
            ("clearValue", clear),
            ("loadOp", JsValue::from_str("clear")),
            ("storeOp", JsValue::from_str("store")),
        ])
        .map_err(|e| gpu_err("webgpu colorAttachment", &e))?;
        let pass_desc = js_obj(&[("colorAttachments", js_sys::Array::of1(&attachment).into())])
            .map_err(|e| gpu_err("webgpu pass desc", &e))?;
        let encoder = js_call0(&self.device, "createCommandEncoder")
            .map_err(|e| gpu_err("webgpu createCommandEncoder", &e))?;
        let pass = js_call1(&encoder, "beginRenderPass", &pass_desc)
            .map_err(|e| gpu_err("webgpu beginRenderPass", &e))?;
        js_call1(&pass, "setPipeline", &self.pipeline)
            .map_err(|e| gpu_err("webgpu setPipeline", &e))?;
        js_call2(&pass, "setBindGroup", &JsValue::from_f64(0.0), &bind_group)
            .map_err(|e| gpu_err("webgpu setBindGroup", &e))?;
        js_call1(&pass, "draw", &JsValue::from_f64(3.0)).map_err(|e| gpu_err("webgpu draw", &e))?;
        js_call0(&pass, "end").map_err(|e| gpu_err("webgpu pass end", &e))?;
        let cmd = js_call0(&encoder, "finish").map_err(|e| gpu_err("webgpu encoder finish", &e))?;
        js_call1(&self.queue, "submit", &js_sys::Array::of1(&cmd).into())
            .map_err(|e| gpu_err("webgpu queue submit", &e))?;

        if full_upload {
            Ok(PresentOutcome::PresentedFull)
        } else {
            Ok(PresentOutcome::PresentedPartial {
                rects: u32::try_from(damage.len()).unwrap_or(u32::MAX),
            })
        }
    }
}

struct WebGl2Presenter {
    gl: WebGl2RenderingContext,
    program: Option<WebGlProgram>,
    vao: Option<WebGlVertexArrayObject>,
    texture: Option<WebGlTexture>,
    u_tex: Option<WebGlUniformLocation>,
    tex_size: (u32, u32),
    built_for_restore_count: u32,
}

impl Drop for WebGl2Presenter {
    fn drop(&mut self) {
        self.release_resources();
    }
}

impl WebGl2Presenter {
    fn compile_shader(
        gl: &WebGl2RenderingContext,
        shader_type: u32,
        source: &str,
    ) -> Result<WebGlShader, JsValue> {
        let shader = gl
            .create_shader(shader_type)
            .ok_or_else(|| JsValue::from_str("webgl2 create_shader failed"))?;
        gl.shader_source(&shader, source);
        gl.compile_shader(&shader);
        let ok = gl
            .get_shader_parameter(&shader, WebGl2RenderingContext::COMPILE_STATUS)
            .as_bool()
            .unwrap_or(false);
        if !ok {
            let log = gl.get_shader_info_log(&shader).unwrap_or_default();
            gl.delete_shader(Some(&shader));
            return Err(JsValue::from_str(&format!(
                "webgl2 shader compile failed: {log}"
            )));
        }
        Ok(shader)
    }

    fn release_resources(&mut self) {
        if let Some(tex) = self.texture.take() {
            self.gl.delete_texture(Some(&tex));
        }
        if let Some(vao) = self.vao.take() {
            self.gl.delete_vertex_array(Some(&vao));
        }
        if let Some(program) = self.program.take() {
            self.gl.delete_program(Some(&program));
        }
        self.u_tex = None;
        self.tex_size = (0, 0);
    }

    fn rebuild_pipeline(&mut self, restored_count: u32) -> Result<(), JsValue> {
        self.release_resources();
        let vs = Self::compile_shader(
            &self.gl,
            WebGl2RenderingContext::VERTEX_SHADER,
            WEBGL2_VERT_GLSL,
        )?;
        let fs = match Self::compile_shader(
            &self.gl,
            WebGl2RenderingContext::FRAGMENT_SHADER,
            WEBGL2_FRAG_GLSL,
        ) {
            Ok(s) => s,
            Err(err) => {
                self.gl.delete_shader(Some(&vs));
                return Err(err);
            }
        };
        let Some(program) = self.gl.create_program() else {
            self.gl.delete_shader(Some(&vs));
            self.gl.delete_shader(Some(&fs));
            return Err(JsValue::from_str("webgl2 create_program failed"));
        };
        self.gl.attach_shader(&program, &vs);
        self.gl.attach_shader(&program, &fs);
        self.gl.link_program(&program);
        self.gl.delete_shader(Some(&vs));
        self.gl.delete_shader(Some(&fs));

        let linked = self
            .gl
            .get_program_parameter(&program, WebGl2RenderingContext::LINK_STATUS)
            .as_bool()
            .unwrap_or(false);
        if !linked {
            let log = self.gl.get_program_info_log(&program).unwrap_or_default();
            self.gl.delete_program(Some(&program));
            return Err(JsValue::from_str(&format!(
                "webgl2 program link failed: {log}"
            )));
        }

        let Some(vao) = self.gl.create_vertex_array() else {
            self.gl.delete_program(Some(&program));
            return Err(JsValue::from_str("webgl2 create_vertex_array failed"));
        };
        let Some(texture) = self.gl.create_texture() else {
            self.gl.delete_vertex_array(Some(&vao));
            self.gl.delete_program(Some(&program));
            return Err(JsValue::from_str("webgl2 create_texture failed"));
        };
        let u_tex = self.gl.get_uniform_location(&program, "u_tex");

        self.gl
            .bind_texture(WebGl2RenderingContext::TEXTURE_2D, Some(&texture));
        self.gl.tex_parameteri(
            WebGl2RenderingContext::TEXTURE_2D,
            WebGl2RenderingContext::TEXTURE_MIN_FILTER,
            WebGl2RenderingContext::NEAREST as i32,
        );
        self.gl.tex_parameteri(
            WebGl2RenderingContext::TEXTURE_2D,
            WebGl2RenderingContext::TEXTURE_MAG_FILTER,
            WebGl2RenderingContext::NEAREST as i32,
        );
        self.gl.tex_parameteri(
            WebGl2RenderingContext::TEXTURE_2D,
            WebGl2RenderingContext::TEXTURE_WRAP_S,
            WebGl2RenderingContext::CLAMP_TO_EDGE as i32,
        );
        self.gl.tex_parameteri(
            WebGl2RenderingContext::TEXTURE_2D,
            WebGl2RenderingContext::TEXTURE_WRAP_T,
            WebGl2RenderingContext::CLAMP_TO_EDGE as i32,
        );
        self.gl
            .pixel_storei(WebGl2RenderingContext::UNPACK_FLIP_Y_WEBGL, 0);
        self.gl
            .pixel_storei(WebGl2RenderingContext::UNPACK_ALIGNMENT, 1);

        self.program = Some(program);
        self.vao = Some(vao);
        self.texture = Some(texture);
        self.u_tex = u_tex;
        self.tex_size = (0, 0);
        self.built_for_restore_count = restored_count;
        Ok(())
    }

    fn try_attach(
        canvas: &HtmlCanvasElement,
        restored_count: u32,
    ) -> Result<Option<Self>, JsValue> {
        let gl = match canvas.get_context("webgl2") {
            Ok(Some(ctx)) => match ctx.dyn_into::<WebGl2RenderingContext>() {
                Ok(gl) => gl,
                Err(_) => return Ok(None),
            },
            _ => return Ok(None),
        };
        let mut presenter = Self {
            gl,
            program: None,
            vao: None,
            texture: None,
            u_tex: None,
            tex_size: (0, 0),
            built_for_restore_count: restored_count,
        };
        // Canvas is now locked to `"webgl2"`; surface any pipeline init failure honestly.
        presenter.rebuild_pipeline(restored_count)?;
        Ok(Some(presenter))
    }

    fn present(
        &mut self,
        pixels: &PixelBuffer,
        damage: &[Rect],
        restored_count: u32,
    ) -> Result<PresentOutcome, FormaError> {
        if self.built_for_restore_count != restored_count || self.program.is_none() {
            self.rebuild_pipeline(restored_count)
                .map_err(|e| gpu_err("webgl2 restore rebuild", &e))?;
        }
        let program = self
            .program
            .as_ref()
            .ok_or_else(|| FormaError::CapabilityDenied {
                extension: String::from("platform.web"),
                reason: String::from("webgl2 program unavailable"),
            })?;
        let vao = self
            .vao
            .as_ref()
            .ok_or_else(|| FormaError::CapabilityDenied {
                extension: String::from("platform.web"),
                reason: String::from("webgl2 vao unavailable"),
            })?;
        let texture = self
            .texture
            .as_ref()
            .ok_or_else(|| FormaError::CapabilityDenied {
                extension: String::from("platform.web"),
                reason: String::from("webgl2 texture unavailable"),
            })?;

        self.gl.use_program(Some(program));
        self.gl.active_texture(WebGl2RenderingContext::TEXTURE0);
        self.gl
            .bind_texture(WebGl2RenderingContext::TEXTURE_2D, Some(texture));
        if let Some(loc) = self.u_tex.as_ref() {
            self.gl.uniform1i(Some(loc), 0);
        }
        self.gl
            .pixel_storei(WebGl2RenderingContext::UNPACK_FLIP_Y_WEBGL, 0);
        self.gl
            .pixel_storei(WebGl2RenderingContext::UNPACK_ALIGNMENT, 1);

        let full_upload = self.tex_size != (pixels.width, pixels.height) || damage.is_empty();
        if full_upload {
            self.gl
                .tex_image_2d_with_i32_and_i32_and_i32_and_format_and_type_and_opt_u8_array(
                    WebGl2RenderingContext::TEXTURE_2D,
                    0,
                    WebGl2RenderingContext::RGBA8 as i32,
                    pixels.width as i32,
                    pixels.height as i32,
                    0,
                    WebGl2RenderingContext::RGBA,
                    WebGl2RenderingContext::UNSIGNED_BYTE,
                    Some(&pixels.rgba),
                )
                .map_err(|e| gpu_err("webgl2 texImage2D", &e))?;
            self.tex_size = (pixels.width, pixels.height);
        } else {
            for rect in damage {
                let Some((x0, y0, x1, y1, region)) = pack_damage_region(pixels, *rect)? else {
                    continue;
                };
                self.gl
                    .tex_sub_image_2d_with_i32_and_i32_and_u32_and_type_and_opt_u8_array(
                        WebGl2RenderingContext::TEXTURE_2D,
                        0,
                        x0 as i32,
                        y0 as i32,
                        (x1 - x0) as i32,
                        (y1 - y0) as i32,
                        WebGl2RenderingContext::RGBA,
                        WebGl2RenderingContext::UNSIGNED_BYTE,
                        Some(&region),
                    )
                    .map_err(|e| gpu_err("webgl2 texSubImage2D", &e))?;
            }
        }

        self.gl
            .viewport(0, 0, pixels.width as i32, pixels.height as i32);
        self.gl.bind_vertex_array(Some(vao));
        self.gl.draw_arrays(WebGl2RenderingContext::TRIANGLES, 0, 3);

        if full_upload {
            Ok(PresentOutcome::PresentedFull)
        } else {
            Ok(PresentOutcome::PresentedPartial {
                rects: u32::try_from(damage.len()).unwrap_or(u32::MAX),
            })
        }
    }
}

enum WebCanvasBackendImpl {
    /// Context not yet requested on `<canvas>` so `negotiate_backend` can probe WebGPU/WebGL2.
    Uninitialized,
    WebGpu(WebGpuPresenter),
    WebGl2(WebGl2Presenter),
    Canvas2d(CanvasRenderingContext2d),
}

/// 同步探测浏览器是否存在 `navigator.gpu`（绝不触发未捕获 Promise 拒绝）。
#[must_use]
pub fn probe_webgpu_available() -> bool {
    let Some(window) = web_sys::window() else {
        return false;
    };
    let Ok(navigator) = js_get(&window, "navigator") else {
        return false;
    };
    if navigator.is_null() || navigator.is_undefined() {
        return false;
    }
    let Ok(gpu) = js_get(&navigator, "gpu") else {
        return false;
    };
    !gpu.is_null() && !gpu.is_undefined()
}

/// 延迟获取上下文的 Web 呈现目标：通过 [`Self::negotiate_backend`] 异步协商
/// `WebGPU` → `WebGL2` → `Canvas2d`（`SPEC-V4-03-R3`）。
pub struct WebGpuCanvasTarget {
    canvas: HtmlCanvasElement,
    window: Option<WindowId>,
    context_loss: Rc<RefCell<crate::web::ContextLossState>>,
    listeners: Vec<ListenerEntry>,
    webgpu_detected: bool,
    active_backend: crate::web::WebCanvasBackend,
    backend_impl: WebCanvasBackendImpl,
}

impl Drop for WebGpuCanvasTarget {
    fn drop(&mut self) {
        // Destroy GPU resources before detaching context-loss listeners.
        self.backend_impl = WebCanvasBackendImpl::Uninitialized;
        remove_listeners(&mut self.listeners);
    }
}

impl WebGpuCanvasTarget {
    /// 绑定画布并挂载上下文丢失监听；**不**提前锁定 `"2d"` 上下文，以便后续调用
    /// [`Self::negotiate_backend`] 完成 `WebGPU` → `WebGL2` → `Canvas2d` 协商。
    ///
    /// # Errors
    /// 无 `window`/`document`、找不到元素、元素不是画布或监听器注册失败时返回 `JsValue` 错误。
    pub fn attach(canvas_id: &str) -> Result<Self, JsValue> {
        let canvas = find_canvas(canvas_id)?;
        let context_loss = Rc::new(RefCell::new(crate::web::ContextLossState::default()));
        let listeners = attach_context_loss_listeners(&canvas, &context_loss)?;
        Ok(Self {
            canvas,
            window: None,
            context_loss,
            listeners,
            webgpu_detected: probe_webgpu_available(),
            active_backend: crate::web::WebCanvasBackend::Canvas2d,
            backend_impl: WebCanvasBackendImpl::Uninitialized,
        })
    }

    /// 异步执行真实后端协商（幂等）：优先 `WebGPU`，其次 `WebGL2`，最后回退 `Canvas2d`。
    ///
    /// 若 `get_context("webgpu")` 或 `get_context("webgl2")` 在画布锁定前失败则平滑降级；
    /// 若画布已锁定到 `"webgpu"`/`"webgl2"` 后初始化失败，则如实保留对应后端标签并置
    /// `is_context_lost() == true`，绝不伪报 `Canvas2d`。
    pub async fn negotiate_backend(&mut self) -> crate::web::WebCanvasBackend {
        if !matches!(self.backend_impl, WebCanvasBackendImpl::Uninitialized)
            || self.is_context_lost()
        {
            return self.active_backend;
        }

        match WebGpuPresenter::negotiate(&self.canvas, &self.context_loss).await {
            Ok(Some(presenter)) => {
                self.active_backend = crate::web::WebCanvasBackend::WebGpu;
                self.backend_impl = WebCanvasBackendImpl::WebGpu(presenter);
                return self.active_backend;
            }
            Ok(None) => {}
            Err(err) => {
                self.active_backend = crate::web::WebCanvasBackend::WebGpu;
                if let Ok(mut st) = self.context_loss.try_borrow_mut() {
                    st.on_context_lost(Some(format!(
                        "webgpu configure failed: {}",
                        js_value_string(&err)
                    )));
                }
                return self.active_backend;
            }
        }

        let restored_count = self.context_restored_count();
        match WebGl2Presenter::try_attach(&self.canvas, restored_count) {
            Ok(Some(presenter)) => {
                self.active_backend = crate::web::WebCanvasBackend::WebGl2;
                self.backend_impl = WebCanvasBackendImpl::WebGl2(presenter);
                return self.active_backend;
            }
            Ok(None) => {}
            Err(err) => {
                self.active_backend = crate::web::WebCanvasBackend::WebGl2;
                if let Ok(mut st) = self.context_loss.try_borrow_mut() {
                    st.on_context_lost(Some(format!(
                        "webgl2 init failed: {}",
                        js_value_string(&err)
                    )));
                }
                return self.active_backend;
            }
        }

        self.active_backend = crate::web::WebCanvasBackend::Canvas2d;
        match acquire_canvas_2d(&self.canvas) {
            Ok(ctx) => self.backend_impl = WebCanvasBackendImpl::Canvas2d(ctx),
            Err(err) => {
                if let Ok(mut st) = self.context_loss.try_borrow_mut() {
                    st.on_context_lost(Some(format!(
                        "canvas2d init failed: {}",
                        js_value_string(&err)
                    )));
                }
            }
        }
        self.active_backend
    }

    /// 浏览器是否同步探测到了 `navigator.gpu`。
    #[must_use]
    pub const fn webgpu_detected(&self) -> bool {
        self.webgpu_detected
    }

    /// 当前协商激活的渲染后端类别。
    #[must_use]
    pub const fn active_backend(&self) -> crate::web::WebCanvasBackend {
        self.active_backend
    }

    /// 设置后备画布像素尺寸。
    pub fn set_backing_size(&self, width: u32, height: u32) {
        self.canvas.set_width(width.max(1));
        self.canvas.set_height(height.max(1));
    }

    /// 获取底层 `<canvas>` 引用。
    #[must_use]
    pub fn canvas(&self) -> &HtmlCanvasElement {
        &self.canvas
    }

    /// 当前画布是否处于上下文丢失状态。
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

    /// 最近一次上下文丢失事件上报的状态消息（普通 `Event` 为空串）。
    #[must_use]
    pub fn last_context_loss_message(&self) -> String {
        self.context_loss.borrow().last_message()
    }
}

impl PresentTarget for WebGpuCanvasTarget {
    fn size(&self, window: WindowId) -> Option<Size<f32>> {
        canvas_size_for_window(self.window, window, &self.canvas)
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
                    reason: "WebGpuCanvasTarget does not support SceneDirect".to_owned(),
                });
            }
        };
        validate_frame_input(self.window, window, &self.canvas, &pixels)?;
        self.window = Some(window);

        if matches!(self.backend_impl, WebCanvasBackendImpl::Uninitialized) {
            let ctx =
                acquire_canvas_2d(&self.canvas).map_err(|e| gpu_err("canvas2d lazy init", &e))?;
            self.active_backend = crate::web::WebCanvasBackend::Canvas2d;
            self.backend_impl = WebCanvasBackendImpl::Canvas2d(ctx);
        }

        let restored_count = self.context_restored_count();
        match &mut self.backend_impl {
            WebCanvasBackendImpl::WebGpu(presenter) => presenter.present(&pixels, &damage),
            WebCanvasBackendImpl::WebGl2(presenter) => {
                presenter.present(&pixels, &damage, restored_count)
            }
            WebCanvasBackendImpl::Canvas2d(ctx) => present_canvas2d(ctx, &pixels, &damage),
            WebCanvasBackendImpl::Uninitialized => Err(FormaError::CapabilityDenied {
                extension: String::from("platform.web"),
                reason: String::from("canvas backend uninitialized"),
            }),
        }
    }
}
