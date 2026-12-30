//! Read-only frame capture and diagnostic overlay handler (`SPEC-02-R3.1`).

use std::collections::BTreeMap;

use forma_kernel::{FormaError, NodeArena, NodeId, PixelBuffer, Rect, RenderBackend};
use forma_render::CpuBackend;
use forma_runtime::{FrameEngine, PayloadValue};

use crate::compact::CompactSnapshot;
use crate::use_cases::{UI_STATE_BOUNDARY, as_map, denied, node_for_eid, round_to, snapshot_of};

const CAPTURE_REGION_PADDING_PX: i32 = 8;
pub(crate) const CAPTURE_SUMMARY_MAX_ITEMS: usize = 8;

#[derive(Debug, Clone, Copy, Default, PartialEq)]
pub(crate) struct CaptureRequest {
    region: Option<u32>,
    pub(crate) hit_rects: bool,
    pub(crate) voronoi: bool,
    pub(crate) apca: bool,
    pub(crate) focus_order: bool,
    pub(crate) ax_tags: bool,
}

impl CaptureRequest {
    pub(crate) fn parse(map: &BTreeMap<String, PayloadValue>) -> Result<Self, FormaError> {
        let mut request = Self::default();
        match map.get("region") {
            None => {}
            Some(PayloadValue::Str(region)) => {
                request.region = Some(
                    region
                        .strip_prefix("@e")
                        .and_then(|n| n.parse::<u32>().ok())
                        .ok_or_else(|| {
                            denied(format!("invalid `region` `{region}` (expected `@eN`)"))
                        })?,
                );
            }
            Some(_) => return Err(denied("`region` must be \"@eN\"")),
        }
        match map.get("overlay") {
            None => {}
            Some(PayloadValue::Str(overlay)) => {
                for token in overlay.split(',').map(str::trim) {
                    match token {
                        "" => {}
                        "hit_rects" => request.hit_rects = true,
                        "voronoi" => request.voronoi = true,
                        "apca" => request.apca = true,
                        "focus_order" => request.focus_order = true,
                        "ax_tags" => request.ax_tags = true,
                        other => {
                            return Err(denied(format!(
                                "unknown overlay `{other}` (expected hit_rects, voronoi, apca, focus_order, ax_tags)"
                            )));
                        }
                    }
                }
            }
            Some(_) => return Err(denied("`overlay` must be a string")),
        }
        match map.get("format") {
            None => {}
            Some(PayloadValue::Str(format)) if format == "png" => {}
            Some(_) => return Err(denied("`format` supports png only")),
        }
        Ok(request)
    }
}

#[derive(Debug, Clone, Copy, PartialEq)]
struct CropRect {
    x: i32,
    y: i32,
    width: i32,
    height: i32,
}

impl CropRect {
    fn intersects(&self, rect: [i32; 4]) -> bool {
        let [x, y, w, h] = rect;
        x < self.x + self.width && x + w > self.x && y < self.y + self.height && y + h > self.y
    }
}

#[derive(Debug, Clone, PartialEq)]
pub(crate) struct ApcaMark {
    #[allow(dead_code)]
    pub(crate) node: NodeId,
    #[allow(dead_code)]
    pub(crate) rect: [i32; 4],
    #[allow(dead_code)]
    pub(crate) anchor: Option<u32>,
    #[allow(dead_code)]
    pub(crate) text: String,
    pub(crate) contrast: crate::audit::TextContrast,
}

struct ApcaCandidate {
    node: NodeId,
    rect: [i32; 4],
    anchor: Option<u32>,
    text: String,
    text_color: [u8; 4],
}

pub(crate) struct CapturedPixels {
    pub(crate) buffer: PixelBuffer,
    #[allow(dead_code)]
    pub(crate) hit_rects: Vec<[i32; 4]>,
    #[allow(dead_code)]
    pub(crate) marks: Vec<ApcaMark>,
}

fn crop_rect(engine: &FrameEngine, node: NodeId, eid: u32) -> Result<CropRect, FormaError> {
    let viewport_width = i32::from(engine.viewport().width.max(1.0) as u16);
    let viewport_height = i32::from(engine.viewport().height.max(1.0) as u16);
    engine
        .hit_rect(node)
        .map(|[x, y, w, h]| {
            let left = (x - CAPTURE_REGION_PADDING_PX).clamp(0, viewport_width);
            let top = (y - CAPTURE_REGION_PADDING_PX).clamp(0, viewport_height);
            let right = (x + w + CAPTURE_REGION_PADDING_PX).clamp(0, viewport_width);
            let bottom = (y + h + CAPTURE_REGION_PADDING_PX).clamp(0, viewport_height);
            CropRect {
                x: left,
                y: top,
                width: right - left,
                height: bottom - top,
            }
        })
        .filter(|crop| crop.width > 0 && crop.height > 0)
        .ok_or_else(|| denied(format!("`region` `@e{eid}` is outside the viewport")))
}

fn nearest_anchor(snapshot: &CompactSnapshot, tree: &NodeArena, node: NodeId) -> Option<u32> {
    let mut current = tree.parent(node).ok().flatten();
    while let Some(parent) = current {
        if let Some(entry) = snapshot.nodes.iter().find(|entry| entry.node == parent) {
            return Some(entry.eid);
        }
        current = tree.parent(parent).ok().flatten();
    }
    None
}

fn apca_candidates(engine: &FrameEngine, crop: Option<CropRect>) -> Vec<ApcaCandidate> {
    let snapshot = snapshot_of(engine);
    let mut candidates: Vec<ApcaCandidate> = Vec::new();
    engine.leaf_texts().for_each(|node, leaf| {
        if leaf.content.is_empty() {
            return;
        }
        let Some(text_color) = engine.node_color(node) else {
            return;
        };
        let Some(rect) = engine.hit_rect(node) else {
            return;
        };
        if crop.is_some_and(|crop| !crop.intersects(rect)) {
            return;
        }
        candidates.push(ApcaCandidate {
            node,
            rect,
            anchor: nearest_anchor(&snapshot, engine.tree(), node),
            text: leaf.content.chars().take(12).collect(),
            text_color,
        });
    });
    candidates
}

fn resolve_apca_marks(
    engine: &FrameEngine,
    buffer: &PixelBuffer,
    crop: Option<CropRect>,
    candidates: Vec<ApcaCandidate>,
) -> Vec<ApcaMark> {
    let origin = crop.map_or([0; 2], |crop| [crop.x, crop.y]);
    let mut marks: Vec<ApcaMark> = Vec::new();
    for candidate in candidates {
        let local = [
            candidate.rect[0] - origin[0],
            candidate.rect[1] - origin[1],
            candidate.rect[2],
            candidate.rect[3],
        ];
        let text_rgb = [
            candidate.text_color[0],
            candidate.text_color[1],
            candidate.text_color[2],
        ];
        let sampled = crate::overlay::sampled_background(buffer, local, text_rgb)
            .and_then(|background| {
                crate::audit::text_contrast_against(engine, candidate.node, background)
            })
            .or_else(|| crate::audit::text_contrast(engine, candidate.node));
        let Some(contrast) = sampled else {
            continue;
        };
        marks.push(ApcaMark {
            node: candidate.node,
            rect: local,
            anchor: candidate.anchor,
            text: candidate.text,
            contrast,
        });
    }
    marks.sort_by_key(|mark| mark.contrast.passes());
    marks
}

struct OverlayInputs {
    hit_rects: Vec<[i32; 4]>,
    voronoi_rects: Vec<[i32; 4]>,
    focus_rects: Vec<[i32; 4]>,
    ax_tags: Vec<(String, [i32; 4], bool)>,
}

fn paint_overlay(
    buffer: &mut PixelBuffer,
    crop: Option<CropRect>,
    inputs: &OverlayInputs,
    marks: &[ApcaMark],
) {
    let origin = crop.map_or((0, 0), |crop| (crop.x, crop.y));
    let (origin_x, origin_y) = origin;
    if !inputs.voronoi_rects.is_empty() {
        crate::overlay::paint_voronoi_overlay(buffer, &inputs.voronoi_rects, origin);
    }
    for [x, y, w, h] in &inputs.hit_rects {
        crate::overlay::stroke_rect(
            buffer,
            x - origin_x,
            y - origin_y,
            *w,
            *h,
            crate::overlay::HIT_RECT_RGBA,
        );
    }
    for mark in marks {
        let lc = mark.contrast.lc.abs();
        let color = if !mark.contrast.passes() {
            crate::overlay::APCA_FAIL_RGBA
        } else if lc < crate::audit::MIN_TEXT_APCA_LC {
            crate::overlay::APCA_LARGE_ONLY_RGBA
        } else {
            crate::overlay::APCA_PASS_RGBA
        };
        let [x, y, w, h] = mark.rect;
        crate::overlay::stroke_rect(buffer, x, y, w, h, color);
        crate::overlay::draw_tag(
            buffer,
            x + 1,
            y + 1,
            &format!("{}", mark.contrast.lc.round() as i32),
        );
    }
    if !inputs.focus_rects.is_empty() {
        crate::overlay::paint_focus_order_overlay(buffer, &inputs.focus_rects, origin);
    }
    if !inputs.ax_tags.is_empty() {
        crate::overlay::paint_ax_tags_overlay(buffer, &inputs.ax_tags, origin);
    }
}

pub(crate) fn capture_pixels(
    engine: &FrameEngine,
    root: NodeId,
    request: &CaptureRequest,
) -> Result<CapturedPixels, FormaError> {
    let width = engine.viewport().width.max(1.0) as u16;
    let height = engine.viewport().height.max(1.0) as u16;
    let crop = match request.region {
        Some(eid) => Some(crop_rect(engine, node_for_eid(engine, eid)?, eid)?),
        None => None,
    };
    let need_snapshot =
        request.hit_rects || request.voronoi || request.focus_order || request.ax_tags;
    let mut hit_rects = Vec::new();
    let mut voronoi_rects = Vec::new();
    let mut focus_rects = Vec::new();
    let mut ax_tags = Vec::new();
    if need_snapshot {
        let snapshot = snapshot_of(engine);
        for entry in &snapshot.nodes {
            let Some(rect) = entry.hit_rect else {
                continue;
            };
            if crop.is_some_and(|crop| !crop.intersects(rect)) {
                continue;
            }
            if entry.role.is_interactive() {
                if request.hit_rects {
                    hit_rects.push(rect);
                }
                if request.voronoi {
                    voronoi_rects.push(rect);
                }
            }
            if request.focus_order && entry.focusable {
                focus_rects.push(rect);
            }
            if request.ax_tags {
                ax_tags.push((
                    format!("@e{}", entry.eid),
                    rect,
                    entry.name.trim().is_empty(),
                ));
            }
        }
    }
    let apca_candidates = if request.apca {
        apca_candidates(engine, crop)
    } else {
        Vec::new()
    };

    let mut backend = CpuBackend::new(width, height);
    let scene = engine.record_scene(root)?;
    backend.submit_frame(&scene)?;
    let region = crop.map(|crop| Rect {
        x: crop.x as f32,
        y: crop.y as f32,
        width: crop.width as f32,
        height: crop.height as f32,
    });
    let mut buffer = backend.readback_rgba(region)?;
    let marks = resolve_apca_marks(engine, &buffer, crop, apca_candidates);
    let overlay_inputs = OverlayInputs {
        hit_rects,
        voronoi_rects,
        focus_rects,
        ax_tags,
    };
    paint_overlay(&mut buffer, crop, &overlay_inputs, &marks);
    Ok(CapturedPixels {
        buffer,
        hit_rects: overlay_inputs.hit_rects,
        marks,
    })
}

/// `forma/capture_frame` (read-only over `&FrameEngine`).
pub(crate) fn capture_frame(
    engine: &FrameEngine,
    root: NodeId,
    payload: &PayloadValue,
) -> Result<PayloadValue, FormaError> {
    let request = CaptureRequest::parse(as_map(payload)?)?;
    let captured = capture_pixels(engine, root, &request)?;
    let png = crate::encode_png(&captured.buffer)?;
    let data = crate::base64_encode(&png);
    let mut out: BTreeMap<String, PayloadValue> = BTreeMap::from([
        ("type".to_string(), PayloadValue::Str("image".into())),
        (
            "mimeType".to_string(),
            PayloadValue::Str("image/png".into()),
        ),
        ("data".to_string(), PayloadValue::Str(data)),
        (
            "width".to_string(),
            PayloadValue::Num(f64::from(captured.buffer.width)),
        ),
        (
            "height".to_string(),
            PayloadValue::Num(f64::from(captured.buffer.height)),
        ),
        (
            "boundary".to_string(),
            PayloadValue::Str(UI_STATE_BOUNDARY.into()),
        ),
    ]);
    if let Some(eid) = request.region {
        out.insert("region".into(), PayloadValue::Str(format!("@e{eid}")));
    }
    let overlay_names: Vec<&str> = [
        request.hit_rects.then_some("hit_rects"),
        request.voronoi.then_some("voronoi"),
        request.apca.then_some("apca"),
        request.focus_order.then_some("focus_order"),
        request.ax_tags.then_some("ax_tags"),
    ]
    .into_iter()
    .flatten()
    .collect();
    if !overlay_names.is_empty() {
        out.insert("overlay".into(), PayloadValue::Str(overlay_names.join(",")));
    }
    if request.hit_rects {
        out.insert(
            "hit_rects".into(),
            PayloadValue::Num(captured.hit_rects.len() as f64),
        );
    }
    if request.apca {
        let shown = captured.marks.len().min(CAPTURE_SUMMARY_MAX_ITEMS);
        let items: Vec<serde_json::Value> = captured.marks[..shown]
            .iter()
            .map(|mark| {
                serde_json::json!({
                    "anchor": mark.anchor.map(|eid| format!("@e{eid}")),
                    "text": mark.text,
                    "lc": round_to(f64::from(mark.contrast.lc), 10.0),
                    "min": f64::from(mark.contrast.min_lc),
                    "pass": mark.contrast.passes(),
                })
            })
            .collect();
        out.insert(
            "apca".into(),
            PayloadValue::Str(serde_json::to_string(&items).unwrap_or_else(|_| "[]".to_owned())),
        );
        if captured.marks.len() > shown {
            out.insert(
                "apca_truncated".into(),
                PayloadValue::Num((captured.marks.len() - shown) as f64),
            );
        }
    }
    Ok(PayloadValue::Map(out))
}
