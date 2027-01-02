//! Concrete `ADR-026` `web-slim` Core Web Runtime probe (`wasm32`, zero `forma-workbench` /
//! zero `serde_json` / zero embedded fonts).
//!
//! Deliberately links and exercises the real runtime surface:
//! - [`forma_platform::web::WebGpuCanvasTarget`] (`PresentFrame::SceneDirect`)
//! - [`forma_render::glyph_atlas::GlyphCellRasterizer`]
//! - [`forma_platform::web::worker::BrowserWorkerTransport`] + [`forma_runtime::WorkerComputePool`]
//!
//! Build:
//! `cargo build -p forma-shell-web-demo --example web_slim_probe --no-default-features --features web-slim-probe --profile release-small --target wasm32-unknown-unknown`

#[cfg(target_arch = "wasm32")]
mod probe {
    use std::cell::RefCell;
    use std::rc::Rc;
    use std::sync::Arc;

    use forma_kernel::{
        GlyphRunData, Paint, Path, PositionedGlyph, RecordedSceneFrame, Rect, SceneItem, Stroke,
    };
    use forma_platform::web::WebGpuCanvasTarget;
    use forma_platform::web::worker::{
        BrowserWorkerTransport, probe_web_compute_capabilities, run_worker_task_promise,
    };
    use forma_render::glyph_atlas::GlyphCellRasterizer;
    use forma_runtime::{PresentFrame, PresentTarget, Size, WindowId, WorkerComputePool};
    use wasm_bindgen::JsValue;
    use wasm_bindgen::prelude::wasm_bindgen;

    thread_local! {
        static TARGET: RefCell<Option<WebGpuCanvasTarget>> = const { RefCell::new(None) };
        static POOL: RefCell<Option<Rc<RefCell<WorkerComputePool<BrowserWorkerTransport>>>>> =
            const { RefCell::new(None) };
    }

    #[wasm_bindgen]
    pub fn probe_attach(canvas_id: &str) -> Result<bool, JsValue> {
        let target = WebGpuCanvasTarget::attach(canvas_id)?;
        let _ = GlyphCellRasterizer::new();
        let slim = forma_platform::web::WEB_SLIM_ENABLED;
        TARGET.with(|cell| *cell.borrow_mut() = Some(target));
        Ok(slim)
    }

    #[wasm_bindgen]
    pub fn probe_present_scene(font_bytes: &[u8]) -> Result<u64, JsValue> {
        let mut path = Path::new();
        path.move_to(10.0, 10.0);
        path.line_to(40.0, 10.0);
        path.line_to(25.0, 40.0);
        path.close();

        let scene = Arc::new(RecordedSceneFrame {
            frame_index: 1,
            items: vec![
                SceneItem::Rect {
                    rect: Rect {
                        x: 0.0,
                        y: 0.0,
                        width: 320.0,
                        height: 240.0,
                    },
                    rgba: [255, 255, 255, 255],
                    clip: None,
                },
                SceneItem::RoundedRect {
                    rect: Rect {
                        x: 16.0,
                        y: 16.0,
                        width: 120.0,
                        height: 48.0,
                    },
                    radii: [8.0; 4],
                    fill: Paint::LinearGradient {
                        start: (16.0, 16.0),
                        end: (136.0, 64.0),
                        stops: vec![(0.0, [30, 64, 175, 255]), (1.0, [56, 189, 248, 255])],
                    },
                    border: Some(Stroke {
                        width: 1.0,
                        color: [15, 23, 42, 255],
                    }),
                    clip: None,
                },
                SceneItem::Path {
                    path,
                    rgba: [220, 38, 38, 255],
                    clip: None,
                },
                SceneItem::GlyphRun {
                    run: GlyphRunData {
                        font_id: 1,
                        font_index: 0,
                        font_size: 16.0,
                        rgba: [15, 23, 42, 255],
                        is_color: false,
                        variations: Vec::new(),
                        glyphs: vec![PositionedGlyph {
                            glyph_id: 36,
                            x: 24.0,
                            y: 44.0,
                        }],
                    },
                    bounds: Rect {
                        x: 20.0,
                        y: 28.0,
                        width: 40.0,
                        height: 24.0,
                    },
                    clip: None,
                },
            ],
        });

        TARGET.with(|cell| {
            let mut slot = cell.borrow_mut();
            let target = slot
                .as_mut()
                .ok_or_else(|| JsValue::from_str("probe target uninitialized"))?;
            if !font_bytes.is_empty() {
                target
                    .register_font_bytes(1, Arc::from(font_bytes))
                    .map_err(|e| JsValue::from_str(&format!("{e:?}")))?;
            }
            let _ = target
                .present_frame(
                    WindowId(1),
                    PresentFrame::SceneDirect {
                        scene,
                        damage: Vec::new(),
                        viewport: Size {
                            width: 320.0,
                            height: 240.0,
                        },
                        scale_factor: 1.0,
                    },
                )
                .map_err(|e| JsValue::from_str(&format!("{e:?}")))?;
            Ok(target.present_counters().scene_direct_frames)
        })
    }

    #[wasm_bindgen]
    pub fn probe_worker_echo(payload: &[u8]) -> js_sys::Promise {
        let caps = probe_web_compute_capabilities();
        if !caps.worker_supported {
            return js_sys::Promise::reject(&JsValue::from_str("worker-api-unavailable"));
        }
        let pool = POOL.with(|cell| {
            if let Some(existing) = cell.borrow().as_ref() {
                return Ok(Rc::clone(existing));
            }
            let transport = BrowserWorkerTransport::new_default(1)
                .map_err(|e| JsValue::from_str(&format!("{e:?}")))?;
            let pool = WorkerComputePool::new(transport, 1, 4)
                .map_err(|e| JsValue::from_str(&format!("{e:?}")))?;
            let rc = Rc::new(RefCell::new(pool));
            *cell.borrow_mut() = Some(Rc::clone(&rc));
            Ok(rc)
        });
        match pool {
            Ok(p) => run_worker_task_promise(&p, "echo", payload, false, 2000),
            Err(e) => js_sys::Promise::reject(&e),
        }
    }
}

#[allow(dead_code)]
fn main() {}
