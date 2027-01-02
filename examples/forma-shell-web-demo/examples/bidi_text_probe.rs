//! Test-only `wasm32` probe exercising dynamic external font-pack shaping and BiDi
//! `CaretAffinity` navigation (`SPEC-V6-05-R3`, `AC5`, `PG-06`).
//!
//! Kept separate from `web_slim_probe` so `ADR-026`'s ~`0.4 MiB` `web-slim` runtime
//! regression baseline stays free of `FrameEngine`/Parley text shaping code.

#[cfg(target_arch = "wasm32")]
mod probe {
    use forma_kernel::{InsertPos, Key, ReactiveGraph, Role, SceneItem};
    use forma_runtime::{CaretAffinity, FrameEngine, Size};
    use wasm_bindgen::JsValue;
    use wasm_bindgen::prelude::wasm_bindgen;

    /// Load `font_bytes`, shape `"Hello Forma"`, and step visually across `"ab\u{05D0}\u{05D1}cd"`.
    #[wasm_bindgen]
    pub fn probe_bidi_text(font_bytes: &[u8]) -> Result<String, JsValue> {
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
