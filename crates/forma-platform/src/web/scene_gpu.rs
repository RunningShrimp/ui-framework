//! Pure-Rust, host-testable Web `SceneDirect` GPU scene compiler, shelf atlas packer,
//! bounded image cache, gradient LUT baker, and path flattener (`SPEC-V5-06-R1`).

use forma_kernel::{
    Affine2D, FormaError, GlyphRunData, ImageBuffer, ImageFit, NativeViewSlot, Paint, Path,
    PathCommand, PositionedGlyph, RecordedSceneFrame, Rect, SceneItem,
};
use forma_runtime::{Size, WindowId};

/// Single-page glyph atlas dimension in pixels (`1024x1024` RGBA8 = 4 MiB).
pub const ATLAS_SIZE: u16 = 1024;
/// Padding between adjacent glyph cells to avoid bilinear bleed.
pub const ATLAS_PADDING: u16 = 1;
/// Hard cap on cached glyph slots per page.
pub const MAX_GLYPH_SLOTS: usize = 4096;
/// Number of rows inside the gradient LUT texture (`64x64` RGBA8 = 16 KiB).
pub const MAX_GRADIENT_ROWS: u16 = 64;
/// Width of each gradient LUT row in texels.
pub const GRADIENT_LUT_WIDTH: u16 = 64;
/// Maximum number of resident GPU image textures.
pub const MAX_IMAGE_CACHE_ENTRIES: usize = 64;
/// Maximum total GPU image cache bytes (`32 MiB`).
pub const MAX_IMAGE_CACHE_BYTES: usize = 32 * 1024 * 1024;
/// Maximum `PushLayer` nesting depth.
pub const MAX_LAYER_DEPTH: usize = 32;
/// Maximum instance quads emitted per frame.
pub const MAX_INSTANCES_PER_FRAME: usize = 16_384;
/// Maximum distinct affine transforms per uniform buffer chunk (fits WebGL2 min `256` vec4 uniforms).
pub const MAX_GPU_TRANSFORMS: usize = 64;
/// Adaptive Bézier flattening tolerance in device pixels.
pub const PATH_FLATTEN_TOLERANCE_PX: f32 = 0.35;
/// Maximum recursive subdivision depth for path flattening.
const MAX_PATH_FLATTEN_DEPTH: u8 = 10;

/// Flat, copyable presentation counters exported via `debug_present_stats()` (`SPEC-V5-06-R1`).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct WebPresentCounters {
    /// Frames submitted through `PresentFrame::SceneDirect`.
    pub scene_direct_frames: u64,
    /// Frames uploaded via full-screen `PresentFrame::CpuPixels` (must be `0` on GPU backends).
    pub cpu_pixels_uploads: u64,
    /// Cumulative bytes uploaded via `PresentFrame::CpuPixels`.
    pub cpu_pixels_bytes_uploaded: u64,
    /// Glyph atlas cache hits.
    pub glyph_atlas_hits: u64,
    /// Glyph atlas cache misses requiring rasterization.
    pub glyph_atlas_misses: u64,
    /// Sub-rectangle uploads into the GPU glyph atlas texture.
    pub glyph_atlas_uploads: u64,
    /// Number of full-page glyph atlas resets triggered by overflow or font replacement.
    pub glyph_atlas_evictions: u64,
    /// Resident GPU image cache hits.
    pub image_cache_hits: u64,
    /// GPU image texture uploads/re-uploads.
    pub image_cache_uploads: u64,
    /// Cumulative GPU draw calls issued.
    pub draw_calls: u64,
}

/// Discriminant for the unified WebGPU/WebGL2 uber-shader.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[repr(u32)]
pub enum QuadKind {
    /// Solid or gradient axis-aligned rectangle.
    Rect = 0,
    /// Per-corner SDF rounded rectangle with optional gradient and border stroke.
    RoundedRect = 1,
    /// Analytical Gaussian rounded-box shadow.
    BoxShadow = 2,
    /// Textured image quad (also reused for `CpuPixels` fallback blit).
    Image = 3,
    /// Alpha-masked outline glyph tinted by straight RGBA `color`.
    GlyphMask = 4,
    /// Pre-colored emoji/COLR glyph modulated by `color.a`.
    GlyphColor = 5,
    /// Solid cover quad restricted to non-zero stencil (resets stencil unconditionally).
    PathCover = 6,
}

/// Exactly 32 `f32` (`128 B`, 8 × `vec4`) per instance, fitting WebGL2's 16 vertex-attrib slots.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
#[repr(C)]
pub struct InstanceQuad {
    /// `[x, y, w, h]` in device px (expanded for `BoxShadow`).
    pub bounds: [f32; 4],
    /// Corner radii `[tl, tr, br, bl]`.
    pub radii: [f32; 4],
    /// Straight RGBA `[0..1]` multiplied by `layer_opacity`.
    pub color: [f32; 4],
    /// Straight RGBA `[0..1]` stroke color.
    pub border_color: [f32; 4],
    /// `[u0, v0, u1, v1]` for textures; `(x0, y0, x1, y1)`/`(cx, cy, r, 0)` for gradients; shadow box for `BoxShadow`.
    pub uv_rect: [f32; 4],
    /// `[x, y, w, h]` local clip rect (`w < 0` sentinel means unclipped).
    pub clip_rect: [f32; 4],
    /// Clip corner radii `[tl, tr, br, bl]`.
    pub clip_radii: [f32; 4],
    /// `[kind, stroke_or_blur, grad_mode_and_row, transform_index]`.
    pub params: [f32; 4],
}

/// Pack gradient mode (`0` solid, `1` linear, `2` radial) and LUT row (`0..MAX_GRADIENT_ROWS`)
/// into an exact IEEE-754 `f32` integer (`<= 131,135 < 2^24`, zero precision loss).
#[must_use]
pub const fn pack_grad_mode_and_row(mode: u8, row: u16) -> f32 {
    (((mode as u32) << 16) | (row as u32)) as f32
}

/// Recover `(mode, row)` packed by [`pack_grad_mode_and_row`].
#[must_use]
pub fn unpack_grad_mode_and_row(packed: f32) -> (u8, u16) {
    if !packed.is_finite() || packed <= 0.0 {
        return (0, 0);
    }
    let bits = packed.round() as u32;
    (((bits >> 16) & 0xff) as u8, (bits & 0xffff) as u16)
}

/// Serialize `InstanceQuad` slices to raw little/native-endian bytes without `unsafe`.
#[must_use]
pub fn instances_to_bytes(instances: &[InstanceQuad]) -> Vec<u8> {
    let mut out = Vec::with_capacity(instances.len().saturating_mul(128));
    for inst in instances {
        for group in [
            inst.bounds,
            inst.radii,
            inst.color,
            inst.border_color,
            inst.uv_rect,
            inst.clip_rect,
            inst.clip_radii,
            inst.params,
        ] {
            for val in group {
                out.extend_from_slice(&val.to_ne_bytes());
            }
        }
    }
    out
}

/// Serialize `[x, y, transform_index]` path vertices to raw bytes without `unsafe`.
#[must_use]
pub fn path_vertices_to_bytes(verts: &[[f32; 3]]) -> Vec<u8> {
    let mut out = Vec::with_capacity(verts.len().saturating_mul(12));
    for v in verts {
        for val in *v {
            out.extend_from_slice(&val.to_ne_bytes());
        }
    }
    out
}

/// Texture binding associated with a coalesced quad batch.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum BatchTexture {
    /// Pure vector/SDF batch (binds 1×1 white fallback texture on WebGPU).
    None,
    /// Shared RGBA8 glyph atlas page.
    Atlas,
    /// Cached image texture identified by [`WebImageKey`].
    Image(u64),
}

/// Coalesced GPU draw batch executed strictly in painter's order.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum DrawBatch {
    /// Draw `count` instanced quads starting at `start`.
    Quads {
        /// First instance index.
        start: u32,
        /// Number of instances.
        count: u32,
        /// Texture bound at `@binding(2)` / `u_tex`.
        texture: BatchTexture,
    },
    /// Two-pass nonzero-winding stencil fill followed by unconditional-reset cover quad.
    PathStencilFill {
        /// First vertex index in `path_vertices`.
        vert_start: u32,
        /// Vertex count (multiple of 3).
        vert_count: u32,
        /// Instance index of the [`QuadKind::PathCover`] quad in `instances`.
        cover_instance_idx: u32,
    },
    /// Flush GPU encoder before uploading `atlas_pages[page_index]` (prevents mid-encoder `writeTexture`).
    NextAtlasPage {
        /// Target atlas page index inside [`CompiledScene::atlas_pages`].
        page_index: u32,
    },
}

/// Cached placement metrics for one glyph inside the current atlas page.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct AtlasGlyphEntry {
    /// Atlas pixel X.
    pub x: u16,
    /// Atlas pixel Y.
    pub y: u16,
    /// Trimmed glyph cell width.
    pub width: u16,
    /// Trimmed glyph cell height.
    pub height: u16,
    /// Horizontal offset from `(glyph.x.floor(), glyph.y.floor())`.
    pub offset_x: i16,
    /// Vertical offset from `(glyph.x.floor(), glyph.y.floor())`.
    pub offset_y: i16,
    /// Scale factor (`> 1.0` when `font_size > MAX_CACHED_FONT_SIZE`).
    pub scale: f32,
}

/// Pending straight-RGBA8 sub-rectangle upload into the GPU glyph atlas texture.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct GlyphAtlasUpload {
    /// Destination X in atlas pixels.
    pub x: u16,
    /// Destination Y in atlas pixels.
    pub y: u16,
    /// Width in pixels.
    pub width: u16,
    /// Height in pixels.
    pub height: u16,
    /// Straight RGBA8 bytes (`width * height * 4`).
    pub rgba: Vec<u8>,
}

/// Uploads belonging to one atlas epoch/page within a compiled frame.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct AtlasPageUploads {
    /// Newly rasterized sub-rectangles to upload before drawing this page's batches.
    pub uploads: Vec<GlyphAtlasUpload>,
}

/// Lookup result returned by [`GlyphAtlasLookup::lookup_or_insert`].
#[derive(Clone, Debug, PartialEq)]
pub enum AtlasLookupResult {
    /// Already resident on the current GPU atlas page.
    Hit(AtlasGlyphEntry),
    /// Whitespace/empty glyph requiring zero atlas space and zero quad.
    Empty,
    /// Newly rasterized on the current atlas page.
    Miss {
        /// Placement metrics.
        entry: AtlasGlyphEntry,
        /// Pixel sub-rect to upload before drawing this batch.
        upload: GlyphAtlasUpload,
    },
    /// Atlas page overflowed; flush previous batches, clear atlas, then upload `upload` on the new page.
    ResetAndMiss {
        /// Placement metrics on the fresh page.
        entry: AtlasGlyphEntry,
        /// Pixel sub-rect to upload after resetting the atlas.
        upload: GlyphAtlasUpload,
    },
}

/// Abstraction over the GPU glyph atlas lookup so `compile_scene_frame` stays pure and host-testable.
pub trait GlyphAtlasLookup {
    /// Resolve one positioned glyph into atlas coordinates, emitting any needed upload/reset op.
    ///
    /// # Errors
    /// Returns [`FormaError`] if rasterization or font lookup fails.
    fn lookup_or_insert(
        &mut self,
        run: &GlyphRunData,
        glyph: PositionedGlyph,
        counters: &mut WebPresentCounters,
    ) -> Result<AtlasLookupResult, FormaError>;
}

/// Compiled GPU frame emitted by [`compile_scene_frame`].
#[derive(Clone, Debug, Default, PartialEq)]
pub struct CompiledScene {
    /// Instanced quad data (length `<= MAX_INSTANCES_PER_FRAME`).
    pub instances: Vec<InstanceQuad>,
    /// Flattened path triangles `[x, y, transform_index]`.
    pub path_vertices: Vec<[f32; 3]>,
    /// Deduplicated 2D affine transforms `[a, b, c, d, e, f]`.
    pub transforms: Vec<[f32; 6]>,
    /// Gradient LUT RGBA8 texels (`GRADIENT_LUT_WIDTH * MAX_GRADIENT_ROWS * 4`) when `grad_rows_used > 0`.
    pub grad_lut_rgba: Vec<u8>,
    /// Number of gradient rows baked into `grad_lut_rgba`.
    pub grad_rows_used: u16,
    /// Per-epoch glyph atlas uploads (always length `>= 1`).
    pub atlas_pages: Vec<AtlasPageUploads>,
    /// Unique images referenced by this frame, keyed by [`WebImageKey`].
    pub referenced_images: Vec<(u64, ImageBuffer)>,
    /// Ordered GPU draw batches.
    pub batches: Vec<DrawBatch>,
    /// True iff at least one [`DrawBatch::PathStencilFill`] is present.
    pub needs_stencil: bool,
    /// Recorded [`SceneItem::NativeViewSlot`] entries (preserved explicitly, no opaque quad drawn).
    pub native_view_slots: Vec<NativeViewSlot>,
}

/// Self-contained batch chunk whose referenced transforms fit inside `MAX_GPU_TRANSFORMS`.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct TransformUniformChunk {
    /// Local transform table (`len <= max_transforms`).
    pub transforms: Vec<[f32; 6]>,
    /// Remapped quad instances.
    pub instances: Vec<InstanceQuad>,
    /// Remapped path vertices `[x, y, local_transform_index]`.
    pub path_vertices: Vec<[f32; 3]>,
    /// Rebased draw batches.
    pub batches: Vec<DrawBatch>,
}

/// Pure shelf rectangle packer for the glyph atlas texture.
#[derive(Clone, Debug)]
pub struct ShelfAtlasPacker {
    width: u16,
    height: u16,
    padding: u16,
    cursor_x: u16,
    cursor_y: u16,
    shelf_h: u16,
    slots_used: usize,
}

impl ShelfAtlasPacker {
    /// Create a packer for an atlas of `(width, height)` with `padding` between cells.
    #[must_use]
    pub const fn new(width: u16, height: u16, padding: u16) -> Self {
        Self {
            width,
            height,
            padding,
            cursor_x: padding,
            cursor_y: padding,
            shelf_h: 0,
            slots_used: 0,
        }
    }

    /// Allocate a `(cell_w, cell_h)` slot, returning `None` when the page is full.
    pub fn alloc(&mut self, cell_w: u16, cell_h: u16) -> Option<(u16, u16)> {
        if cell_w == 0 || cell_h == 0 || self.slots_used >= MAX_GLYPH_SLOTS {
            return None;
        }
        let fits_row = self
            .cursor_x
            .checked_add(cell_w)
            .and_then(|v| v.checked_add(self.padding))
            .is_some_and(|end| end <= self.width);
        if !fits_row {
            self.cursor_x = self.padding;
            self.cursor_y = self
                .cursor_y
                .checked_add(self.shelf_h)
                .and_then(|v| v.checked_add(self.padding))?;
            self.shelf_h = 0;
        }
        let x_ok = self
            .cursor_x
            .checked_add(cell_w)
            .and_then(|v| v.checked_add(self.padding))
            .is_some_and(|end| end <= self.width);
        let y_ok = self
            .cursor_y
            .checked_add(cell_h)
            .and_then(|v| v.checked_add(self.padding))
            .is_some_and(|end| end <= self.height);
        if !x_ok || !y_ok {
            return None;
        }
        let pos = (self.cursor_x, self.cursor_y);
        self.cursor_x = self
            .cursor_x
            .saturating_add(cell_w)
            .saturating_add(self.padding);
        self.shelf_h = self.shelf_h.max(cell_h);
        self.slots_used = self.slots_used.saturating_add(1);
        Some(pos)
    }

    /// Reset cursor state for a clean atlas page.
    pub fn reset(&mut self) {
        self.cursor_x = self.padding;
        self.cursor_y = self.padding;
        self.shelf_h = 0;
        self.slots_used = 0;
    }
}

/// Stable GPU image cache key derived from `content_id` or 64-bit FNV-1a byte hash.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct WebImageKey(pub u64);

impl WebImageKey {
    /// Compute key using `content_id` when non-zero, otherwise FNV-1a over dimensions + RGBA bytes.
    #[must_use]
    pub fn from_buffer(image: &ImageBuffer) -> Self {
        if image.content_id != 0 {
            return Self(image.content_id);
        }
        let mut hash: u64 = 0xcbf2_9ce4_8422_2325;
        let mut feed = |bytes: &[u8]| {
            for &b in bytes {
                hash ^= u64::from(b);
                hash = hash.wrapping_mul(0x0100_0000_01b3);
            }
        };
        feed(&image.width.to_le_bytes());
        feed(&image.height.to_le_bytes());
        feed(&image.rgba);
        Self(hash)
    }
}

/// Byte- and count-bounded LRU cache for GPU image textures (linear `Vec` beats `BTreeMap` for `<= 64` entries).
#[derive(Debug)]
pub struct BoundedImageCache<V> {
    max_entries: usize,
    max_bytes: usize,
    total_bytes: usize,
    entries: Vec<(WebImageKey, usize, V)>,
}

impl<V> BoundedImageCache<V> {
    /// Create a bounded cache with explicit entry and byte ceilings.
    #[must_use]
    pub const fn new(max_entries: usize, max_bytes: usize) -> Self {
        Self {
            max_entries,
            max_bytes,
            total_bytes: 0,
            entries: Vec::new(),
        }
    }

    /// Total bytes currently held by cached entries.
    #[must_use]
    pub const fn total_bytes(&self) -> usize {
        self.total_bytes
    }

    /// Lookup an entry and promote it to most-recently-used.
    pub fn get(&mut self, key: WebImageKey) -> Option<&V> {
        let pos = self.entries.iter().position(|(k, _, _)| *k == key)?;
        let item = self.entries.remove(pos);
        self.entries.push(item);
        self.entries.last().map(|(_, _, v)| v)
    }

    /// Insert `value` consuming `bytes`, returning any evicted values so GPU handles can be destroyed.
    pub fn insert(&mut self, key: WebImageKey, bytes: usize, value: V) -> Vec<V> {
        let mut evicted = Vec::new();
        if let Some(pos) = self.entries.iter().position(|(k, _, _)| *k == key) {
            let (_, old_bytes, old_val) = self.entries.remove(pos);
            self.total_bytes = self.total_bytes.saturating_sub(old_bytes);
            evicted.push(old_val);
        }
        while !self.entries.is_empty()
            && (self.entries.len() >= self.max_entries
                || self.total_bytes.saturating_add(bytes) > self.max_bytes)
        {
            let (_, old_bytes, old_val) = self.entries.remove(0);
            self.total_bytes = self.total_bytes.saturating_sub(old_bytes);
            evicted.push(old_val);
        }
        self.total_bytes = self.total_bytes.saturating_add(bytes);
        self.entries.push((key, bytes, value));
        evicted
    }

    /// Drain and return all cached values (for context restore / drop cleanup).
    pub fn drain_all(&mut self) -> Vec<V> {
        self.total_bytes = 0;
        self.entries.drain(..).map(|(_, _, v)| v).collect()
    }
}

/// Validate `PresentFrame::SceneDirect` viewport, DPR, window binding, and canvas pixel dimensions.
///
/// # Errors
/// Returns [`FormaError::InvalidOperation`] for mismatched window or non-finite/non-positive dimensions/scale,
/// and [`FormaError::CapabilityDenied`] if `canvas_w`/`canvas_h` differs from `viewport * scale` by `> 1 px`.
pub fn validate_scene_frame_input(
    bound_window: Option<WindowId>,
    window: WindowId,
    canvas_w: u32,
    canvas_h: u32,
    viewport: Size<f32>,
    scale_factor: f32,
) -> Result<(u32, u32), FormaError> {
    if let Some(bound) = bound_window
        && bound != window
    {
        return Err(FormaError::InvalidOperation {
            reason: String::from("window mismatch"),
        });
    }
    if !viewport.width.is_finite()
        || !viewport.height.is_finite()
        || viewport.width <= 0.0
        || viewport.height <= 0.0
        || !scale_factor.is_finite()
        || scale_factor <= 0.0
    {
        return Err(FormaError::InvalidOperation {
            reason: String::from("invalid SceneDirect viewport/scale"),
        });
    }
    if canvas_w == 0 || canvas_h == 0 {
        return Err(FormaError::CapabilityDenied {
            extension: String::from("platform.web"),
            reason: String::from("zero canvas backing size"),
        });
    }
    let exp_w = (f64::from(viewport.width) * f64::from(scale_factor)).round();
    let exp_h = (f64::from(viewport.height) * f64::from(scale_factor)).round();
    let dw = (f64::from(canvas_w) - exp_w).abs();
    let dh = (f64::from(canvas_h) - exp_h).abs();
    if dw > 1.0 || dh > 1.0 {
        return Err(FormaError::CapabilityDenied {
            extension: String::from("platform.web"),
            reason: String::from("canvas size mismatch"),
        });
    }
    Ok((canvas_w, canvas_h))
}

/// Bake linear color stops into one `GRADIENT_LUT_WIDTH * 4` RGBA8 row.
pub fn bake_gradient_row(stops: &[(f32, [u8; 4])], out_row: &mut [u8]) {
    let texels = (out_row.len() / 4).min(usize::from(GRADIENT_LUT_WIDTH));
    if texels == 0 {
        return;
    }
    let mut sorted: Vec<(f32, [u8; 4])> = stops
        .iter()
        .filter(|(t, _)| t.is_finite())
        .map(|&(t, c)| (t.clamp(0.0, 1.0), c))
        .collect();
    sorted.sort_by(|a, b| a.0.total_cmp(&b.0));
    if sorted.is_empty() {
        for px in out_row.as_chunks_mut::<4>().0.iter_mut().take(texels) {
            *px = [0, 0, 0, 0];
        }
        return;
    }
    let last_idx = texels.saturating_sub(1).max(1) as f32;
    for i in 0..texels {
        let t = (i as f32) / last_idx;
        let color = sample_stops(&sorted, t);
        let base = i * 4;
        out_row[base..base + 4].copy_from_slice(&color);
    }
}

fn sample_stops(sorted: &[(f32, [u8; 4])], t: f32) -> [u8; 4] {
    let Some(first) = sorted.first() else {
        return [0, 0, 0, 0];
    };
    if t <= first.0 || sorted.len() == 1 {
        return first.1;
    }
    for win in sorted.windows(2) {
        let (t0, c0) = win[0];
        let (t1, c1) = win[1];
        if t <= t1 {
            let span = (t1 - t0).max(1e-6);
            let k = ((t - t0) / span).clamp(0.0, 1.0);
            let lerp = |a: u8, b: u8| -> u8 {
                (f32::from(a) + (f32::from(b) - f32::from(a)) * k)
                    .round()
                    .clamp(0.0, 255.0) as u8
            };
            return [
                lerp(c0[0], c1[0]),
                lerp(c0[1], c1[1]),
                lerp(c0[2], c1[2]),
                lerp(c0[3], c1[3]),
            ];
        }
    }
    sorted.last().map_or([0, 0, 0, 0], |(_, c)| *c)
}

/// Adaptively flatten a kernel [`Path`] into triangle-fan vertices and compute its bounding box.
#[must_use]
pub fn flatten_path_to_triangles(path: &Path, tolerance_px: f32) -> (Vec<[f32; 2]>, Option<Rect>) {
    let tol = if tolerance_px.is_finite() && tolerance_px > 0.01 {
        tolerance_px
    } else {
        PATH_FLATTEN_TOLERANCE_PX
    };
    let mut verts = Vec::new();
    let mut min_x = f32::INFINITY;
    let mut min_y = f32::INFINITY;
    let mut max_x = f32::NEG_INFINITY;
    let mut max_y = f32::NEG_INFINITY;
    let mut start: Option<[f32; 2]> = None;
    let mut curr: Option<[f32; 2]> = None;

    let mut push_tri = |a: [f32; 2], b: [f32; 2], c: [f32; 2]| {
        if ![a[0], a[1], b[0], b[1], c[0], c[1]]
            .iter()
            .all(|v| v.is_finite())
        {
            return;
        }
        verts.push(a);
        verts.push(b);
        verts.push(c);
        for p in [a, b, c] {
            min_x = min_x.min(p[0]);
            min_y = min_y.min(p[1]);
            max_x = max_x.max(p[0]);
            max_y = max_y.max(p[1]);
        }
    };

    for cmd in &path.commands {
        match *cmd {
            PathCommand::MoveTo(x, y) => {
                if x.is_finite() && y.is_finite() {
                    start = Some([x, y]);
                    curr = Some([x, y]);
                }
            }
            PathCommand::LineTo(x, y) => {
                if x.is_finite()
                    && y.is_finite()
                    && let (Some(s), Some(c)) = (start, curr)
                {
                    push_tri(s, c, [x, y]);
                    curr = Some([x, y]);
                }
            }
            PathCommand::QuadTo(cx, cy, x, y) => {
                if [cx, cy, x, y].iter().all(|v| v.is_finite())
                    && let (Some(s), Some(c)) = (start, curr)
                {
                    let mut segs = Vec::new();
                    flatten_quad(c, [cx, cy], [x, y], tol, 0, &mut segs);
                    let mut prev = c;
                    for pt in segs {
                        push_tri(s, prev, pt);
                        prev = pt;
                    }
                    curr = Some([x, y]);
                }
            }
            PathCommand::CubicTo(x1, y1, x2, y2, x, y) => {
                if [x1, y1, x2, y2, x, y].iter().all(|v| v.is_finite())
                    && let (Some(s), Some(c)) = (start, curr)
                {
                    let mut segs = Vec::new();
                    flatten_cubic(c, [x1, y1], [x2, y2], [x, y], tol, 0, &mut segs);
                    let mut prev = c;
                    for pt in segs {
                        push_tri(s, prev, pt);
                        prev = pt;
                    }
                    curr = Some([x, y]);
                }
            }
            PathCommand::Close => {
                curr = start;
            }
        }
    }

    if verts.is_empty() || !min_x.is_finite() || max_x <= min_x || max_y <= min_y {
        return (Vec::new(), None);
    }
    (
        verts,
        Some(Rect {
            x: min_x,
            y: min_y,
            width: max_x - min_x,
            height: max_y - min_y,
        }),
    )
}

fn mid(a: [f32; 2], b: [f32; 2]) -> [f32; 2] {
    [(a[0] + b[0]) * 0.5, (a[1] + b[1]) * 0.5]
}

fn point_line_dist(p: [f32; 2], a: [f32; 2], b: [f32; 2]) -> f32 {
    let dx = b[0] - a[0];
    let dy = b[1] - a[1];
    let len_sq = dx * dx + dy * dy;
    if len_sq <= 1e-6 {
        let ex = p[0] - a[0];
        let ey = p[1] - a[1];
        return (ex * ex + ey * ey).sqrt();
    }
    ((p[0] - a[0]) * dy - (p[1] - a[1]) * dx).abs() / len_sq.sqrt()
}

fn flatten_quad(
    p0: [f32; 2],
    p1: [f32; 2],
    p2: [f32; 2],
    tol: f32,
    depth: u8,
    out: &mut Vec<[f32; 2]>,
) {
    if depth >= MAX_PATH_FLATTEN_DEPTH || point_line_dist(p1, p0, p2) <= tol {
        out.push(p2);
        return;
    }
    let p01 = mid(p0, p1);
    let p12 = mid(p1, p2);
    let p012 = mid(p01, p12);
    flatten_quad(p0, p01, p012, tol, depth + 1, out);
    flatten_quad(p012, p12, p2, tol, depth + 1, out);
}

fn flatten_cubic(
    p0: [f32; 2],
    p1: [f32; 2],
    p2: [f32; 2],
    p3: [f32; 2],
    tol: f32,
    depth: u8,
    out: &mut Vec<[f32; 2]>,
) {
    let d = point_line_dist(p1, p0, p3).max(point_line_dist(p2, p0, p3));
    if depth >= MAX_PATH_FLATTEN_DEPTH || d <= tol {
        out.push(p3);
        return;
    }
    let p01 = mid(p0, p1);
    let p12 = mid(p1, p2);
    let p23 = mid(p2, p3);
    let p012 = mid(p01, p12);
    let p123 = mid(p12, p23);
    let p0123 = mid(p012, p123);
    flatten_cubic(p0, p01, p012, p0123, tol, depth + 1, out);
    flatten_cubic(p0123, p123, p23, p3, tol, depth + 1, out);
}

#[derive(Clone, Copy)]
struct LayerState {
    clip_rect: [f32; 4],
    clip_radii: [f32; 4],
    opacity: f32,
    transform: [f64; 6],
    transform_idx: u32,
}

fn mul_affine(parent: [f64; 6], child: [f64; 6]) -> [f64; 6] {
    [
        parent[0] * child[0] + parent[2] * child[1],
        parent[1] * child[0] + parent[3] * child[1],
        parent[0] * child[2] + parent[2] * child[3],
        parent[1] * child[2] + parent[3] * child[3],
        parent[0] * child[4] + parent[2] * child[5] + parent[4],
        parent[1] * child[4] + parent[3] * child[5] + parent[5],
    ]
}

fn intern_transform(table: &mut Vec<[f32; 6]>, affine: [f64; 6]) -> u32 {
    let mat = [
        affine[0] as f32,
        affine[1] as f32,
        affine[2] as f32,
        affine[3] as f32,
        affine[4] as f32,
        affine[5] as f32,
    ];
    if let Some(idx) = table.iter().position(|m| *m == mat) {
        return idx as u32;
    }
    let idx = table.len() as u32;
    table.push(mat);
    idx
}

fn is_valid_rect(r: Rect) -> bool {
    r.x.is_finite()
        && r.y.is_finite()
        && r.width.is_finite()
        && r.height.is_finite()
        && r.width > 0.0
        && r.height > 0.0
}

fn normalize_rgba(rgba: [u8; 4], opacity: f32) -> [f32; 4] {
    [
        f32::from(rgba[0]) / 255.0,
        f32::from(rgba[1]) / 255.0,
        f32::from(rgba[2]) / 255.0,
        (f32::from(rgba[3]) / 255.0) * opacity,
    ]
}

fn clamp_radii(rect: Rect, radii: [f32; 4]) -> [f32; 4] {
    let max_r = (rect.width.min(rect.height) * 0.5).max(0.0);
    let c = |r: f32| {
        if r.is_finite() {
            r.clamp(0.0, max_r)
        } else {
            0.0
        }
    };
    [c(radii[0]), c(radii[1]), c(radii[2]), c(radii[3])]
}

fn intersect_clip(layer_rect: [f32; 4], item_clip: Option<Rect>) -> ([f32; 4], bool) {
    let Some(c) = item_clip else {
        return (layer_rect, false);
    };
    if !is_valid_rect(c) {
        return ([0.0, 0.0, 0.0, 0.0], true);
    }
    if layer_rect[2] < 0.0 {
        return ([c.x, c.y, c.width, c.height], false);
    }
    let x0 = layer_rect[0].max(c.x);
    let y0 = layer_rect[1].max(c.y);
    let x1 = (layer_rect[0] + layer_rect[2]).min(c.x + c.width);
    let y1 = (layer_rect[1] + layer_rect[3]).min(c.y + c.height);
    if x1 <= x0 || y1 <= y0 {
        ([0.0, 0.0, 0.0, 0.0], true)
    } else {
        ([x0, y0, x1 - x0, y1 - y0], false)
    }
}

#[allow(clippy::too_many_arguments)]
fn push_solid_rrect(
    scene: &mut CompiledScene,
    counters: &mut WebPresentCounters,
    layer: LayerState,
    rect: Rect,
    radii: [f32; 4],
    rgba: [u8; 4],
    clip: Option<Rect>,
) -> Result<(), FormaError> {
    if !is_valid_rect(rect) || rgba[3] == 0 {
        return Ok(());
    }
    let (clip_rect, culled) = intersect_clip(layer.clip_rect, clip);
    if culled {
        return Ok(());
    }
    push_quad(
        scene,
        counters,
        BatchTexture::None,
        InstanceQuad {
            bounds: [rect.x, rect.y, rect.width, rect.height],
            radii: clamp_radii(rect, radii),
            color: normalize_rgba(rgba, layer.opacity),
            border_color: [0.0; 4],
            uv_rect: [0.0; 4],
            clip_rect,
            clip_radii: layer.clip_radii,
            params: [
                QuadKind::RoundedRect as u32 as f32,
                0.0,
                0.0,
                layer.transform_idx as f32,
            ],
        },
    )
}

fn push_quad(
    scene: &mut CompiledScene,
    counters: &mut WebPresentCounters,
    texture: BatchTexture,
    quad: InstanceQuad,
) -> Result<(), FormaError> {
    if scene.instances.len() >= MAX_INSTANCES_PER_FRAME {
        return Err(FormaError::InvalidOperation {
            reason: String::from("SceneDirect instance limit exceeded"),
        });
    }
    let start = scene.instances.len() as u32;
    scene.instances.push(quad);
    if let Some(DrawBatch::Quads {
        count,
        texture: prev_tex,
        ..
    }) = scene.batches.last_mut()
        && *prev_tex == texture
    {
        *count = count.saturating_add(1);
        return Ok(());
    }
    scene.batches.push(DrawBatch::Quads {
        start,
        count: 1,
        texture,
    });
    counters.draw_calls = counters.draw_calls.saturating_add(1);
    Ok(())
}

fn bake_paint(scene: &mut CompiledScene, paint: &Paint, opacity: f32) -> ([f32; 4], [f32; 4], f32) {
    match paint {
        Paint::Solid(rgba) => (normalize_rgba(*rgba, opacity), [0.0; 4], 0.0),
        Paint::LinearGradient { start, end, stops } => {
            if usize::from(scene.grad_rows_used) >= usize::from(MAX_GRADIENT_ROWS) {
                let fallback = stops.first().map_or([0, 0, 0, 0], |(_, c)| *c);
                return (normalize_rgba(fallback, opacity), [0.0; 4], 0.0);
            }
            if scene.grad_lut_rgba.is_empty() {
                scene.grad_lut_rgba.resize(
                    usize::from(GRADIENT_LUT_WIDTH) * usize::from(MAX_GRADIENT_ROWS) * 4,
                    0,
                );
            }
            let row = scene.grad_rows_used;
            scene.grad_rows_used = scene.grad_rows_used.saturating_add(1);
            let row_bytes = usize::from(GRADIENT_LUT_WIDTH) * 4;
            let off = usize::from(row) * row_bytes;
            bake_gradient_row(stops, &mut scene.grad_lut_rgba[off..off + row_bytes]);
            (
                [1.0, 1.0, 1.0, opacity],
                [start.0, start.1, end.0, end.1],
                pack_grad_mode_and_row(1, row),
            )
        }
        Paint::RadialGradient {
            center,
            radius,
            stops,
        } => {
            if usize::from(scene.grad_rows_used) >= usize::from(MAX_GRADIENT_ROWS) {
                let fallback = stops.first().map_or([0, 0, 0, 0], |(_, c)| *c);
                return (normalize_rgba(fallback, opacity), [0.0; 4], 0.0);
            }
            if scene.grad_lut_rgba.is_empty() {
                scene.grad_lut_rgba.resize(
                    usize::from(GRADIENT_LUT_WIDTH) * usize::from(MAX_GRADIENT_ROWS) * 4,
                    0,
                );
            }
            let row = scene.grad_rows_used;
            scene.grad_rows_used = scene.grad_rows_used.saturating_add(1);
            let row_bytes = usize::from(GRADIENT_LUT_WIDTH) * 4;
            let off = usize::from(row) * row_bytes;
            bake_gradient_row(stops, &mut scene.grad_lut_rgba[off..off + row_bytes]);
            (
                [1.0, 1.0, 1.0, opacity],
                [center.0, center.1, (*radius).max(0.001), 0.0],
                pack_grad_mode_and_row(2, row),
            )
        }
    }
}

fn image_fit_bounds_and_uv(rect: Rect, img_w: u32, img_h: u32, fit: ImageFit) -> (Rect, [f32; 4]) {
    if img_w == 0 || img_h == 0 || rect.width <= 0.0 || rect.height <= 0.0 {
        return (rect, [0.0, 0.0, 1.0, 1.0]);
    }
    let src_ar = (img_w as f32) / (img_h as f32);
    let dst_ar = rect.width / rect.height;
    match fit {
        ImageFit::Fill => (rect, [0.0, 0.0, 1.0, 1.0]),
        ImageFit::Cover => {
            if src_ar > dst_ar {
                let frac = (dst_ar / src_ar).clamp(0.0, 1.0);
                let pad = (1.0 - frac) * 0.5;
                (rect, [pad, 0.0, 1.0 - pad, 1.0])
            } else {
                let frac = (src_ar / dst_ar).clamp(0.0, 1.0);
                let pad = (1.0 - frac) * 0.5;
                (rect, [0.0, pad, 1.0, 1.0 - pad])
            }
        }
        ImageFit::Contain => {
            if src_ar > dst_ar {
                let h = rect.width / src_ar;
                let y = rect.y + (rect.height - h) * 0.5;
                (
                    Rect {
                        x: rect.x,
                        y,
                        width: rect.width,
                        height: h,
                    },
                    [0.0, 0.0, 1.0, 1.0],
                )
            } else {
                let w = rect.height * src_ar;
                let x = rect.x + (rect.width - w) * 0.5;
                (
                    Rect {
                        x,
                        y: rect.y,
                        width: w,
                        height: rect.height,
                    },
                    [0.0, 0.0, 1.0, 1.0],
                )
            }
        }
    }
}

/// Compile a [`RecordedSceneFrame`] into painter-ordered GPU batches without CPU pixel readback.
///
/// # Errors
/// Returns [`FormaError::InvalidOperation`] if layer depth exceeds [`MAX_LAYER_DEPTH`],
/// instance count exceeds [`MAX_INSTANCES_PER_FRAME`], or glyph lookup fails.
pub fn compile_scene_frame(
    frame: &RecordedSceneFrame,
    _viewport_px: (u32, u32),
    dpr: f32,
    atlas: &mut dyn GlyphAtlasLookup,
    counters: &mut WebPresentCounters,
) -> Result<CompiledScene, FormaError> {
    let eff_dpr = if dpr.is_finite() && dpr > 0.0 {
        dpr
    } else {
        1.0
    };
    let mut scene = CompiledScene {
        transforms: vec![[1.0, 0.0, 0.0, 1.0, 0.0, 0.0]],
        atlas_pages: vec![AtlasPageUploads::default()],
        ..CompiledScene::default()
    };
    let mut current_layer = LayerState {
        clip_rect: [0.0, 0.0, -1.0, 0.0],
        clip_radii: [0.0; 4],
        opacity: 1.0,
        transform: Affine2D::IDENTITY.0,
        transform_idx: 0,
    };
    let mut stack: Vec<LayerState> = Vec::new();

    for item in &frame.items {
        match item {
            SceneItem::PushLayer {
                clip,
                opacity,
                transform,
            } => {
                if stack.len() >= MAX_LAYER_DEPTH {
                    return Err(FormaError::InvalidOperation {
                        reason: String::from("PushLayer depth exceeded"),
                    });
                }
                stack.push(current_layer);
                let next_op = if opacity.is_finite() {
                    (current_layer.opacity * opacity.clamp(0.0, 1.0)).clamp(0.0, 1.0)
                } else {
                    current_layer.opacity
                };
                let next_xform = mul_affine(current_layer.transform, transform.0);
                let next_xform_idx = intern_transform(&mut scene.transforms, next_xform);
                let mut next_clip = current_layer.clip_rect;
                let mut next_radii = current_layer.clip_radii;
                if next_clip[2] >= 0.0
                    && (transform.0[0] - 1.0).abs() <= 1e-6
                    && (transform.0[3] - 1.0).abs() <= 1e-6
                    && transform.0[1].abs() <= 1e-6
                    && transform.0[2].abs() <= 1e-6
                {
                    next_clip[0] -= transform.0[4] as f32;
                    next_clip[1] -= transform.0[5] as f32;
                }
                if let Some(rc) = clip {
                    let (inter, _) = intersect_clip(next_clip, Some(rc.rect));
                    next_clip = inter;
                    next_radii = clamp_radii(rc.rect, rc.radii);
                }
                current_layer = LayerState {
                    clip_rect: next_clip,
                    clip_radii: next_radii,
                    opacity: next_op,
                    transform: next_xform,
                    transform_idx: next_xform_idx,
                };
            }
            SceneItem::PopLayer => {
                if let Some(prev) = stack.pop() {
                    current_layer = prev;
                }
            }
            SceneItem::Rect { rect, rgba, clip } => {
                if !is_valid_rect(*rect) || rgba[3] == 0 {
                    continue;
                }
                let (clip_rect, culled) = intersect_clip(current_layer.clip_rect, *clip);
                if culled {
                    continue;
                }
                push_quad(
                    &mut scene,
                    counters,
                    BatchTexture::None,
                    InstanceQuad {
                        bounds: [rect.x, rect.y, rect.width, rect.height],
                        radii: [0.0; 4],
                        color: normalize_rgba(*rgba, current_layer.opacity),
                        border_color: [0.0; 4],
                        uv_rect: [0.0; 4],
                        clip_rect,
                        clip_radii: current_layer.clip_radii,
                        params: [
                            QuadKind::Rect as u32 as f32,
                            0.0,
                            0.0,
                            current_layer.transform_idx as f32,
                        ],
                    },
                )?;
            }
            SceneItem::RoundedRect {
                rect,
                radii,
                fill,
                border,
                clip,
            } => {
                if !is_valid_rect(*rect) {
                    continue;
                }
                let (clip_rect, culled) = intersect_clip(current_layer.clip_rect, *clip);
                if culled {
                    continue;
                }
                let (color, uv_rect, grad_packed) =
                    bake_paint(&mut scene, fill, current_layer.opacity);
                let (stroke_w, border_color) = match border {
                    Some(s) if s.width.is_finite() && s.width > 0.0 && s.color[3] > 0 => {
                        (s.width, normalize_rgba(s.color, current_layer.opacity))
                    }
                    _ => (0.0, [0.0; 4]),
                };
                push_quad(
                    &mut scene,
                    counters,
                    BatchTexture::None,
                    InstanceQuad {
                        bounds: [rect.x, rect.y, rect.width, rect.height],
                        radii: clamp_radii(*rect, *radii),
                        color,
                        border_color,
                        uv_rect,
                        clip_rect,
                        clip_radii: current_layer.clip_radii,
                        params: [
                            QuadKind::RoundedRect as u32 as f32,
                            stroke_w,
                            grad_packed,
                            current_layer.transform_idx as f32,
                        ],
                    },
                )?;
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
                if !is_valid_rect(*rect) || color[3] == 0 {
                    continue;
                }
                let (clip_rect, culled) = intersect_clip(current_layer.clip_rect, *clip);
                if culled {
                    continue;
                }
                let blur_clean = if blur.is_finite() && *blur > 0.0 {
                    *blur
                } else {
                    0.0
                };
                let spread_clean = if spread.is_finite() { *spread } else { 0.0 };
                let dx = if offset.0.is_finite() { offset.0 } else { 0.0 };
                let dy = if offset.1.is_finite() { offset.1 } else { 0.0 };
                let sx = rect.x + dx - spread_clean;
                let sy = rect.y + dy - spread_clean;
                let sw = (rect.width + spread_clean * 2.0).max(0.0);
                let sh = (rect.height + spread_clean * 2.0).max(0.0);
                let pad = blur_clean * 1.5;
                let expanded = [sx - pad, sy - pad, sw + pad * 2.0, sh + pad * 2.0];
                push_quad(
                    &mut scene,
                    counters,
                    BatchTexture::None,
                    InstanceQuad {
                        bounds: expanded,
                        radii: clamp_radii(
                            Rect {
                                x: sx,
                                y: sy,
                                width: sw,
                                height: sh,
                            },
                            [
                                (radii[0] + spread_clean).max(0.0),
                                (radii[1] + spread_clean).max(0.0),
                                (radii[2] + spread_clean).max(0.0),
                                (radii[3] + spread_clean).max(0.0),
                            ],
                        ),
                        color: normalize_rgba(*color, current_layer.opacity),
                        border_color: [0.0; 4],
                        uv_rect: [sx, sy, sw, sh],
                        clip_rect,
                        clip_radii: current_layer.clip_radii,
                        params: [
                            QuadKind::BoxShadow as u32 as f32,
                            blur_clean,
                            0.0,
                            current_layer.transform_idx as f32,
                        ],
                    },
                )?;
            }
            SceneItem::BackdropBlur {
                rect,
                radii,
                tint,
                clip,
                ..
            } => {
                // Full Dual-Kawase BackdropBlur belongs to SPEC-V5-06-R2; encode as tinted translucent glass card.
                push_solid_rrect(
                    &mut scene,
                    counters,
                    current_layer,
                    *rect,
                    *radii,
                    *tint,
                    *clip,
                )?;
            }
            SceneItem::Image {
                rect,
                image,
                fit,
                radii,
                clip,
            } => {
                if !is_valid_rect(*rect) || image.width == 0 || image.height == 0 {
                    continue;
                }
                let expected_len = usize::try_from(image.width)
                    .ok()
                    .and_then(|w| {
                        usize::try_from(image.height)
                            .ok()
                            .and_then(|h| w.checked_mul(h))
                    })
                    .and_then(|px| px.checked_mul(4));
                if expected_len != Some(image.rgba.len()) {
                    continue;
                }
                let (clip_rect, culled) = intersect_clip(current_layer.clip_rect, *clip);
                if culled {
                    continue;
                }
                let key = WebImageKey::from_buffer(image);
                if !scene.referenced_images.iter().any(|(k, _)| *k == key.0) {
                    scene.referenced_images.push((key.0, image.clone()));
                }
                let (dest, uv_rect) =
                    image_fit_bounds_and_uv(*rect, image.width, image.height, *fit);
                push_quad(
                    &mut scene,
                    counters,
                    BatchTexture::Image(key.0),
                    InstanceQuad {
                        bounds: [dest.x, dest.y, dest.width, dest.height],
                        radii: clamp_radii(dest, *radii),
                        color: [1.0, 1.0, 1.0, current_layer.opacity],
                        border_color: [0.0; 4],
                        uv_rect,
                        clip_rect,
                        clip_radii: current_layer.clip_radii,
                        params: [
                            QuadKind::Image as u32 as f32,
                            0.0,
                            0.0,
                            current_layer.transform_idx as f32,
                        ],
                    },
                )?;
            }
            SceneItem::GlyphRun { run, bounds, clip } => {
                if !is_valid_rect(*bounds)
                    || run.glyphs.is_empty()
                    || !run.font_size.is_finite()
                    || run.font_size <= 0.0
                    || (!run.is_color && run.rgba[3] == 0)
                {
                    continue;
                }
                let (clip_rect, culled) = intersect_clip(current_layer.clip_rect, *clip);
                if culled {
                    continue;
                }
                let kind = if run.is_color {
                    QuadKind::GlyphColor
                } else {
                    QuadKind::GlyphMask
                };
                let color = if run.is_color {
                    [
                        1.0,
                        1.0,
                        1.0,
                        (f32::from(run.rgba[3]) / 255.0) * current_layer.opacity,
                    ]
                } else {
                    normalize_rgba(run.rgba, current_layer.opacity)
                };
                let inv_atlas = 1.0 / f32::from(ATLAS_SIZE);
                for g in &run.glyphs {
                    if !g.x.is_finite() || !g.y.is_finite() {
                        continue;
                    }
                    let entry = match atlas.lookup_or_insert(run, *g, counters)? {
                        AtlasLookupResult::Hit(e) => e,
                        AtlasLookupResult::Empty => continue,
                        AtlasLookupResult::Miss { entry, upload } => {
                            if let Some(page) = scene.atlas_pages.last_mut() {
                                page.uploads.push(upload);
                            }
                            entry
                        }
                        AtlasLookupResult::ResetAndMiss { entry, upload } => {
                            let next_page_idx = scene.atlas_pages.len() as u32;
                            scene.atlas_pages.push(AtlasPageUploads {
                                uploads: vec![upload],
                            });
                            scene.batches.push(DrawBatch::NextAtlasPage {
                                page_index: next_page_idx,
                            });
                            entry
                        }
                    };
                    if entry.width == 0 || entry.height == 0 {
                        continue;
                    }
                    let scale = if entry.scale.is_finite() && entry.scale > 0.0 {
                        entry.scale
                    } else {
                        1.0
                    };
                    let gx = (g.x * eff_dpr).floor() / eff_dpr + f32::from(entry.offset_x) * scale;
                    let gy = (g.y * eff_dpr).floor() / eff_dpr + f32::from(entry.offset_y) * scale;
                    let gw = f32::from(entry.width) * scale;
                    let gh = f32::from(entry.height) * scale;
                    let u0 = f32::from(entry.x) * inv_atlas;
                    let v0 = f32::from(entry.y) * inv_atlas;
                    let u1 = f32::from(entry.x.saturating_add(entry.width)) * inv_atlas;
                    let v1 = f32::from(entry.y.saturating_add(entry.height)) * inv_atlas;
                    push_quad(
                        &mut scene,
                        counters,
                        BatchTexture::Atlas,
                        InstanceQuad {
                            bounds: [gx, gy, gw, gh],
                            radii: [0.0; 4],
                            color,
                            border_color: [0.0; 4],
                            uv_rect: [u0, v0, u1, v1],
                            clip_rect,
                            clip_radii: current_layer.clip_radii,
                            params: [
                                kind as u32 as f32,
                                0.0,
                                0.0,
                                current_layer.transform_idx as f32,
                            ],
                        },
                    )?;
                }
            }
            SceneItem::Path { path, rgba, clip } => {
                if rgba[3] == 0 {
                    continue;
                }
                let (clip_rect, culled) = intersect_clip(current_layer.clip_rect, *clip);
                if culled {
                    continue;
                }
                let (tri_verts, Some(bounds)) =
                    flatten_path_to_triangles(path, PATH_FLATTEN_TOLERANCE_PX)
                else {
                    continue;
                };
                if scene.instances.len() >= MAX_INSTANCES_PER_FRAME {
                    return Err(FormaError::InvalidOperation {
                        reason: String::from("SceneDirect instance limit exceeded"),
                    });
                }
                let vert_start = scene.path_vertices.len() as u32;
                let t_idx_f = current_layer.transform_idx as f32;
                for [vx, vy] in tri_verts {
                    scene.path_vertices.push([vx, vy, t_idx_f]);
                }
                let vert_count = (scene.path_vertices.len() as u32).saturating_sub(vert_start);
                let cover_instance_idx = scene.instances.len() as u32;
                scene.instances.push(InstanceQuad {
                    bounds: [
                        bounds.x - 1.0,
                        bounds.y - 1.0,
                        bounds.width + 2.0,
                        bounds.height + 2.0,
                    ],
                    radii: [0.0; 4],
                    color: normalize_rgba(*rgba, current_layer.opacity),
                    border_color: [0.0; 4],
                    uv_rect: [0.0; 4],
                    clip_rect,
                    clip_radii: current_layer.clip_radii,
                    params: [QuadKind::PathCover as u32 as f32, 0.0, 0.0, t_idx_f],
                });
                scene.batches.push(DrawBatch::PathStencilFill {
                    vert_start,
                    vert_count,
                    cover_instance_idx,
                });
                scene.needs_stencil = true;
                counters.draw_calls = counters.draw_calls.saturating_add(2);
            }
            SceneItem::WideRect {
                rect,
                radii,
                color,
                clip,
            } => {
                if let Ok(rgba) = color.to_srgb_rgba8() {
                    push_solid_rrect(
                        &mut scene,
                        counters,
                        current_layer,
                        *rect,
                        *radii,
                        rgba,
                        *clip,
                    )?;
                }
            }
            SceneItem::NativeViewSlot(slot) => {
                // Native OS / external texture slots are tracked explicitly without emitting an opaque quad.
                scene.native_view_slots.push(slot.clone());
            }
        }
    }

    Ok(scene)
}

/// Partition `compiled` into painter-ordered uniform chunks each referencing `<= max_transforms`.
#[must_use]
pub fn chunk_scene_for_uniform_transforms(
    compiled: &CompiledScene,
    max_transforms: usize,
) -> Vec<TransformUniformChunk> {
    let limit = max_transforms.max(1);
    if compiled.transforms.len() <= limit {
        return vec![TransformUniformChunk {
            transforms: compiled.transforms.clone(),
            instances: compiled.instances.clone(),
            path_vertices: compiled.path_vertices.clone(),
            batches: compiled.batches.clone(),
        }];
    }

    let mut chunks: Vec<TransformUniformChunk> = Vec::new();
    let mut cur = TransformUniformChunk::default();
    let mut map: Vec<(usize, u32)> = Vec::new();

    let flush = |chunks: &mut Vec<TransformUniformChunk>,
                 cur: &mut TransformUniformChunk,
                 map: &mut Vec<(usize, u32)>| {
        if !cur.batches.is_empty() {
            chunks.push(std::mem::take(cur));
            map.clear();
        }
    };

    let intern_local = |cur: &mut TransformUniformChunk,
                        map: &mut Vec<(usize, u32)>,
                        global_idx: usize|
     -> Option<u32> {
        if let Some(&(_, local)) = map.iter().find(|(g, _)| *g == global_idx) {
            return Some(local);
        }
        if cur.transforms.len() >= limit {
            return None;
        }
        let local = cur.transforms.len() as u32;
        let mat = compiled
            .transforms
            .get(global_idx)
            .copied()
            .unwrap_or([1.0, 0.0, 0.0, 1.0, 0.0, 0.0]);
        cur.transforms.push(mat);
        map.push((global_idx, local));
        Some(local)
    };

    for &batch in &compiled.batches {
        match batch {
            DrawBatch::NextAtlasPage { page_index } => {
                cur.batches.push(DrawBatch::NextAtlasPage { page_index });
                flush(&mut chunks, &mut cur, &mut map);
            }
            DrawBatch::Quads {
                start,
                count,
                texture,
            } => {
                let s = start as usize;
                let end = s
                    .saturating_add(count as usize)
                    .min(compiled.instances.len());
                for mut inst in compiled.instances[s..end].iter().copied() {
                    let g_idx = inst.params[3].round().max(0.0) as usize;
                    let local = match intern_local(&mut cur, &mut map, g_idx) {
                        Some(l) => l,
                        None => {
                            flush(&mut chunks, &mut cur, &mut map);
                            intern_local(&mut cur, &mut map, g_idx).unwrap_or(0)
                        }
                    };
                    inst.params[3] = local as f32;
                    let inst_start = cur.instances.len() as u32;
                    cur.instances.push(inst);
                    if let Some(DrawBatch::Quads {
                        count: prev_count,
                        texture: prev_tex,
                        ..
                    }) = cur.batches.last_mut()
                        && *prev_tex == texture
                    {
                        *prev_count = prev_count.saturating_add(1);
                    } else {
                        cur.batches.push(DrawBatch::Quads {
                            start: inst_start,
                            count: 1,
                            texture,
                        });
                    }
                }
            }
            DrawBatch::PathStencilFill {
                vert_start,
                vert_count,
                cover_instance_idx,
            } => {
                let Some(mut cover) = compiled.instances.get(cover_instance_idx as usize).copied()
                else {
                    continue;
                };
                let g_idx = cover.params[3].round().max(0.0) as usize;
                if !map.iter().any(|(g, _)| *g == g_idx) && cur.transforms.len() >= limit {
                    flush(&mut chunks, &mut cur, &mut map);
                }
                let local = intern_local(&mut cur, &mut map, g_idx).unwrap_or(0);
                cover.params[3] = local as f32;
                let v_s = vert_start as usize;
                let v_e = v_s
                    .saturating_add(vert_count as usize)
                    .min(compiled.path_vertices.len());
                let new_v_start = cur.path_vertices.len() as u32;
                for mut v in compiled.path_vertices[v_s..v_e].iter().copied() {
                    v[2] = local as f32;
                    cur.path_vertices.push(v);
                }
                let new_v_count = (cur.path_vertices.len() as u32).saturating_sub(new_v_start);
                let new_cover_idx = cur.instances.len() as u32;
                cur.instances.push(cover);
                cur.batches.push(DrawBatch::PathStencilFill {
                    vert_start: new_v_start,
                    vert_count: new_v_count,
                    cover_instance_idx: new_cover_idx,
                });
            }
        }
    }
    flush(&mut chunks, &mut cur, &mut map);
    chunks
}

#[cfg(test)]
#[allow(clippy::unwrap_used, clippy::expect_used)]
mod tests {
    use super::*;
    use forma_kernel::{
        Affine2D, FormaError, GlyphRunData, ImageBuffer, ImageFit, NativeViewId, NativeViewSlot,
        Paint, Path, PositionedGlyph, RecordedSceneFrame, Rect, RoundedClip, SceneItem, Stroke,
    };
    use forma_runtime::{Size, WindowId};

    type TestGlyphKey = (u64, u32, u32, u8, bool);
    type TestGlyphVal = (u32, u16, u16, u16, u16, i16, i16);

    struct TestAtlas {
        packer: ShelfAtlasPacker,
        evictions: u64,
        uploads: Vec<(u16, u16, u16, u16, u64)>,
        page: u32,
        map: std::collections::BTreeMap<TestGlyphKey, TestGlyphVal>,
        cell_w: u16,
        cell_h: u16,
    }

    impl TestAtlas {
        fn new(cell_w: u16, cell_h: u16) -> Self {
            Self {
                packer: ShelfAtlasPacker::new(ATLAS_SIZE, ATLAS_SIZE, ATLAS_PADDING),
                evictions: 0,
                uploads: Vec::new(),
                page: 0,
                map: std::collections::BTreeMap::new(),
                cell_w,
                cell_h,
            }
        }
    }

    impl GlyphAtlasLookup for TestAtlas {
        fn lookup_or_insert(
            &mut self,
            run: &GlyphRunData,
            glyph: PositionedGlyph,
            counters: &mut WebPresentCounters,
        ) -> Result<AtlasLookupResult, FormaError> {
            let key = (
                run.font_id,
                glyph.glyph_id,
                run.font_size.to_bits(),
                0,
                run.is_color,
            );
            if let Some(&(page, x, y, w, h, ox, oy)) = self.map.get(&key)
                && page == self.page
            {
                counters.glyph_atlas_hits = counters.glyph_atlas_hits.saturating_add(1);
                return Ok(AtlasLookupResult::Hit(AtlasGlyphEntry {
                    x,
                    y,
                    width: w,
                    height: h,
                    offset_x: ox,
                    offset_y: oy,
                    scale: 1.0,
                }));
            }
            counters.glyph_atlas_misses = counters.glyph_atlas_misses.saturating_add(1);
            let mut reset_page = false;
            let (x, y) = match self.packer.alloc(self.cell_w, self.cell_h) {
                Some(pos) => pos,
                None => {
                    self.packer.reset();
                    self.map.clear();
                    self.page = self.page.saturating_add(1);
                    self.evictions = self.evictions.saturating_add(1);
                    counters.glyph_atlas_evictions =
                        counters.glyph_atlas_evictions.saturating_add(1);
                    reset_page = true;
                    self.packer.alloc(self.cell_w, self.cell_h).unwrap()
                }
            };
            self.map
                .insert(key, (self.page, x, y, self.cell_w, self.cell_h, 0, -10));
            counters.glyph_atlas_uploads = counters.glyph_atlas_uploads.saturating_add(1);
            self.uploads
                .push((x, y, self.cell_w, self.cell_h, run.font_id));
            let entry = AtlasGlyphEntry {
                x,
                y,
                width: self.cell_w,
                height: self.cell_h,
                offset_x: 0,
                offset_y: -10,
                scale: 1.0,
            };
            let upload = GlyphAtlasUpload {
                x,
                y,
                width: self.cell_w,
                height: self.cell_h,
                rgba: vec![255; usize::from(self.cell_w) * usize::from(self.cell_h) * 4],
            };
            if reset_page {
                Ok(AtlasLookupResult::ResetAndMiss { entry, upload })
            } else {
                Ok(AtlasLookupResult::Miss { entry, upload })
            }
        }
    }

    #[test]
    fn scene_gpu_compiles_items_preserves_order_and_batches_quads() {
        for mode in [0u8, 1, 2] {
            for row in 0..MAX_GRADIENT_ROWS {
                let packed = pack_grad_mode_and_row(mode, row);
                assert_eq!(unpack_grad_mode_and_row(packed), (mode, row));
            }
        }

        let mut path = Path::new();
        path.move_to(10.0, 10.0);
        path.line_to(60.0, 10.0);
        path.quad_to(80.0, 30.0, 60.0, 60.0);
        path.cubic_to(40.0, 80.0, 20.0, 70.0, 10.0, 50.0);
        path.close();

        let img = ImageBuffer::new(4, 4, vec![120u8; 4 * 4 * 4]);
        let native_slot = NativeViewSlot {
            view_id: NativeViewId {
                index: 1,
                generation: 1,
            },
            rect: Rect {
                x: 10.0,
                y: 10.0,
                width: 100.0,
                height: 60.0,
            },
            clip_rect: None,
            clip_radius: 0.0,
            z_order: 1,
            occluding_rects: Vec::new(),
        };

        let frame = RecordedSceneFrame {
            frame_index: 1,
            items: vec![
                SceneItem::Rect {
                    rect: Rect {
                        x: 0.0,
                        y: 0.0,
                        width: 200.0,
                        height: 100.0,
                    },
                    rgba: [255, 255, 255, 255],
                    clip: None,
                },
                SceneItem::RoundedRect {
                    rect: Rect {
                        x: 8.0,
                        y: 8.0,
                        width: 80.0,
                        height: 40.0,
                    },
                    radii: [6.0; 4],
                    fill: Paint::Solid([30, 60, 200, 255]),
                    border: Some(Stroke {
                        width: 1.5,
                        color: [10, 20, 30, 255],
                    }),
                    clip: None,
                },
                SceneItem::RoundedRect {
                    rect: Rect {
                        x: 12.0,
                        y: 12.0,
                        width: 60.0,
                        height: 24.0,
                    },
                    radii: [4.0; 4],
                    fill: Paint::LinearGradient {
                        start: (12.0, 12.0),
                        end: (72.0, 36.0),
                        stops: vec![(0.0, [255, 0, 0, 255]), (1.0, [0, 0, 255, 255])],
                    },
                    border: None,
                    clip: None,
                },
                SceneItem::RoundedRect {
                    rect: Rect {
                        x: 20.0,
                        y: 20.0,
                        width: 40.0,
                        height: 40.0,
                    },
                    radii: [20.0; 4],
                    fill: Paint::RadialGradient {
                        center: (40.0, 40.0),
                        radius: 20.0,
                        stops: vec![(0.0, [255, 255, 0, 255]), (1.0, [0, 255, 0, 255])],
                    },
                    border: None,
                    clip: None,
                },
                SceneItem::BoxShadow {
                    rect: Rect {
                        x: 8.0,
                        y: 8.0,
                        width: 80.0,
                        height: 40.0,
                    },
                    radii: [6.0; 4],
                    color: [0, 0, 0, 80],
                    blur: 12.0,
                    spread: 2.0,
                    offset: (0.0, 4.0),
                    clip: None,
                },
                SceneItem::BackdropBlur {
                    rect: Rect {
                        x: 4.0,
                        y: 4.0,
                        width: 90.0,
                        height: 50.0,
                    },
                    radii: [8.0; 4],
                    sigma: 6.0,
                    tint: [255, 255, 255, 160],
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
                        glyphs: vec![
                            PositionedGlyph {
                                glyph_id: 36,
                                x: 10.0,
                                y: 24.0,
                            },
                            PositionedGlyph {
                                glyph_id: 37,
                                x: 22.0,
                                y: 24.0,
                            },
                        ],
                    },
                    bounds: Rect {
                        x: 10.0,
                        y: 8.0,
                        width: 30.0,
                        height: 20.0,
                    },
                    clip: None,
                },
                SceneItem::Image {
                    rect: Rect {
                        x: 100.0,
                        y: 10.0,
                        width: 32.0,
                        height: 16.0,
                    },
                    image: img.clone(),
                    fit: ImageFit::Cover,
                    radii: [2.0; 4],
                    clip: None,
                },
                SceneItem::Image {
                    rect: Rect {
                        x: 140.0,
                        y: 10.0,
                        width: 32.0,
                        height: 16.0,
                    },
                    image: img,
                    fit: ImageFit::Contain,
                    radii: [0.0; 4],
                    clip: None,
                },
                SceneItem::PushLayer {
                    clip: Some(RoundedClip {
                        rect: Rect {
                            x: 0.0,
                            y: 0.0,
                            width: 120.0,
                            height: 120.0,
                        },
                        radii: [4.0; 4],
                    }),
                    opacity: 0.5,
                    transform: Affine2D([1.0, 0.0, 0.0, 1.0, 15.0, 10.0]),
                },
                SceneItem::Path {
                    path,
                    rgba: [220, 40, 40, 255],
                    clip: None,
                },
                SceneItem::NativeViewSlot(native_slot.clone()),
                SceneItem::PopLayer,
            ],
        };

        let mut atlas = TestAtlas::new(12, 16);
        let mut counters = WebPresentCounters::default();
        let compiled =
            compile_scene_frame(&frame, (200, 100), 1.0, &mut atlas, &mut counters).unwrap();

        assert!(compiled.needs_stencil);
        assert_eq!(compiled.grad_rows_used, 2);
        assert_eq!(compiled.native_view_slots, vec![native_slot]);
        assert_eq!(counters.cpu_pixels_uploads, 0);
        assert_eq!(counters.cpu_pixels_bytes_uploaded, 0);
        assert_eq!(counters.glyph_atlas_misses, 2);
        assert_eq!(counters.glyph_atlas_uploads, 2);
        assert!(matches!(
            compiled.batches.first(),
            Some(DrawBatch::Quads {
                start: 0,
                count: 6,
                texture: BatchTexture::None
            })
        ));
        assert!(
            compiled
                .batches
                .iter()
                .any(|b| matches!(b, DrawBatch::PathStencilFill { .. }))
        );
        assert!(compiled.transforms.len() >= 2);
    }

    #[test]
    fn scene_gpu_validates_dpr_rounding_and_layer_guards() {
        assert_eq!(
            validate_scene_frame_input(
                Some(WindowId(1)),
                WindowId(1),
                1400,
                875,
                Size {
                    width: 1120.0,
                    height: 700.0
                },
                1.25,
            )
            .unwrap(),
            (1400, 875)
        );
        assert!(matches!(
            validate_scene_frame_input(
                Some(WindowId(1)),
                WindowId(2),
                1400,
                875,
                Size {
                    width: 1120.0,
                    height: 700.0
                },
                1.25,
            ),
            Err(FormaError::InvalidOperation { .. })
        ));
        assert!(matches!(
            validate_scene_frame_input(
                None,
                WindowId(1),
                1400,
                875,
                Size {
                    width: 1120.0,
                    height: 700.0
                },
                f32::NAN,
            ),
            Err(FormaError::InvalidOperation { .. })
        ));
        assert!(matches!(
            validate_scene_frame_input(
                None,
                WindowId(1),
                800,
                600,
                Size {
                    width: 1120.0,
                    height: 700.0
                },
                1.0,
            ),
            Err(FormaError::CapabilityDenied { .. })
        ));

        let mut items = vec![SceneItem::PopLayer];
        for _ in 0..(MAX_LAYER_DEPTH + 4) {
            items.push(SceneItem::PushLayer {
                clip: None,
                opacity: 0.9,
                transform: Affine2D::IDENTITY,
            });
        }
        let frame = RecordedSceneFrame {
            frame_index: 0,
            items,
        };
        let mut atlas = TestAtlas::new(8, 8);
        let mut counters = WebPresentCounters::default();
        assert!(matches!(
            compile_scene_frame(&frame, (100, 100), 1.0, &mut atlas, &mut counters),
            Err(FormaError::InvalidOperation { .. })
        ));
    }

    #[test]
    fn shelf_atlas_packer_evicts_cleanly_and_image_cache_caps_bytes() {
        let mut packer = ShelfAtlasPacker::new(1024, 1024, 1);
        let mut count = 0usize;
        while packer.alloc(128, 128).is_some() {
            count += 1;
        }
        assert!(count > 0);
        packer.reset();
        assert_eq!(packer.alloc(128, 128), Some((1, 1)));

        // Trigger mid-frame atlas overflow inside compile_scene_frame.
        let mut glyphs = Vec::new();
        for id in 0..40u32 {
            glyphs.push(PositionedGlyph {
                glyph_id: id,
                x: (id * 10) as f32,
                y: 20.0,
            });
        }
        let frame = RecordedSceneFrame {
            frame_index: 0,
            items: vec![SceneItem::GlyphRun {
                run: GlyphRunData {
                    font_id: 1,
                    font_index: 0,
                    font_size: 16.0,
                    rgba: [0, 0, 0, 255],
                    is_color: false,
                    variations: Vec::new(),
                    glyphs,
                },
                bounds: Rect {
                    x: 0.0,
                    y: 0.0,
                    width: 400.0,
                    height: 40.0,
                },
                clip: None,
            }],
        };
        let mut big_atlas = TestAtlas::new(256, 256);
        let mut counters = WebPresentCounters::default();
        let compiled =
            compile_scene_frame(&frame, (400, 40), 1.0, &mut big_atlas, &mut counters).unwrap();
        assert!(counters.glyph_atlas_evictions >= 1);
        assert!(compiled.atlas_pages.len() >= 2);
        assert!(
            compiled
                .batches
                .iter()
                .any(|b| matches!(b, DrawBatch::NextAtlasPage { .. }))
        );

        let a = ImageBuffer::with_id(2, 2, vec![7u8; 16], 0);
        let b = ImageBuffer::with_id(2, 2, vec![7u8; 16], 0);
        let c = ImageBuffer::with_id(2, 2, vec![8u8; 16], 0);
        assert_eq!(WebImageKey::from_buffer(&a), WebImageKey::from_buffer(&b));
        assert_ne!(WebImageKey::from_buffer(&a), WebImageKey::from_buffer(&c));

        let mut cache = BoundedImageCache::new(2, 32);
        cache.insert(WebImageKey(1), 16, 100);
        cache.insert(WebImageKey(2), 16, 200);
        let evicted = cache.insert(WebImageKey(3), 16, 300);
        assert_eq!(evicted.len(), 1);
        assert!(cache.total_bytes() <= 32);
    }

    #[test]
    fn scene_gpu_chunks_webgl2_transforms_above_64() {
        let mut items = Vec::new();
        for i in 0..80usize {
            items.push(SceneItem::PushLayer {
                clip: None,
                opacity: 1.0,
                transform: Affine2D([1.0, 0.0, 0.0, 1.0, i as f64, (i * 2) as f64]),
            });
            items.push(SceneItem::Rect {
                rect: Rect {
                    x: 0.0,
                    y: 0.0,
                    width: 10.0,
                    height: 10.0,
                },
                rgba: [10, 20, 30, 255],
                clip: None,
            });
            items.push(SceneItem::PopLayer);
        }
        let frame = RecordedSceneFrame {
            frame_index: 0,
            items,
        };
        let mut atlas = TestAtlas::new(8, 8);
        let mut counters = WebPresentCounters::default();
        let compiled =
            compile_scene_frame(&frame, (400, 400), 1.0, &mut atlas, &mut counters).unwrap();
        assert_eq!(compiled.transforms.len(), 80); // i=0 deduplicates with identity

        let chunks = chunk_scene_for_uniform_transforms(&compiled, MAX_GPU_TRANSFORMS);
        assert!(chunks.len() >= 2);
        for chunk in &chunks {
            assert!(chunk.transforms.len() <= MAX_GPU_TRANSFORMS);
        }
        let mut reconstructed = Vec::new();
        for chunk in &chunks {
            for inst in &chunk.instances {
                let local = inst.params[3].round() as usize;
                reconstructed.push(chunk.transforms[local]);
            }
        }
        assert_eq!(reconstructed.len(), 80);
        assert_eq!(reconstructed[79], [1.0, 0.0, 0.0, 1.0, 79.0, 158.0]);
    }

    #[test]
    fn scene_gpu_snaps_glyph_origin_in_device_pixels_at_hidpi() {
        struct ZeroOffsetAtlas;
        impl GlyphAtlasLookup for ZeroOffsetAtlas {
            fn lookup_or_insert(
                &mut self,
                _run: &GlyphRunData,
                _glyph: PositionedGlyph,
                _counters: &mut WebPresentCounters,
            ) -> Result<AtlasLookupResult, FormaError> {
                Ok(AtlasLookupResult::Hit(AtlasGlyphEntry {
                    x: 1,
                    y: 1,
                    width: 10,
                    height: 12,
                    offset_x: 0,
                    offset_y: 0,
                    scale: 0.5,
                }))
            }
        }

        let frame = RecordedSceneFrame {
            frame_index: 0,
            items: vec![SceneItem::GlyphRun {
                run: GlyphRunData {
                    font_id: 1,
                    font_index: 0,
                    font_size: 16.0,
                    rgba: [0, 0, 0, 255],
                    is_color: false,
                    variations: Vec::new(),
                    glyphs: vec![PositionedGlyph {
                        glyph_id: 36,
                        x: 10.6,
                        y: 20.6,
                    }],
                },
                bounds: Rect {
                    x: 0.0,
                    y: 0.0,
                    width: 100.0,
                    height: 100.0,
                },
                clip: None,
            }],
        };

        let mut atlas = ZeroOffsetAtlas;
        let mut counters = WebPresentCounters::default();
        let hidpi =
            compile_scene_frame(&frame, (200, 200), 2.0, &mut atlas, &mut counters).unwrap();
        assert_eq!(hidpi.instances.len(), 1);
        assert_eq!(hidpi.instances[0].bounds[0], 10.5);
        assert_eq!(hidpi.instances[0].bounds[1], 20.5);

        let lodpi =
            compile_scene_frame(&frame, (100, 100), 1.0, &mut atlas, &mut counters).unwrap();
        assert_eq!(lodpi.instances[0].bounds[0], 10.0);
        assert_eq!(lodpi.instances[0].bounds[1], 20.0);
    }
}
