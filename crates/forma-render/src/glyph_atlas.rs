//! Deterministic glyph atlas key ordering, preheating, and snapshots (`SPEC-V4-06-R3`).

use std::sync::Arc;

use forma_kernel::{FormaError, RecordedSceneFrame, SceneItem};
use vello_cpu::{
    Glyph, PixelFormat, Pixmap, RasterizerSettings, RenderContext, RenderMode, ResetOptions,
    Resources, TargetInit, color::AlphaColor, kurbo::Affine, peniko::FontData,
};

use crate::cache::{ByteBudgetLru, DEFAULT_FONT_CACHE_BUDGET_BYTES};
use crate::common;
use crate::cpu_backend::{CachedFont, make_render_context};

/// Sentinel `subpixel_x` value for COLR color glyphs (`glifo-0.6.0/src/atlas/key.rs:33`).
pub const SUBPIXEL_COLR: u8 = 4;
/// Sentinel `subpixel_x` value for bitmap strike glyphs (`glifo-0.6.0/src/atlas/key.rs:36`).
pub const SUBPIXEL_BITMAP: u8 = 5;
/// Maximum cached font size in `glifo 0.6.0` (`glifo-0.6.0/src/atlas/cache.rs:67`).
pub const MAX_CACHED_FONT_SIZE: f32 = 128.0;

/// Matches `glifo-0.6.0/src/util.rs:11` (`SCALAR_NEARLY_ZERO_F64`).
const SCALAR_NEARLY_ZERO_F64: f64 = 1.0 / (1 << 12) as f64;
const GLYPH_PADDING: u16 = 1;
const PREHEAT_SURFACE_SIZE: u16 = 256;
const PREHEAT_BASELINE_Y: f32 = 160.0;
const OUTLINE_CONTEXT_RGBA: [u8; 4] = [0, 0, 0, 255];

/// Canonical, totally ordered key matching `glifo 0.6.0` cache semantics (`SPEC-V4-06-R3`).
///
/// Derived `Ord` sorts strictly by
/// `(font_id, glyph_id, size_bits, font_index, subpixel_x, context_color_packed, variations)`.
#[derive(Clone, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct GlyphAtlasKey {
    /// Registered font identifier.
    pub font_id: u64,
    /// Glyph index within font.
    pub glyph_id: u32,
    /// `effective_font_size.to_bits()` (`-0.0` normalized to `+0.0`);
    /// `bitmap_ppem.to_bits()` for [`SUBPIXEL_BITMAP`].
    pub size_bits: u32,
    /// TTC face index.
    pub font_index: u32,
    /// `0..=3` for outlines, [`SUBPIXEL_COLR`] for COLR, [`SUBPIXEL_BITMAP`] for bitmap strikes.
    pub subpixel_x: u8,
    /// Premultiplied RGBA8 packed into `u32` (matching `glifo::atlas::key::pack_color`).
    pub context_color_packed: u32,
    /// Normalized F2Dot14 variation coordinates (empty for [`SUBPIXEL_BITMAP`]).
    pub variations: Vec<i16>,
}

/// Deterministic shelf-packed glyph placement record (flat owned value, zero lifetimes).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct PackedGlyphSlot {
    /// Canonical glyph cache key stored in this slot.
    pub key: GlyphAtlasKey,
    /// Inner slot origin X in atlas pixels.
    pub x: u16,
    /// Inner slot origin Y in atlas pixels.
    pub y: u16,
    /// Inner slot width in atlas pixels.
    pub width: u16,
    /// Inner slot height in atlas pixels.
    pub height: u16,
}

/// Owned snapshot of the deterministic glyph atlas page (flat API, zero `<'a>`).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct GlyphAtlasSnapshot {
    /// Snapshot width in pixels.
    pub width: u32,
    /// Snapshot height in pixels.
    pub height: u32,
    /// Straight RGBA8 pixel buffer (`width * height * 4` bytes).
    pub rgba: Vec<u8>,
    /// Packed glyph slot records in canonical sorted key order.
    pub slots: Vec<PackedGlyphSlot>,
}

#[inline]
fn normalize_size_bits(size: f32) -> u32 {
    if size == 0.0 {
        0.0_f32.to_bits()
    } else {
        size.to_bits()
    }
}

/// Quantize a fractional pixel offset into `0..=3` (`glifo-0.6.0/src/atlas/key.rs:197-205`).
pub(crate) fn quantize_subpixel_x(x: f32) -> u8 {
    if !x.is_finite() {
        return 0;
    }
    let normalized = x.fract();
    let normalized = if normalized < 0.0 {
        normalized + 1.0
    } else {
        normalized
    };
    ((normalized * 4.0).round() as u8).min(3)
}

/// Premultiply and pack an RGBA8 color into `u32` matching `glifo::atlas::key::pack_color`.
pub(crate) fn pack_premul_rgba8(rgba: [u8; 4]) -> u32 {
    common::to_color(rgba).premultiply().to_rgba8().to_u32()
}

/// Matches `glifo-0.6.0/src/util.rs:81` (`is_positive_uniform_scale_without_vertical_skew`).
#[inline]
fn is_positive_uniform_scale_without_vertical_skew(coeffs: [f64; 6]) -> bool {
    let [a, b, _c, d, _e, _f] = coeffs;
    coeffs.iter().all(|v| v.is_finite())
        && b.abs() <= SCALAR_NEARLY_ZERO_F64
        && a > 0.0
        && d > 0.0
        && (a - d).abs() <= SCALAR_NEARLY_ZERO_F64
}

#[inline(never)]
pub(crate) fn insert_glyph_key_if_absent(
    entries: &mut Vec<(GlyphAtlasKey, [u8; 4])>,
    key: GlyphAtlasKey,
    rgba: [u8; 4],
) -> bool {
    match entries.binary_search_by(|(k, _)| k.cmp(&key)) {
        Ok(_) => false,
        Err(idx) => {
            entries.insert(idx, (key, rgba));
            true
        }
    }
}

/// Collect canonical sorted glyph cache keys using a font-validity closure shared by CPU/GPU.
pub(crate) fn collect_sorted_glyph_keys_with(
    frame: &RecordedSceneFrame,
    mut is_valid_font: impl FnMut(u64, u32) -> bool,
) -> Vec<(GlyphAtlasKey, [u8; 4])> {
    let mut keys: Vec<(GlyphAtlasKey, [u8; 4])> = Vec::new();
    let mut transform_stack: Vec<Affine> = Vec::new();
    let mut current_transform = Affine::IDENTITY;
    let outline_packed = pack_premul_rgba8(OUTLINE_CONTEXT_RGBA);

    for item in &frame.items {
        match item {
            SceneItem::PushLayer { transform, .. } => {
                transform_stack.push(current_transform);
                current_transform *= Affine::new(transform.0);
            }
            SceneItem::PopLayer => {
                if let Some(prev) = transform_stack.pop() {
                    current_transform = prev;
                }
            }
            SceneItem::GlyphRun { run, bounds, .. } => {
                if !common::is_valid_rect(*bounds)
                    || run.glyphs.is_empty()
                    || !run.font_size.is_finite()
                    || run.font_size <= 0.0
                    || (!run.is_color && run.rgba[3] == 0)
                {
                    continue;
                }
                if !is_valid_font(run.font_id, run.font_index) {
                    continue;
                }
                let coeffs = current_transform.as_coeffs();
                if !is_positive_uniform_scale_without_vertical_skew(coeffs) {
                    continue;
                }
                let [t_a, _t_b, t_c, t_d, t_e, _t_f] = coeffs;
                let effective_size = run.font_size * t_d as f32;
                if !effective_size.is_finite()
                    || effective_size <= 0.0
                    || effective_size > MAX_CACHED_FONT_SIZE
                {
                    continue;
                }
                let size_bits = normalize_size_bits(effective_size);
                let variations = common::to_normalized_coords(&run.variations);

                for g in &run.glyphs {
                    if !g.x.is_finite() || !g.y.is_finite() {
                        continue;
                    }
                    let (subpixel_x, context_color_packed, straight_rgba) = if run.is_color {
                        (SUBPIXEL_COLR, pack_premul_rgba8(run.rgba), run.rgba)
                    } else {
                        let effective_x = t_a * f64::from(g.x) + t_c * f64::from(g.y) + t_e;
                        (
                            quantize_subpixel_x(effective_x as f32),
                            outline_packed,
                            OUTLINE_CONTEXT_RGBA,
                        )
                    };
                    let key = GlyphAtlasKey {
                        font_id: run.font_id,
                        glyph_id: g.glyph_id,
                        size_bits,
                        font_index: run.font_index,
                        subpixel_x,
                        context_color_packed,
                        variations: variations.clone(),
                    };
                    let _ = insert_glyph_key_if_absent(&mut keys, key, straight_rgba);
                }
            }
            _ => {}
        }
    }

    keys
}

/// Collect canonical sorted glyph cache keys paired with straight paint RGBA for `preheat_resources`.
pub(crate) fn collect_sorted_glyph_keys(
    frame: &RecordedSceneFrame,
    fonts: &mut ByteBudgetLru<u64, CachedFont>,
) -> Vec<(GlyphAtlasKey, [u8; 4])> {
    collect_sorted_glyph_keys_with(frame, |font_id, font_index| {
        fonts
            .get(&font_id)
            .is_some_and(|cached| common::is_valid_font_bytes(&cached.bytes, font_index))
    })
}

fn fnv_feed(hash: &mut u64, bytes: &[u8]) {
    const FNV_PRIME: u64 = 0x0100_0000_01b3;
    for &b in bytes {
        *hash ^= u64::from(b);
        *hash = hash.wrapping_mul(FNV_PRIME);
    }
}

/// Deterministic FNV-1a 64-bit signature over canonically sorted `(GlyphAtlasKey, rgba)` entries.
pub(crate) fn deterministic_atlas_signature(keys: &[(GlyphAtlasKey, [u8; 4])]) -> (usize, u64) {
    let mut hash = 0xcbf2_9ce4_8422_2325_u64;
    fnv_feed(&mut hash, &(keys.len() as u64).to_le_bytes());
    for (k, rgba) in keys {
        fnv_feed(&mut hash, &k.font_id.to_le_bytes());
        fnv_feed(&mut hash, &k.glyph_id.to_le_bytes());
        fnv_feed(&mut hash, &k.size_bits.to_le_bytes());
        fnv_feed(&mut hash, &k.font_index.to_le_bytes());
        fnv_feed(&mut hash, &[k.subpixel_x]);
        fnv_feed(&mut hash, &k.context_color_packed.to_le_bytes());
        fnv_feed(&mut hash, &(k.variations.len() as u32).to_le_bytes());
        for &coord in &k.variations {
            fnv_feed(&mut hash, &coord.to_le_bytes());
        }
        fnv_feed(&mut hash, rgba);
    }
    (keys.len(), hash)
}

/// Materialize a bounded `ByteBudgetLru<GlyphAtlasKey, [u8; 4]>` in canonical sorted order.
pub(crate) fn active_atlas_map_to_btree(
    map: &ByteBudgetLru<GlyphAtlasKey, [u8; 4]>,
) -> Vec<(GlyphAtlasKey, [u8; 4])> {
    let mut out = Vec::new();
    map.for_each_entry(|k, v| {
        let _ = insert_glyph_key_if_absent(&mut out, k.clone(), *v);
    });
    out
}

/// Preheat `glifo`'s internal shelf atlas strictly in sorted `GlyphAtlasKey` order
/// (called only when `deterministic_atlas` is enabled for golden parity).
pub(crate) fn preheat_resources(
    resources: &mut Resources,
    fonts: &mut ByteBudgetLru<u64, CachedFont>,
    keys: &[(GlyphAtlasKey, [u8; 4])],
) {
    if keys.is_empty() {
        return;
    }
    let mut ctx = make_render_context(PREHEAT_SURFACE_SIZE, PREHEAT_SURFACE_SIZE, 0);
    let mut scratch = Pixmap::new(PREHEAT_SURFACE_SIZE, PREHEAT_SURFACE_SIZE);
    let mut submitted = false;

    for (key, straight_rgba) in keys {
        let Some(cached_font) = fonts.get(&key.font_id) else {
            continue;
        };
        if !common::is_valid_font_bytes(&cached_font.bytes, key.font_index) {
            continue;
        }
        let font = FontData::new(cached_font.blob.clone(), key.font_index);
        let x = if key.subpixel_x < SUBPIXEL_COLR {
            f32::from(key.subpixel_x) * 0.25
        } else {
            0.0
        };
        // Pass straight RGBA to `set_paint` so `glifo` does not double-premultiply COLR tint.
        ctx.set_paint(common::to_color(*straight_rgba));
        let _ = ctx
            .glyph_run(resources, &font)
            .font_size(f32::from_bits(key.size_bits))
            .atlas_cache(true)
            .normalized_coords(&key.variations)
            .fill_glyphs(std::iter::once(Glyph {
                id: key.glyph_id,
                x,
                y: PREHEAT_BASELINE_Y,
            }));
        submitted = true;
    }

    if !submitted {
        return;
    }
    ctx.flush();
    ctx.render_with(
        &mut scratch,
        resources,
        RasterizerSettings {
            render_mode: RenderMode::OptimizeSpeed,
            target_init: TargetInit::Clear(AlphaColor::TRANSPARENT),
            pixel_format: PixelFormat::Rgba8,
            offset: (0, 0),
        },
    );
}

/// Pack and rasterize `active_map` into a deterministic straight-RGBA8 atlas snapshot using a
/// font-lookup closure shared by CPU and GPU backends.
pub(crate) fn build_snapshot_with(
    active_map: &[(GlyphAtlasKey, [u8; 4])],
    mut font_data: impl FnMut(u64, u32) -> Option<FontData>,
    width: u16,
    height: u16,
) -> Result<GlyphAtlasSnapshot, FormaError> {
    if width == 0 || height == 0 {
        return Err(FormaError::InvalidOperation {
            reason: format!("glyph atlas snapshot size must be non-zero, got {width}x{height}"),
        });
    }
    let total_bytes = usize::from(width)
        .checked_mul(usize::from(height))
        .and_then(|px| px.checked_mul(4))
        .ok_or_else(|| FormaError::InvalidOperation {
            reason: format!("glyph atlas snapshot dimensions overflow: {width}x{height}"),
        })?;

    let mut rgba = vec![0u8; total_bytes];
    let mut slots = Vec::with_capacity(active_map.len());
    let mut resources = Resources::new();
    let mut slot_ctx = make_render_context(16, 16, 0);
    let mut slot_pixmap = Pixmap::new(16, 16);

    let mut cursor_x = GLYPH_PADDING;
    let mut cursor_y = GLYPH_PADDING;
    let mut shelf_h = 0u16;

    for (key, straight_rgba) in active_map {
        let Some(font) = font_data(key.font_id, key.font_index) else {
            continue;
        };
        let font_size = f32::from_bits(key.size_bits);
        let side = if font_size.is_finite() {
            font_size.ceil().clamp(4.0, 256.0) as u16
        } else {
            continue;
        };
        let cell_w = side;
        let cell_h = side.saturating_add(side / 2);

        let fits_row = cursor_x
            .checked_add(cell_w)
            .and_then(|v| v.checked_add(GLYPH_PADDING))
            .is_some_and(|end| end <= width);
        if !fits_row {
            cursor_x = GLYPH_PADDING;
            cursor_y = cursor_y
                .checked_add(shelf_h)
                .and_then(|v| v.checked_add(GLYPH_PADDING))
                .ok_or_else(|| FormaError::InvalidOperation {
                    reason: "glyph atlas snapshot vertical overflow".into(),
                })?;
            shelf_h = 0;
        }

        let x_end_ok = cursor_x
            .checked_add(cell_w)
            .and_then(|v| v.checked_add(GLYPH_PADDING))
            .is_some_and(|end| end <= width);
        let y_end_ok = cursor_y
            .checked_add(cell_h)
            .and_then(|v| v.checked_add(GLYPH_PADDING))
            .is_some_and(|end| end <= height);
        if !x_end_ok || !y_end_ok {
            return Err(FormaError::InvalidOperation {
                reason: format!("glyph atlas snapshot overflow on {width}x{height}"),
            });
        }

        if slot_pixmap.width() != cell_w || slot_pixmap.height() != cell_h {
            slot_pixmap.resize(cell_w, cell_h);
        }
        slot_ctx.reset_with(ResetOptions {
            size: Some((cell_w, cell_h)),
            shrink: false,
        });
        let subpixel_offset = if key.subpixel_x < SUBPIXEL_COLR {
            f32::from(key.subpixel_x) * 0.25
        } else {
            0.0
        };
        slot_ctx.set_paint(common::to_color(*straight_rgba));
        let _ = slot_ctx
            .glyph_run(&mut resources, &font)
            .font_size(font_size)
            .atlas_cache(false)
            .normalized_coords(&key.variations)
            .fill_glyphs(std::iter::once(Glyph {
                id: key.glyph_id,
                x: subpixel_offset,
                y: f32::from(side),
            }));
        slot_ctx.flush();
        slot_ctx.render_with(
            &mut slot_pixmap,
            &mut resources,
            RasterizerSettings {
                render_mode: RenderMode::OptimizeSpeed,
                target_init: TargetInit::Clear(AlphaColor::TRANSPARENT),
                pixel_format: PixelFormat::Rgba8,
                offset: (0, 0),
            },
        );

        let src = slot_pixmap.data_as_u8_slice();
        let dst_w = usize::from(width);
        let row_w = usize::from(cell_w);
        for row in 0..usize::from(cell_h) {
            for col in 0..row_w {
                let si = (row * row_w + col) * 4;
                let di = ((usize::from(cursor_y) + row) * dst_w + usize::from(cursor_x) + col) * 4;
                let a = src[si + 3];
                if a == 255 {
                    rgba[di..di + 4].copy_from_slice(&src[si..si + 4]);
                } else if a > 0 {
                    let (r, g, b) = common::unpremultiply(src[si], src[si + 1], src[si + 2], a);
                    rgba[di] = r;
                    rgba[di + 1] = g;
                    rgba[di + 2] = b;
                    rgba[di + 3] = a;
                }
            }
        }

        slots.push(PackedGlyphSlot {
            key: key.clone(),
            x: cursor_x,
            y: cursor_y,
            width: cell_w,
            height: cell_h,
        });
        cursor_x = cursor_x
            .saturating_add(cell_w)
            .saturating_add(GLYPH_PADDING);
        shelf_h = shelf_h.max(cell_h);
    }

    Ok(GlyphAtlasSnapshot {
        width: u32::from(width),
        height: u32::from(height),
        rgba,
        slots,
    })
}

/// Pack and rasterize `active_map` into a deterministic straight-RGBA8 atlas snapshot.
pub(crate) fn build_snapshot(
    active_map: &[(GlyphAtlasKey, [u8; 4])],
    fonts: &mut ByteBudgetLru<u64, CachedFont>,
    width: u16,
    height: u16,
) -> Result<GlyphAtlasSnapshot, FormaError> {
    build_snapshot_with(
        active_map,
        |font_id, font_index| {
            let cached = fonts.get(&font_id)?;
            if !common::is_valid_font_bytes(&cached.bytes, font_index) {
                return None;
            }
            Some(FontData::new(cached.blob.clone(), font_index))
        },
        width,
        height,
    )
}

/// Tightly trimmed straight-RGBA8 rasterization of one glyph (`SPEC-V5-06-R1`).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct RasterizedGlyphCell {
    /// Trimmed pixel width (`0` for whitespace/empty glyphs).
    pub width: u16,
    /// Trimmed pixel height (`0` for whitespace/empty glyphs).
    pub height: u16,
    /// Horizontal offset from `(glyph_x.floor(), glyph_y.floor())` to cell top-left (px).
    pub offset_x: i16,
    /// Vertical offset from `(glyph_x.floor(), glyph_y.floor())` to cell top-left (px).
    pub offset_y: i16,
    /// Straight RGBA8 bytes (`width * height * 4`); empty when `width == 0 || height == 0`.
    pub rgba: Vec<u8>,
}

/// Reusable single-glyph cell rasterizer for GPU glyph atlases (`SPEC-V5-06-R1`).
pub struct GlyphCellRasterizer {
    fonts: ByteBudgetLru<u64, CachedFont>,
    resources: Resources,
    ctx: RenderContext,
    pixmap: Pixmap,
}

impl Default for GlyphCellRasterizer {
    fn default() -> Self {
        Self::new()
    }
}

impl GlyphCellRasterizer {
    /// Construct a rasterizer with bounded font cache budget (`DEFAULT_FONT_CACHE_BUDGET_BYTES`).
    #[must_use]
    pub fn new() -> Self {
        Self {
            fonts: ByteBudgetLru::new(DEFAULT_FONT_CACHE_BUDGET_BYTES),
            resources: Resources::new(),
            ctx: make_render_context(16, 16, 0),
            pixmap: Pixmap::new(16, 16),
        }
    }

    /// Register or replace SFNT/TTC bytes for `font_id`.
    ///
    /// Matches [`crate::CpuBackend::register_font_bytes`]: rejects `font_id == 0` and invalid
    /// font headers, short-circuits via `Arc::ptr_eq` when identical bytes are re-submitted,
    /// and returns `Ok(true)` iff an existing `font_id` was replaced with different bytes
    /// (signalling callers to invalidate cached atlas entries).
    ///
    /// # Errors
    /// Returns [`FormaError::InvalidOperation`] if `font_id == 0` or `bytes` fails font validation.
    pub fn register_font_bytes(
        &mut self,
        font_id: u64,
        bytes: Arc<[u8]>,
    ) -> Result<bool, FormaError> {
        if font_id == 0 || !common::is_valid_font_bytes(&bytes, 0) {
            return Err(FormaError::InvalidOperation {
                reason: format!("invalid font bytes for font_id={font_id}"),
            });
        }
        let replaced = match self.fonts.get(&font_id) {
            Some(existing) if Arc::ptr_eq(&existing.bytes, &bytes) => return Ok(false),
            Some(_) => true,
            None => false,
        };
        let blob = common::shared_blob(&bytes);
        let len = bytes.len();
        let _ = self
            .fonts
            .insert_with_bytes(font_id, CachedFont { bytes, blob }, len);
        Ok(replaced)
    }

    /// Returns `true` iff `font_id` is currently registered.
    #[must_use]
    pub fn has_font(&self, font_id: u64) -> bool {
        self.fonts.peek(&font_id).is_some()
    }

    /// Rasterize one glyph into a trimmed straight-RGBA8 cell.
    ///
    /// Outline glyphs (`is_color == false`) render in opaque white `[255, 255, 255, 255]`
    /// so all colors share one atlas slot and tinting happens in the GPU fragment shader.
    /// Color glyphs (`is_color == true`) use `tint_rgba` RGB with opaque alpha so callers
    /// apply opacity once in the fragment shader without double-multiplying alpha.
    ///
    /// # Errors
    /// Returns [`FormaError::InvalidOperation`] for missing font, invalid index, or non-finite/non-positive `font_size`.
    #[allow(clippy::too_many_arguments)]
    pub fn rasterize(
        &mut self,
        font_id: u64,
        font_index: u32,
        glyph_id: u32,
        font_size: f32,
        subpixel_x: u8,
        variations: &[(u32, f32)],
        is_color: bool,
        tint_rgba: [u8; 4],
    ) -> Result<RasterizedGlyphCell, FormaError> {
        if !font_size.is_finite() || font_size <= 0.0 {
            return Err(FormaError::InvalidOperation {
                reason: format!("invalid glyph font_size={font_size}"),
            });
        }
        let cached_font = self
            .fonts
            .get(&font_id)
            .ok_or_else(|| FormaError::InvalidOperation {
                reason: format!("font_id={font_id} not registered"),
            })?;
        if !common::is_valid_font_bytes(&cached_font.bytes, font_index) {
            return Err(FormaError::InvalidOperation {
                reason: format!("invalid font_index={font_index} for font_id={font_id}"),
            });
        }
        let effective_size = font_size.min(MAX_CACHED_FONT_SIZE);
        let side = effective_size.ceil().clamp(4.0, 256.0) as u16;
        let pad = 2u16;
        let origin_x_i = (side / 4).max(pad) as i16;
        let origin_y_i = (f32::from(side) * 1.25).ceil().clamp(4.0, 320.0) as i16;
        let cell_w = side.saturating_mul(2).saturating_add(origin_x_i as u16);
        let cell_h = (side.saturating_mul(7) / 4).saturating_add(pad * 2);

        if self.pixmap.width() != cell_w || self.pixmap.height() != cell_h {
            self.pixmap.resize(cell_w, cell_h);
        }
        self.ctx.reset_with(ResetOptions {
            size: Some((cell_w, cell_h)),
            shrink: false,
        });
        let font = FontData::new(cached_font.blob.clone(), font_index);
        let subpixel_offset = if is_color {
            0.0
        } else {
            f32::from(subpixel_x.min(3)) * 0.25
        };
        let paint_rgba = if is_color {
            [tint_rgba[0], tint_rgba[1], tint_rgba[2], 255]
        } else {
            [255, 255, 255, 255]
        };
        let coords = common::to_normalized_coords(variations);
        self.ctx.set_paint(common::to_color(paint_rgba));
        let _ = self
            .ctx
            .glyph_run(&mut self.resources, &font)
            .font_size(effective_size)
            .atlas_cache(false)
            .normalized_coords(&coords)
            .fill_glyphs(std::iter::once(Glyph {
                id: glyph_id,
                x: f32::from(origin_x_i) + subpixel_offset,
                y: f32::from(origin_y_i),
            }));
        self.ctx.flush();
        self.ctx.render_with(
            &mut self.pixmap,
            &mut self.resources,
            RasterizerSettings {
                render_mode: RenderMode::OptimizeSpeed,
                target_init: TargetInit::Clear(AlphaColor::TRANSPARENT),
                pixel_format: PixelFormat::Rgba8,
                offset: (0, 0),
            },
        );

        let src = self.pixmap.data_as_u8_slice();
        let stride_px = usize::from(cell_w);
        let height_px = usize::from(cell_h);
        let mut min_x = stride_px;
        let mut min_y = height_px;
        let mut max_x = 0usize;
        let mut max_y = 0usize;
        let mut found = false;

        for y in 0..height_px {
            for x in 0..stride_px {
                let a = src[(y * stride_px + x) * 4 + 3];
                if a > 0 {
                    found = true;
                    min_x = min_x.min(x);
                    min_y = min_y.min(y);
                    max_x = max_x.max(x);
                    max_y = max_y.max(y);
                }
            }
        }
        if !found {
            return Ok(RasterizedGlyphCell {
                width: 0,
                height: 0,
                offset_x: 0,
                offset_y: 0,
                rgba: Vec::new(),
            });
        }
        let out_w = (max_x - min_x + 1) as u16;
        let out_h = (max_y - min_y + 1) as u16;
        let mut rgba = Vec::with_capacity(usize::from(out_w) * usize::from(out_h) * 4);
        for y in min_y..=max_y {
            for x in min_x..=max_x {
                let si = (y * stride_px + x) * 4;
                let a = src[si + 3];
                if a == 255 {
                    rgba.extend_from_slice(&src[si..si + 4]);
                } else if a > 0 {
                    let (r, g, b) = common::unpremultiply(src[si], src[si + 1], src[si + 2], a);
                    rgba.extend_from_slice(&[r, g, b, a]);
                } else {
                    rgba.extend_from_slice(&[0, 0, 0, 0]);
                }
            }
        }
        Ok(RasterizedGlyphCell {
            width: out_w,
            height: out_h,
            offset_x: min_x as i16 - origin_x_i,
            offset_y: min_y as i16 - origin_y_i,
            rgba,
        })
    }
}

#[cfg(test)]
#[allow(clippy::unwrap_used, clippy::expect_used)]
mod tests {
    use std::sync::Arc;

    use forma_kernel::{
        Affine2D, FormaError, GlyphRunData, PositionedGlyph, RecordedSceneFrame, Rect,
        RenderBackend, SceneItem,
    };
    use vello_cpu::color::AlphaColor;

    use super::*;
    use crate::CpuBackend;

    const NOTO_SANS_TTF: &[u8] = include_bytes!("../../forma-text/assets/NotoSans-Regular.ttf");

    fn glyph_run_item(
        font_id: u64,
        font_size: f32,
        rgba: [u8; 4],
        is_color: bool,
        glyphs: Vec<PositionedGlyph>,
    ) -> SceneItem {
        SceneItem::GlyphRun {
            run: GlyphRunData {
                font_id,
                font_index: 0,
                font_size,
                rgba,
                is_color,
                variations: Vec::new(),
                glyphs,
            },
            bounds: Rect {
                x: 0.0,
                y: 0.0,
                width: 240.0,
                height: 160.0,
            },
            clip: None,
        }
    }

    fn build_scene_frame(items: Vec<SceneItem>) -> RecordedSceneFrame {
        let mut all = vec![SceneItem::Rect {
            rect: Rect {
                x: 0.0,
                y: 0.0,
                width: 240.0,
                height: 160.0,
            },
            rgba: [255, 255, 255, 255],
            clip: None,
        }];
        all.extend(items);
        RecordedSceneFrame {
            items: all,
            frame_index: 0,
        }
    }

    #[test]
    fn glyph_atlas_packing_is_independent_of_insertion_order() {
        let noto: Arc<[u8]> = Arc::from(NOTO_SANS_TTF);
        let colr: Arc<[u8]> = Arc::from(crate::cpu_backend::build_test_colr_font());

        let mut backend_1 = CpuBackend::new(240, 160);
        let mut backend_2 = CpuBackend::new(240, 160);
        backend_1.set_deterministic_atlas(true);
        backend_2.set_deterministic_atlas(true);
        assert!(backend_1.deterministic_atlas());
        assert!(backend_2.deterministic_atlas());
        backend_1.register_font_bytes(1, Arc::clone(&noto)).unwrap();
        backend_2.register_font_bytes(1, Arc::clone(&noto)).unwrap();
        backend_1.register_font_bytes(2, Arc::clone(&colr)).unwrap();
        backend_2.register_font_bytes(2, Arc::clone(&colr)).unwrap();

        // Prior unrelated frame history on backend_1 (`[Z]`) must not affect subsequent frames.
        let prior_z = build_scene_frame(vec![glyph_run_item(
            1,
            20.0,
            [20, 20, 20, 255],
            false,
            vec![PositionedGlyph {
                glyph_id: 61, // 'Z'
                x: 16.0,
                y: 40.0,
            }],
        )]);
        backend_1.submit_frame(&prior_z).unwrap();

        // Outline runs across sizes 12.0 / 20.0, fractional x (0.0 / 0.25 / 0.5),
        // positive uniform scale PushLayer (1.5x), and a non-black semi-transparent COLR glyph.
        let colr_tint = [200, 60, 40, 180];
        let expected_packed = AlphaColor::from_rgba8(200, 60, 40, 180)
            .premultiply()
            .to_rgba8()
            .to_u32();
        assert_eq!(pack_premul_rgba8(colr_tint), expected_packed);
        assert_eq!(quantize_subpixel_x(0.0), 0);
        assert_eq!(quantize_subpixel_x(0.25), 1);
        assert_eq!(quantize_subpixel_x(0.5), 2);
        assert_eq!(quantize_subpixel_x(0.95), 3);

        let a = glyph_run_item(
            1,
            12.0,
            [15, 23, 42, 255],
            false,
            vec![PositionedGlyph {
                glyph_id: 68, // 'a'
                x: 12.0,
                y: 28.0,
            }],
        );
        let b = glyph_run_item(
            1,
            20.0,
            [15, 23, 42, 255],
            false,
            vec![PositionedGlyph {
                glyph_id: 69, // 'b'
                x: 34.25,
                y: 36.0,
            }],
        );
        let c = glyph_run_item(
            1,
            20.0,
            [15, 23, 42, 255],
            false,
            vec![PositionedGlyph {
                glyph_id: 70, // 'c'
                x: 64.5,
                y: 36.0,
            }],
        );
        let scaled_layer = vec![
            SceneItem::PushLayer {
                clip: None,
                opacity: 1.0,
                transform: Affine2D([1.5, 0.0, 0.0, 1.5, 0.0, 0.0]),
            },
            glyph_run_item(
                1,
                16.0,
                [30, 64, 175, 255],
                false,
                vec![PositionedGlyph {
                    glyph_id: 36, // 'A' at effective 24.0
                    x: 8.0,
                    y: 64.0,
                }],
            ),
            SceneItem::PopLayer,
        ];
        let colr_item = glyph_run_item(
            2,
            28.0,
            colr_tint,
            true,
            vec![PositionedGlyph {
                glyph_id: 1,
                x: 120.0,
                y: 112.0,
            }],
        );

        let mut rev_items = vec![c.clone(), b.clone(), a.clone(), colr_item.clone()];
        rev_items.extend(scaled_layer.clone());
        let mut fwd_items = vec![a, b, c, colr_item];
        fwd_items.extend(scaled_layer);

        let frame_1 = build_scene_frame(rev_items);
        let frame_2 = build_scene_frame(fwd_items);

        backend_1.submit_frame(&frame_1).unwrap();
        backend_2.submit_frame(&frame_2).unwrap();

        let snap_1 = backend_1.glyph_atlas_snapshot(256, 256).unwrap();
        let snap_2 = backend_2.glyph_atlas_snapshot(256, 256).unwrap();
        assert!(
            !snap_1.slots.is_empty(),
            "expected non-empty deterministic atlas slots"
        );
        assert_eq!(snap_1.slots, snap_2.slots);
        assert_eq!(snap_1.rgba, snap_2.rgba);
        assert!(
            snap_1.slots.windows(2).all(|w| w[0].key < w[1].key),
            "atlas slots must be strictly sorted by GlyphAtlasKey"
        );
        assert!(
            snap_1
                .slots
                .iter()
                .any(|s| s.key.subpixel_x == SUBPIXEL_COLR
                    && s.key.context_color_packed == expected_packed),
            "expected non-black COLR key with premultiplied context_color_packed"
        );
        assert!(
            snap_1
                .slots
                .iter()
                .any(|s| s.key.size_bits == 24.0_f32.to_bits() && s.key.glyph_id == 36),
            "expected positive uniform-scale PushLayer glyph preheated at effective size 24.0"
        );

        // Snapshot equality alone does not prove vello_cpu's internal etagere packing;
        // assert byte-identical rendered frames across both backends.
        let px_1 = backend_1.readback_rgba(None).unwrap();
        let px_2 = backend_2.readback_rgba(None).unwrap();
        assert_eq!(px_1.rgba, px_2.rgba);

        // Zero-dimension snapshot must return FormaError::InvalidOperation.
        assert!(matches!(
            backend_1.glyph_atlas_snapshot(0, 0),
            Err(FormaError::InvalidOperation { .. })
        ));
    }

    #[test]
    fn glyph_cell_rasterizer_trims_ink_skips_whitespace_handles_colr_and_replaces_font() {
        let noto: Arc<[u8]> = Arc::from(NOTO_SANS_TTF);
        let colr: Arc<[u8]> = Arc::from(crate::cpu_backend::build_test_colr_font());
        let mut rast = GlyphCellRasterizer::new();

        // font_id == 0 and invalid bytes must fail like CpuBackend::register_font_bytes.
        assert!(matches!(
            rast.register_font_bytes(0, Arc::clone(&noto)),
            Err(FormaError::InvalidOperation { .. })
        ));
        assert!(matches!(
            rast.register_font_bytes(1, Arc::from(&b"not-a-font"[..])),
            Err(FormaError::InvalidOperation { .. })
        ));

        // Initial registration returns Ok(false); identical Arc short-circuits Ok(false).
        assert!(!rast.register_font_bytes(1, Arc::clone(&noto)).unwrap());
        assert!(rast.has_font(1));
        assert!(!rast.register_font_bytes(1, Arc::clone(&noto)).unwrap());

        // Replacing existing font_id with different valid bytes returns Ok(true).
        assert!(rast.register_font_bytes(1, Arc::clone(&colr)).unwrap());
        // Restore Noto under id=1 and COLR under id=2 for rasterization checks.
        assert!(rast.register_font_bytes(1, Arc::clone(&noto)).unwrap());
        assert!(!rast.register_font_bytes(2, Arc::clone(&colr)).unwrap());

        // Outline glyph 'A' (glyph_id 36 in NotoSans-Regular) trims to non-empty white RGB cell.
        let a_cell = rast
            .rasterize(1, 0, 36, 20.0, 1, &[], false, [20, 40, 200, 255])
            .unwrap();
        assert!(a_cell.width > 0 && a_cell.height > 0);
        assert_eq!(
            a_cell.rgba.len(),
            usize::from(a_cell.width) * usize::from(a_cell.height) * 4
        );
        let mut saw_white_ink = false;
        for &px in a_cell.rgba.as_chunks::<4>().0 {
            if px[3] > 0 {
                assert_eq!([px[0], px[1], px[2]], [255, 255, 255]);
                saw_white_ink = true;
            }
        }
        assert!(
            saw_white_ink,
            "expected opaque white outline pixels for 'A'"
        );

        // Whitespace glyph ' ' (glyph_id 3 in NotoSans-Regular) returns empty 0x0 cell.
        let space_cell = rast
            .rasterize(1, 0, 3, 20.0, 0, &[], false, [0, 0, 0, 255])
            .unwrap();
        assert_eq!(space_cell.width, 0);
        assert_eq!(space_cell.height, 0);
        assert!(space_cell.rgba.is_empty());

        // COLR emoji preserves non-white color.
        let colr_cell = rast
            .rasterize(2, 0, 1, 28.0, 0, &[], true, [200, 60, 40, 180])
            .unwrap();
        assert!(colr_cell.width > 0 && colr_cell.height > 0);
        assert!(
            colr_cell
                .rgba
                .as_chunks::<4>()
                .0
                .iter()
                .any(|px| px[3] > 0 && [px[0], px[1], px[2]] != [255, 255, 255]),
            "expected non-white COLR pixels"
        );

        // Missing font_id and non-finite / non-positive sizes return InvalidOperation.
        assert!(matches!(
            rast.rasterize(999, 0, 36, 16.0, 0, &[], false, [0, 0, 0, 255]),
            Err(FormaError::InvalidOperation { .. })
        ));
        assert!(matches!(
            rast.rasterize(1, 0, 36, f32::NAN, 0, &[], false, [0, 0, 0, 255]),
            Err(FormaError::InvalidOperation { .. })
        ));
        assert!(matches!(
            rast.rasterize(1, 0, 36, 0.0, 0, &[], false, [0, 0, 0, 255]),
            Err(FormaError::InvalidOperation { .. })
        ));
    }

    #[test]
    fn active_atlas_map_lru_bounded_under_10000_glyphs() {
        let noto: Arc<[u8]> = Arc::from(NOTO_SANS_TTF);
        let mut cpu = CpuBackend::new(64, 64);
        cpu.register_font_bytes(1, noto).unwrap();

        let mut items = Vec::new();
        for batch in 0..50u32 {
            let glyphs = (0..200u32)
                .map(|j| PositionedGlyph {
                    glyph_id: (j % 50) + 3,
                    x: (j as f32) * 0.25,
                    y: 20.0,
                })
                .collect();
            items.push(glyph_run_item(
                1,
                8.0 + (batch as f32) * 0.25,
                [0, 0, 0, 255],
                false,
                glyphs,
            ));
        }
        let frame = RecordedSceneFrame {
            frame_index: 1,
            items,
        };
        cpu.submit_frame(&frame).unwrap();
        assert!(cpu.active_atlas_map_len() <= crate::cache::DEFAULT_ACTIVE_ATLAS_MAX_ENTRIES);
        assert!(
            cpu.active_atlas_map_bytes() <= crate::cache::DEFAULT_ACTIVE_ATLAS_MAP_BUDGET_BYTES
        );

        cpu.set_deterministic_atlas(true);
        cpu.submit_frame(&frame).unwrap();
        assert!(cpu.active_atlas_map_len() <= crate::cache::DEFAULT_ACTIVE_ATLAS_MAX_ENTRIES);
        assert!(
            cpu.active_atlas_map_bytes() <= crate::cache::DEFAULT_ACTIVE_ATLAS_MAP_BUDGET_BYTES
        );
    }
}
