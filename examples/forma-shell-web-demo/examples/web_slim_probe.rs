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

    /// Exercise dynamic external font-pack shaping and BiDi `CaretAffinity` navigation in `wasm32`
    /// (`SPEC-V6-05-R3`, `AC5`, `PG-06`).
    #[wasm_bindgen]
    pub fn probe_bidi_text(font_bytes: &[u8]) -> Result<String, JsValue> {
        use forma_kernel::{InsertPos, Key, ReactiveGraph, Role};
        use forma_runtime::{CaretAffinity, FrameEngine};

        if font_bytes.is_empty() {
            return Ok(String::from(
                "{\"font_loaded\":false,\"latin_glyphs\":0,\"forward_reached_end\":false,\"backward_returned_start\":false,\"visited_rtl_interior\":false,\"saw_downstream\":false,\"saw_upstream\":false,\"oscillations\":0}",
            ));
        }

        let err = |e: forma_kernel::FormaError| JsValue::from_str(&e.to_string());
        let mut engine = FrameEngine::new(Size {
            width: 320.0,
            height: 120.0,
        });
        engine.register_font_data(font_bytes.to_vec());
        let graph = ReactiveGraph::new();
        let root = engine.create_node();
        engine
            .set_style(
                root,
                forma_layout::Style {
                    size: forma_layout::Size {
                        width: forma_layout::Dimension::length(320.0),
                        height: forma_layout::Dimension::length(120.0),
                    },
                    ..forma_layout::Style::default()
                },
            )
            .map_err(err)?;

        let latin = engine.create_node();
        engine
            .insert_child(root, latin, InsertPos::Append)
            .map_err(err)?;
        engine.set_leaf_text(latin, "Hello Forma", 16.0, 400, None);
        engine.tick(&graph, root).map_err(err)?;
        let latin_glyphs = engine.last_recorded_scene().map_or(0usize, |scene| {
            scene
                .items
                .iter()
                .map(|item| match item {
                    SceneItem::GlyphRun { run, .. } => run.glyphs.len(),
                    _ => 0,
                })
                .sum()
        });

        let bidi = engine.create_node();
        engine
            .insert_child(root, bidi, InsertPos::Append)
            .map_err(err)?;
        engine
            .register_ax(bidi, Role::TextInput, "BiDi Probe")
            .map_err(err)?;
        let sample = "ab\u{05D0}\u{05D1}cd";
        engine.set_leaf_text(bidi, sample, 16.0, 400, None);
        engine.set_text_caret(bidi, 0);
        engine.tick(&graph, root).map_err(err)?;

        let mut visited_rtl_interior = false;
        let mut saw_downstream = false;
        let mut saw_upstream = false;
        let mut oscillations = 0u32;

        let mut record = |c: usize,
                          aff: CaretAffinity,
                          prev: &mut Option<(usize, CaretAffinity)>,
                          prev2: &mut Option<(usize, CaretAffinity)>| {
            if (2..6).contains(&c) {
                visited_rtl_interior = true;
            }
            match aff {
                CaretAffinity::Downstream => saw_downstream = true,
                CaretAffinity::Upstream => saw_upstream = true,
            }
            let cur = (c, aff);
            if *prev2 == Some(cur) && *prev != Some(cur) {
                oscillations = oscillations.saturating_add(1);
            }
            *prev2 = *prev;
            *prev = Some(cur);
        };

        let mut prev = Some((
            engine.caret(bidi).unwrap_or(0),
            engine
                .text_caret_affinity(bidi)
                .unwrap_or(CaretAffinity::Downstream),
        ));
        let mut prev2 = None;
        let mut forward_reached_end = false;
        for _ in 0..16 {
            let _ = engine.apply_text_key(bidi, Key::ArrowRight, false);
            let c = engine.caret(bidi).unwrap_or(0);
            let aff = engine
                .text_caret_affinity(bidi)
                .unwrap_or(CaretAffinity::Downstream);
            record(c, aff, &mut prev, &mut prev2);
            if c == sample.len() {
                forward_reached_end = true;
                break;
            }
        }

        prev2 = None;
        let mut backward_returned_start = false;
        for _ in 0..16 {
            let _ = engine.apply_text_key(bidi, Key::ArrowLeft, false);
            let c = engine.caret(bidi).unwrap_or(0);
            let aff = engine
                .text_caret_affinity(bidi)
                .unwrap_or(CaretAffinity::Downstream);
            record(c, aff, &mut prev, &mut prev2);
            if c == 0 {
                backward_returned_start = true;
                break;
            }
        }

        Ok(format!(
            "{{\"font_loaded\":true,\"latin_glyphs\":{latin_glyphs},\"forward_reached_end\":{forward_reached_end},\"backward_returned_start\":{backward_returned_start},\"visited_rtl_interior\":{visited_rtl_interior},\"saw_downstream\":{saw_downstream},\"saw_upstream\":{saw_upstream},\"oscillations\":{oscillations}}}"
        ))
    }
}

#[allow(dead_code)]
fn main() {}
