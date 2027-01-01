//! Web 画布呈现后端(`wasm32` 目标，`SPEC-V4-03-R3` / `SPEC-V5-06-R1`)。
//!
//! - [`CanvasTarget`]：`CanvasRenderingContext2d` 像素提交（拒绝 `SceneDirect`）；
//! - [`WebGpuCanvasTarget`]：`WebGPU` → `WebGL2` → `Canvas2d` 真实协商，在 GPU 后端以统一
//!   uber-shader、`GlyphCellRasterizer` 字形图集与两遍模板填充直接呈现 `PresentFrame::SceneDirect`。

use std::cell::{Cell, RefCell};
use std::collections::BTreeMap;
use std::future::Future;
use std::pin::Pin;
use std::rc::Rc;
use std::sync::Arc;
use std::task::{Context, Poll, Waker};

use forma_kernel::{FormaError, GlyphRunData, PixelBuffer, PositionedGlyph, Rect};
use forma_runtime::present::{PresentFrame, PresentOutcome, PresentTarget};
use forma_runtime::{Size, WindowId};
use wasm_bindgen::closure::Closure;
use wasm_bindgen::{Clamped, JsCast, JsValue};
use web_sys::{
    CanvasRenderingContext2d, EventTarget, HtmlCanvasElement, WebGl2RenderingContext, WebGlBuffer,
    WebGlContextEvent, WebGlProgram, WebGlShader, WebGlTexture, WebGlUniformLocation,
    WebGlVertexArrayObject,
};

use crate::web::scene_gpu::{
    ATLAS_PADDING, ATLAS_SIZE, AtlasGlyphEntry, AtlasLookupResult, BatchTexture, BoundedImageCache,
    CompiledScene, DrawBatch, GRADIENT_LUT_WIDTH, GlyphAtlasLookup, GlyphAtlasUpload, InstanceQuad,
    MAX_GPU_TRANSFORMS, MAX_GRADIENT_ROWS, MAX_IMAGE_CACHE_BYTES, MAX_IMAGE_CACHE_ENTRIES,
    QuadKind, ShelfAtlasPacker, WebImageKey, WebPresentCounters,
    chunk_scene_for_uniform_transforms, compile_scene_frame, instances_to_bytes,
    path_vertices_to_bytes, validate_scene_frame_input,
};
use crate::web::{
    OnceClosurePair, WebNegotiationPlan, WebNegotiationSlot, WebNegotiationState, WebTierOutcome,
    fold_web_negotiation_outcomes,
};

type EventClosure = Closure<dyn FnMut(web_sys::Event)>;
type ListenerEntry = (EventTarget, &'static str, EventClosure);

const GPU_BUF_DST: u32 = 0x08;
const GPU_BUF_VERTEX: u32 = 0x20;
const GPU_BUF_UNIFORM: u32 = 0x40;
const GPU_TEX_DST: u32 = 0x02;
const GPU_TEX_BIND: u32 = 0x04;
const GPU_TEX_ATT: u32 = 0x10;
const GPU_STAGE_VERT: u32 = 0x01;
const GPU_STAGE_FRAG: u32 = 0x02;
const SCENE_UNIFORM_BYTES: usize = 2064;
const SCENE_UNIFORM_STRIDE: usize = 2304;
const INSTANCE_STRIDE: usize = 128;
const PATH_VERT_STRIDE: usize = 12;

/// Compact unified WGSL uber-shader. Samples both textures in uniform control flow (Dawn rule)
/// and never uses `discard` so `PathCover` always resets stencil unconditionally to 0.
const WEBGPU_SCENE_WGSL: &str = "struct U{vp:vec4<f32>,xf:array<vec4<f32>,128>};
@group(0)@binding(0)var<uniform>u:U;
@group(0)@binding(1)var ut:texture_2d<f32>;
@group(0)@binding(2)var ug:texture_2d<f32>;
@group(0)@binding(3)var us:sampler;
struct Q{@location(0)b:vec4<f32>,@location(1)r:vec4<f32>,@location(2)c:vec4<f32>,@location(3)bc:vec4<f32>,@location(4)uv:vec4<f32>,@location(5)cr:vec4<f32>,@location(6)cd:vec4<f32>,@location(7)p:vec4<f32>};
struct V{@builtin(position)pos:vec4<f32>,@location(0)lp:vec2<f32>,@location(1)uv:vec2<f32>,@location(2)b:vec4<f32>,@location(3)r:vec4<f32>,@location(4)c:vec4<f32>,@location(5)bc:vec4<f32>,@location(6)ur:vec4<f32>,@location(7)cr:vec4<f32>,@location(8)cd:vec4<f32>,@location(9)p:vec4<f32>};
fn xf(l:vec2<f32>,ti:f32)->vec4<f32>{let i=min(u32(round(max(ti,0.0))),63u);let a=u.xf[i*2u];let b=u.xf[i*2u+1u];let x=a.x*l.x+a.z*l.y+b.x;let y=a.y*l.x+a.w*l.y+b.y;return vec4<f32>(x/max(u.vp.x,1.0)*2.0-1.0,1.0-y/max(u.vp.y,1.0)*2.0,0.0,1.0);}
@vertex fn vs_quad(@builtin(vertex_index)vi:u32,q:Q)->V{var k=array<vec2<f32>,6>(vec2(0.,0.),vec2(1.,0.),vec2(1.,1.),vec2(0.,0.),vec2(1.,1.),vec2(0.,1.));let c=k[vi%6u];let lp=q.b.xy+c*q.b.zw;return V(xf(lp,q.p.w),lp,mix(q.uv.xy,q.uv.zw,c),q.b,q.r,q.c,q.bc,q.uv,q.cr,q.cd,q.p);}
@vertex fn vs_pw(@location(0)pt:vec3<f32>)->@builtin(position)vec4<f32>{return xf(pt.xy,pt.z);}
@fragment fn fs_pw()->@location(0)vec4<f32>{return vec4<f32>(0.0);}
fn sdb(p:vec2<f32>,b:vec2<f32>,r:vec4<f32>)->f32{let t=select(vec2(r.w,r.z),vec2(r.x,r.y),p.y<0.0);let rr=select(t.x,t.y,p.x>0.0);let q=abs(p)-b+vec2(rr,rr);return min(max(q.x,q.y),0.0)+length(max(q,vec2(0.0,0.0)))-rr;}
fn clp(p:vec2<f32>,cr:vec4<f32>,cd:vec4<f32>)->f32{if(cr.z<0.0){return 1.0;}let h=cr.zw*0.5;return clamp(0.5-sdb(p-(cr.xy+h),h,cd),0.0,1.0);}
@fragment fn fs_quad(i:V)->@location(0)vec4<f32>{
let pk=u32(round(max(i.p.z,0.0)));let gm=pk>>16u;let gr=f32(pk&0xffffu);
let d=i.ur.zw-i.ur.xy;let tl=clamp(dot(i.lp-i.ur.xy,d)/max(dot(d,d),1e-6),0.0,1.0);
let tr=clamp(length(i.lp-i.ur.xy)/max(i.ur.z,1e-4),0.0,1.0);
let tc=textureSample(ut,us,i.uv);let gc=textureSample(ug,us,vec2(select(tl,tr,gm==2u),(gr+0.5)/64.0));
let ca=clp(i.lp,i.cr,i.cd);let k=u32(round(max(i.p.x,0.0)));
let fc=select(i.c,vec4(gc.rgb,gc.a*i.c.a),gm!=0u);
if(k==0u||k==6u){let a=fc.a*ca;return vec4(fc.rgb*a,a);}
if(k==1u){let h=i.b.zw*0.5;let sd=sdb(i.lp-(i.b.xy+h),h,i.r);let fcov=clamp(0.5-sd,0.0,1.0);let fa=fc.a*fcov;var pm=vec4(fc.rgb*fa,fa);if(i.p.y>0.0){let rc=max(fcov-clamp(0.5-(sd+i.p.y),0.0,1.0),0.0);let ba=i.bc.a*rc;pm=vec4(i.bc.rgb*ba,ba)+pm*(1.0-ba);}return pm*ca;}
if(k==2u){let h=i.ur.zw*0.5;let sd=sdb(i.lp-(i.ur.xy+h),h,i.r);let sg=max(i.p.y*0.5,0.5);let cv=select(select(exp(-(sd*sd)/(2.0*sg*sg)),1.0,sd<=0.0),clamp(0.5-sd,0.0,1.0),i.p.y<=0.01);let a=i.c.a*cv*ca;return vec4(i.c.rgb*a,a);}
if(k==3u){var m=1.0;if(max(max(i.r.x,i.r.y),max(i.r.z,i.r.w))>0.0){let h=i.b.zw*0.5;m=clamp(0.5-sdb(i.lp-(i.b.xy+h),h,i.r),0.0,1.0);}let a=tc.a*i.c.a*m*ca;return vec4(tc.rgb*a,a);}
if(k==4u){let a=tc.a*i.c.a*ca;return vec4(i.c.rgb*a,a);}
let a=tc.a*i.c.a*ca;return vec4(tc.rgb*a,a);}";

const WEBGL2_SCENE_VERT_GLSL: &str = "#version 300 es
precision highp float;
layout(location=0)in vec4 a0;layout(location=1)in vec4 a1;layout(location=2)in vec4 a2;layout(location=3)in vec4 a3;
layout(location=4)in vec4 a4;layout(location=5)in vec4 a5;layout(location=6)in vec4 a6;layout(location=7)in vec4 a7;
uniform vec2 uv;uniform vec4 ux[128];
out vec2 lp;out vec2 tc;out vec4 b,r,c,bc,ur,cr,cd,p;
void main(){vec2 k[6]=vec2[6](vec2(0,0),vec2(1,0),vec2(1,1),vec2(0,0),vec2(1,1),vec2(0,1));vec2 q=k[gl_VertexID%6];vec2 l=a0.xy+q*a0.zw;
int i=clamp(int(floor(max(a7.w,0.0)+0.5)),0,63);vec4 s=ux[i*2];vec4 t=ux[i*2+1];
gl_Position=vec4((s.x*l.x+s.z*l.y+t.x)/max(uv.x,1.0)*2.0-1.0,1.0-(s.y*l.x+s.w*l.y+t.y)/max(uv.y,1.0)*2.0,0.0,1.0);
lp=l;tc=mix(a4.xy,a4.zw,q);b=a0;r=a1;c=a2;bc=a3;ur=a4;cr=a5;cd=a6;p=a7;}";

const WEBGL2_SCENE_FRAG_GLSL: &str = "#version 300 es
precision highp float;
in vec2 lp;in vec2 tc;in vec4 b,r,c,bc,ur,cr,cd,p;
uniform sampler2D ut;uniform sampler2D ug;out vec4 o;
float sdb(vec2 x,vec2 h,vec4 rad){vec2 t=(x.y<0.0)?vec2(rad.x,rad.y):vec2(rad.w,rad.z);float rr=(x.x>0.0)?t.y:t.x;vec2 q=abs(x)-h+vec2(rr);return min(max(q.x,q.y),0.0)+length(max(q,vec2(0.0)))-rr;}
float clp(vec2 x){if(cr.z<0.0)return 1.0;vec2 h=cr.zw*0.5;return clamp(0.5-sdb(x-(cr.xy+h),h,cd),0.0,1.0);}
void main(){
uint pk=uint(max(p.z,0.0)+0.5);uint gm=pk>>16u;float gr=float(pk&0xffffu);
vec2 d=ur.zw-ur.xy;float gt=(gm==2u)?clamp(length(lp-ur.xy)/max(ur.z,1e-4),0.0,1.0):clamp(dot(lp-ur.xy,d)/max(dot(d,d),1e-6),0.0,1.0);
vec4 gc=texture(ug,vec2(gt,(gr+0.5)/64.0));vec4 tx=texture(ut,tc);float ca=clp(lp);uint k=uint(max(p.x,0.0)+0.5);
vec4 fc=(gm!=0u)?vec4(gc.rgb,gc.a*c.a):c;
if(k==0u||k==6u){float a=fc.a*ca;o=vec4(fc.rgb*a,a);return;}
if(k==1u){vec2 h=b.zw*0.5;float sd=sdb(lp-(b.xy+h),h,r);float fcov=clamp(0.5-sd,0.0,1.0);float fa=fc.a*fcov;vec4 pm=vec4(fc.rgb*fa,fa);if(p.y>0.0){float rc=max(fcov-clamp(0.5-(sd+p.y),0.0,1.0),0.0);float ba=bc.a*rc;pm=vec4(bc.rgb*ba,ba)+pm*(1.0-ba);}o=pm*ca;return;}
if(k==2u){vec2 h=ur.zw*0.5;float sd=sdb(lp-(ur.xy+h),h,r);float sg=max(p.y*0.5,0.5);float cv=(p.y<=0.01)?clamp(0.5-sd,0.0,1.0):((sd<=0.0)?1.0:exp(-(sd*sd)/(2.0*sg*sg)));float a=c.a*cv*ca;o=vec4(c.rgb*a,a);return;}
if(k==3u){float m=1.0;if(max(max(r.x,r.y),max(r.z,r.w))>0.0){vec2 h=b.zw*0.5;m=clamp(0.5-sdb(lp-(b.xy+h),h,r),0.0,1.0);}float a=tx.a*c.a*m*ca;o=vec4(tx.rgb*a,a);return;}
if(k==4u){float a=tx.a*c.a*ca;o=vec4(c.rgb*a,a);return;}
float a=tx.a*c.a*ca;o=vec4(tx.rgb*a,a);}";

const WEBGL2_PATH_VERT_GLSL: &str = "#version 300 es
precision highp float;
layout(location=0)in vec3 pt;uniform vec2 uv;uniform vec4 ux[128];
void main(){int i=clamp(int(floor(max(pt.z,0.0)+0.5)),0,63);vec4 s=ux[i*2];vec4 t=ux[i*2+1];
gl_Position=vec4((s.x*pt.x+s.z*pt.y+t.x)/max(uv.x,1.0)*2.0-1.0,1.0-(s.y*pt.x+s.w*pt.y+t.y)/max(uv.y,1.0)*2.0,0.0,1.0);}";

const WEBGL2_PATH_FRAG_GLSL: &str = "#version 300 es
precision mediump float;out vec4 o;void main(){o=vec4(0.0);}";

fn register_listener(
    listeners: &mut Vec<ListenerEntry>,
    target: &EventTarget,
    name: &'static str,
    mut handler: impl FnMut(web_sys::Event) + 'static,
) -> Result<(), JsValue> {
    let cb: EventClosure = Closure::wrap(Box::new(move |ev: web_sys::Event| handler(ev)));
    target.add_event_listener_with_callback(name, cb.as_ref().unchecked_ref())?;
    listeners.push((target.clone(), name, cb));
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
    let mut listeners = Vec::new();
    let target: &EventTarget = canvas.as_ref();
    let res = (|| {
        register_listener(&mut listeners, target, "webglcontextlost", {
            let st = Rc::clone(context_loss);
            move |ev| {
                ev.prevent_default();
                let msg = ev
                    .dyn_ref::<WebGlContextEvent>()
                    .map(WebGlContextEvent::status_message);
                if let Ok(mut s) = st.try_borrow_mut() {
                    s.on_context_lost(msg);
                }
            }
        })?;
        register_listener(&mut listeners, target, "webglcontextrestored", {
            let st = Rc::clone(context_loss);
            move |_| {
                if let Ok(mut s) = st.try_borrow_mut() {
                    s.on_context_restored();
                }
            }
        })
    })();
    if let Err(err) = res {
        remove_listeners(&mut listeners);
        return Err(err);
    }
    Ok(listeners)
}

fn find_canvas(id: &str) -> Result<HtmlCanvasElement, JsValue> {
    web_sys::window()
        .ok_or_else(|| JsValue::from_str("no window"))?
        .document()
        .ok_or_else(|| JsValue::from_str("no document"))?
        .get_element_by_id(id)
        .ok_or_else(|| JsValue::from_str("no canvas"))?
        .dyn_into::<HtmlCanvasElement>()
        .map_err(|_| JsValue::from_str("not canvas"))
}

fn acquire_canvas_2d(canvas: &HtmlCanvasElement) -> Result<CanvasRenderingContext2d, JsValue> {
    canvas
        .get_context("2d")?
        .ok_or_else(|| JsValue::from_str("no 2d"))?
        .dyn_into::<CanvasRenderingContext2d>()
        .map_err(|_| JsValue::from_str("not 2d"))
}

fn cap_err(reason: impl Into<String>) -> FormaError {
    FormaError::CapabilityDenied {
        extension: String::from("platform.web"),
        reason: reason.into(),
    }
}

fn js_value_string(val: &JsValue) -> String {
    val.as_string()
        .or_else(|| {
            js_sys::Reflect::get(val, &JsValue::from_str("message"))
                .ok()
                .and_then(|m| m.as_string())
        })
        .unwrap_or_default()
}

fn js_err(err: JsValue) -> FormaError {
    cap_err(js_value_string(&err))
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
            reason: String::from("window mismatch"),
        });
    }
    if canvas.width() != frame.width || canvas.height() != frame.height {
        return Err(cap_err("canvas size mismatch"));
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
            reason: String::from("frame size overflow"),
        })?;
    if frame.rgba.len() != expected {
        return Err(FormaError::InvalidOperation {
            reason: String::from("frame len mismatch"),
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
        reason: String::from("width overflow"),
    })?;
    let mut region = Vec::with_capacity((x1 - x0).saturating_mul(y1 - y0).saturating_mul(4));
    for y in y0..y1 {
        let start = y.saturating_mul(width).saturating_add(x0).saturating_mul(4);
        let end = y.saturating_mul(width).saturating_add(x1).saturating_mul(4);
        if end > pixels.rgba.len() {
            return Err(FormaError::InvalidOperation {
                reason: String::from("damage out of bounds"),
            });
        }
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
        .map_err(js_err)?;
        ctx.put_image_data(&image, 0.0, 0.0).map_err(js_err)?;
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
        .map_err(js_err)?;
        ctx.put_image_data(&image, x0 as f64, y0 as f64)
            .map_err(js_err)?;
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
    if bound_window.is_some_and(|b| b != window) {
        return None;
    }
    Some(Size {
        width: canvas.width().clamp(1, u32::from(u16::MAX)) as f32,
        height: canvas.height().clamp(1, u32::from(u16::MAX)) as f32,
    })
}

#[inline]
fn js_get(target: &JsValue, key: &str) -> Result<JsValue, JsValue> {
    js_sys::Reflect::get(target, &JsValue::from_str(key))
}

#[inline]
fn js_set(target: &JsValue, key: &str, value: &JsValue) -> Result<(), JsValue> {
    let _ = js_sys::Reflect::set(target, &JsValue::from_str(key), value)?;
    Ok(())
}

#[inline]
fn js_fn(target: &JsValue, method: &str) -> Result<js_sys::Function, JsValue> {
    js_get(target, method)?
        .dyn_into::<js_sys::Function>()
        .map_err(|_| JsValue::from_str(method))
}

fn js_call0(t: &JsValue, m: &str) -> Result<JsValue, JsValue> {
    js_fn(t, m)?.call0(t)
}
fn js_call1(t: &JsValue, m: &str, a: &JsValue) -> Result<JsValue, JsValue> {
    js_fn(t, m)?.call1(t, a)
}
fn js_call2(t: &JsValue, m: &str, a: &JsValue, b: &JsValue) -> Result<JsValue, JsValue> {
    js_fn(t, m)?.call2(t, a, b)
}
fn js_call3(
    t: &JsValue,
    m: &str,
    a: &JsValue,
    b: &JsValue,
    c: &JsValue,
) -> Result<JsValue, JsValue> {
    js_fn(t, m)?.call3(t, a, b, c)
}
fn js_call4(
    t: &JsValue,
    m: &str,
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
    js_fn(t, m)?.apply(t, &args)
}
fn js_obj(fields: &[(&str, JsValue)]) -> Result<JsValue, JsValue> {
    let obj = js_sys::Object::new();
    for (k, v) in fields {
        js_set(&obj, k, v)?;
    }
    Ok(obj.into())
}
#[inline]
fn jnum(v: f64) -> JsValue {
    JsValue::from_f64(v)
}
#[inline]
fn jstr(s: &str) -> JsValue {
    JsValue::from_str(s)
}

fn pack_uniform_chunk(vp: (f32, f32), dpr: f32, transforms: &[[f32; 6]]) -> Vec<u8> {
    let mut out = Vec::with_capacity(SCENE_UNIFORM_STRIDE);
    for v in [vp.0, vp.1, dpr.max(1.0), 0.0f32] {
        out.extend_from_slice(&v.to_ne_bytes());
    }
    for i in 0..MAX_GPU_TRANSFORMS {
        let m = transforms
            .get(i)
            .copied()
            .unwrap_or([1.0, 0.0, 0.0, 1.0, 0.0, 0.0]);
        for v in [m[0], m[1], m[2], m[3], m[4], m[5], 0.0f32, 0.0f32] {
            out.extend_from_slice(&v.to_ne_bytes());
        }
    }
    out.resize(SCENE_UNIFORM_STRIDE, 0);
    out
}

fn pack_webgl2_transforms(transforms: &[[f32; 6]]) -> Vec<f32> {
    let mut out = Vec::with_capacity(MAX_GPU_TRANSFORMS * 8);
    for i in 0..MAX_GPU_TRANSFORMS {
        let m = transforms
            .get(i)
            .copied()
            .unwrap_or([1.0, 0.0, 0.0, 1.0, 0.0, 0.0]);
        out.extend_from_slice(&[m[0], m[1], m[2], m[3], m[4], m[5], 0.0, 0.0]);
    }
    out
}

fn attach_then_swallow_dropped(
    promise: &js_sys::Promise,
    on_ok: &JsValue,
    on_er: &JsValue,
) -> Result<(), JsValue> {
    let derived = js_call2(promise, "then", on_ok, on_er)?;
    // Built-in `globalThis.Boolean` absorbs derived rejections when a dropped closure throws,
    // keeping CSP clean with zero `inline_js` or `pkg/snippets/`.
    if let Ok(noop) = js_get(&js_sys::global(), "Boolean")
        && noop.is_function()
    {
        let _ = js_call1(&derived, "catch", &noop);
    }
    Ok(())
}

struct PromiseState {
    result: Option<Result<JsValue, JsValue>>,
    waker: Option<Waker>,
}

struct JsPromiseFuture {
    state: Rc<RefCell<PromiseState>>,
    closures: OnceClosurePair<Closure<dyn FnMut(JsValue)>>,
}

impl JsPromiseFuture {
    fn new(promise: js_sys::Promise) -> Self {
        let state = Rc::new(RefCell::new(PromiseState {
            result: None,
            waker: None,
        }));
        let closures = OnceClosurePair::new();
        let ok_st = Rc::clone(&state);
        let ok_weak = closures.downgrade();
        let on_ok: Closure<dyn FnMut(JsValue)> = Closure::once(move |v: JsValue| {
            let waker = if let Ok(mut s) = ok_st.try_borrow_mut() {
                if s.result.is_none() {
                    s.result = Some(Ok(v));
                    s.waker.take()
                } else {
                    None
                }
            } else {
                None
            };
            ok_weak.clear();
            if let Some(w) = waker {
                w.wake();
            }
        });
        let er_st = Rc::clone(&state);
        let er_weak = closures.downgrade();
        let on_er: Closure<dyn FnMut(JsValue)> = Closure::once(move |e: JsValue| {
            let waker = if let Ok(mut s) = er_st.try_borrow_mut() {
                if s.result.is_none() {
                    s.result = Some(Err(e));
                    s.waker.take()
                } else {
                    None
                }
            } else {
                None
            };
            er_weak.clear();
            if let Some(w) = waker {
                w.wake();
            }
        });
        let attached = if closures.install(on_ok, on_er) {
            let handles = closures.inspect(|ok, er| {
                (
                    ok.map(|c| c.as_ref().clone()),
                    er.map(|c| c.as_ref().clone()),
                )
            });
            match handles {
                Some((Some(ok_js), Some(er_js))) => {
                    attach_then_swallow_dropped(&promise, &ok_js, &er_js).is_ok()
                }
                _ => false,
            }
        } else {
            false
        };
        if !attached {
            closures.clear();
            if let Ok(mut s) = state.try_borrow_mut()
                && s.result.is_none()
            {
                s.result = Some(Err(jstr("then failed")));
            }
        }
        Self { state, closures }
    }
}

impl Drop for JsPromiseFuture {
    fn drop(&mut self) {
        self.closures.clear();
    }
}

impl Future for JsPromiseFuture {
    type Output = Result<JsValue, JsValue>;
    fn poll(self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<Self::Output> {
        let Ok(mut s) = self.state.try_borrow_mut() else {
            return Poll::Pending;
        };
        if let Some(res) = s.result.take() {
            Poll::Ready(res)
        } else {
            s.waker = Some(cx.waker().clone());
            Poll::Pending
        }
    }
}

/// Web Canvas2D 呈现目标（纯 2D `putImageData` 回退，不支持 `SceneDirect`）。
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
    /// 绑定页面中的画布元素。
    ///
    /// # Errors
    /// 找不到画布或无法获取 2D 上下文时返回 `JsValue`。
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
    /// 当前是否处于上下文丢失状态。
    #[must_use]
    pub fn is_context_lost(&self) -> bool {
        self.context_loss.borrow().is_lost()
    }
    /// 累计上下文恢复次数。
    #[must_use]
    pub fn context_restored_count(&self) -> u32 {
        self.context_loss.borrow().restored_count()
    }
    /// 读取并清除待处理的上下文恢复标记。
    #[must_use]
    pub fn take_context_restored(&self) -> bool {
        self.context_loss.borrow_mut().take_restored()
    }
    /// 最近一次上下文丢失消息。
    #[must_use]
    pub fn last_context_loss_message(&self) -> String {
        self.context_loss.borrow().last_message()
    }
    /// 绑定画布所属窗口。
    #[must_use]
    pub fn with_window(mut self, window: WindowId) -> Self {
        self.window = Some(window);
        self
    }
    /// 设置后备画布尺寸。
    pub fn set_backing_size(&self, w: u32, h: u32) {
        self.canvas.set_width(w.max(1));
        self.canvas.set_height(h.max(1));
    }
    /// 底层 `<canvas>` 元素。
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
            return Err(cap_err("context lost"));
        }
        let PresentFrame::CpuPixels { pixels, damage } = frame else {
            return Err(cap_err("CanvasTarget rejects SceneDirect"));
        };
        validate_frame_input(self.window, window, &self.canvas, &pixels)?;
        self.window = Some(window);
        present_canvas2d(&self.ctx, &pixels, &damage)
    }
}

struct WebGpuTexEntry {
    texture: JsValue,
    bind_group: JsValue,
}

impl WebGpuTexEntry {
    fn destroy(self) {
        let _ = js_call0(&self.texture, "destroy");
    }
}

struct WebGpuPresenter {
    device: JsValue,
    queue: JsValue,
    context: JsValue,
    bgl: JsValue,
    sampler: JsValue,
    quad_pipe: JsValue,
    quad_st_pipe: JsValue,
    wind_pipe: JsValue,
    cover_pipe: JsValue,
    grad_tex: JsValue,
    grad_view: JsValue,
    dummy_tex: JsValue,
    dummy_bg: JsValue,
    atlas_tex: JsValue,
    atlas_bg: JsValue,
    cpu_tex: Option<JsValue>,
    cpu_bg: Option<JsValue>,
    cpu_size: (u32, u32),
    st_tex: Option<JsValue>,
    st_view: Option<JsValue>,
    st_size: (u32, u32),
    ubuf: Option<JsValue>,
    ubuf_cap: usize,
    ibuf: Option<JsValue>,
    ibuf_cap: usize,
    pbuf: Option<JsValue>,
    pbuf_cap: usize,
    images: BoundedImageCache<WebGpuTexEntry>,
    lost_disarmed: Rc<Cell<bool>>,
    lost_pair: OnceClosurePair<Closure<dyn FnMut(JsValue)>>,
}

impl Drop for WebGpuPresenter {
    fn drop(&mut self) {
        // Disarm `dev.lost` before `device.destroy()` so teardown cannot poison `context_loss`.
        self.disarm_lost_hook();
        for e in self.images.drain_all() {
            e.destroy();
        }
        for t in [
            self.cpu_tex.take(),
            self.st_tex.take(),
            self.ubuf.take(),
            self.ibuf.take(),
            self.pbuf.take(),
        ]
        .into_iter()
        .flatten()
        {
            let _ = js_call0(&t, "destroy");
        }
        for t in [&self.atlas_tex, &self.dummy_tex, &self.grad_tex] {
            let _ = js_call0(t, "destroy");
        }
        let _ = js_call0(&self.context, "unconfigure");
        let _ = js_call0(&self.device, "destroy");
    }
}

impl WebGpuPresenter {
    fn create_tex(
        dev: &JsValue,
        w: u32,
        h: u32,
        fmt: &str,
        usage: u32,
    ) -> Result<(JsValue, JsValue), JsValue> {
        let sz = js_sys::Array::of3(&jnum(f64::from(w)), &jnum(f64::from(h)), &jnum(1.0));
        let tex = js_call1(
            dev,
            "createTexture",
            &js_obj(&[
                ("size", sz.into()),
                ("format", jstr(fmt)),
                ("usage", jnum(f64::from(usage))),
            ])?,
        )?;
        let view = js_call0(&tex, "createView")?;
        Ok((tex, view))
    }

    fn make_bg(&self, ubuf: &JsValue, tv: &JsValue) -> Result<JsValue, JsValue> {
        let arr = js_sys::Array::new();
        arr.push(&js_obj(&[
            ("binding", jnum(0.0)),
            (
                "resource",
                js_obj(&[
                    ("buffer", ubuf.clone()),
                    ("offset", jnum(0.0)),
                    ("size", jnum(SCENE_UNIFORM_BYTES as f64)),
                ])?,
            ),
        ])?);
        arr.push(&js_obj(&[
            ("binding", jnum(1.0)),
            ("resource", tv.clone()),
        ])?);
        arr.push(&js_obj(&[
            ("binding", jnum(2.0)),
            ("resource", self.grad_view.clone()),
        ])?);
        arr.push(&js_obj(&[
            ("binding", jnum(3.0)),
            ("resource", self.sampler.clone()),
        ])?);
        js_call1(
            &self.device,
            "createBindGroup",
            &js_obj(&[("layout", self.bgl.clone()), ("entries", arr.into())])?,
        )
    }

    fn write_tex(
        q: &JsValue,
        tex: &JsValue,
        x: u32,
        y: u32,
        w: u32,
        h: u32,
        rgba: &[u8],
    ) -> Result<(), JsValue> {
        let dest = js_obj(&[
            ("texture", tex.clone()),
            (
                "origin",
                js_obj(&[
                    ("x", jnum(f64::from(x))),
                    ("y", jnum(f64::from(y))),
                    ("z", jnum(0.0)),
                ])?,
            ),
        ])?;
        let layout = js_obj(&[
            ("offset", jnum(0.0)),
            ("bytesPerRow", jnum(f64::from(w.saturating_mul(4)))),
            ("rowsPerImage", jnum(f64::from(h))),
        ])?;
        let ext = js_obj(&[
            ("width", jnum(f64::from(w))),
            ("height", jnum(f64::from(h))),
            ("depthOrArrayLayers", jnum(1.0)),
        ])?;
        let _ = js_call4(
            q,
            "writeTexture",
            &dest,
            &js_sys::Uint8Array::from(rgba),
            &layout,
            &ext,
        )?;
        Ok(())
    }

    fn write_buf(q: &JsValue, buf: &JsValue, bytes: &[u8]) -> Result<(), JsValue> {
        let _ = js_call3(
            q,
            "writeBuffer",
            buf,
            &jnum(0.0),
            &js_sys::Uint8Array::from(bytes),
        )?;
        Ok(())
    }

    fn stencil_face(cmp: &str, fail: &str, pass: &str) -> Result<JsValue, JsValue> {
        js_obj(&[
            ("compare", jstr(cmp)),
            ("failOp", jstr(fail)),
            ("depthFailOp", jstr(fail)),
            ("passOp", jstr(pass)),
        ])
    }

    fn ds_state(front: JsValue, back: JsValue) -> Result<JsValue, JsValue> {
        js_obj(&[
            ("format", jstr("depth24plus-stencil8")),
            ("depthWriteEnabled", JsValue::FALSE),
            ("depthCompare", jstr("always")),
            ("stencilFront", front),
            ("stencilBack", back),
        ])
    }

    #[allow(clippy::too_many_arguments)]
    fn build_pipe(
        dev: &JsValue,
        layout: &JsValue,
        shader: &JsValue,
        fmt: &str,
        vs: &str,
        fs: &str,
        bufs: JsValue,
        wmask: u32,
        blend: Option<JsValue>,
        ds: Option<JsValue>,
    ) -> Result<JsValue, JsValue> {
        let mut tf = vec![("format", jstr(fmt)), ("writeMask", jnum(f64::from(wmask)))];
        if let Some(b) = blend {
            tf.push(("blend", b));
        }
        let mut pf = vec![
            ("layout", layout.clone()),
            (
                "vertex",
                js_obj(&[
                    ("module", shader.clone()),
                    ("entryPoint", jstr(vs)),
                    ("buffers", bufs),
                ])?,
            ),
            (
                "fragment",
                js_obj(&[
                    ("module", shader.clone()),
                    ("entryPoint", jstr(fs)),
                    ("targets", js_sys::Array::of1(&js_obj(&tf)?).into()),
                ])?,
            ),
            (
                "primitive",
                js_obj(&[
                    ("topology", jstr("triangle-list")),
                    ("cullMode", jstr("none")),
                ])?,
            ),
        ];
        if let Some(d) = ds {
            pf.push(("depthStencil", d));
        }
        js_call1(dev, "createRenderPipeline", &js_obj(&pf)?)
    }

    fn disarm_lost_hook(&mut self) {
        self.lost_disarmed.set(true);
        self.lost_pair.clear();
    }

    fn hook_lost(
        presenter: &mut WebGpuPresenter,
        loss: &Rc<RefCell<crate::web::ContextLossState>>,
    ) {
        let Ok(p) = js_get(&presenter.device, "lost").and_then(|v| v.dyn_into::<js_sys::Promise>())
        else {
            return;
        };
        let st = Rc::clone(loss);
        let lost_disarmed = Rc::clone(&presenter.lost_disarmed);
        let lost_weak = presenter.lost_pair.downgrade();
        let on_lost: Closure<dyn FnMut(JsValue)> = Closure::once(move |info: JsValue| {
            if lost_disarmed.get() {
                lost_weak.clear();
                return;
            }
            lost_disarmed.set(true);
            let msg = js_get(&info, "message").ok().and_then(|v| v.as_string());
            if let Ok(mut s) = st.try_borrow_mut() {
                s.on_context_lost(msg);
            }
            lost_weak.clear();
        });
        let er_disarmed = Rc::clone(&presenter.lost_disarmed);
        let er_weak = presenter.lost_pair.downgrade();
        let on_er: Closure<dyn FnMut(JsValue)> = Closure::once(move |_: JsValue| {
            er_disarmed.set(true);
            er_weak.clear();
        });
        if !presenter.lost_pair.install(on_lost, on_er) {
            presenter.disarm_lost_hook();
            return;
        }
        let handles = presenter.lost_pair.inspect(|ok, er| {
            (
                ok.map(|c| c.as_ref().clone()),
                er.map(|c| c.as_ref().clone()),
            )
        });
        let attached = match handles {
            Some((Some(ok_js), Some(er_js))) => {
                attach_then_swallow_dropped(&p, &ok_js, &er_js).is_ok()
            }
            _ => false,
        };
        if !attached {
            presenter.disarm_lost_hook();
        }
    }

    async fn negotiate(
        canvas: &HtmlCanvasElement,
        loss: &Rc<RefCell<crate::web::ContextLossState>>,
    ) -> Result<Option<Self>, JsValue> {
        let Some(win) = web_sys::window() else {
            return Ok(None);
        };
        let Ok(nav) = js_get(&win, "navigator") else {
            return Ok(None);
        };
        let Ok(gpu) = js_get(&nav, "gpu") else {
            return Ok(None);
        };
        if gpu.is_null() || gpu.is_undefined() {
            return Ok(None);
        }
        let Ok(ap) = js_call0(&gpu, "requestAdapter").and_then(|v| v.dyn_into::<js_sys::Promise>())
        else {
            return Ok(None);
        };
        let ad = JsPromiseFuture::new(ap).await?;
        if ad.is_null() || ad.is_undefined() {
            return Ok(None);
        }
        let Ok(dp) = js_call0(&ad, "requestDevice").and_then(|v| v.dyn_into::<js_sys::Promise>())
        else {
            return Ok(None);
        };
        let dev = JsPromiseFuture::new(dp).await?;
        if dev.is_null() || dev.is_undefined() {
            return Ok(None);
        }
        let fmt = js_call0(&gpu, "getPreferredCanvasFormat")
            .ok()
            .and_then(|v| v.as_string())
            .filter(|s| !s.is_empty())
            .unwrap_or_else(|| String::from("bgra8unorm"));
        let Ok(q) = js_get(&dev, "queue") else {
            let _ = js_call0(&dev, "destroy");
            return Ok(None);
        };

        let mut configured_ctx: Option<JsValue> = None;
        let init = (|| -> Result<Self, JsValue> {
            let shader = js_call1(
                &dev,
                "createShaderModule",
                &js_obj(&[("code", jstr(WEBGPU_SCENE_WGSL))])?,
            )?;
            let sampler = js_call1(
                &dev,
                "createSampler",
                &js_obj(&[
                    ("magFilter", jstr("linear")),
                    ("minFilter", jstr("linear")),
                    ("addressModeU", jstr("clamp-to-edge")),
                    ("addressModeV", jstr("clamp-to-edge")),
                ])?,
            )?;
            let ents = js_sys::Array::new();
            ents.push(&js_obj(&[
                ("binding", jnum(0.0)),
                (
                    "visibility",
                    jnum(f64::from(GPU_STAGE_VERT | GPU_STAGE_FRAG)),
                ),
                (
                    "buffer",
                    js_obj(&[
                        ("type", jstr("uniform")),
                        ("hasDynamicOffset", JsValue::TRUE),
                        ("minBindingSize", jnum(SCENE_UNIFORM_BYTES as f64)),
                    ])?,
                ),
            ])?);
            for b in [1.0, 2.0] {
                ents.push(&js_obj(&[
                    ("binding", jnum(b)),
                    ("visibility", jnum(f64::from(GPU_STAGE_FRAG))),
                    ("texture", js_obj(&[("sampleType", jstr("float"))])?),
                ])?);
            }
            ents.push(&js_obj(&[
                ("binding", jnum(3.0)),
                ("visibility", jnum(f64::from(GPU_STAGE_FRAG))),
                ("sampler", js_obj(&[("type", jstr("filtering"))])?),
            ])?);
            let bgl = js_call1(
                &dev,
                "createBindGroupLayout",
                &js_obj(&[("entries", ents.into())])?,
            )?;
            let pl = js_call1(
                &dev,
                "createPipelineLayout",
                &js_obj(&[("bindGroupLayouts", js_sys::Array::of1(&bgl).into())])?,
            )?;

            let attrs = js_sys::Array::new();
            for loc in 0..8u32 {
                attrs.push(&js_obj(&[
                    ("shaderLocation", jnum(f64::from(loc))),
                    ("offset", jnum(f64::from(loc * 16))),
                    ("format", jstr("float32x4")),
                ])?);
            }
            let qbuf: JsValue = js_sys::Array::of1(&js_obj(&[
                ("arrayStride", jnum(INSTANCE_STRIDE as f64)),
                ("stepMode", jstr("instance")),
                ("attributes", attrs.into()),
            ])?)
            .into();
            let pbuf: JsValue = js_sys::Array::of1(&js_obj(&[
                ("arrayStride", jnum(PATH_VERT_STRIDE as f64)),
                ("stepMode", jstr("vertex")),
                (
                    "attributes",
                    js_sys::Array::of1(&js_obj(&[
                        ("shaderLocation", jnum(0.0)),
                        ("offset", jnum(0.0)),
                        ("format", jstr("float32x3")),
                    ])?)
                    .into(),
                ),
            ])?)
            .into();
            let bc = js_obj(&[
                ("srcFactor", jstr("one")),
                ("dstFactor", jstr("one-minus-src-alpha")),
                ("operation", jstr("add")),
            ])?;
            let blend = js_obj(&[("color", bc.clone()), ("alpha", bc)])?;

            let quad_pipe = Self::build_pipe(
                &dev,
                &pl,
                &shader,
                &fmt,
                "vs_quad",
                "fs_quad",
                qbuf.clone(),
                0xF,
                Some(blend.clone()),
                None,
            )?;
            let quad_st_pipe = Self::build_pipe(
                &dev,
                &pl,
                &shader,
                &fmt,
                "vs_quad",
                "fs_quad",
                qbuf.clone(),
                0xF,
                Some(blend.clone()),
                Some(Self::ds_state(
                    Self::stencil_face("always", "keep", "keep")?,
                    Self::stencil_face("always", "keep", "keep")?,
                )?),
            )?;
            let wind_pipe = Self::build_pipe(
                &dev,
                &pl,
                &shader,
                &fmt,
                "vs_pw",
                "fs_pw",
                pbuf,
                0x0,
                None,
                Some(Self::ds_state(
                    Self::stencil_face("always", "keep", "increment-wrap")?,
                    Self::stencil_face("always", "keep", "decrement-wrap")?,
                )?),
            )?;
            let cover_pipe = Self::build_pipe(
                &dev,
                &pl,
                &shader,
                &fmt,
                "vs_quad",
                "fs_quad",
                qbuf,
                0xF,
                Some(blend),
                Some(Self::ds_state(
                    Self::stencil_face("not-equal", "zero", "zero")?,
                    Self::stencil_face("not-equal", "zero", "zero")?,
                )?),
            )?;

            let ubuf = js_call1(
                &dev,
                "createBuffer",
                &js_obj(&[
                    ("size", jnum(SCENE_UNIFORM_STRIDE as f64)),
                    ("usage", jnum(f64::from(GPU_BUF_UNIFORM | GPU_BUF_DST))),
                ])?,
            )?;
            let (grad_tex, grad_view) = Self::create_tex(
                &dev,
                u32::from(GRADIENT_LUT_WIDTH),
                u32::from(MAX_GRADIENT_ROWS),
                "rgba8unorm",
                GPU_TEX_BIND | GPU_TEX_DST,
            )?;
            let (dummy_tex, dummy_view) =
                Self::create_tex(&dev, 1, 1, "rgba8unorm", GPU_TEX_BIND | GPU_TEX_DST)?;
            Self::write_tex(&q, &dummy_tex, 0, 0, 1, 1, &[255, 255, 255, 255])?;
            let (atlas_tex, atlas_view) = Self::create_tex(
                &dev,
                u32::from(ATLAS_SIZE),
                u32::from(ATLAS_SIZE),
                "rgba8unorm",
                GPU_TEX_BIND | GPU_TEX_DST,
            )?;
            let context: JsValue = canvas
                .get_context("webgpu")?
                .ok_or_else(|| jstr("no webgpu"))?
                .into();
            js_call1(
                &context,
                "configure",
                &js_obj(&[
                    ("device", dev.clone()),
                    ("format", jstr(&fmt)),
                    ("alphaMode", jstr("premultiplied")),
                ])?,
            )?;
            configured_ctx = Some(context.clone());

            let mut p = Self {
                device: dev.clone(),
                queue: q,
                context,
                bgl,
                sampler,
                quad_pipe,
                quad_st_pipe,
                wind_pipe,
                cover_pipe,
                grad_tex,
                grad_view,
                dummy_tex,
                dummy_bg: JsValue::UNDEFINED,
                atlas_tex,
                atlas_bg: JsValue::UNDEFINED,
                cpu_tex: None,
                cpu_bg: None,
                cpu_size: (0, 0),
                st_tex: None,
                st_view: None,
                st_size: (0, 0),
                ubuf: Some(ubuf),
                ubuf_cap: SCENE_UNIFORM_STRIDE,
                ibuf: None,
                ibuf_cap: 0,
                pbuf: None,
                pbuf_cap: 0,
                images: BoundedImageCache::new(MAX_IMAGE_CACHE_ENTRIES, MAX_IMAGE_CACHE_BYTES),
                lost_disarmed: Rc::new(Cell::new(false)),
                lost_pair: OnceClosurePair::new(),
            };
            if let Some(u) = p.ubuf.as_ref() {
                p.dummy_bg = p.make_bg(u, &dummy_view)?;
                p.atlas_bg = p.make_bg(u, &atlas_view)?;
            }
            Ok(p)
        })();
        match init {
            Ok(mut p) => {
                // Attach `dev.lost` only after full initialization succeeds.
                Self::hook_lost(&mut p, loss);
                Ok(Some(p))
            }
            Err(e) => {
                if let Some(ctx) = configured_ctx {
                    let _ = js_call0(&ctx, "unconfigure");
                }
                let _ = js_call0(&dev, "destroy");
                Err(e)
            }
        }
    }

    fn ensure_buf(
        dev: &JsValue,
        slot: &mut Option<JsValue>,
        cap: &mut usize,
        need: usize,
        usage: u32,
    ) -> Result<bool, JsValue> {
        let min_b = need.max(256);
        if slot.is_some() && *cap >= min_b {
            return Ok(false);
        }
        if let Some(old) = slot.take() {
            let _ = js_call0(&old, "destroy");
        }
        let next = min_b.next_power_of_two().max(*cap * 2).max(256);
        *slot = Some(js_call1(
            dev,
            "createBuffer",
            &js_obj(&[
                ("size", jnum(next as f64)),
                ("usage", jnum(f64::from(usage))),
            ])?,
        )?);
        *cap = next;
        Ok(true)
    }

    fn open_pass(
        &self,
        tv: &JsValue,
        sv: Option<&JsValue>,
        clear: bool,
    ) -> Result<(JsValue, JsValue), JsValue> {
        let mut af = vec![
            ("view", tv.clone()),
            ("loadOp", jstr(if clear { "clear" } else { "load" })),
            ("storeOp", jstr("store")),
        ];
        if clear {
            af.push((
                "clearValue",
                js_obj(&[
                    ("r", jnum(0.0)),
                    ("g", jnum(0.0)),
                    ("b", jnum(0.0)),
                    ("a", jnum(0.0)),
                ])?,
            ));
        }
        let mut pf = vec![("colorAttachments", js_sys::Array::of1(&js_obj(&af)?).into())];
        if let Some(s) = sv {
            pf.push((
                "depthStencilAttachment",
                js_obj(&[
                    ("view", s.clone()),
                    ("depthClearValue", jnum(1.0)),
                    ("depthLoadOp", jstr("clear")),
                    ("depthStoreOp", jstr("discard")),
                    ("stencilClearValue", jnum(0.0)),
                    ("stencilLoadOp", jstr("clear")),
                    ("stencilStoreOp", jstr("discard")),
                ])?,
            ));
        }
        let enc = js_call0(&self.device, "createCommandEncoder")?;
        let pass = js_call1(&enc, "beginRenderPass", &js_obj(&pf)?)?;
        if sv.is_some() {
            let _ = js_call1(&pass, "setStencilReference", &jnum(0.0));
        }
        Ok((enc, pass))
    }

    fn clear_atlas(&self) -> Result<(), JsValue> {
        let s = u32::from(ATLAS_SIZE);
        Self::write_tex(
            &self.queue,
            &self.atlas_tex,
            0,
            0,
            s,
            s,
            &vec![0u8; (s * s * 4) as usize],
        )
    }

    fn upload_atlas(&self, ops: &[GlyphAtlasUpload]) -> Result<(), JsValue> {
        for up in ops {
            if up.width > 0 && up.height > 0 {
                Self::write_tex(
                    &self.queue,
                    &self.atlas_tex,
                    u32::from(up.x),
                    u32::from(up.y),
                    u32::from(up.width),
                    u32::from(up.height),
                    &up.rgba,
                )?;
            }
        }
        Ok(())
    }

    #[allow(clippy::too_many_arguments)]
    fn draw_cmd(
        pass: &JsValue,
        pipe: &JsValue,
        bg: &JsValue,
        off: &JsValue,
        vb: &JsValue,
        vcnt: u32,
        icnt: u32,
        first_v: u32,
        first_i: u32,
    ) -> Result<(), JsValue> {
        let _ = js_call1(pass, "setPipeline", pipe)?;
        let _ = js_call3(pass, "setBindGroup", &jnum(0.0), bg, off)?;
        let _ = js_call2(pass, "setVertexBuffer", &jnum(0.0), vb)?;
        let _ = js_call4(
            pass,
            "draw",
            &jnum(f64::from(vcnt)),
            &jnum(f64::from(icnt)),
            &jnum(f64::from(first_v)),
            &jnum(f64::from(first_i)),
        )?;
        Ok(())
    }

    fn present_scene(
        &mut self,
        compiled: &CompiledScene,
        logical_vp: (f32, f32),
        vp_px: (u32, u32),
        dpr: f32,
        clear_first: bool,
        counters: &mut WebPresentCounters,
    ) -> Result<PresentOutcome, JsValue> {
        let chunks = chunk_scene_for_uniform_transforms(compiled, MAX_GPU_TRANSFORMS);
        let ulen = chunks.len().max(1) * SCENE_UNIFORM_STRIDE;
        if Self::ensure_buf(
            &self.device,
            &mut self.ubuf,
            &mut self.ubuf_cap,
            ulen,
            GPU_BUF_UNIFORM | GPU_BUF_DST,
        )? && let Some(u) = self.ubuf.clone()
        {
            self.dummy_bg = self.make_bg(&u, &js_call0(&self.dummy_tex, "createView")?)?;
            self.atlas_bg = self.make_bg(&u, &js_call0(&self.atlas_tex, "createView")?)?;
            if let Some(ct) = self.cpu_tex.as_ref() {
                self.cpu_bg = Some(self.make_bg(&u, &js_call0(ct, "createView")?)?);
            }
            for e in self.images.drain_all() {
                e.destroy();
            }
        }
        let mut all_i = Vec::new();
        let mut all_p = Vec::new();
        let mut bases = Vec::with_capacity(chunks.len());
        let mut ublob = Vec::with_capacity(ulen);
        for c in &chunks {
            bases.push((all_i.len() as u32, all_p.len() as u32));
            all_i.extend_from_slice(&c.instances);
            all_p.extend_from_slice(&c.path_vertices);
            ublob.extend_from_slice(&pack_uniform_chunk(logical_vp, dpr, &c.transforms));
        }
        if ublob.is_empty() {
            ublob.extend_from_slice(&pack_uniform_chunk(logical_vp, dpr, &[]));
        }
        let ib = instances_to_bytes(&all_i);
        let pb = path_vertices_to_bytes(&all_p);
        let _ = Self::ensure_buf(
            &self.device,
            &mut self.ibuf,
            &mut self.ibuf_cap,
            ib.len().max(INSTANCE_STRIDE),
            GPU_BUF_VERTEX | GPU_BUF_DST,
        )?;
        let _ = Self::ensure_buf(
            &self.device,
            &mut self.pbuf,
            &mut self.pbuf_cap,
            pb.len().max(PATH_VERT_STRIDE),
            GPU_BUF_VERTEX | GPU_BUF_DST,
        )?;
        if let Some(u) = self.ubuf.as_ref() {
            Self::write_buf(&self.queue, u, &ublob)?;
        }
        if !ib.is_empty()
            && let Some(b) = self.ibuf.as_ref()
        {
            Self::write_buf(&self.queue, b, &ib)?;
        }
        if !pb.is_empty()
            && let Some(b) = self.pbuf.as_ref()
        {
            Self::write_buf(&self.queue, b, &pb)?;
        }
        if compiled.grad_rows_used > 0 && !compiled.grad_lut_rgba.is_empty() {
            let n = usize::from(GRADIENT_LUT_WIDTH) * usize::from(compiled.grad_rows_used) * 4;
            Self::write_tex(
                &self.queue,
                &self.grad_tex,
                0,
                0,
                u32::from(GRADIENT_LUT_WIDTH),
                u32::from(compiled.grad_rows_used),
                &compiled.grad_lut_rgba[..n],
            )?;
        }
        for (key, img) in &compiled.referenced_images {
            let key = *key;
            if self.images.get(WebImageKey(key)).is_some() {
                counters.image_cache_hits = counters.image_cache_hits.saturating_add(1);
                continue;
            }
            let (tex, view) = Self::create_tex(
                &self.device,
                img.width,
                img.height,
                "rgba8unorm",
                GPU_TEX_BIND | GPU_TEX_DST,
            )?;
            Self::write_tex(&self.queue, &tex, 0, 0, img.width, img.height, &img.rgba)?;
            let u = self.ubuf.as_ref().ok_or_else(|| jstr("no ubuf"))?;
            let bg = self.make_bg(u, &view)?;
            for old in self.images.insert(
                WebImageKey(key),
                img.rgba.len(),
                WebGpuTexEntry {
                    texture: tex,
                    bind_group: bg,
                },
            ) {
                old.destroy();
            }
            counters.image_cache_uploads = counters.image_cache_uploads.saturating_add(1);
        }
        if clear_first {
            self.clear_atlas()?;
        }
        if let Some(p0) = compiled.atlas_pages.first() {
            self.upload_atlas(&p0.uploads)?;
        }

        let tv = js_call0(&js_call0(&self.context, "getCurrentTexture")?, "createView")?;
        let sv = if compiled.needs_stencil {
            if self.st_size != vp_px || self.st_view.is_none() {
                if let Some(old) = self.st_tex.take() {
                    let _ = js_call0(&old, "destroy");
                }
                let (t, v) = Self::create_tex(
                    &self.device,
                    vp_px.0,
                    vp_px.1,
                    "depth24plus-stencil8",
                    GPU_TEX_ATT,
                )?;
                self.st_tex = Some(t);
                self.st_view = Some(v);
                self.st_size = vp_px;
            }
            self.st_view.clone()
        } else {
            None
        };
        let qp = if compiled.needs_stencil {
            &self.quad_st_pipe
        } else {
            &self.quad_pipe
        };
        let ibuf = self.ibuf.as_ref().ok_or_else(|| jstr("no ibuf"))?;
        let pbuf = self.pbuf.as_ref().ok_or_else(|| jstr("no pbuf"))?;
        let (mut enc, mut pass) = self.open_pass(&tv, sv.as_ref(), true)?;
        for (ci, chunk) in chunks.iter().enumerate() {
            let (ib_base, pb_base) = bases[ci];
            let off: JsValue =
                js_sys::Uint32Array::new_from_slice(&[(ci * SCENE_UNIFORM_STRIDE) as u32]).into();
            for batch in &chunk.batches {
                match *batch {
                    DrawBatch::NextAtlasPage { page_index } => {
                        let _ = js_call0(&pass, "end")?;
                        let cmd = js_call0(&enc, "finish")?;
                        let _ = js_call1(&self.queue, "submit", &js_sys::Array::of1(&cmd).into())?;
                        self.clear_atlas()?;
                        if let Some(pg) = compiled.atlas_pages.get(page_index as usize) {
                            self.upload_atlas(&pg.uploads)?;
                        }
                        (enc, pass) = self.open_pass(&tv, sv.as_ref(), false)?;
                    }
                    DrawBatch::Quads {
                        start,
                        count,
                        texture,
                    } => {
                        let bg = match texture {
                            BatchTexture::None => &self.dummy_bg,
                            BatchTexture::Atlas => &self.atlas_bg,
                            BatchTexture::Image(k) => self
                                .images
                                .get(WebImageKey(k))
                                .map_or(&self.dummy_bg, |e| &e.bind_group),
                        };
                        Self::draw_cmd(&pass, qp, bg, &off, ibuf, 6, count, 0, ib_base + start)?;
                    }
                    DrawBatch::PathStencilFill {
                        vert_start,
                        vert_count,
                        cover_instance_idx,
                    } => {
                        Self::draw_cmd(
                            &pass,
                            &self.wind_pipe,
                            &self.dummy_bg,
                            &off,
                            pbuf,
                            vert_count,
                            1,
                            pb_base + vert_start,
                            0,
                        )?;
                        Self::draw_cmd(
                            &pass,
                            &self.cover_pipe,
                            &self.dummy_bg,
                            &off,
                            ibuf,
                            6,
                            1,
                            0,
                            ib_base + cover_instance_idx,
                        )?;
                    }
                }
            }
        }
        let _ = js_call0(&pass, "end")?;
        let cmd = js_call0(&enc, "finish")?;
        let _ = js_call1(&self.queue, "submit", &js_sys::Array::of1(&cmd).into())?;
        Ok(PresentOutcome::PresentedFull)
    }

    fn present_cpu(
        &mut self,
        pixels: &PixelBuffer,
        damage: &[Rect],
    ) -> Result<PresentOutcome, FormaError> {
        (|| -> Result<PresentOutcome, JsValue> {
            let rec = self.cpu_size != (pixels.width, pixels.height)
                || self.cpu_tex.is_none()
                || self.cpu_bg.is_none();
            if rec {
                if let Some(old) = self.cpu_tex.take() {
                    let _ = js_call0(&old, "destroy");
                }
                let (t, v) = Self::create_tex(
                    &self.device,
                    pixels.width,
                    pixels.height,
                    "rgba8unorm",
                    GPU_TEX_BIND | GPU_TEX_DST,
                )?;
                let u = self.ubuf.as_ref().ok_or_else(|| jstr("no ubuf"))?;
                self.cpu_bg = Some(self.make_bg(u, &v)?);
                self.cpu_tex = Some(t);
                self.cpu_size = (pixels.width, pixels.height);
            }
            let full = rec || damage.is_empty();
            if let Some(t) = self.cpu_tex.as_ref() {
                if full {
                    Self::write_tex(
                        &self.queue,
                        t,
                        0,
                        0,
                        pixels.width,
                        pixels.height,
                        &pixels.rgba,
                    )?;
                } else {
                    for r in damage {
                        if let Some((x0, y0, x1, y1, reg)) =
                            pack_damage_region(pixels, *r).map_err(|e| jstr(&e.to_string()))?
                        {
                            Self::write_tex(
                                &self.queue,
                                t,
                                x0 as u32,
                                y0 as u32,
                                (x1 - x0) as u32,
                                (y1 - y0) as u32,
                                &reg,
                            )?;
                        }
                    }
                }
            }
            let ib = instances_to_bytes(&[InstanceQuad {
                bounds: [0.0, 0.0, pixels.width as f32, pixels.height as f32],
                color: [1.0; 4],
                uv_rect: [0.0, 0.0, 1.0, 1.0],
                clip_rect: [0.0, 0.0, -1.0, 0.0],
                params: [QuadKind::Image as u32 as f32, 0.0, 0.0, 0.0],
                ..InstanceQuad::default()
            }]);
            let _ = Self::ensure_buf(
                &self.device,
                &mut self.ibuf,
                &mut self.ibuf_cap,
                ib.len(),
                GPU_BUF_VERTEX | GPU_BUF_DST,
            )?;
            if let Some(u) = self.ubuf.as_ref() {
                Self::write_buf(
                    &self.queue,
                    u,
                    &pack_uniform_chunk((pixels.width as f32, pixels.height as f32), 1.0, &[]),
                )?;
            }
            if let Some(b) = self.ibuf.as_ref() {
                Self::write_buf(&self.queue, b, &ib)?;
            }
            let tv = js_call0(&js_call0(&self.context, "getCurrentTexture")?, "createView")?;
            let (enc, pass) = self.open_pass(&tv, None, true)?;
            let off: JsValue = js_sys::Uint32Array::new_from_slice(&[0]).into();
            if let (Some(bg), Some(ibuf)) = (self.cpu_bg.as_ref(), self.ibuf.as_ref()) {
                Self::draw_cmd(&pass, &self.quad_pipe, bg, &off, ibuf, 6, 1, 0, 0)?;
            }
            let _ = js_call0(&pass, "end")?;
            let cmd = js_call0(&enc, "finish")?;
            let _ = js_call1(&self.queue, "submit", &js_sys::Array::of1(&cmd).into())?;
            Ok(if full {
                PresentOutcome::PresentedFull
            } else {
                PresentOutcome::PresentedPartial {
                    rects: u32::try_from(damage.len()).unwrap_or(u32::MAX),
                }
            })
        })()
        .map_err(js_err)
    }
}

struct WebGl2Presenter {
    gl: WebGl2RenderingContext,
    qprog: Option<WebGlProgram>,
    pprog: Option<WebGlProgram>,
    qvao: Option<WebGlVertexArrayObject>,
    pvao: Option<WebGlVertexArrayObject>,
    ibuf: Option<WebGlBuffer>,
    pbuf: Option<WebGlBuffer>,
    dummy_tex: Option<WebGlTexture>,
    atlas_tex: Option<WebGlTexture>,
    grad_tex: Option<WebGlTexture>,
    cpu_tex: Option<WebGlTexture>,
    cpu_size: (u32, u32),
    uqv: Option<WebGlUniformLocation>,
    uqx: Option<WebGlUniformLocation>,
    uqt: Option<WebGlUniformLocation>,
    uqg: Option<WebGlUniformLocation>,
    upv: Option<WebGlUniformLocation>,
    upx: Option<WebGlUniformLocation>,
    images: BoundedImageCache<WebGlTexture>,
    restored: u32,
}

impl Drop for WebGl2Presenter {
    fn drop(&mut self) {
        self.release();
    }
}

impl WebGl2Presenter {
    fn compile(gl: &WebGl2RenderingContext, ty: u32, src: &str) -> Result<WebGlShader, JsValue> {
        let s = gl.create_shader(ty).ok_or_else(|| jstr("shader"))?;
        gl.shader_source(&s, src);
        gl.compile_shader(&s);
        if !gl
            .get_shader_parameter(&s, WebGl2RenderingContext::COMPILE_STATUS)
            .as_bool()
            .unwrap_or(false)
        {
            let log = gl.get_shader_info_log(&s).unwrap_or_default();
            gl.delete_shader(Some(&s));
            return Err(jstr(&log));
        }
        Ok(s)
    }

    fn link(gl: &WebGl2RenderingContext, vs: &str, fs: &str) -> Result<WebGlProgram, JsValue> {
        let v = Self::compile(gl, WebGl2RenderingContext::VERTEX_SHADER, vs)?;
        let f = match Self::compile(gl, WebGl2RenderingContext::FRAGMENT_SHADER, fs) {
            Ok(s) => s,
            Err(e) => {
                gl.delete_shader(Some(&v));
                return Err(e);
            }
        };
        let p = gl.create_program().ok_or_else(|| jstr("prog"))?;
        gl.attach_shader(&p, &v);
        gl.attach_shader(&p, &f);
        gl.link_program(&p);
        gl.delete_shader(Some(&v));
        gl.delete_shader(Some(&f));
        if !gl
            .get_program_parameter(&p, WebGl2RenderingContext::LINK_STATUS)
            .as_bool()
            .unwrap_or(false)
        {
            let log = gl.get_program_info_log(&p).unwrap_or_default();
            gl.delete_program(Some(&p));
            return Err(jstr(&log));
        }
        Ok(p)
    }

    fn mk_tex(
        gl: &WebGl2RenderingContext,
        w: u32,
        h: u32,
        data: Option<&[u8]>,
    ) -> Result<WebGlTexture, JsValue> {
        let t = gl.create_texture().ok_or_else(|| jstr("tex"))?;
        gl.bind_texture(WebGl2RenderingContext::TEXTURE_2D, Some(&t));
        for (p, v) in [
            (
                WebGl2RenderingContext::TEXTURE_MIN_FILTER,
                WebGl2RenderingContext::LINEAR as i32,
            ),
            (
                WebGl2RenderingContext::TEXTURE_MAG_FILTER,
                WebGl2RenderingContext::LINEAR as i32,
            ),
            (
                WebGl2RenderingContext::TEXTURE_WRAP_S,
                WebGl2RenderingContext::CLAMP_TO_EDGE as i32,
            ),
            (
                WebGl2RenderingContext::TEXTURE_WRAP_T,
                WebGl2RenderingContext::CLAMP_TO_EDGE as i32,
            ),
        ] {
            gl.tex_parameteri(WebGl2RenderingContext::TEXTURE_2D, p, v);
        }
        gl.pixel_storei(WebGl2RenderingContext::UNPACK_FLIP_Y_WEBGL, 0);
        gl.pixel_storei(WebGl2RenderingContext::UNPACK_ALIGNMENT, 1);
        gl.tex_image_2d_with_i32_and_i32_and_i32_and_format_and_type_and_opt_u8_array(
            WebGl2RenderingContext::TEXTURE_2D,
            0,
            WebGl2RenderingContext::RGBA8 as i32,
            w as i32,
            h as i32,
            0,
            WebGl2RenderingContext::RGBA,
            WebGl2RenderingContext::UNSIGNED_BYTE,
            data,
        )?;
        Ok(t)
    }

    fn release(&mut self) {
        for t in self.images.drain_all() {
            self.gl.delete_texture(Some(&t));
        }
        for t in [
            self.dummy_tex.take(),
            self.atlas_tex.take(),
            self.grad_tex.take(),
            self.cpu_tex.take(),
        ]
        .into_iter()
        .flatten()
        {
            self.gl.delete_texture(Some(&t));
        }
        for b in [self.ibuf.take(), self.pbuf.take()].into_iter().flatten() {
            self.gl.delete_buffer(Some(&b));
        }
        for v in [self.qvao.take(), self.pvao.take()].into_iter().flatten() {
            self.gl.delete_vertex_array(Some(&v));
        }
        for p in [self.qprog.take(), self.pprog.take()].into_iter().flatten() {
            self.gl.delete_program(Some(&p));
        }
        self.cpu_size = (0, 0);
    }

    fn rebuild(&mut self, restored: u32) -> Result<(), JsValue> {
        self.release();
        let qp = Self::link(&self.gl, WEBGL2_SCENE_VERT_GLSL, WEBGL2_SCENE_FRAG_GLSL)?;
        let pp = Self::link(&self.gl, WEBGL2_PATH_VERT_GLSL, WEBGL2_PATH_FRAG_GLSL)?;
        let qv = self.gl.create_vertex_array().ok_or_else(|| jstr("qvao"))?;
        let pv = self.gl.create_vertex_array().ok_or_else(|| jstr("pvao"))?;
        let ib = self.gl.create_buffer().ok_or_else(|| jstr("ibuf"))?;
        let pb = self.gl.create_buffer().ok_or_else(|| jstr("pbuf"))?;
        self.gl.bind_vertex_array(Some(&qv));
        self.gl
            .bind_buffer(WebGl2RenderingContext::ARRAY_BUFFER, Some(&ib));
        for loc in 0..8u32 {
            self.gl.enable_vertex_attrib_array(loc);
            self.gl.vertex_attrib_pointer_with_i32(
                loc,
                4,
                WebGl2RenderingContext::FLOAT,
                false,
                INSTANCE_STRIDE as i32,
                (loc * 16) as i32,
            );
            self.gl.vertex_attrib_divisor(loc, 1);
        }
        self.gl.bind_vertex_array(Some(&pv));
        self.gl
            .bind_buffer(WebGl2RenderingContext::ARRAY_BUFFER, Some(&pb));
        self.gl.enable_vertex_attrib_array(0);
        self.gl.vertex_attrib_pointer_with_i32(
            0,
            3,
            WebGl2RenderingContext::FLOAT,
            false,
            PATH_VERT_STRIDE as i32,
            0,
        );
        self.gl.vertex_attrib_divisor(0, 0);
        self.gl.bind_vertex_array(None);
        self.dummy_tex = Some(Self::mk_tex(&self.gl, 1, 1, Some(&[255, 255, 255, 255]))?);
        self.atlas_tex = Some(Self::mk_tex(
            &self.gl,
            u32::from(ATLAS_SIZE),
            u32::from(ATLAS_SIZE),
            None,
        )?);
        self.grad_tex = Some(Self::mk_tex(
            &self.gl,
            u32::from(GRADIENT_LUT_WIDTH),
            u32::from(MAX_GRADIENT_ROWS),
            None,
        )?);
        self.cpu_tex = Some(Self::mk_tex(&self.gl, 1, 1, Some(&[0, 0, 0, 0]))?);
        self.uqv = self.gl.get_uniform_location(&qp, "uv");
        self.uqx = self.gl.get_uniform_location(&qp, "ux");
        self.uqt = self.gl.get_uniform_location(&qp, "ut");
        self.uqg = self.gl.get_uniform_location(&qp, "ug");
        self.upv = self.gl.get_uniform_location(&pp, "uv");
        self.upx = self.gl.get_uniform_location(&pp, "ux");
        self.qprog = Some(qp);
        self.pprog = Some(pp);
        self.qvao = Some(qv);
        self.pvao = Some(pv);
        self.ibuf = Some(ib);
        self.pbuf = Some(pb);
        self.cpu_size = (1, 1);
        self.restored = restored;
        Ok(())
    }

    fn try_attach(canvas: &HtmlCanvasElement, restored: u32) -> Result<Option<Self>, JsValue> {
        let opts = js_obj(&[
            ("stencil", JsValue::TRUE),
            ("alpha", JsValue::TRUE),
            ("premultipliedAlpha", JsValue::TRUE),
        ])?;
        let gl = match canvas.get_context_with_context_options("webgl2", &opts)? {
            Some(c) => match c.dyn_into::<WebGl2RenderingContext>() {
                Ok(g) => g,
                Err(_) => return Ok(None),
            },
            None => return Ok(None),
        };
        let mut p = Self {
            gl,
            qprog: None,
            pprog: None,
            qvao: None,
            pvao: None,
            ibuf: None,
            pbuf: None,
            dummy_tex: None,
            atlas_tex: None,
            grad_tex: None,
            cpu_tex: None,
            cpu_size: (0, 0),
            uqv: None,
            uqx: None,
            uqt: None,
            uqg: None,
            upv: None,
            upx: None,
            images: BoundedImageCache::new(MAX_IMAGE_CACHE_ENTRIES, MAX_IMAGE_CACHE_BYTES),
            restored,
        };
        p.rebuild(restored)?;
        Ok(Some(p))
    }

    fn tex_sub(
        &self,
        tex: Option<&WebGlTexture>,
        x: i32,
        y: i32,
        w: i32,
        h: i32,
        rgba: &[u8],
    ) -> Result<(), JsValue> {
        self.gl
            .bind_texture(WebGl2RenderingContext::TEXTURE_2D, tex);
        self.gl
            .pixel_storei(WebGl2RenderingContext::UNPACK_ALIGNMENT, 1);
        self.gl
            .tex_sub_image_2d_with_i32_and_i32_and_u32_and_type_and_opt_u8_array(
                WebGl2RenderingContext::TEXTURE_2D,
                0,
                x,
                y,
                w,
                h,
                WebGl2RenderingContext::RGBA,
                WebGl2RenderingContext::UNSIGNED_BYTE,
                Some(rgba),
            )
    }

    fn clear_atlas(&self) -> Result<(), JsValue> {
        let s = u32::from(ATLAS_SIZE);
        self.tex_sub(
            self.atlas_tex.as_ref(),
            0,
            0,
            s as i32,
            s as i32,
            &vec![0u8; (s * s * 4) as usize],
        )
    }

    fn upload_atlas(&self, ops: &[GlyphAtlasUpload]) -> Result<(), JsValue> {
        for u in ops {
            if u.width > 0 && u.height > 0 {
                self.tex_sub(
                    self.atlas_tex.as_ref(),
                    i32::from(u.x),
                    i32::from(u.y),
                    i32::from(u.width),
                    i32::from(u.height),
                    &u.rgba,
                )?;
            }
        }
        Ok(())
    }

    fn bind_quad_base(&self, ib: &WebGlBuffer, start: u32) {
        self.gl.bind_vertex_array(self.qvao.as_ref());
        self.gl
            .bind_buffer(WebGl2RenderingContext::ARRAY_BUFFER, Some(ib));
        let off = (start as usize) * INSTANCE_STRIDE;
        for loc in 0..8u32 {
            self.gl.vertex_attrib_pointer_with_i32(
                loc,
                4,
                WebGl2RenderingContext::FLOAT,
                false,
                INSTANCE_STRIDE as i32,
                (off + (loc as usize) * 16) as i32,
            );
        }
    }

    fn use_quad(&self, vp: (f32, f32), xf: &[f32]) {
        self.gl.use_program(self.qprog.as_ref());
        self.gl.uniform2f(self.uqv.as_ref(), vp.0, vp.1);
        self.gl.uniform4fv_with_f32_array(self.uqx.as_ref(), xf);
        self.gl.uniform1i(self.uqt.as_ref(), 0);
        self.gl.uniform1i(self.uqg.as_ref(), 1);
    }

    fn present_scene(
        &mut self,
        compiled: &CompiledScene,
        logical_vp: (f32, f32),
        vp_px: (u32, u32),
        restored: u32,
        clear_first: bool,
        counters: &mut WebPresentCounters,
    ) -> Result<(PresentOutcome, bool), JsValue> {
        let mut did = false;
        if self.restored != restored || self.qprog.is_none() {
            self.rebuild(restored)?;
            did = true;
        }
        if compiled.grad_rows_used > 0 && !compiled.grad_lut_rgba.is_empty() {
            let n = usize::from(GRADIENT_LUT_WIDTH) * usize::from(compiled.grad_rows_used) * 4;
            self.tex_sub(
                self.grad_tex.as_ref(),
                0,
                0,
                i32::from(GRADIENT_LUT_WIDTH),
                i32::from(compiled.grad_rows_used),
                &compiled.grad_lut_rgba[..n],
            )?;
        }
        for (k, img) in &compiled.referenced_images {
            let k = *k;
            if self.images.get(WebImageKey(k)).is_some() {
                counters.image_cache_hits = counters.image_cache_hits.saturating_add(1);
                continue;
            }
            let t = Self::mk_tex(&self.gl, img.width, img.height, Some(&img.rgba))?;
            for old in self.images.insert(WebImageKey(k), img.rgba.len(), t) {
                self.gl.delete_texture(Some(&old));
            }
            counters.image_cache_uploads = counters.image_cache_uploads.saturating_add(1);
        }
        if clear_first || did {
            self.clear_atlas()?;
        }
        if let Some(p0) = compiled.atlas_pages.first() {
            self.upload_atlas(&p0.uploads)?;
        }

        self.gl.viewport(0, 0, vp_px.0 as i32, vp_px.1 as i32);
        self.gl.clear_color(0.0, 0.0, 0.0, 0.0);
        self.gl.clear_stencil(0);
        self.gl.clear(
            WebGl2RenderingContext::COLOR_BUFFER_BIT | WebGl2RenderingContext::STENCIL_BUFFER_BIT,
        );
        self.gl.disable(WebGl2RenderingContext::CULL_FACE);
        self.gl.disable(WebGl2RenderingContext::DEPTH_TEST);
        self.gl.enable(WebGl2RenderingContext::BLEND);
        self.gl.blend_func(
            WebGl2RenderingContext::ONE,
            WebGl2RenderingContext::ONE_MINUS_SRC_ALPHA,
        );
        self.gl.active_texture(WebGl2RenderingContext::TEXTURE1);
        self.gl
            .bind_texture(WebGl2RenderingContext::TEXTURE_2D, self.grad_tex.as_ref());
        self.gl.active_texture(WebGl2RenderingContext::TEXTURE0);
        let ib = self.ibuf.clone().ok_or_else(|| jstr("no ibuf"))?;
        let pb = self.pbuf.clone().ok_or_else(|| jstr("no pbuf"))?;

        for chunk in chunk_scene_for_uniform_transforms(compiled, MAX_GPU_TRANSFORMS) {
            let xf = pack_webgl2_transforms(&chunk.transforms);
            let i_bytes = instances_to_bytes(&chunk.instances);
            if !i_bytes.is_empty() {
                self.gl
                    .bind_buffer(WebGl2RenderingContext::ARRAY_BUFFER, Some(&ib));
                self.gl.buffer_data_with_u8_array(
                    WebGl2RenderingContext::ARRAY_BUFFER,
                    &i_bytes,
                    WebGl2RenderingContext::STREAM_DRAW,
                );
            }
            let p_bytes = path_vertices_to_bytes(&chunk.path_vertices);
            if !p_bytes.is_empty() {
                self.gl
                    .bind_buffer(WebGl2RenderingContext::ARRAY_BUFFER, Some(&pb));
                self.gl.buffer_data_with_u8_array(
                    WebGl2RenderingContext::ARRAY_BUFFER,
                    &p_bytes,
                    WebGl2RenderingContext::STREAM_DRAW,
                );
            }
            for batch in chunk.batches {
                match batch {
                    DrawBatch::NextAtlasPage { page_index } => {
                        self.clear_atlas()?;
                        if let Some(pg) = compiled.atlas_pages.get(page_index as usize) {
                            self.upload_atlas(&pg.uploads)?;
                        }
                    }
                    DrawBatch::Quads {
                        start,
                        count,
                        texture,
                    } => {
                        self.gl.disable(WebGl2RenderingContext::STENCIL_TEST);
                        self.gl.color_mask(true, true, true, true);
                        self.use_quad(logical_vp, &xf);
                        let t = match texture {
                            BatchTexture::None => self.dummy_tex.as_ref(),
                            BatchTexture::Atlas => self.atlas_tex.as_ref(),
                            BatchTexture::Image(k) => {
                                self.images.get(WebImageKey(k)).or(self.dummy_tex.as_ref())
                            }
                        };
                        self.gl.bind_texture(WebGl2RenderingContext::TEXTURE_2D, t);
                        self.bind_quad_base(&ib, start);
                        self.gl.draw_arrays_instanced(
                            WebGl2RenderingContext::TRIANGLES,
                            0,
                            6,
                            count as i32,
                        );
                    }
                    DrawBatch::PathStencilFill {
                        vert_start,
                        vert_count,
                        cover_instance_idx,
                    } => {
                        self.gl.enable(WebGl2RenderingContext::STENCIL_TEST);
                        self.gl.color_mask(false, false, false, false);
                        self.gl
                            .stencil_func(WebGl2RenderingContext::ALWAYS, 0, 0xFF);
                        self.gl.stencil_op_separate(
                            WebGl2RenderingContext::FRONT,
                            WebGl2RenderingContext::KEEP,
                            WebGl2RenderingContext::KEEP,
                            WebGl2RenderingContext::INCR_WRAP,
                        );
                        self.gl.stencil_op_separate(
                            WebGl2RenderingContext::BACK,
                            WebGl2RenderingContext::KEEP,
                            WebGl2RenderingContext::KEEP,
                            WebGl2RenderingContext::DECR_WRAP,
                        );
                        self.gl.use_program(self.pprog.as_ref());
                        self.gl
                            .uniform2f(self.upv.as_ref(), logical_vp.0, logical_vp.1);
                        self.gl.uniform4fv_with_f32_array(self.upx.as_ref(), &xf);
                        self.gl.bind_vertex_array(self.pvao.as_ref());
                        self.gl.draw_arrays(
                            WebGl2RenderingContext::TRIANGLES,
                            vert_start as i32,
                            vert_count as i32,
                        );

                        self.gl.color_mask(true, true, true, true);
                        self.gl
                            .stencil_func(WebGl2RenderingContext::NOTEQUAL, 0, 0xFF);
                        self.gl.stencil_op(
                            WebGl2RenderingContext::ZERO,
                            WebGl2RenderingContext::ZERO,
                            WebGl2RenderingContext::ZERO,
                        );
                        self.use_quad(logical_vp, &xf);
                        self.gl.bind_texture(
                            WebGl2RenderingContext::TEXTURE_2D,
                            self.dummy_tex.as_ref(),
                        );
                        self.bind_quad_base(&ib, cover_instance_idx);
                        self.gl
                            .draw_arrays_instanced(WebGl2RenderingContext::TRIANGLES, 0, 6, 1);
                        self.gl.disable(WebGl2RenderingContext::STENCIL_TEST);
                    }
                }
            }
        }
        Ok((PresentOutcome::PresentedFull, did))
    }

    fn present_cpu(
        &mut self,
        pixels: &PixelBuffer,
        damage: &[Rect],
        restored: u32,
    ) -> Result<(PresentOutcome, bool), JsValue> {
        let mut did = false;
        if self.restored != restored || self.qprog.is_none() {
            self.rebuild(restored)?;
            did = true;
        }
        let full = self.cpu_size != (pixels.width, pixels.height) || damage.is_empty();
        self.gl.active_texture(WebGl2RenderingContext::TEXTURE0);
        self.gl
            .bind_texture(WebGl2RenderingContext::TEXTURE_2D, self.cpu_tex.as_ref());
        self.gl
            .pixel_storei(WebGl2RenderingContext::UNPACK_ALIGNMENT, 1);
        if full {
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
                )?;
            self.cpu_size = (pixels.width, pixels.height);
        } else {
            for r in damage {
                if let Some((x0, y0, x1, y1, reg)) =
                    pack_damage_region(pixels, *r).map_err(|e| jstr(&e.to_string()))?
                {
                    self.tex_sub(
                        self.cpu_tex.as_ref(),
                        x0 as i32,
                        y0 as i32,
                        (x1 - x0) as i32,
                        (y1 - y0) as i32,
                        &reg,
                    )?;
                }
            }
        }
        let ib = self.ibuf.clone().ok_or_else(|| jstr("no ibuf"))?;
        let bytes = instances_to_bytes(&[InstanceQuad {
            bounds: [0.0, 0.0, pixels.width as f32, pixels.height as f32],
            color: [1.0; 4],
            uv_rect: [0.0, 0.0, 1.0, 1.0],
            clip_rect: [0.0, 0.0, -1.0, 0.0],
            params: [QuadKind::Image as u32 as f32, 0.0, 0.0, 0.0],
            ..InstanceQuad::default()
        }]);
        self.gl
            .bind_buffer(WebGl2RenderingContext::ARRAY_BUFFER, Some(&ib));
        self.gl.buffer_data_with_u8_array(
            WebGl2RenderingContext::ARRAY_BUFFER,
            &bytes,
            WebGl2RenderingContext::STREAM_DRAW,
        );
        self.gl
            .viewport(0, 0, pixels.width as i32, pixels.height as i32);
        self.gl.clear_color(0.0, 0.0, 0.0, 0.0);
        self.gl.clear(WebGl2RenderingContext::COLOR_BUFFER_BIT);
        self.gl.disable(WebGl2RenderingContext::STENCIL_TEST);
        self.gl.enable(WebGl2RenderingContext::BLEND);
        self.gl.blend_func(
            WebGl2RenderingContext::ONE,
            WebGl2RenderingContext::ONE_MINUS_SRC_ALPHA,
        );
        self.gl.active_texture(WebGl2RenderingContext::TEXTURE1);
        self.gl
            .bind_texture(WebGl2RenderingContext::TEXTURE_2D, self.grad_tex.as_ref());
        self.gl.active_texture(WebGl2RenderingContext::TEXTURE0);
        self.use_quad(
            (pixels.width as f32, pixels.height as f32),
            &pack_webgl2_transforms(&[]),
        );
        self.bind_quad_base(&ib, 0);
        self.gl
            .draw_arrays_instanced(WebGl2RenderingContext::TRIANGLES, 0, 6, 1);
        let out = if full {
            PresentOutcome::PresentedFull
        } else {
            PresentOutcome::PresentedPartial {
                rects: u32::try_from(damage.len()).unwrap_or(u32::MAX),
            }
        };
        Ok((out, did))
    }
}

#[cfg(feature = "cpu")]
#[derive(Clone, Debug, PartialEq, Eq, PartialOrd, Ord)]
struct LocalGlyphKey {
    font_id: u64,
    font_index: u32,
    glyph_id: u32,
    size_bits: u32,
    subpixel_x: u8,
    color_key: u32,
    variations: Vec<i16>,
}

#[cfg(feature = "cpu")]
struct TargetGlyphAtlas<'a> {
    rasterizer: &'a mut forma_render::glyph_atlas::GlyphCellRasterizer,
    packer: &'a mut ShelfAtlasPacker,
    map: &'a mut BTreeMap<LocalGlyphKey, (u32, AtlasGlyphEntry)>,
    page_epoch: &'a mut u32,
    scale_factor: f32,
}

#[cfg(feature = "cpu")]
fn quantize_subpixel_x(x: f32) -> u8 {
    if !x.is_finite() {
        return 0;
    }
    let f = x.fract();
    (((if f < 0.0 { f + 1.0 } else { f }) * 4.0).round() as u8).min(3)
}

#[cfg(feature = "cpu")]
impl GlyphAtlasLookup for TargetGlyphAtlas<'_> {
    fn lookup_or_insert(
        &mut self,
        run: &GlyphRunData,
        glyph: PositionedGlyph,
        counters: &mut WebPresentCounters,
    ) -> Result<AtlasLookupResult, FormaError> {
        let dpr = if self.scale_factor.is_finite() && self.scale_factor > 0.0 {
            self.scale_factor
        } else {
            1.0
        };
        let eff = (run.font_size * dpr).min(forma_render::glyph_atlas::MAX_CACHED_FONT_SIZE);
        let scale = run.font_size / eff.max(0.01);
        let sx = if run.is_color {
            forma_render::glyph_atlas::SUBPIXEL_COLR
        } else {
            quantize_subpixel_x(glyph.x * dpr)
        };
        let ck = if run.is_color {
            u32::from_be_bytes([run.rgba[0], run.rgba[1], run.rgba[2], 255])
        } else {
            0
        };
        let vars: Vec<i16> = run
            .variations
            .iter()
            .map(|&(_, v)| {
                (if v.is_finite() {
                    v.clamp(-1.0, 1.0)
                } else {
                    0.0
                } * 16_384.0)
                    .round() as i16
            })
            .collect();
        let key = LocalGlyphKey {
            font_id: run.font_id,
            font_index: run.font_index,
            glyph_id: glyph.glyph_id,
            size_bits: if eff == 0.0 { 0 } else { eff.to_bits() },
            subpixel_x: sx,
            color_key: ck,
            variations: vars,
        };
        if let Some(&(ep, e)) = self.map.get(&key)
            && ep == *self.page_epoch
        {
            counters.glyph_atlas_hits = counters.glyph_atlas_hits.saturating_add(1);
            return Ok(if e.width == 0 || e.height == 0 {
                AtlasLookupResult::Empty
            } else {
                AtlasLookupResult::Hit(AtlasGlyphEntry { scale, ..e })
            });
        }
        counters.glyph_atlas_misses = counters.glyph_atlas_misses.saturating_add(1);
        let Ok(cell) = self.rasterizer.rasterize(
            run.font_id,
            run.font_index,
            glyph.glyph_id,
            eff,
            sx,
            &run.variations,
            run.is_color,
            run.rgba,
        ) else {
            return Ok(AtlasLookupResult::Empty);
        };
        if cell.width == 0 || cell.height == 0 {
            self.map.insert(
                key,
                (
                    *self.page_epoch,
                    AtlasGlyphEntry {
                        x: 0,
                        y: 0,
                        width: 0,
                        height: 0,
                        offset_x: 0,
                        offset_y: 0,
                        scale: 1.0,
                    },
                ),
            );
            return Ok(AtlasLookupResult::Empty);
        }
        let mut reset = false;
        let (x, y) = match self.packer.alloc(cell.width, cell.height) {
            Some(p) => p,
            None => {
                self.packer.reset();
                self.map.clear();
                *self.page_epoch = self.page_epoch.saturating_add(1);
                counters.glyph_atlas_evictions = counters.glyph_atlas_evictions.saturating_add(1);
                reset = true;
                self.packer.alloc(cell.width, cell.height).ok_or_else(|| {
                    FormaError::InvalidOperation {
                        reason: String::from("glyph exceeds atlas"),
                    }
                })?
            }
        };
        let entry = AtlasGlyphEntry {
            x,
            y,
            width: cell.width,
            height: cell.height,
            offset_x: cell.offset_x,
            offset_y: cell.offset_y,
            scale,
        };
        self.map.insert(key, (*self.page_epoch, entry));
        counters.glyph_atlas_uploads = counters.glyph_atlas_uploads.saturating_add(1);
        let upload = GlyphAtlasUpload {
            x,
            y,
            width: cell.width,
            height: cell.height,
            rgba: cell.rgba,
        };
        Ok(if reset {
            AtlasLookupResult::ResetAndMiss { entry, upload }
        } else {
            AtlasLookupResult::Miss { entry, upload }
        })
    }
}

enum WebCanvasBackendImpl {
    Uninitialized,
    WebGpu(WebGpuPresenter),
    WebGl2(WebGl2Presenter),
    Canvas2d(CanvasRenderingContext2d),
}

/// 同步探测浏览器是否存在 `navigator.gpu`。
#[must_use]
pub fn probe_webgpu_available() -> bool {
    web_sys::window()
        .and_then(|w| js_get(&w, "navigator").ok())
        .filter(|n| !n.is_null() && !n.is_undefined())
        .and_then(|n| js_get(&n, "gpu").ok())
        .is_some_and(|g| !g.is_null() && !g.is_undefined())
}

/// 延迟获取上下文的 Web 呈现目标（`WebGPU` → `WebGL2` → `Canvas2d`）。
pub struct WebGpuCanvasTarget {
    canvas: HtmlCanvasElement,
    window: Option<WindowId>,
    context_loss: Rc<RefCell<crate::web::ContextLossState>>,
    listeners: Vec<ListenerEntry>,
    webgpu_detected: bool,
    negotiation: WebNegotiationState,
    backend_impl: WebCanvasBackendImpl,
    counters: WebPresentCounters,
    #[cfg(feature = "cpu")]
    glyph_rasterizer: forma_render::glyph_atlas::GlyphCellRasterizer,
    #[cfg(feature = "cpu")]
    glyph_packer: ShelfAtlasPacker,
    #[cfg(feature = "cpu")]
    glyph_map: BTreeMap<LocalGlyphKey, (u32, AtlasGlyphEntry)>,
    #[cfg(feature = "cpu")]
    atlas_page_epoch: u32,
    #[cfg(feature = "cpu")]
    atlas_dirty_clear: bool,
}

impl Drop for WebGpuCanvasTarget {
    fn drop(&mut self) {
        self.backend_impl = WebCanvasBackendImpl::Uninitialized;
        remove_listeners(&mut self.listeners);
    }
}

impl WebGpuCanvasTarget {
    /// 绑定画布并挂载上下文丢失监听。
    ///
    /// # Errors
    /// 找不到画布或监听器注册失败时返回 `JsValue`。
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
            negotiation: WebNegotiationState::default(),
            backend_impl: WebCanvasBackendImpl::Uninitialized,
            counters: WebPresentCounters::default(),
            #[cfg(feature = "cpu")]
            glyph_rasterizer: forma_render::glyph_atlas::GlyphCellRasterizer::new(),
            #[cfg(feature = "cpu")]
            glyph_packer: ShelfAtlasPacker::new(ATLAS_SIZE, ATLAS_SIZE, ATLAS_PADDING),
            #[cfg(feature = "cpu")]
            glyph_map: BTreeMap::new(),
            #[cfg(feature = "cpu")]
            atlas_page_epoch: 0,
            #[cfg(feature = "cpu")]
            atlas_dirty_clear: true,
        })
    }

    /// 异步执行后端协商（`WebGPU` → `WebGL2` → `Canvas2d`）。
    pub async fn negotiate_backend(&mut self) -> crate::web::WebCanvasBackend {
        let current_slot = self.negotiation.slot;
        let was_lost_gpu = self.is_context_lost()
            && matches!(
                current_slot,
                WebNegotiationSlot::WebGpu | WebNegotiationSlot::WebGl2
            );
        let WebNegotiationPlan::Run(tiers) = self.negotiation.plan(self.is_context_lost()) else {
            return self.active_backend();
        };
        let prior_loss = was_lost_gpu.then(|| self.last_context_loss_message());
        if was_lost_gpu && current_slot == WebNegotiationSlot::WebGpu {
            // Destroy lost WebGPU presenter before probing fallback tiers.
            self.backend_impl = WebCanvasBackendImpl::Uninitialized;
        }
        let target_restored = self
            .context_restored_count()
            .saturating_add(u32::from(was_lost_gpu));
        let mut pending_impl = None;
        let mut outcomes = Vec::with_capacity(tiers.len());
        for &tier in tiers {
            match tier {
                crate::web::WebCanvasBackend::WebGpu => {
                    match WebGpuPresenter::negotiate(&self.canvas, &self.context_loss).await {
                        Ok(Some(p)) => {
                            pending_impl = Some(WebCanvasBackendImpl::WebGpu(p));
                            outcomes.push((tier, WebTierOutcome::Ready));
                            break;
                        }
                        Ok(None) => outcomes.push((tier, WebTierOutcome::Unavailable)),
                        Err(e) => outcomes.push((tier, WebTierOutcome::Error(js_value_string(&e)))),
                    }
                }
                crate::web::WebCanvasBackend::WebGl2 => {
                    match WebGl2Presenter::try_attach(&self.canvas, target_restored) {
                        Ok(Some(p)) => {
                            pending_impl = Some(WebCanvasBackendImpl::WebGl2(p));
                            outcomes.push((tier, WebTierOutcome::Ready));
                            break;
                        }
                        Ok(None) => outcomes.push((tier, WebTierOutcome::Unavailable)),
                        Err(e) => outcomes.push((tier, WebTierOutcome::Error(js_value_string(&e)))),
                    }
                }
                crate::web::WebCanvasBackend::Canvas2d => match acquire_canvas_2d(&self.canvas) {
                    Ok(c) => {
                        pending_impl = Some(WebCanvasBackendImpl::Canvas2d(c));
                        outcomes.push((tier, WebTierOutcome::Ready));
                        break;
                    }
                    Err(e) => outcomes.push((tier, WebTierOutcome::Error(js_value_string(&e)))),
                },
            }
        }
        let res = fold_web_negotiation_outcomes(current_slot, was_lost_gpu, prior_loss, &outcomes);
        if let Some(next_impl) = pending_impl {
            self.backend_impl = next_impl;
            #[cfg(feature = "cpu")]
            if was_lost_gpu && res.next_slot == WebNegotiationSlot::WebGl2 {
                self.invalidate_atlas();
            }
        } else if res.next_slot == WebNegotiationSlot::Uninitialized {
            self.backend_impl = WebCanvasBackendImpl::Uninitialized;
        }
        if let Ok(mut loss) = self.context_loss.try_borrow_mut() {
            self.negotiation.apply_result(res, &mut loss);
        } else {
            self.negotiation.slot = res.next_slot;
            self.negotiation.active_backend = res.active_backend;
            self.negotiation.implicit_canvas2d_from_cpu = res.implicit_canvas2d_from_cpu;
            self.negotiation.last_negotiation_error = res.last_negotiation_error;
        }
        self.active_backend()
    }

    /// 呈现统计快照。
    #[must_use]
    pub const fn present_counters(&self) -> WebPresentCounters {
        self.counters
    }
    /// 重置呈现统计。
    pub fn reset_present_counters(&mut self) {
        self.counters = WebPresentCounters::default();
    }
    /// 是否探测到 `navigator.gpu`。
    #[must_use]
    pub const fn webgpu_detected(&self) -> bool {
        self.webgpu_detected
    }
    /// 当前激活后端。
    #[must_use]
    pub const fn active_backend(&self) -> crate::web::WebCanvasBackend {
        self.negotiation.active_backend
    }
    /// 最近一次协商阶段记录的错误（若无则返回 `None`）。
    #[must_use]
    pub fn last_negotiation_error(&self) -> Option<&str> {
        self.negotiation.last_negotiation_error.as_deref()
    }
    /// 尚未协商时是否曾以临时 Canvas2D 呈现 `CpuPixels`（仍允许后续 `negotiate_backend` 升级）。
    #[must_use]
    pub const fn implicit_canvas2d_from_cpu(&self) -> bool {
        self.negotiation.implicit_canvas2d_from_cpu
    }
    /// 设置后备画布像素尺寸。
    pub fn set_backing_size(&self, w: u32, h: u32) {
        self.canvas.set_width(w.max(1));
        self.canvas.set_height(h.max(1));
    }
    /// 底层 `<canvas>` 引用。
    #[must_use]
    pub fn canvas(&self) -> &HtmlCanvasElement {
        &self.canvas
    }
    /// 是否处于上下文丢失状态。
    #[must_use]
    pub fn is_context_lost(&self) -> bool {
        self.context_loss.borrow().is_lost()
    }
    /// 累计上下文恢复次数。
    #[must_use]
    pub fn context_restored_count(&self) -> u32 {
        self.context_loss.borrow().restored_count()
    }
    /// 读取并清除恢复标记。
    #[must_use]
    pub fn take_context_restored(&self) -> bool {
        self.context_loss.borrow_mut().take_restored()
    }
    /// 最近上下文丢失消息。
    #[must_use]
    pub fn last_context_loss_message(&self) -> String {
        self.context_loss.borrow().last_message()
    }

    #[cfg(feature = "cpu")]
    fn invalidate_atlas(&mut self) {
        self.glyph_packer.reset();
        self.glyph_map.clear();
        self.atlas_page_epoch = self.atlas_page_epoch.saturating_add(1);
        self.atlas_dirty_clear = true;
        self.counters.glyph_atlas_evictions = self.counters.glyph_atlas_evictions.saturating_add(1);
    }
}

impl PresentTarget for WebGpuCanvasTarget {
    fn size(&self, window: WindowId) -> Option<Size<f32>> {
        canvas_size_for_window(self.window, window, &self.canvas)
    }

    fn supports_scene_direct(&self) -> bool {
        cfg!(feature = "cpu")
            && matches!(
                self.active_backend(),
                crate::web::WebCanvasBackend::WebGpu | crate::web::WebCanvasBackend::WebGl2
            )
            && !self.is_context_lost()
            && !matches!(
                self.backend_impl,
                WebCanvasBackendImpl::Uninitialized | WebCanvasBackendImpl::Canvas2d(_)
            )
    }

    fn register_font_bytes(&mut self, font_id: u64, bytes: Arc<[u8]>) -> Result<(), FormaError> {
        #[cfg(feature = "cpu")]
        {
            // Match CpuBackend replacement semantics: never skip on `has_font(font_id)`.
            if self.glyph_rasterizer.register_font_bytes(font_id, bytes)? {
                self.invalidate_atlas();
            }
            Ok(())
        }
        #[cfg(not(feature = "cpu"))]
        {
            let _ = (font_id, bytes);
            Ok(())
        }
    }

    fn present_frame(
        &mut self,
        window: WindowId,
        frame: PresentFrame,
    ) -> Result<PresentOutcome, FormaError> {
        if self.is_context_lost() {
            return Err(cap_err("context lost"));
        }
        match frame {
            PresentFrame::CpuPixels { pixels, damage } => {
                validate_frame_input(self.window, window, &self.canvas, &pixels)?;
                self.window = Some(window);
                if matches!(self.backend_impl, WebCanvasBackendImpl::Uninitialized) {
                    let c = acquire_canvas_2d(&self.canvas).map_err(js_err)?;
                    let _ = self.negotiation.on_cpu_pixels_present();
                    self.counters.cpu_pixels_uploads =
                        self.counters.cpu_pixels_uploads.saturating_add(1);
                    self.counters.cpu_pixels_bytes_uploaded = self
                        .counters
                        .cpu_pixels_bytes_uploaded
                        .saturating_add(pixels.rgba.len() as u64);
                    return present_canvas2d(&c, &pixels, &damage);
                }
                self.counters.cpu_pixels_uploads =
                    self.counters.cpu_pixels_uploads.saturating_add(1);
                self.counters.cpu_pixels_bytes_uploaded = self
                    .counters
                    .cpu_pixels_bytes_uploaded
                    .saturating_add(pixels.rgba.len() as u64);
                let rc = self.context_restored_count();
                match &mut self.backend_impl {
                    WebCanvasBackendImpl::WebGpu(p) => p.present_cpu(&pixels, &damage),
                    WebCanvasBackendImpl::WebGl2(p) => {
                        let (out, did) = p.present_cpu(&pixels, &damage, rc).map_err(js_err)?;
                        #[cfg(feature = "cpu")]
                        if did {
                            self.invalidate_atlas();
                        }
                        #[cfg(not(feature = "cpu"))]
                        let _ = did;
                        Ok(out)
                    }
                    WebCanvasBackendImpl::Canvas2d(c) => present_canvas2d(c, &pixels, &damage),
                    WebCanvasBackendImpl::Uninitialized => Err(cap_err("uninitialized")),
                }
            }
            PresentFrame::SceneDirect {
                scene,
                viewport,
                scale_factor,
                ..
            } => {
                #[cfg(not(feature = "cpu"))]
                {
                    let _ = (scene, viewport, scale_factor);
                    Err(cap_err("cpu feature required"))
                }
                #[cfg(feature = "cpu")]
                {
                    if !self.supports_scene_direct() {
                        return Err(cap_err("SceneDirect unsupported"));
                    }
                    let vp_px = validate_scene_frame_input(
                        self.window,
                        window,
                        self.canvas.width(),
                        self.canvas.height(),
                        viewport,
                        scale_factor,
                    )?;
                    self.window = Some(window);
                    let rc = self.context_restored_count();
                    if let WebCanvasBackendImpl::WebGl2(p) = &self.backend_impl
                        && p.restored != rc
                    {
                        self.invalidate_atlas();
                    }
                    let mut atlas = TargetGlyphAtlas {
                        rasterizer: &mut self.glyph_rasterizer,
                        packer: &mut self.glyph_packer,
                        map: &mut self.glyph_map,
                        page_epoch: &mut self.atlas_page_epoch,
                        scale_factor,
                    };
                    let compiled = compile_scene_frame(
                        &scene,
                        vp_px,
                        scale_factor,
                        &mut atlas,
                        &mut self.counters,
                    )?;
                    let clear_first = core::mem::take(&mut self.atlas_dirty_clear);
                    let lvp = (viewport.width, viewport.height);
                    let out = match &mut self.backend_impl {
                        WebCanvasBackendImpl::WebGpu(p) => match p.present_scene(
                            &compiled,
                            lvp,
                            vp_px,
                            scale_factor,
                            clear_first,
                            &mut self.counters,
                        ) {
                            Ok(o) => o,
                            Err(e) => {
                                self.atlas_dirty_clear |= clear_first;
                                self.invalidate_atlas();
                                return Err(js_err(e));
                            }
                        },
                        WebCanvasBackendImpl::WebGl2(p) => {
                            let (o, did) = match p.present_scene(
                                &compiled,
                                lvp,
                                vp_px,
                                rc,
                                clear_first,
                                &mut self.counters,
                            ) {
                                Ok(pair) => pair,
                                Err(e) => {
                                    self.atlas_dirty_clear |= clear_first;
                                    self.invalidate_atlas();
                                    return Err(js_err(e));
                                }
                            };
                            if did {
                                self.invalidate_atlas();
                            }
                            o
                        }
                        _ => return Err(cap_err("SceneDirect unavailable")),
                    };
                    self.counters.scene_direct_frames =
                        self.counters.scene_direct_frames.saturating_add(1);
                    Ok(out)
                }
            }
        }
    }
}
