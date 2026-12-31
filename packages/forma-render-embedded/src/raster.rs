//! Zero-dependency `no_std + alloc` strip/line-buffer software rasterizer.

use alloc::vec;
use alloc::vec::Vec;

use forma_kernel::{FormaError, RecordedSceneFrame, Rect, RoundedClip, SceneItem};

use super::math::{
    ceil_f32, clamp_f32, floor_f32, inv_affine, is_identity_affine, max_f32, mul_affine,
    transform_point,
};
use super::pixel::{bytes_per_row, bytes_per_strip, encode_row, x_align};
use super::raster_ops::{
    PathScratch, apply_opacity, blend_px, intersect_opt_clip, point_in_rect, raster_image_into,
    raster_path_into, rrect_coverage, rrect_sdf, sample_paint, transform_bounds_to_clip,
    valid_rect,
};
use super::{DisplaySink, StripConfig, StripRenderStats};

/// Active compositing layer snapshot saved across `PushLayer`/`PopLayer`.
#[derive(Copy, Clone, Debug)]
pub(super) struct LayerState {
    pub(super) clip: Option<RoundedClip>,
    pub(super) clip_inv: Option<[f64; 6]>,
    pub(super) opacity: f32,
    pub(super) transform: [f64; 6],
    pub(super) inv_transform: Option<[f64; 6]>,
}

impl LayerState {
    const IDENTITY: Self = Self {
        clip: None,
        clip_inv: None,
        opacity: 1.0,
        transform: [1.0, 0.0, 0.0, 1.0, 0.0, 0.0],
        inv_transform: Some([1.0, 0.0, 0.0, 1.0, 0.0, 0.0]),
    };
}

/// Evaluates combined rounded-rect clip coverage across all active layers.
pub(super) fn layer_clip_alpha_of(layers: &[LayerState], px: f32, py: f32) -> f32 {
    let mut cov = 1.0_f32;
    for layer in layers {
        if let Some(rc) = layer.clip {
            let Some(inv) = layer.clip_inv else {
                return 0.0;
            };
            let (lx, ly) = transform_point(inv, px, py);
            cov *= rrect_coverage(lx, ly, rc.rect, rc.radii);
            if cov <= 0.0 {
                return 0.0;
            }
        }
    }
    cov
}

const MAX_POLY_PTS_CAP: usize = 256;
const MAX_SUBPATHS_CAP: usize = 16;
const MAX_EDGE_XS_CAP: usize = 64;
const MAX_LAYER_STACK_CAP: usize = 16;

/// Strip-based software rasterizer with pre-allocated reusable buffers.
///
/// Only a single horizontal strip (`width x strip_height`) is held in RAM at a
/// time, enabling rich FormaUI rendering on KB-class microcontrollers.
pub struct StripRenderer {
    config: StripConfig,
    rgba_strip: Vec<u8>,
    encoded_strip: Vec<u8>,
    row_cov: Vec<f32>,
    poly_pts: Vec<(f32, f32)>,
    subpaths: Vec<(usize, usize)>,
    edge_xs: Vec<f32>,
    layer_stack: Vec<LayerState>,
}

impl StripRenderer {
    /// Constructs a new strip renderer allocating all working buffers upfront.
    #[must_use]
    pub fn new(config: StripConfig) -> Self {
        let strip_h = config.strip_height.max(1);
        let cfg = StripConfig {
            strip_height: strip_h,
            ..config
        };
        let rgba_len = usize::from(cfg.width)
            .saturating_mul(usize::from(cfg.strip_height))
            .saturating_mul(4);
        let encoded_len = bytes_per_strip(cfg.width, cfg.strip_height, cfg.format);
        Self {
            config: cfg,
            rgba_strip: vec![0u8; rgba_len],
            encoded_strip: vec![0u8; encoded_len],
            row_cov: vec![0.0f32; usize::from(cfg.width)],
            poly_pts: Vec::with_capacity(256),
            subpaths: Vec::with_capacity(16),
            edge_xs: Vec::with_capacity(64),
            layer_stack: Vec::with_capacity(16),
        }
    }

    /// Returns the renderer configuration.
    #[must_use]
    pub const fn config(&self) -> StripConfig {
        self.config
    }

    /// Returns the exact encoded strip buffer size in bytes.
    #[must_use]
    pub fn strip_buffer_bytes(&self) -> usize {
        self.encoded_strip.len()
    }

    /// Renders a [`RecordedSceneFrame`] strip-by-strip into `sink`.
    pub fn render_frame(
        &mut self,
        frame: &RecordedSceneFrame,
        dirty_rect: Option<Rect>,
        sink: &mut impl DisplaySink,
    ) -> Result<StripRenderStats, FormaError> {
        self.render_items(&frame.items, [0, 0, 0, 255], dirty_rect, sink)
    }

    /// Renders raw `SceneItem`s with `clear_rgba` background into `sink`.
    pub fn render_items(
        &mut self,
        items: &[SceneItem],
        clear_rgba: [u8; 4],
        dirty_rect: Option<Rect>,
        sink: &mut impl DisplaySink,
    ) -> Result<StripRenderStats, FormaError> {
        let mut stats = StripRenderStats::default();
        let (w, h, strip_h) = (
            self.config.width,
            self.config.height,
            self.config.strip_height,
        );
        if w == 0 || h == 0 || strip_h == 0 {
            return Ok(stats);
        }
        let (dx0, dy0, dx1, dy1) = match self.compute_dirty_bounds(dirty_rect) {
            Some(b) => b,
            None => {
                stats.strips_skipped = u32::from(h.div_ceil(strip_h));
                return Ok(stats);
            }
        };
        let flush_w = dx1 - dx0;
        let flush_row_bytes = bytes_per_row(flush_w, self.config.format);
        let strip_w = usize::from(w);

        let mut sy = 0u16;
        while sy < h {
            let sy_end = sy.saturating_add(strip_h).min(h);
            if sy_end <= dy0 || sy >= dy1 {
                stats.strips_skipped = stats.strips_skipped.saturating_add(1);
                sy = sy_end;
                continue;
            }
            let y0 = dy0.max(sy);
            let y1 = dy1.min(sy_end);
            for row in usize::from(y0 - sy)..usize::from(y1 - sy) {
                let off = row * strip_w * 4;
                for px in self.rgba_strip[off..off + strip_w * 4]
                    .as_chunks_mut::<4>()
                    .0
                {
                    *px = clear_rgba;
                }
            }
            let draws = self.raster_items_into_strip(items, sy, (dx0, y0, dx1, y1));
            stats.draw_calls = stats.draw_calls.saturating_add(draws);

            let mut out_off = 0usize;
            for y in y0..y1 {
                let off = usize::from(y - sy) * strip_w * 4;
                out_off += encode_row(
                    &self.rgba_strip[off..off + strip_w * 4],
                    dx0,
                    flush_w,
                    y,
                    self.config.format,
                    &mut self.encoded_strip[out_off..out_off + flush_row_bytes],
                );
            }
            if let Err(err) =
                sink.flush_strip(dx0, y0, flush_w, y1 - y0, &self.encoded_strip[..out_off])
            {
                self.trim_scratch();
                return Err(err);
            }
            stats.strips_rendered = stats.strips_rendered.saturating_add(1);
            stats.bytes_flushed = stats.bytes_flushed.saturating_add(out_off);
            sy = sy_end;
        }
        self.trim_scratch();
        Ok(stats)
    }

    fn trim_scratch(&mut self) {
        self.poly_pts.clear();
        self.subpaths.clear();
        self.edge_xs.clear();
        self.layer_stack.clear();
        self.poly_pts.shrink_to(MAX_POLY_PTS_CAP);
        self.subpaths.shrink_to(MAX_SUBPATHS_CAP);
        self.edge_xs.shrink_to(MAX_EDGE_XS_CAP);
        self.layer_stack.shrink_to(MAX_LAYER_STACK_CAP);
    }

    fn compute_dirty_bounds(&self, dirty_rect: Option<Rect>) -> Option<(u16, u16, u16, u16)> {
        let (w, h) = (self.config.width, self.config.height);
        let (rx0, ry0, rx1, ry1) = match dirty_rect {
            None => (0u16, 0u16, w, h),
            Some(r) => {
                if !valid_rect(r) {
                    return None;
                }
                let x0 = clamp_f32(floor_f32(r.x), 0.0, f32::from(w)) as u16;
                let y0 = clamp_f32(floor_f32(r.y), 0.0, f32::from(h)) as u16;
                let x1 = clamp_f32(ceil_f32(r.x + r.width), 0.0, f32::from(w)) as u16;
                let y1 = clamp_f32(ceil_f32(r.y + r.height), 0.0, f32::from(h)) as u16;
                if x1 <= x0 || y1 <= y0 {
                    return None;
                }
                (x0, y0, x1, y1)
            }
        };
        let align = x_align(self.config.format);
        let ax0 = (rx0 / align) * align;
        let ax1 = rx1.div_ceil(align).saturating_mul(align).min(w);
        (ax1 > ax0).then_some((ax0, ry0, ax1, ry1))
    }

    fn raster_items_into_strip(
        &mut self,
        items: &[SceneItem],
        strip_y0: u16,
        clip_box: (u16, u16, u16, u16),
    ) -> u32 {
        self.layer_stack.clear();
        let mut draw_calls = 0u32;
        for item in items {
            match item {
                SceneItem::PushLayer {
                    clip,
                    opacity,
                    transform,
                } => {
                    let parent = self
                        .layer_stack
                        .last()
                        .copied()
                        .unwrap_or(LayerState::IDENTITY);
                    let next_tf = mul_affine(parent.transform, transform.0);
                    let next_inv = inv_affine(next_tf);
                    let a = if opacity.is_finite() {
                        clamp_f32(*opacity, 0.0, 1.0)
                    } else {
                        1.0
                    };
                    self.layer_stack.push(LayerState {
                        clip: *clip,
                        clip_inv: next_inv,
                        opacity: parent.opacity * a,
                        transform: next_tf,
                        inv_transform: next_inv,
                    });
                }
                SceneItem::PopLayer => {
                    self.layer_stack.pop();
                }
                other => {
                    if self.raster_single_item(other, strip_y0, clip_box) {
                        draw_calls = draw_calls.saturating_add(1);
                    }
                }
            }
        }
        self.layer_stack.clear();
        draw_calls
    }

    fn active_state(&self) -> LayerState {
        self.layer_stack
            .last()
            .copied()
            .unwrap_or(LayerState::IDENTITY)
    }

    fn raster_single_item(
        &mut self,
        item: &SceneItem,
        strip_y0: u16,
        clip_box: (u16, u16, u16, u16),
    ) -> bool {
        let state = self.active_state();
        if state.opacity <= 0.001 {
            return false;
        }
        let identity = is_identity_affine(state.transform);
        let w = usize::from(self.config.width);
        match item {
            SceneItem::Rect { rect, rgba, clip } => {
                if !valid_rect(*rect) || rgba[3] == 0 {
                    return false;
                }
                let Some(local) = intersect_opt_clip(*rect, *clip) else {
                    return false;
                };
                let Some((x0, y0, x1, y1)) =
                    transform_bounds_to_clip(local, state.transform, clip_box)
                else {
                    return false;
                };
                if identity && self.layer_stack.iter().all(|l| l.clip.is_none()) {
                    let eff = apply_opacity(*rgba, state.opacity);
                    if eff[3] > 0 {
                        self.fill_rect_fast(x0, y0, x1, y1, strip_y0, eff);
                    }
                    return true;
                }
                let Some(inv) = state.inv_transform else {
                    return false;
                };
                for y in y0..y1 {
                    let py = f32::from(y) + 0.5;
                    let row_off = usize::from(y - strip_y0) * w * 4;
                    for x in x0..x1 {
                        let px = f32::from(x) + 0.5;
                        let (lx, ly) = transform_point(inv, px, py);
                        if point_in_rect(lx, ly, local) {
                            let lc = layer_clip_alpha_of(&self.layer_stack, px, py);
                            if lc > 0.0 {
                                blend_px(
                                    &mut self.rgba_strip,
                                    row_off + usize::from(x) * 4,
                                    *rgba,
                                    lc * state.opacity,
                                );
                            }
                        }
                    }
                }
                true
            }
            SceneItem::RoundedRect {
                rect,
                radii,
                fill,
                border,
                clip,
            } => {
                if !valid_rect(*rect) {
                    return false;
                }
                let exp = border.map_or(0.0, |s| max_f32(s.width, 0.0) * 0.5 + 1.0);
                let expanded = Rect {
                    x: rect.x - exp,
                    y: rect.y - exp,
                    width: rect.width + exp * 2.0,
                    height: rect.height + exp * 2.0,
                };
                let Some(local) = intersect_opt_clip(expanded, *clip) else {
                    return false;
                };
                let Some((x0, y0, x1, y1)) =
                    transform_bounds_to_clip(local, state.transform, clip_box)
                else {
                    return false;
                };
                let Some(inv) = state.inv_transform else {
                    return false;
                };
                for y in y0..y1 {
                    let py = f32::from(y) + 0.5;
                    let row_off = usize::from(y - strip_y0) * w * 4;
                    for x in x0..x1 {
                        let px = f32::from(x) + 0.5;
                        let (lx, ly) = if identity {
                            (px, py)
                        } else {
                            transform_point(inv, px, py)
                        };
                        if let Some(c) = *clip
                            && !point_in_rect(lx, ly, c)
                        {
                            continue;
                        }
                        let lc = layer_clip_alpha_of(&self.layer_stack, px, py);
                        if lc <= 0.0 {
                            continue;
                        }
                        let sd = rrect_sdf(lx, ly, *rect, *radii);
                        let dst = row_off + usize::from(x) * 4;
                        let fill_cov = clamp_f32(0.5 - sd, 0.0, 1.0);
                        if fill_cov > 0.0 {
                            let c = sample_paint(fill, lx, ly);
                            if c[3] > 0 {
                                blend_px(
                                    &mut self.rgba_strip,
                                    dst,
                                    c,
                                    fill_cov * lc * state.opacity,
                                );
                            }
                        }
                        if let Some(st) = border
                            && st.width.is_finite()
                            && st.width > 0.0
                            && st.color[3] > 0
                        {
                            let scov = clamp_f32(st.width * 0.5 + 0.5 - sd.abs(), 0.0, 1.0);
                            if scov > 0.0 {
                                blend_px(
                                    &mut self.rgba_strip,
                                    dst,
                                    st.color,
                                    scov * lc * state.opacity,
                                );
                            }
                        }
                    }
                }
                true
            }
            SceneItem::BoxShadow {
                rect,
                radii,
                color,
                blur,
                spread,
                offset,
                clip,
            } => {
                if !valid_rect(*rect) || color[3] == 0 {
                    return false;
                }
                let s = if spread.is_finite() { *spread } else { 0.0 };
                let b = if blur.is_finite() && *blur > 0.0 {
                    *blur
                } else {
                    0.0
                };
                let srect = Rect {
                    x: rect.x + offset.0 - s,
                    y: rect.y + offset.1 - s,
                    width: rect.width + s * 2.0,
                    height: rect.height + s * 2.0,
                };
                if !valid_rect(srect) {
                    return false;
                }
                let pad = max_f32(b, 1.0);
                let bounds = Rect {
                    x: srect.x - pad,
                    y: srect.y - pad,
                    width: srect.width + pad * 2.0,
                    height: srect.height + pad * 2.0,
                };
                let Some(local) = intersect_opt_clip(bounds, *clip) else {
                    return false;
                };
                let Some((x0, y0, x1, y1)) =
                    transform_bounds_to_clip(local, state.transform, clip_box)
                else {
                    return false;
                };
                let Some(inv) = state.inv_transform else {
                    return false;
                };
                let s_radii = radii.map(|r| max_f32(r + s, 0.0));
                for y in y0..y1 {
                    let py = f32::from(y) + 0.5;
                    let row_off = usize::from(y - strip_y0) * w * 4;
                    for x in x0..x1 {
                        let px = f32::from(x) + 0.5;
                        let (lx, ly) = if identity {
                            (px, py)
                        } else {
                            transform_point(inv, px, py)
                        };
                        if let Some(c) = *clip
                            && !point_in_rect(lx, ly, c)
                        {
                            continue;
                        }
                        let sd = rrect_sdf(lx, ly, srect, s_radii);
                        let cov = if b <= 0.01 {
                            clamp_f32(0.5 - sd, 0.0, 1.0)
                        } else {
                            let t = clamp_f32(0.5 - sd / pad, 0.0, 1.0);
                            t * t * (3.0 - 2.0 * t)
                        };
                        if cov > 0.0 {
                            let lc = layer_clip_alpha_of(&self.layer_stack, px, py);
                            if lc > 0.0 {
                                blend_px(
                                    &mut self.rgba_strip,
                                    row_off + usize::from(x) * 4,
                                    *color,
                                    cov * lc * state.opacity,
                                );
                            }
                        }
                    }
                }
                true
            }
            SceneItem::BackdropBlur {
                rect,
                radii,
                tint,
                clip,
                ..
            } => {
                // Embedded low-RAM fallback: translucent tinted rounded rect.
                if !valid_rect(*rect) || tint[3] == 0 {
                    return false;
                }
                let Some(local) = intersect_opt_clip(*rect, *clip) else {
                    return false;
                };
                let Some((x0, y0, x1, y1)) =
                    transform_bounds_to_clip(local, state.transform, clip_box)
                else {
                    return false;
                };
                let Some(inv) = state.inv_transform else {
                    return false;
                };
                for y in y0..y1 {
                    let py = f32::from(y) + 0.5;
                    let row_off = usize::from(y - strip_y0) * w * 4;
                    for x in x0..x1 {
                        let px = f32::from(x) + 0.5;
                        let (lx, ly) = if identity {
                            (px, py)
                        } else {
                            transform_point(inv, px, py)
                        };
                        let cov = rrect_coverage(lx, ly, *rect, *radii);
                        if cov > 0.0 {
                            let lc = layer_clip_alpha_of(&self.layer_stack, px, py);
                            if lc > 0.0 {
                                blend_px(
                                    &mut self.rgba_strip,
                                    row_off + usize::from(x) * 4,
                                    *tint,
                                    cov * lc * state.opacity,
                                );
                            }
                        }
                    }
                }
                true
            }
            SceneItem::Image {
                rect,
                image,
                fit,
                radii,
                clip,
            } => raster_image_into(
                &mut self.rgba_strip,
                self.config.width,
                *rect,
                image,
                *fit,
                *radii,
                *clip,
                strip_y0,
                clip_box,
                &state,
                &self.layer_stack,
            ),
            SceneItem::Path { path, rgba, clip } => raster_path_into(
                &mut self.rgba_strip,
                self.config.width,
                PathScratch {
                    poly_pts: &mut self.poly_pts,
                    subpaths: &mut self.subpaths,
                    edge_xs: &mut self.edge_xs,
                    row_cov: &mut self.row_cov,
                },
                path,
                *rgba,
                *clip,
                strip_y0,
                clip_box,
                &state,
                &self.layer_stack,
            ),
            SceneItem::WideRect {
                rect,
                radii,
                color,
                clip,
            } => {
                let Ok(rgba) = color.to_srgb_rgba8() else {
                    return false;
                };
                if rgba[3] == 0 {
                    return false;
                }
                self.raster_single_item(
                    &SceneItem::RoundedRect {
                        rect: *rect,
                        radii: *radii,
                        fill: forma_kernel::Paint::Solid(rgba),
                        border: None,
                        clip: *clip,
                    },
                    strip_y0,
                    clip_box,
                )
            }
            // Contract: embedded StripRenderer requires path/bitmap lowering; GlyphRun and NativeViewSlot are skipped without panicking.
            SceneItem::GlyphRun { .. }
            | SceneItem::NativeViewSlot(_)
            | SceneItem::PushLayer { .. }
            | SceneItem::PopLayer => false,
        }
    }

    fn fill_rect_fast(&mut self, x0: u16, y0: u16, x1: u16, y1: u16, strip_y0: u16, rgba: [u8; 4]) {
        let w = usize::from(self.config.width);
        for y in y0..y1 {
            let row_off = usize::from(y - strip_y0) * w * 4;
            if rgba[3] == 255 {
                let start = row_off + usize::from(x0) * 4;
                let end = row_off + usize::from(x1) * 4;
                for px in self.rgba_strip[start..end].as_chunks_mut::<4>().0 {
                    *px = rgba;
                }
            } else {
                for x in x0..x1 {
                    blend_px(
                        &mut self.rgba_strip,
                        row_off + usize::from(x) * 4,
                        rgba,
                        1.0,
                    );
                }
            }
        }
    }
}
