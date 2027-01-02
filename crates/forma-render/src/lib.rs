//! Vello CPU 无头渲染后端(ADR-003/ADR-005):`RenderBackend` §5.2 契约的
//! 纯 Rust CPU 光栅实现,产物为确定性 RGBA8 像素(CI 截图 / AI 视觉断言)。
//!
//! 只做「已录制场景帧 → 像素」一件事:不依赖窗口、GPU 或平台 API,满足
//! 总纲 §4.5「无 GPU 环境下的确定性渲染」与 ADR-005 的依赖收口。

#![cfg_attr(not(feature = "std"), no_std)]

extern crate alloc;

#[cfg(feature = "std")]
pub mod cache;
#[cfg(feature = "std")]
pub use cache::ByteBudgetLru;

/// Validates SFNT/TTC font headers and table directory bounds (`SPEC-V6-03-R4`).
///
/// Prevents downstream `skrifa::FontRef::from_index` panics and rejects malformed deferred font
/// registrations before mutating surface or GPU caches.
#[must_use]
pub fn is_valid_font_bytes(bytes: &[u8], font_index: u32) -> bool {
    if bytes.len() < 12 {
        return false;
    }
    let tag = [bytes[0], bytes[1], bytes[2], bytes[3]];
    if &tag == b"ttcf" {
        let num_fonts = u32::from_be_bytes([bytes[8], bytes[9], bytes[10], bytes[11]]);
        let Some(entry_end) = 12usize.checked_add((num_fonts as usize).saturating_mul(4)) else {
            return false;
        };
        if font_index >= num_fonts || bytes.len() < entry_end {
            return false;
        }
        let off_pos = 12 + (font_index as usize) * 4;
        let sub_off = u32::from_be_bytes([
            bytes[off_pos],
            bytes[off_pos + 1],
            bytes[off_pos + 2],
            bytes[off_pos + 3],
        ]) as usize;
        return is_valid_sfnt_offset_table(bytes, sub_off);
    }
    font_index == 0 && is_valid_sfnt_offset_table(bytes, 0)
}

fn is_valid_sfnt_offset_table(file_bytes: &[u8], header_off: usize) -> bool {
    let Some(header_end) = header_off.checked_add(12) else {
        return false;
    };
    let Some(header) = file_bytes.get(header_off..header_end) else {
        return false;
    };
    let tag = [header[0], header[1], header[2], header[3]];
    let valid_sfnt = matches!(&tag, b"\x00\x01\x00\x00" | b"OTTO" | b"true" | b"typ1");
    if !valid_sfnt {
        return false;
    }
    let num_tables = u16::from_be_bytes([header[4], header[5]]) as usize;
    let dir_end = match num_tables
        .checked_mul(16)
        .and_then(|n| n.checked_add(header_end))
    {
        Some(end) if end <= file_bytes.len() => end,
        _ => return false,
    };
    let mut i = header_end;
    while i < dir_end {
        // SFNT table offsets in a TTC are measured from the start of the TTC file.
        let off = u32::from_be_bytes([
            file_bytes[i + 8],
            file_bytes[i + 9],
            file_bytes[i + 10],
            file_bytes[i + 11],
        ]) as usize;
        let len = u32::from_be_bytes([
            file_bytes[i + 12],
            file_bytes[i + 13],
            file_bytes[i + 14],
            file_bytes[i + 15],
        ]) as usize;
        match off.checked_add(len) {
            Some(end) if end <= file_bytes.len() => {}
            _ => return false,
        }
        i += 16;
    }
    true
}

#[cfg(feature = "vello-cpu")]
pub(crate) mod common;
#[cfg(feature = "vello-cpu")]
pub mod glyph_atlas;
#[cfg(feature = "vello-cpu")]
pub mod ladder;
#[cfg(all(feature = "vello-cpu", not(target_arch = "wasm32")))]
pub mod subpixel;

#[cfg(feature = "gpu")]
pub(crate) mod dual_kawase;
// ADR-011:GPU 后端(Level 0/1 执行体),仅 `gpu` 特性编译。
#[cfg(feature = "gpu")]
pub mod gpu;

// ADR-011 M5:窗口呈现后端(vello offscreen→copy→present)。
#[cfg(feature = "gpu")]
pub mod gpu_window;

#[cfg(feature = "gpu")]
pub use gpu::GpuFrameCounters;
#[cfg(feature = "gpu")]
pub use gpu_window::{
    ColorSpacePreference, DeviceRecoveryState, GpuProbeResult, GpuSurfaceSource, GpuWindowBackend,
    GpuWindowConfig, MAX_RECOVERY_ATTEMPTS, NegotiatedSurfaceFormat, probe_gpu_capabilities,
};

#[cfg(feature = "vello-cpu")]
mod cpu_backend {
    use std::sync::{Arc, Mutex};

    use crate::cache::{
        ByteBudgetLru, DEFAULT_FONT_CACHE_BUDGET_BYTES, DEFAULT_IMAGE_CACHE_BUDGET_BYTES,
        ImageCacheKey,
    };
    use crate::common;
    use forma_kernel::{
        BackendKind, FormaError, FrameStats, ImageFit, LuminanceStats, Paint, PixelBuffer,
        RecordedSceneFrame, Rect, RenderBackend, RenderCapabilities, SceneItem,
    };
    use vello_cpu::{
        Glyph, ImageSource, Level, PixelFormat, Pixmap, RasterizerSettings, RenderContext,
        RenderMode, RenderSettings, ResetOptions, Resources, TargetInit,
        color::{AlphaColor, PremulRgba8},
        kurbo::{Affine, Stroke as KurboStroke},
        peniko::{
            Blob, Fill, FontData, ImageAlphaType, ImageBrush, ImageData, ImageFormat, ImageSampler,
        },
    };

    #[derive(Debug)]
    struct CachedImage {
        #[cfg(test)]
        content_id: u64,
        #[cfg(test)]
        hash: u64,
        source: ImageSource,
    }

    #[derive(Debug)]
    struct ImageSourceCache {
        cache: ByteBudgetLru<ImageCacheKey, CachedImage>,
    }

    impl Default for ImageSourceCache {
        fn default() -> Self {
            Self {
                cache: ByteBudgetLru::new(DEFAULT_IMAGE_CACHE_BUDGET_BYTES),
            }
        }
    }

    impl ImageSourceCache {
        #[cfg(test)]
        fn with_budget(budget_bytes: usize) -> Self {
            Self {
                cache: ByteBudgetLru::new(budget_bytes),
            }
        }

        fn get_or_insert(&mut self, image: &forma_kernel::ImageBuffer) -> ImageSource {
            let hash = if image.content_id == 0 {
                common::hash_rgba_bytes(image.width, image.height, &image.rgba)
            } else {
                0
            };
            let key = ImageCacheKey {
                width: image.width,
                height: image.height,
                content_id: image.content_id,
                hash,
            };
            if let Some(entry) = self.cache.get(&key) {
                return entry.source.clone();
            }
            let img_data = ImageData {
                data: crate::common::shared_blob(&image.rgba),
                format: ImageFormat::Rgba8,
                alpha_type: ImageAlphaType::Alpha,
                width: image.width,
                height: image.height,
            };
            let source = ImageSource::from_peniko_image_data(&img_data);
            let _ = self.cache.insert_with_bytes(
                key,
                CachedImage {
                    #[cfg(test)]
                    content_id: image.content_id,
                    #[cfg(test)]
                    hash,
                    source: source.clone(),
                },
                image.rgba.len(),
            );
            source
        }
    }

    pub(crate) fn make_render_context(width: u16, height: u16, num_threads: u16) -> RenderContext {
        let settings = RenderSettings {
            level: Level::try_detect().unwrap_or_else(Level::baseline),
            num_threads,
        };
        RenderContext::new_with(width, height, settings)
    }

    /// 缓存原始字节与稳定 `Blob` 句柄,避免每次绘制 `GlyphRun` 分配新 `Blob::id()` 击穿 `glifo` 图集缓存。
    #[derive(Debug)]
    pub(crate) struct CachedFont {
        pub(crate) bytes: Arc<[u8]>,
        pub(crate) blob: Blob<u8>,
    }

    /// `RenderContext` 含 `OnceCell` 与 `Box<dyn Dispatcher>`(非 `Sync`),
    /// 归入 `Mutex` 以满足 `RenderBackend: Send + Sync`;热路径经 `get_mut()` 零锁访问。
    #[derive(Debug)]
    struct CpuScratch {
        ctx: RenderContext,
        resources: Resources,
        damage_ctx: Option<RenderContext>,
        damage_pixmap: Option<Pixmap>,
        image_cache: ImageSourceCache,
        fonts: ByteBudgetLru<u64, CachedFont>,
        missing_font_count: u64,
        deterministic_atlas: bool,
        deterministic_frame_sig: Option<(usize, u64)>,
        active_atlas_map: ByteBudgetLru<crate::glyph_atlas::GlyphAtlasKey, [u8; 4]>,
    }

    /// Vello CPU 无头后端。
    #[derive(Debug)]
    pub struct CpuBackend {
        width: u16,
        height: u16,
        pixmap: Pixmap,
        scratch: Mutex<CpuScratch>,
        frames: u64,
        #[cfg(not(target_arch = "wasm32"))]
        subpixel_order: crate::subpixel::SubpixelOrder,
        texture_counters: forma_kernel::ExternalTextureCounters,
    }

    impl CpuBackend {
        /// 创建指定尺寸的后端(像素为设备像素,§5.2 着色回读契约;默认单线程确定性光栅)。
        pub fn new(width: u16, height: u16) -> Self {
            Self::with_font_budget_inner(width, height, DEFAULT_FONT_CACHE_BUDGET_BYTES)
        }

        #[cfg(test)]
        pub(crate) fn with_font_budget(width: u16, height: u16, font_budget_bytes: usize) -> Self {
            Self::with_font_budget_inner(width, height, font_budget_bytes)
        }

        fn with_font_budget_inner(width: u16, height: u16, font_budget_bytes: usize) -> Self {
            Self {
                width,
                height,
                pixmap: Pixmap::new(width, height),
                scratch: Mutex::new(CpuScratch {
                    ctx: make_render_context(width, height, 0),
                    resources: Resources::new(),
                    damage_ctx: None,
                    damage_pixmap: None,
                    image_cache: ImageSourceCache::default(),
                    fonts: ByteBudgetLru::new(font_budget_bytes),
                    missing_font_count: 0,
                    deterministic_atlas: false,
                    deterministic_frame_sig: None,
                    active_atlas_map: ByteBudgetLru::new(
                        crate::cache::DEFAULT_ACTIVE_ATLAS_MAP_BUDGET_BYTES,
                    ),
                }),
                frames: 0,
                #[cfg(not(target_arch = "wasm32"))]
                subpixel_order: crate::subpixel::SubpixelOrder::Grayscale,
                texture_counters: forma_kernel::ExternalTextureCounters::new(),
            }
        }

        /// Set LCD subpixel antialiasing mode (`Grayscale` default preserves golden baselines).
        #[cfg(not(target_arch = "wasm32"))]
        pub fn set_subpixel_order(&mut self, order: crate::subpixel::SubpixelOrder) {
            self.subpixel_order = order;
        }

        /// Current LCD subpixel antialiasing mode.
        #[cfg(not(target_arch = "wasm32"))]
        #[must_use]
        pub fn subpixel_order(&self) -> crate::subpixel::SubpixelOrder {
            self.subpixel_order
        }

        /// Enable or disable strictly history-independent glyph atlas packing (`SPEC-V4-06-R3`).
        pub fn set_deterministic_atlas(&mut self, enabled: bool) {
            let scratch = self
                .scratch
                .get_mut()
                .unwrap_or_else(std::sync::PoisonError::into_inner);
            if enabled && !scratch.deterministic_atlas {
                // Drop any prior non-deterministic atlas state immediately.
                scratch.resources = Resources::new();
                scratch.active_atlas_map.clear();
                scratch.deterministic_frame_sig = None;
            }
            scratch.deterministic_atlas = enabled;
        }

        /// Number of resident entries tracked in the bounded `active_atlas_map` LRU.
        #[must_use]
        pub fn active_atlas_map_len(&self) -> usize {
            self.scratch
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner)
                .active_atlas_map
                .len()
        }

        /// Resident byte footprint tracked in the bounded `active_atlas_map` LRU.
        #[must_use]
        pub fn active_atlas_map_bytes(&self) -> usize {
            self.scratch
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner)
                .active_atlas_map
                .bytes_used()
        }

        /// Whether strictly history-independent glyph atlas packing is enabled (`SPEC-V4-06-R3`).
        #[must_use]
        pub fn deterministic_atlas(&self) -> bool {
            self.scratch
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner)
                .deterministic_atlas
        }

        /// Build an owned snapshot of the active glyph atlas packed in canonical sorted key order.
        ///
        /// # Errors
        /// Returns [`FormaError::InvalidOperation`] if `width`/`height` is zero or the atlas overflows.
        pub fn glyph_atlas_snapshot(
            &mut self,
            width: u16,
            height: u16,
        ) -> Result<crate::glyph_atlas::GlyphAtlasSnapshot, FormaError> {
            let scratch = self
                .scratch
                .get_mut()
                .unwrap_or_else(std::sync::PoisonError::into_inner);
            let ordered = crate::glyph_atlas::active_atlas_map_to_btree(&scratch.active_atlas_map);
            crate::glyph_atlas::build_snapshot(&ordered, &mut scratch.fonts, width, height)
        }

        /// Snapshot of CPU readback / external texture counters (`SPEC-V4-06-AC2`).
        #[must_use]
        pub fn external_texture_probe(&self) -> forma_kernel::ExternalTextureProbe {
            self.texture_counters.snapshot()
        }

        /// 注册字体原始字节供 `SceneItem::GlyphRun` 通过 `glifo` 字形图集直接光栅化。
        ///
        /// # Errors
        /// `font_id == 0` 或字节不是合法 SFNT/TTC 字体时返回 [`FormaError::InvalidOperation`]。
        pub fn register_font_bytes(
            &mut self,
            font_id: u64,
            bytes: Arc<[u8]>,
        ) -> Result<(), FormaError> {
            if font_id == 0 || !common::is_valid_font_bytes(&bytes, 0) {
                return Err(FormaError::InvalidOperation {
                    reason: format!("invalid font bytes for font_id={font_id}"),
                });
            }
            let scratch = self
                .scratch
                .get_mut()
                .unwrap_or_else(std::sync::PoisonError::into_inner);
            if scratch
                .fonts
                .get(&font_id)
                .is_some_and(|existing| Arc::ptr_eq(&existing.bytes, &bytes))
            {
                return Ok(());
            }
            let blob = common::shared_blob(&bytes);
            let len = bytes.len();
            let _ = scratch
                .fonts
                .insert_with_bytes(font_id, CachedFont { bytes, blob }, len);
            Ok(())
        }

        /// 因缺失 `font_id` 而被安全跳过的 `GlyphRun` 累计次数（诊断计数，SPEC-V3-01-R2）。
        #[must_use]
        pub fn missing_font_count(&self) -> u64 {
            self.scratch
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner)
                .missing_font_count
        }

        /// 调整画布尺寸(窗口 resize 时重建画布与上下文缓冲)。
        pub fn resize(&mut self, width: u16, height: u16) {
            self.width = width;
            self.height = height;
            self.pixmap = Pixmap::new(width, height);
            let scratch = self
                .scratch
                .get_mut()
                .unwrap_or_else(std::sync::PoisonError::into_inner);
            scratch.ctx = make_render_context(width, height, 0);
            scratch.damage_ctx = None;
            scratch.damage_pixmap = None;
        }

        /// 画布宽(像素)。
        pub fn width(&self) -> u16 {
            self.width
        }

        /// 画布高(像素)。
        pub fn height(&self) -> u16 {
            self.height
        }

        /// 已渲染帧数。
        pub fn frames(&self) -> u64 {
            self.frames
        }

        /// 将 `Paint` 应用到 `RenderContext`;若完全透明或无有效色标返回 `false`。
        fn apply_paint(ctx: &mut RenderContext, paint: &Paint) -> bool {
            match paint {
                Paint::Solid(rgba) => {
                    if rgba[3] == 0 {
                        return false;
                    }
                    ctx.set_paint(common::to_color(*rgba));
                    true
                }
                Paint::LinearGradient { .. } | Paint::RadialGradient { .. } => {
                    let Some(gradient) = common::build_peniko_gradient(paint) else {
                        return false;
                    };
                    ctx.set_paint(gradient);
                    true
                }
            }
        }

        /// 绘制单条非模糊/非层切换场景项;返回是否实际产生一次绘制调用。
        fn paint_item(
            ctx: &mut RenderContext,
            resources: &mut Resources,
            image_cache: &mut ImageSourceCache,
            fonts: &mut ByteBudgetLru<u64, CachedFont>,
            missing_font_count: &mut u64,
            use_atlas_cache: bool,
            item: &SceneItem,
        ) -> bool {
            match item {
                SceneItem::Rect { rect, rgba, clip } => {
                    if !common::is_valid_rect(*rect) || rgba[3] == 0 {
                        return false;
                    }
                    let clip_rect = clip.map(common::to_kurbo_rect);
                    if let Some(clip_rect) = clip_rect {
                        ctx.push_clip_rect(&clip_rect);
                    }
                    ctx.set_paint(common::to_color(*rgba));
                    ctx.fill_rect(&common::to_kurbo_rect(*rect));
                    if clip_rect.is_some() {
                        ctx.pop_clip();
                    }
                    true
                }
                SceneItem::Path { path, rgba, clip } => {
                    if rgba[3] == 0 || path.is_empty() {
                        return false;
                    }
                    let bez = common::bez_path_from_commands(path);
                    if bez.is_empty() {
                        return false;
                    }
                    let clip_rect = clip.map(common::to_kurbo_rect);
                    if let Some(clip_rect) = clip_rect {
                        ctx.push_clip_rect(&clip_rect);
                    }
                    ctx.set_paint(common::to_color(*rgba));
                    ctx.fill_path(&bez);
                    if clip_rect.is_some() {
                        ctx.pop_clip();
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
                    if !common::is_valid_rect(*rect) {
                        return false;
                    }
                    let path = common::rounded_rect_path(*rect, *radii);
                    let clip_rect = clip.map(common::to_kurbo_rect);
                    if let Some(clip_rect) = clip_rect {
                        ctx.push_clip_rect(&clip_rect);
                    }
                    let mut drew = false;
                    if Self::apply_paint(ctx, fill) {
                        ctx.fill_path(&path);
                        drew = true;
                    }
                    if let Some(stroke) = border
                        && stroke.width.is_finite()
                        && stroke.width > 0.0
                        && stroke.color[3] > 0
                    {
                        ctx.set_paint(common::to_color(stroke.color));
                        ctx.set_stroke(KurboStroke::new(f64::from(stroke.width)));
                        ctx.stroke_path(&path);
                        drew = true;
                    }
                    if clip_rect.is_some() {
                        ctx.pop_clip();
                    }
                    drew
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
                    if color[3] == 0 {
                        return false;
                    }
                    let Some((shadow_rect, radius, std_dev)) =
                        common::shadow_geometry(*rect, *radii, *blur, *spread, *offset)
                    else {
                        return false;
                    };
                    let clip_rect = clip.map(common::to_kurbo_rect);
                    if let Some(clip_rect) = clip_rect {
                        ctx.push_clip_rect(&clip_rect);
                    }
                    ctx.set_paint(common::to_color(*color));
                    if std_dev <= 0.01 {
                        let path = common::rounded_rect_path(shadow_rect, [radius as f32; 4]);
                        ctx.fill_path(&path);
                    } else {
                        ctx.fill_blurred_rounded_rect(
                            &common::to_kurbo_rect(shadow_rect),
                            radius as f32,
                            std_dev,
                        );
                    }
                    if clip_rect.is_some() {
                        ctx.pop_clip();
                    }
                    true
                }
                SceneItem::Image {
                    rect,
                    image,
                    fit,
                    radii,
                    clip,
                } => {
                    if !common::is_valid_image(image)
                        || image.width > u32::from(u16::MAX)
                        || image.height > u32::from(u16::MAX)
                    {
                        return false;
                    }
                    let Some((draw_rect, transform)) =
                        common::compute_image_placement(*rect, image.width, image.height, *fit)
                    else {
                        return false;
                    };
                    let source = image_cache.get_or_insert(image);
                    let brush = ImageBrush {
                        image: source,
                        sampler: ImageSampler::default(),
                    };
                    let clip_rect = clip.map(common::to_kurbo_rect);
                    if let Some(clip_rect) = clip_rect {
                        ctx.push_clip_rect(&clip_rect);
                    }
                    let rounded = common::has_nonzero_radius(*radii);
                    if rounded {
                        let path = common::rounded_rect_path(*rect, *radii);
                        ctx.push_clip_path(&path);
                    } else if *fit == ImageFit::Cover {
                        ctx.push_clip_rect(&common::to_kurbo_rect(*rect));
                    }
                    ctx.set_paint(brush);
                    ctx.set_paint_transform(transform);
                    ctx.fill_rect(&common::to_kurbo_rect(draw_rect));
                    ctx.reset_paint_transform();
                    if rounded || *fit == ImageFit::Cover {
                        ctx.pop_clip();
                    }
                    if clip_rect.is_some() {
                        ctx.pop_clip();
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
                    // 嵌套层内的回退路径:仅绘制着色圆角矩形,避免破坏开放的层栈。
                    if !common::is_valid_rect(*rect) || tint[3] == 0 {
                        return false;
                    }
                    let clip_rect = clip.map(common::to_kurbo_rect);
                    if let Some(clip_rect) = clip_rect {
                        ctx.push_clip_rect(&clip_rect);
                    }
                    let path = common::rounded_rect_path(*rect, *radii);
                    ctx.set_paint(common::to_color(*tint));
                    ctx.fill_path(&path);
                    if clip_rect.is_some() {
                        ctx.pop_clip();
                    }
                    true
                }
                SceneItem::GlyphRun { run, bounds, clip } => {
                    if !common::is_valid_rect(*bounds)
                        || run.glyphs.is_empty()
                        || !run.font_size.is_finite()
                        || run.font_size <= 0.0
                        || (!run.is_color && run.rgba[3] == 0)
                    {
                        return false;
                    }
                    let Some(cached_font) = fonts.get(&run.font_id) else {
                        *missing_font_count = missing_font_count.saturating_add(1);
                        return false;
                    };
                    if !common::is_valid_font_bytes(&cached_font.bytes, run.font_index) {
                        *missing_font_count = missing_font_count.saturating_add(1);
                        return false;
                    }
                    let font = FontData::new(cached_font.blob.clone(), run.font_index);
                    let coords = common::to_normalized_coords(&run.variations);
                    let glyphs: Vec<Glyph> = run
                        .glyphs
                        .iter()
                        .filter(|g| g.x.is_finite() && g.y.is_finite())
                        .map(|g| Glyph {
                            id: g.glyph_id,
                            x: g.x,
                            y: g.y,
                        })
                        .collect();
                    if glyphs.is_empty() {
                        return false;
                    }
                    let clip_rect = clip.map(common::to_kurbo_rect);
                    if let Some(clip_rect) = clip_rect {
                        ctx.push_clip_rect(&clip_rect);
                    }
                    ctx.set_paint(common::to_color(run.rgba));
                    // Accepted divergence (`vello_cpu 0.5.0` limitation): `DEFAULT_GLYPH_ATLAS_SIZE`
                    // is `pub(crate)` hardcoded to `4096` (a 64 MiB RGBA8 page) with no public config
                    // knob. `deterministic_atlas == true` (used by `forma capture` for locked goldens)
                    // retains `atlas_cache(true)`; default rendering uses `atlas_cache(false)` with
                    // `glyph_prep_cache` outlines to avoid a 64 MiB RSS spike. Measured parity on the
                    // `default` golden scene is `ssim = 0.999396`, `max_channel_diff = 53` due to
                    // subpixel quantization vs direct rasterization; covered by
                    // `cpu_backend::tests::non_atlas_glyph_run_renders_crisp_text_with_bounded_parity`.
                    let _ = ctx
                        .glyph_run(resources, &font)
                        .font_size(run.font_size)
                        .atlas_cache(use_atlas_cache)
                        .normalized_coords(&coords)
                        .fill_glyphs(glyphs.into_iter());
                    if clip_rect.is_some() {
                        ctx.pop_clip();
                    }
                    true
                }
                SceneItem::WideRect {
                    rect,
                    radii,
                    color,
                    clip,
                } => {
                    let Ok(rgba) = color.to_srgb_rgba8() else {
                        return false;
                    };
                    Self::paint_item(
                        ctx,
                        resources,
                        image_cache,
                        fonts,
                        missing_font_count,
                        use_atlas_cache,
                        &SceneItem::RoundedRect {
                            rect: *rect,
                            radii: *radii,
                            fill: Paint::Solid(rgba),
                            border: None,
                            clip: *clip,
                        },
                    )
                }
                SceneItem::NativeViewSlot(_)
                | SceneItem::PushLayer { .. }
                | SceneItem::PopLayer => false,
            }
        }

        fn flush_segment(
            pixmap: &mut Pixmap,
            ctx: &mut RenderContext,
            resources: &mut Resources,
            rendered_any: &mut bool,
        ) {
            ctx.flush();
            let target_init = if *rendered_any {
                TargetInit::SrcOver
            } else {
                TargetInit::Clear(AlphaColor::TRANSPARENT)
            };
            let settings = RasterizerSettings {
                render_mode: RenderMode::OptimizeSpeed,
                target_init,
                pixel_format: PixelFormat::Rgba8,
                offset: (0, 0),
            };
            ctx.render_with(pixmap, resources, settings);
            *rendered_any = true;
        }

        /// Synchronize bounded `active_atlas_map` for `frame`, returning `false` if deterministic
        /// mode detected a set change (caller must fall back to full `draw`).
        fn sync_active_atlas_map(
            scratch: &mut CpuScratch,
            frame: &RecordedSceneFrame,
            rebuild_on_deterministic_change: bool,
        ) -> bool {
            let frame_map =
                crate::glyph_atlas::collect_sorted_glyph_keys(frame, &mut scratch.fonts);
            if scratch.deterministic_atlas {
                let sig = crate::glyph_atlas::deterministic_atlas_signature(&frame_map);
                let unchanged = if frame_map.len() <= crate::cache::DEFAULT_ACTIVE_ATLAS_MAX_ENTRIES
                    && scratch.active_atlas_map.len() == frame_map.len()
                {
                    scratch.deterministic_frame_sig == Some(sig)
                        && frame_map
                            .iter()
                            .all(|(k, _)| scratch.active_atlas_map.peek(k).is_some())
                } else {
                    scratch.deterministic_frame_sig == Some(sig)
                };
                if unchanged {
                    return true;
                }
                if !rebuild_on_deterministic_change {
                    return false;
                }
                scratch.resources = Resources::new();
                scratch.active_atlas_map.clear();
                // Insert in canonical sorted order; ByteBudgetLru retains deterministic suffix.
                for (k, v) in frame_map {
                    let cost = crate::cache::glyph_atlas_entry_bytes(k.variations.len());
                    let _ = scratch.active_atlas_map.insert_with_bytes(k, v, cost);
                }
                // Warm strictly from retained LRU entries, never all evicted keys.
                let retained =
                    crate::glyph_atlas::active_atlas_map_to_btree(&scratch.active_atlas_map);
                crate::glyph_atlas::preheat_resources(
                    &mut scratch.resources,
                    &mut scratch.fonts,
                    &retained,
                );
                scratch.deterministic_frame_sig = Some(sig);
                return true;
            }
            for (k, v) in frame_map {
                if scratch.active_atlas_map.get(&k).is_none() {
                    let cost = crate::cache::glyph_atlas_entry_bytes(k.variations.len());
                    let _ = scratch.active_atlas_map.insert_with_bytes(k, v, cost);
                }
            }
            true
        }

        fn draw(&mut self, frame: &RecordedSceneFrame) -> u32 {
            let scratch = self
                .scratch
                .get_mut()
                .unwrap_or_else(std::sync::PoisonError::into_inner);
            // 复用持久 RenderContext/Resources 以保留内部条带/tile 容量与缓存。
            scratch.ctx.reset();
            let _ = Self::sync_active_atlas_map(scratch, frame, true);
            let mut transform_stack: Vec<Affine> = Vec::new();
            let mut draw_calls = 0u32;
            let mut rendered_any = false;

            for item in &frame.items {
                match item {
                    SceneItem::PushLayer {
                        clip,
                        opacity,
                        transform,
                    } => {
                        let prev = *scratch.ctx.transform();
                        transform_stack.push(prev);
                        let next = prev * Affine::new(transform.0);
                        scratch.ctx.set_transform(next);
                        scratch.ctx.set_fill_rule(Fill::NonZero);
                        let clip_path = clip.map(|rc| common::rounded_rect_path(rc.rect, rc.radii));
                        let alpha = if opacity.is_finite() {
                            opacity.clamp(0.0, 1.0)
                        } else {
                            1.0
                        };
                        scratch
                            .ctx
                            .push_layer(clip_path.as_ref(), None, Some(alpha), None, None);
                    }
                    SceneItem::PopLayer => {
                        if let Some(prev) = transform_stack.pop() {
                            scratch.ctx.pop_layer();
                            scratch.ctx.set_transform(prev);
                        }
                    }
                    SceneItem::BackdropBlur {
                        rect,
                        radii,
                        sigma,
                        tint,
                        clip,
                    } if transform_stack.is_empty() => {
                        if !common::is_valid_rect(*rect) {
                            continue;
                        }
                        Self::flush_segment(
                            &mut self.pixmap,
                            &mut scratch.ctx,
                            &mut scratch.resources,
                            &mut rendered_any,
                        );
                        apply_backdrop_blur(&mut self.pixmap, *rect, *radii, *sigma, *tint, *clip);
                        scratch.ctx.reset();
                        draw_calls = draw_calls.saturating_add(1);
                    }
                    #[cfg(not(target_arch = "wasm32"))]
                    SceneItem::GlyphRun { run, bounds, clip }
                        if transform_stack.is_empty()
                            && self.subpixel_order != crate::subpixel::SubpixelOrder::Grayscale
                            && !run.is_color
                            && run.rgba[3] > 0
                            && common::is_valid_rect(*bounds) =>
                    {
                        let font_data = scratch.fonts.get(&run.font_id).and_then(|cached| {
                            common::is_valid_font_bytes(&cached.bytes, run.font_index)
                                .then(|| FontData::new(cached.blob.clone(), run.font_index))
                        });
                        if let Some(font) = font_data {
                            // Flush pending draws before checking dst alpha < 255 in subpixel pass.
                            Self::flush_segment(
                                &mut self.pixmap,
                                &mut scratch.ctx,
                                &mut scratch.resources,
                                &mut rendered_any,
                            );
                            scratch.ctx.reset();
                            if crate::subpixel::rasterize_subpixel_glyph_run(
                                &mut self.pixmap,
                                &mut scratch.resources,
                                &font,
                                run,
                                *bounds,
                                *clip,
                                self.subpixel_order,
                            ) || Self::paint_item(
                                &mut scratch.ctx,
                                &mut scratch.resources,
                                &mut scratch.image_cache,
                                &mut scratch.fonts,
                                &mut scratch.missing_font_count,
                                scratch.deterministic_atlas,
                                item,
                            ) {
                                draw_calls = draw_calls.saturating_add(1);
                            }
                        } else {
                            scratch.missing_font_count =
                                scratch.missing_font_count.saturating_add(1);
                        }
                    }
                    other => {
                        if Self::paint_item(
                            &mut scratch.ctx,
                            &mut scratch.resources,
                            &mut scratch.image_cache,
                            &mut scratch.fonts,
                            &mut scratch.missing_font_count,
                            scratch.deterministic_atlas,
                            other,
                        ) {
                            draw_calls = draw_calls.saturating_add(1);
                        }
                    }
                }
            }
            // 收敛未配对的 PushLayer,避免底层断言失败。
            while transform_stack.pop().is_some() {
                scratch.ctx.pop_layer();
            }
            if !rendered_any || !frame.items.is_empty() {
                Self::flush_segment(
                    &mut self.pixmap,
                    &mut scratch.ctx,
                    &mut scratch.resources,
                    &mut rendered_any,
                );
            }
            draw_calls
        }

        /// 按脏矩形局部重绘(§4.5):逐区光栅化后把像素块复制回主画布。
        ///
        /// 结果必须与 [`Self::draw`] 的整帧输出逐字节一致:每个脏区重建同尺寸
        /// `RenderContext` 并施加平移变换,只绘制「包围盒∩裁剪」与脏区相交的项。
        /// 仅当合成层或 `BackdropBlur` 的有效影响范围与任一脏区相交(或含无裁剪/
        /// 变换层)时才回退整帧重绘,其余情形保持局部光栅快路径。
        fn draw_damaged(&mut self, frame: &RecordedSceneFrame, damage: &[Rect]) -> u32 {
            #[cfg(not(target_arch = "wasm32"))]
            if self.subpixel_order != crate::subpixel::SubpixelOrder::Grayscale {
                return self.draw(frame);
            }
            let mut regions: Vec<(usize, usize, usize, usize)> = Vec::with_capacity(damage.len());
            for r in damage {
                let x0 = (r.x.max(0.0).floor() as usize).min(usize::from(self.width));
                let y0 = (r.y.max(0.0).floor() as usize).min(usize::from(self.height));
                let x1 = ((r.x + r.width).max(0.0).ceil() as usize).min(usize::from(self.width));
                let y1 = ((r.y + r.height).max(0.0).ceil() as usize).min(usize::from(self.height));
                if x1 > x0 && y1 > y0 {
                    regions.push((x0, y0, x1, y1));
                }
            }
            // 脏区覆盖面过半或块数过多时,逐块光栅化的固定开销超过收益,退化为整帧。
            let viewport_area = u64::from(self.width) * u64::from(self.height);
            let dirty_area: u64 = regions
                .iter()
                .map(|&(x0, y0, x1, y1)| (x1 - x0) as u64 * (y1 - y0) as u64)
                .sum();
            if regions.is_empty() || dirty_area * 2 >= viewport_area || regions.len() > 32 {
                return self.draw(frame);
            }
            if damage_touches_layer_or_blur(&frame.items, &regions) {
                return self.draw(frame);
            }
            let scratch = self
                .scratch
                .get_mut()
                .unwrap_or_else(std::sync::PoisonError::into_inner);
            if !Self::sync_active_atlas_map(scratch, frame, false) {
                return self.draw(frame);
            }
            let mut draw_calls = 0u32;
            let mut d_ctx = scratch.damage_ctx.take();
            let mut d_pix = scratch.damage_pixmap.take();
            for &(x0, y0, x1, y1) in &regions {
                let rw = (x1 - x0) as u16;
                let rh = (y1 - y0) as u16;
                let region = match d_pix.as_mut() {
                    Some(p) => {
                        if p.width() != rw || p.height() != rh {
                            p.resize(rw, rh);
                        }
                        p
                    }
                    None => d_pix.insert(Pixmap::new(rw, rh)),
                };
                let ctx = match d_ctx.as_mut() {
                    Some(c) => {
                        c.reset_with(ResetOptions {
                            size: Some((rw, rh)),
                            shrink: false,
                        });
                        c
                    }
                    None => d_ctx.insert(make_render_context(rw, rh, 0)),
                };
                ctx.set_transform(Affine::translate((
                    -f64::from(x0 as u32),
                    -f64::from(y0 as u32),
                )));
                let mut skip_layer_depth = 0usize;
                for item in &frame.items {
                    match item {
                        SceneItem::PushLayer { .. } => {
                            skip_layer_depth = skip_layer_depth.saturating_add(1);
                            continue;
                        }
                        SceneItem::PopLayer => {
                            skip_layer_depth = skip_layer_depth.saturating_sub(1);
                            continue;
                        }
                        SceneItem::BackdropBlur { .. } => continue,
                        _ if skip_layer_depth > 0 => continue,
                        _ => {}
                    }
                    if !item_intersects(item, x0, y0, x1, y1) {
                        continue;
                    }
                    if Self::paint_item(
                        ctx,
                        &mut scratch.resources,
                        &mut scratch.image_cache,
                        &mut scratch.fonts,
                        &mut scratch.missing_font_count,
                        scratch.deterministic_atlas,
                        item,
                    ) {
                        draw_calls = draw_calls.saturating_add(1);
                    }
                }
                ctx.flush();
                let settings = RasterizerSettings {
                    render_mode: RenderMode::OptimizeSpeed,
                    target_init: TargetInit::Clear(AlphaColor::TRANSPARENT),
                    pixel_format: PixelFormat::Rgba8,
                    offset: (0, 0),
                };
                ctx.render_with(&mut *region, &mut scratch.resources, settings);
                let src = region.data();
                let dst = self.pixmap.data_mut();
                let dst_width = usize::from(self.width);
                let rw = usize::from(rw);
                for row in 0..usize::from(rh) {
                    let src_start = row * rw;
                    let dst_start = (y0 + row) * dst_width + x0;
                    dst[dst_start..dst_start + rw].copy_from_slice(&src[src_start..src_start + rw]);
                }
            }
            scratch.damage_ctx = d_ctx;
            scratch.damage_pixmap = d_pix;
            draw_calls
        }
    }

    /// 与 `apply_backdrop_blur` 共享的 3 遍盒式模糊读光环半径（像素）。
    fn backdrop_blur_radius(sigma: f32) -> usize {
        if sigma.is_finite() && sigma > 0.0 {
            (sigma.ceil() as usize).clamp(1, 24)
        } else {
            0
        }
    }

    /// 确定性三遍可分离盒式模糊 + 着色叠加(SPEC-03-R1 CPU `BackdropBlur` 实现)。
    fn apply_backdrop_blur(
        pixmap: &mut Pixmap,
        rect: Rect,
        radii: [f32; 4],
        sigma: f32,
        tint: [u8; 4],
        clip: Option<Rect>,
    ) {
        let w = usize::from(pixmap.width());
        let h = usize::from(pixmap.height());
        if w == 0 || h == 0 {
            return;
        }
        let effective = match clip {
            Some(c) => match rect.intersect(c) {
                Some(r) => r,
                None => return,
            },
            None => rect,
        };
        let rx0 = (effective.x.max(0.0).floor() as usize).min(w);
        let ry0 = (effective.y.max(0.0).floor() as usize).min(h);
        let rx1 = ((effective.x + effective.width).max(0.0).ceil() as usize).min(w);
        let ry1 = ((effective.y + effective.height).max(0.0).ceil() as usize).min(h);
        if rx1 <= rx0 || ry1 <= ry0 {
            return;
        }
        let radius = backdrop_blur_radius(sigma);
        let src_data = pixmap.data();
        let pad = radius.saturating_mul(3);
        let px0 = rx0.saturating_sub(pad);
        let py0 = ry0.saturating_sub(pad);
        let px1 = (rx1 + pad).min(w);
        let py1 = (ry1 + pad).min(h);
        let bw = px1 - px0;
        let bh = py1 - py0;

        let mut cur: Vec<[u8; 4]> = Vec::with_capacity(bw * bh);
        for y in py0..py1 {
            for x in px0..px1 {
                let p = src_data[y * w + x];
                cur.push([p.r, p.g, p.b, p.a]);
            }
        }
        if radius > 0 {
            let mut tmp = vec![[0u8; 4]; bw * bh];
            for _ in 0..3 {
                box_blur_h(&cur, &mut tmp, bw, bh, radius);
                box_blur_v(&tmp, &mut cur, bw, bh, radius);
            }
        }
        let tint_a = f32::from(tint[3]) / 255.0;
        let tint_pm = [
            f32::from(tint[0]) * tint_a,
            f32::from(tint[1]) * tint_a,
            f32::from(tint[2]) * tint_a,
            f32::from(tint[3]),
        ];
        let dst_data = pixmap.data_mut();
        for y in ry0..ry1 {
            for x in rx0..rx1 {
                let cov = common::rrect_coverage(x as f32 + 0.5, y as f32 + 0.5, rect, radii);
                if cov <= 0.0 {
                    continue;
                }
                let b = cur[(y - py0) * bw + (x - px0)];
                // 先将着色层 src-over 叠加到模糊像素上,再按圆角覆盖率写入目标。
                let out_r = tint_pm[0] + f32::from(b[0]) * (1.0 - tint_a);
                let out_g = tint_pm[1] + f32::from(b[1]) * (1.0 - tint_a);
                let out_b = tint_pm[2] + f32::from(b[2]) * (1.0 - tint_a);
                let out_a = tint_pm[3] + f32::from(b[3]) * (1.0 - tint_a);
                let orig = dst_data[y * w + x];
                let inv = 1.0 - cov;
                dst_data[y * w + x] = PremulRgba8 {
                    r: (out_r * cov + f32::from(orig.r) * inv)
                        .round()
                        .clamp(0.0, 255.0) as u8,
                    g: (out_g * cov + f32::from(orig.g) * inv)
                        .round()
                        .clamp(0.0, 255.0) as u8,
                    b: (out_b * cov + f32::from(orig.b) * inv)
                        .round()
                        .clamp(0.0, 255.0) as u8,
                    a: (out_a * cov + f32::from(orig.a) * inv)
                        .round()
                        .clamp(0.0, 255.0) as u8,
                };
            }
        }
    }

    /// Exact `(acc + half) / win` using a precomputed reciprocal for small windows.
    #[inline]
    fn div_round_win(acc: u32, half: u32, win: u32, recip: u64) -> u8 {
        let q = if win <= 1024 {
            ((u64::from(acc + half) * recip) >> 32) as u32
        } else {
            (acc + half) / win
        };
        q.min(255) as u8
    }

    /// O(w×h) 滑动窗口水平盒式模糊(钳制边界语义与朴素求和逐字节一致)。
    fn box_blur_h(src: &[[u8; 4]], dst: &mut [[u8; 4]], w: usize, h: usize, radius: usize) {
        if w == 0 || h == 0 {
            return;
        }
        let win = (radius * 2 + 1) as u32;
        let half = win / 2;
        let recip = (1u64 << 32).div_ceil(u64::from(win));
        let left_init = radius as u32 + 1;
        for y in 0..h {
            let row = y * w;
            let row_src = &src[row..row + w];
            let row_dst = &mut dst[row..row + w];
            let p_left = row_src[0];
            let p_right = row_src[w - 1];
            let mut acc = [
                u32::from(p_left[0]) * left_init,
                u32::from(p_left[1]) * left_init,
                u32::from(p_left[2]) * left_init,
                u32::from(p_left[3]) * left_init,
            ];
            for i in 1..=radius {
                let p = row_src[i.min(w - 1)];
                acc[0] += u32::from(p[0]);
                acc[1] += u32::from(p[1]);
                acc[2] += u32::from(p[2]);
                acc[3] += u32::from(p[3]);
            }
            for x in 0..w {
                row_dst[x] = [
                    div_round_win(acc[0], half, win, recip),
                    div_round_win(acc[1], half, win, recip),
                    div_round_win(acc[2], half, win, recip),
                    div_round_win(acc[3], half, win, recip),
                ];
                let p_out = if x >= radius {
                    row_src[x - radius]
                } else {
                    p_left
                };
                let in_idx = x + radius + 1;
                let p_in = if in_idx < w { row_src[in_idx] } else { p_right };
                acc[0] = acc[0] + u32::from(p_in[0]) - u32::from(p_out[0]);
                acc[1] = acc[1] + u32::from(p_in[1]) - u32::from(p_out[1]);
                acc[2] = acc[2] + u32::from(p_in[2]) - u32::from(p_out[2]);
                acc[3] = acc[3] + u32::from(p_in[3]) - u32::from(p_out[3]);
            }
        }
    }

    /// O(w×h) 滑动窗口垂直盒式模糊(行主序遍历以保持缓存局部性,逐字节一致)。
    fn box_blur_v(src: &[[u8; 4]], dst: &mut [[u8; 4]], w: usize, h: usize, radius: usize) {
        if w == 0 || h == 0 {
            return;
        }
        let win = (radius * 2 + 1) as u32;
        let half = win / 2;
        let recip = (1u64 << 32).div_ceil(u64::from(win));
        let top_init = radius as u32 + 1;
        let top_row = &src[..w];
        let bot_row = &src[(h - 1) * w..h * w];
        let mut acc: Vec<[u32; 4]> = top_row
            .iter()
            .map(|p| {
                [
                    u32::from(p[0]) * top_init,
                    u32::from(p[1]) * top_init,
                    u32::from(p[2]) * top_init,
                    u32::from(p[3]) * top_init,
                ]
            })
            .collect();
        for i in 1..=radius {
            let row_src = &src[i.min(h - 1) * w..(i.min(h - 1) + 1) * w];
            for (a, p) in acc.iter_mut().zip(row_src.iter()) {
                a[0] += u32::from(p[0]);
                a[1] += u32::from(p[1]);
                a[2] += u32::from(p[2]);
                a[3] += u32::from(p[3]);
            }
        }
        for y in 0..h {
            let dst_row = &mut dst[y * w..(y + 1) * w];
            for (d, a) in dst_row.iter_mut().zip(acc.iter()) {
                *d = [
                    div_round_win(a[0], half, win, recip),
                    div_round_win(a[1], half, win, recip),
                    div_round_win(a[2], half, win, recip),
                    div_round_win(a[3], half, win, recip),
                ];
            }
            let out_row = if y >= radius {
                let sy = y - radius;
                &src[sy * w..(sy + 1) * w]
            } else {
                top_row
            };
            let in_idx = y + radius + 1;
            let in_row = if in_idx < h {
                &src[in_idx * w..(in_idx + 1) * w]
            } else {
                bot_row
            };
            for ((a, p_in), p_out) in acc.iter_mut().zip(in_row.iter()).zip(out_row.iter()) {
                a[0] = a[0] + u32::from(p_in[0]) - u32::from(p_out[0]);
                a[1] = a[1] + u32::from(p_in[1]) - u32::from(p_out[1]);
                a[2] = a[2] + u32::from(p_in[2]) - u32::from(p_out[2]);
                a[3] = a[3] + u32::from(p_in[3]) - u32::from(p_out[3]);
            }
        }
    }

    /// 场景项是否与给定像素区域相交(R-M5:局部重绘的项筛选)。
    fn rect_intersects_any(rect: Rect, regions: &[(usize, usize, usize, usize)]) -> bool {
        regions.iter().any(|&(x0, y0, x1, y1)| {
            let (x0f, y0f, x1f, y1f) = (x0 as f32, y0 as f32, x1 as f32, y1 as f32);
            rect.x < x1f && rect.x + rect.width > x0f && rect.y < y1f && rect.y + rect.height > y0f
        })
    }

    /// 仅当 `PushLayer` / `BackdropBlur` 的有效影响区域与任一脏区相交(或存在无裁剪/变换层)
    /// 时返回 `true`,指示 `draw_damaged` 保守回退整帧重绘。
    fn damage_touches_layer_or_blur(
        items: &[SceneItem],
        regions: &[(usize, usize, usize, usize)],
    ) -> bool {
        let mut depth = 0usize;
        for item in items {
            match item {
                SceneItem::PushLayer {
                    clip, transform, ..
                } => {
                    if depth > 0 {
                        depth = depth.saturating_add(1);
                        continue;
                    }
                    if *transform != forma_kernel::Affine2D::IDENTITY {
                        return true;
                    }
                    let Some(c) = clip else {
                        return true;
                    };
                    if rect_intersects_any(c.rect, regions) {
                        return true;
                    }
                    depth = 1;
                }
                SceneItem::PopLayer => {
                    depth = depth.saturating_sub(1);
                }
                SceneItem::BackdropBlur {
                    rect, sigma, clip, ..
                } => {
                    if depth > 0 || !common::is_valid_rect(*rect) {
                        continue;
                    }
                    // Intersect with clip first, then expand by the exact 3*radius read-halo used
                    // by `apply_backdrop_blur` so changes outside `clip` still trigger a repaint.
                    let effective = match clip {
                        Some(c) => match rect.intersect(*c) {
                            Some(r) => r,
                            None => continue,
                        },
                        None => *rect,
                    };
                    let rx0 = effective.x.max(0.0).floor();
                    let ry0 = effective.y.max(0.0).floor();
                    let rx1 = (effective.x + effective.width).max(0.0).ceil();
                    let ry1 = (effective.y + effective.height).max(0.0).ceil();
                    if rx1 <= rx0 || ry1 <= ry0 {
                        continue;
                    }
                    let pad = backdrop_blur_radius(*sigma).saturating_mul(3) as f32;
                    let hx0 = (rx0 - pad).max(0.0);
                    let hy0 = (ry0 - pad).max(0.0);
                    let read_halo = Rect {
                        x: hx0,
                        y: hy0,
                        width: (rx1 + pad) - hx0,
                        height: (ry1 + pad) - hy0,
                    };
                    if rect_intersects_any(read_halo, regions) {
                        return true;
                    }
                }
                _ => {}
            }
        }
        false
    }

    fn item_intersects(item: &SceneItem, x0: usize, y0: usize, x1: usize, y1: usize) -> bool {
        let Some((rect, clip)) = common::scene_item_region(item) else {
            return true;
        };
        let Some(bounds) = clip.map_or(Some(rect), |c| rect.intersect(c)) else {
            return false;
        };
        let (x0f, y0f, x1f, y1f) = (x0 as f32, y0 as f32, x1 as f32, y1 as f32);
        bounds.x < x1f
            && bounds.x + bounds.width > x0f
            && bounds.y < y1f
            && bounds.y + bounds.height > y0f
    }

    impl RenderBackend for CpuBackend {
        fn backend_kind(&self) -> BackendKind {
            BackendKind::VelloCpuHeadless
        }

        fn capabilities(&self) -> RenderCapabilities {
            RenderCapabilities {
                supports_readback: true,
                max_layers: 32,
            }
        }

        fn submit_frame(&mut self, frame: &RecordedSceneFrame) -> Result<FrameStats, FormaError> {
            self.submit_frame_damaged(frame, &[])
        }

        fn submit_frame_damaged(
            &mut self,
            frame: &RecordedSceneFrame,
            damage: &[Rect],
        ) -> Result<FrameStats, FormaError> {
            // 浏览器裸 wasm 没有 std 单调时钟，光栅耗时不可测时记 0。
            let start = (!cfg!(all(target_family = "wasm", target_os = "unknown")))
                .then(std::time::Instant::now);
            let draw_calls = if damage.is_empty() {
                self.draw(frame)
            } else {
                self.draw_damaged(frame, damage)
            };
            self.frames += 1;
            Ok(FrameStats {
                raster_time_ns: start.map_or(0, |t| {
                    u64::try_from(t.elapsed().as_nanos()).unwrap_or(u64::MAX)
                }),
                draw_calls,
                gpu_time_ns: 0,
            })
        }

        fn readback_rgba(&mut self, region: Option<Rect>) -> Result<PixelBuffer, FormaError> {
            let (x0, y0, x1, y1) = match region {
                None => (0u32, 0u32, u32::from(self.width), u32::from(self.height)),
                Some(r) => {
                    let x0 = r.x.max(0.0) as u32;
                    let y0 = r.y.max(0.0) as u32;
                    let x1 = (r.x + r.width).max(0.0) as u32;
                    let y1 = (r.y + r.height).max(0.0) as u32;
                    (
                        x0.min(u32::from(self.width)),
                        y0.min(u32::from(self.height)),
                        x1.min(u32::from(self.width)),
                        y1.min(u32::from(self.height)),
                    )
                }
            };
            let width = x1.saturating_sub(x0);
            let height = y1.saturating_sub(y0);
            let src_bytes = self.pixmap.data_as_u8_slice();
            let mut rgba = if x0 == 0
                && y0 == 0
                && width == u32::from(self.width)
                && height == u32::from(self.height)
            {
                // 整帧快路径:单次 memcpy,避免逐像素 Bounds Check 与预清零。
                src_bytes.to_vec()
            } else {
                let mut out = Vec::with_capacity((width * height * 4) as usize);
                let stride = usize::from(self.width) * 4;
                let row_bytes = width as usize * 4;
                for row in 0..height {
                    let start = (y0 + row) as usize * stride + x0 as usize * 4;
                    if let Some(slice) = src_bytes.get(start..start + row_bytes) {
                        out.extend_from_slice(slice);
                    } else {
                        out.resize(out.len() + row_bytes, 0);
                    }
                }
                out
            };
            // 原地反预乘:全不透明(a == 255)与全透明(a == 0)走快路径免除法。
            for px in rgba.as_chunks_mut::<4>().0 {
                let a = px[3];
                if a == 255 {
                    continue;
                }
                if a == 0 {
                    px[0] = 0;
                    px[1] = 0;
                    px[2] = 0;
                } else {
                    let (r, g, b) = common::unpremultiply(px[0], px[1], px[2], a);
                    px[0] = r;
                    px[1] = g;
                    px[2] = b;
                }
            }
            self.texture_counters.record_readback(rgba.len() as u64);
            Ok(PixelBuffer {
                width,
                height,
                rgba,
            })
        }

        fn on_resize(&mut self, width: u16, height: u16) {
            self.resize(width, height);
        }

        fn register_font_bytes(
            &mut self,
            font_id: u64,
            bytes: Arc<[u8]>,
        ) -> Result<(), FormaError> {
            CpuBackend::register_font_bytes(self, font_id, bytes)
        }

        fn sample_luminance_stats(&self, region: Rect) -> Option<LuminanceStats> {
            // 直接在目标区域上读取并反预乘,避免整帧拷贝与分配。
            common::sample_luminance_stats_rgba(
                self.pixmap.data_as_u8_slice(),
                u32::from(self.width),
                u32::from(self.height),
                region,
            )
        }
    }

    /// 把 RGBA8 像素缓冲编码为 PNG 字节(CI 截图/视觉断言共用出口)。
    ///
    /// 编码参数固定(无滤波、非隔行),保证同一样本输出确定性字节。
    #[cfg(feature = "png")]
    pub fn encode_png(pixels: &PixelBuffer) -> Result<Vec<u8>, FormaError> {
        let mut out = Vec::new();
        let mut encoder = png::Encoder::new(&mut out, pixels.width, pixels.height);
        encoder.set_color(png::ColorType::Rgba);
        encoder.set_depth(png::BitDepth::Eight);
        let mut writer = encoder
            .write_header()
            .map_err(|e| FormaError::InvalidOperation {
                reason: format!("png header: {e}"),
            })?;
        writer
            .write_image_data(&pixels.rgba)
            .map_err(|e| FormaError::InvalidOperation {
                reason: format!("png data: {e}"),
            })?;
        drop(writer);
        Ok(out)
    }

    /// 解码有界 8-bit 非隔行 `RGBA`/`RGB`/`Grayscale` PNG 为 [`PixelBuffer`]（`SPEC-V4-04-R2`）。
    ///
    /// 防解压炸弹与畸形载荷（全部校验在分配像素缓冲前完成）。
    ///
    /// # Errors
    /// 超出线长度/像素上限/尺寸上限、隔行、非 8-bit、索引色/`GrayscaleAlpha` 或解码失败时
    /// 返回 [`FormaError::InvalidOperation`]。
    #[cfg(feature = "png")]
    pub fn decode_png(
        bytes: &[u8],
        max_wire_bytes: usize,
        max_dim: u32,
        max_bytes: usize,
    ) -> Result<PixelBuffer, FormaError> {
        if bytes.len() > max_wire_bytes {
            return Err(FormaError::InvalidOperation {
                reason: format!(
                    "png wire bytes exceed limit ({} > {max_wire_bytes})",
                    bytes.len()
                ),
            });
        }
        let limits = png::Limits { bytes: max_bytes };
        let mut decoder = png::Decoder::new_with_limits(std::io::Cursor::new(bytes), limits);
        // Ignore ancillary text/ICC chunks so clipboard PNG bombs cannot inflate metadata buffers.
        decoder.set_ignore_text_chunk(true);
        decoder.set_ignore_iccp_chunk(true);
        let mut reader = decoder
            .read_info()
            .map_err(|e| FormaError::InvalidOperation {
                reason: format!("png header: {e}"),
            })?;
        let info = reader.info();
        let (width, height) = (info.width, info.height);
        if width == 0 || height == 0 || width > max_dim || height > max_dim {
            return Err(FormaError::InvalidOperation {
                reason: format!("png dimensions out of bounds: {width}x{height} (max {max_dim})"),
            });
        }
        if info.bit_depth != png::BitDepth::Eight {
            return Err(FormaError::InvalidOperation {
                reason: format!("unsupported png bit depth: {:?}", info.bit_depth),
            });
        }
        if info.interlaced {
            return Err(FormaError::InvalidOperation {
                reason: "interlaced png is not supported".to_owned(),
            });
        }
        let color_type = info.color_type;
        if !matches!(
            color_type,
            png::ColorType::Rgba | png::ColorType::Rgb | png::ColorType::Grayscale
        ) {
            return Err(FormaError::InvalidOperation {
                reason: format!("unsupported png color type: {color_type:?}"),
            });
        }
        let pixel_count = (width as usize)
            .checked_mul(height as usize)
            .ok_or_else(|| FormaError::InvalidOperation {
                reason: "png pixel count overflow".to_owned(),
            })?;
        if pixel_count > max_bytes / 4 {
            return Err(FormaError::InvalidOperation {
                reason: format!("png decoded RGBA exceeds limit ({pixel_count} px)"),
            });
        }
        let rgba_len = pixel_count
            .checked_mul(4)
            .ok_or_else(|| FormaError::InvalidOperation {
                reason: "png RGBA byte length overflow".to_owned(),
            })?;
        let scratch_len = reader
            .output_buffer_size()
            .filter(|&sz| sz <= max_bytes)
            .ok_or_else(|| FormaError::InvalidOperation {
                reason: "png output buffer size missing or exceeds limit".to_owned(),
            })?;
        let mut scratch = vec![0u8; scratch_len];
        let out_info =
            reader
                .next_frame(&mut scratch)
                .map_err(|e| FormaError::InvalidOperation {
                    reason: format!("png data: {e}"),
                })?;
        let frame_bytes = out_info.buffer_size();
        if frame_bytes > scratch.len() {
            return Err(FormaError::InvalidOperation {
                reason: "png decoded frame exceeds pre-allocated buffer".to_owned(),
            });
        }
        let src = &scratch[..frame_bytes];
        let rgba = match color_type {
            png::ColorType::Rgba => {
                if src.len() != rgba_len {
                    return Err(FormaError::InvalidOperation {
                        reason: format!(
                            "png RGBA length mismatch: got {}, expected {rgba_len}",
                            src.len()
                        ),
                    });
                }
                src.to_vec()
            }
            png::ColorType::Rgb => {
                let expected =
                    pixel_count
                        .checked_mul(3)
                        .ok_or_else(|| FormaError::InvalidOperation {
                            reason: "png RGB length overflow".to_owned(),
                        })?;
                if src.len() != expected {
                    return Err(FormaError::InvalidOperation {
                        reason: format!(
                            "png RGB length mismatch: got {}, expected {expected}",
                            src.len()
                        ),
                    });
                }
                let mut out = Vec::with_capacity(rgba_len);
                for px in src.as_chunks::<3>().0 {
                    out.extend_from_slice(&[px[0], px[1], px[2], 255]);
                }
                out
            }
            png::ColorType::Grayscale => {
                if src.len() != pixel_count {
                    return Err(FormaError::InvalidOperation {
                        reason: format!(
                            "png grayscale length mismatch: got {}, expected {pixel_count}",
                            src.len()
                        ),
                    });
                }
                let mut out = Vec::with_capacity(rgba_len);
                for &g in src {
                    out.extend_from_slice(&[g, g, g, 255]);
                }
                out
            }
            _ => {
                return Err(FormaError::InvalidOperation {
                    reason: format!("unsupported png color type: {color_type:?}"),
                });
            }
        };
        Ok(PixelBuffer {
            width,
            height,
            rgba,
        })
    }

    /// 环境变量 opt-in 通道:`FORMA_GPU=1`(或 `true`,大小写不敏感)请求 GPU 后端。
    /// 其余值与未设置均返回 `false`(ADR-011 M4:默认恒 CPU,保产物逐字节确定性)。
    #[must_use]
    pub fn gpu_env_requested() -> bool {
        match std::env::var("FORMA_GPU") {
            Ok(v) => v.eq_ignore_ascii_case("1") || v.eq_ignore_ascii_case("true"),
            Err(_) => false,
        }
    }

    /// 后端工厂(ADR-011 M4):`prefer_gpu` 且探针可用时尝试 GPU 后端,
    /// 无 `gpu` 特性、无适配器或构造失败一律回退 CPU(§6.2 阶梯:尽力上升,失败落 CPU)。
    #[must_use]
    pub fn make_backend(
        width: u16,
        height: u16,
        prefer_gpu: bool,
    ) -> Box<dyn forma_kernel::RenderBackend> {
        make_backend_named(width, height, prefer_gpu).0
    }

    /// `make_backend` 的命名化版本:连同实际使用的后端名一起返回,
    /// 供诊断信封如实上报(适配器不可用即落 CPU 名,不谎报 GPU)。
    #[must_use]
    pub fn make_backend_named(
        width: u16,
        height: u16,
        prefer_gpu: bool,
    ) -> (Box<dyn forma_kernel::RenderBackend>, &'static str) {
        if cfg!(feature = "gpu") && prefer_gpu {
            #[cfg(feature = "gpu")]
            if let Ok(gpu) = crate::gpu::GpuBackend::new(width, height) {
                return (Box::new(gpu), "vello_gpu_headless");
            }
        }
        (
            Box::new(CpuBackend::new(width, height)),
            "vello_cpu_headless",
        )
    }

    #[cfg(all(test, feature = "vello-cpu"))]
    pub(crate) use tests::build_test_colr_font;

    #[cfg(all(test, feature = "vello-cpu"))]
    mod tests {
        #![allow(clippy::unwrap_used, clippy::expect_used)]
        use super::*;
        use forma_kernel::{Affine2D, ImageBuffer, RoundedClip, Stroke};

        fn pixel_at(buf: &PixelBuffer, x: u32, y: u32) -> [u8; 4] {
            let i = ((y * buf.width + x) * 4) as usize;
            [
                buf.rgba[i],
                buf.rgba[i + 1],
                buf.rgba[i + 2],
                buf.rgba[i + 3],
            ]
        }

        #[test]
        fn submit_frame_reports_positive_cpu_raster_time() {
            let mut backend = super::CpuBackend::new(8, 8);
            let frame = super::RecordedSceneFrame {
                items: Vec::new(),
                frame_index: 0,
            };
            let stats = super::RenderBackend::submit_frame(&mut backend, &frame).unwrap();
            assert!(stats.raster_time_ns > 0, "CPU 光栅计时应为正(墙钟)");
            assert_eq!(stats.draw_calls, 0);
        }

        // 详设 §7-7:提交一帧红块,回读命中像素为纯红、未绘制区域透明。
        #[test]
        fn submit_frame_paints_rect_deterministically() {
            let mut backend = CpuBackend::new(32, 16);
            let frame = RecordedSceneFrame {
                frame_index: 0,
                items: vec![SceneItem::Rect {
                    rect: Rect {
                        x: 0.0,
                        y: 0.0,
                        width: 10.0,
                        height: 10.0,
                    },
                    rgba: [255, 0, 0, 255],
                    clip: None,
                }],
            };
            let stats = backend.submit_frame(&frame).unwrap();
            assert_eq!(stats.draw_calls, 1);
            let buffer = backend.readback_rgba(None).unwrap();
            assert_eq!((buffer.width, buffer.height), (32, 16));
            assert_eq!(pixel_at(&buffer, 5, 5), [255, 0, 0, 255]);
            assert_eq!(pixel_at(&buffer, 20, 12)[3], 0);
            assert_eq!(backend.frames(), 1);
        }

        // 区域回读裁剪与边界钳制。
        #[test]
        fn readback_region_is_clamped_and_cropped() {
            let mut backend = CpuBackend::new(20, 20);
            let frame = RecordedSceneFrame {
                frame_index: 0,
                items: vec![SceneItem::Rect {
                    rect: Rect {
                        x: 0.0,
                        y: 0.0,
                        width: 20.0,
                        height: 20.0,
                    },
                    rgba: [0, 255, 0, 255],
                    clip: None,
                }],
            };
            backend.submit_frame(&frame).unwrap();
            let crop = backend
                .readback_rgba(Some(Rect {
                    x: 5.0,
                    y: 5.0,
                    width: 30.0,
                    height: 30.0,
                }))
                .unwrap();
            assert_eq!((crop.width, crop.height), (15, 15));
            assert_eq!(crop.rgba[3], 255);
        }

        #[test]
        fn luminance_of_white_is_high_and_of_black_is_low() {
            let mut backend = CpuBackend::new(8, 8);
            let frame = RecordedSceneFrame {
                frame_index: 0,
                items: vec![SceneItem::Rect {
                    rect: Rect {
                        x: 0.0,
                        y: 0.0,
                        width: 8.0,
                        height: 8.0,
                    },
                    rgba: [255, 255, 255, 255],
                    clip: None,
                }],
            };
            backend.submit_frame(&frame).unwrap();
            let stats = backend
                .sample_luminance_stats(Rect {
                    x: 0.0,
                    y: 0.0,
                    width: 8.0,
                    height: 8.0,
                })
                .unwrap();
            assert!(stats.mean > 0.5);
            assert_eq!(stats.contrast, 1.0);
        }

        /// R-M5:按脏区局部重绘与整帧重绘逐字节一致。
        #[test]
        fn damaged_repaint_matches_full_repaint_bytes() {
            let frame = |right: [u8; 4]| RecordedSceneFrame {
                frame_index: 0,
                items: vec![
                    SceneItem::Rect {
                        rect: Rect {
                            x: 0.0,
                            y: 0.0,
                            width: 100.0,
                            height: 100.0,
                        },
                        rgba: [10, 10, 10, 255],
                        clip: None,
                    },
                    SceneItem::Rect {
                        rect: Rect {
                            x: 50.0,
                            y: 0.0,
                            width: 50.0,
                            height: 100.0,
                        },
                        rgba: right,
                        clip: None,
                    },
                ],
            };
            let v1 = frame([0, 255, 0, 255]);
            let v2 = frame([0, 0, 255, 255]);
            let damage = [Rect {
                x: 50.0,
                y: 0.0,
                width: 50.0,
                height: 100.0,
            }];

            let mut incremental = CpuBackend::new(100, 100);
            incremental.submit_frame(&v1).unwrap();
            incremental.submit_frame_damaged(&v2, &damage).unwrap();
            let got = incremental.readback_rgba(None).unwrap();

            let mut full = CpuBackend::new(100, 100);
            full.submit_frame(&v2).unwrap();
            let want = full.readback_rgba(None).unwrap();
            assert_eq!(got, want, "局部重绘结果必须与整帧重绘一致");
        }

        /// SPEC-03-AC1: 每个新 Paint IR 变体在 CpuBackend 中产生非平凡且可区分的像素。
        #[test]
        fn paint_ir_renders_rrect_border_shadow_gradient_image_blur_and_layers() {
            let mut backend = CpuBackend::new(256, 192);

            // 2x2 棋盘图:红、绿、蓝、黄。
            let img = ImageBuffer::new(
                2,
                2,
                vec![
                    255, 0, 0, 255, 0, 255, 0, 255, 0, 0, 255, 255, 255, 255, 0, 255,
                ],
            );

            let frame = RecordedSceneFrame {
                frame_index: 0,
                items: vec![
                    // 深灰背景,便于观察阴影/模糊/透明度。
                    SceneItem::Rect {
                        rect: Rect {
                            x: 0.0,
                            y: 0.0,
                            width: 256.0,
                            height: 192.0,
                        },
                        rgba: [240, 240, 245, 255],
                        clip: None,
                    },
                    // 1) 圆角矩形 + 线性渐变 + 描边。
                    SceneItem::RoundedRect {
                        rect: Rect {
                            x: 16.0,
                            y: 16.0,
                            width: 64.0,
                            height: 48.0,
                        },
                        radii: [12.0, 12.0, 12.0, 12.0],
                        fill: Paint::LinearGradient {
                            start: (16.0, 16.0),
                            end: (80.0, 64.0),
                            stops: vec![(0.0, [255, 64, 64, 255]), (1.0, [64, 64, 255, 255])],
                        },
                        border: Some(Stroke {
                            width: 2.0,
                            color: [20, 20, 20, 255],
                        }),
                        clip: None,
                    },
                    // 2) 圆角矩形 + 径向渐变。
                    SceneItem::RoundedRect {
                        rect: Rect {
                            x: 96.0,
                            y: 16.0,
                            width: 64.0,
                            height: 48.0,
                        },
                        radii: [10.0, 10.0, 10.0, 10.0],
                        fill: Paint::RadialGradient {
                            center: (128.0, 40.0),
                            radius: 28.0,
                            stops: vec![(0.0, [255, 255, 0, 255]), (1.0, [0, 128, 255, 255])],
                        },
                        border: None,
                        clip: None,
                    },
                    // 3) 盒阴影。
                    SceneItem::BoxShadow {
                        rect: Rect {
                            x: 180.0,
                            y: 20.0,
                            width: 52.0,
                            height: 36.0,
                        },
                        radii: [8.0, 8.0, 8.0, 8.0],
                        color: [0, 0, 0, 160],
                        blur: 10.0,
                        spread: 2.0,
                        offset: (4.0, 4.0),
                        clip: None,
                    },
                    // 4) 图片(Fill + 圆角裁剪)。
                    SceneItem::Image {
                        rect: Rect {
                            x: 16.0,
                            y: 88.0,
                            width: 64.0,
                            height: 64.0,
                        },
                        image: img,
                        fit: ImageFit::Fill,
                        radii: [8.0, 8.0, 8.0, 8.0],
                        clip: None,
                    },
                    // 5) 背景模糊:先在下方画黑白条纹,再叠加磨砂玻璃。
                    SceneItem::Rect {
                        rect: Rect {
                            x: 96.0,
                            y: 88.0,
                            width: 32.0,
                            height: 64.0,
                        },
                        rgba: [0, 0, 0, 255],
                        clip: None,
                    },
                    SceneItem::Rect {
                        rect: Rect {
                            x: 128.0,
                            y: 88.0,
                            width: 32.0,
                            height: 64.0,
                        },
                        rgba: [255, 255, 255, 255],
                        clip: None,
                    },
                    SceneItem::BackdropBlur {
                        rect: Rect {
                            x: 104.0,
                            y: 96.0,
                            width: 48.0,
                            height: 48.0,
                        },
                        radii: [8.0, 8.0, 8.0, 8.0],
                        sigma: 4.0,
                        tint: [220, 230, 255, 64],
                        clip: None,
                    },
                    // 6) 合成层:圆角裁剪 + 0.5 透明度 + 平移变换。
                    SceneItem::PushLayer {
                        clip: Some(RoundedClip {
                            rect: Rect {
                                x: 0.0,
                                y: 0.0,
                                width: 48.0,
                                height: 48.0,
                            },
                            radii: [16.0, 16.0, 16.0, 16.0],
                        }),
                        opacity: 0.5,
                        transform: Affine2D([1.0, 0.0, 0.0, 1.0, 180.0, 96.0]),
                    },
                    SceneItem::Rect {
                        rect: Rect {
                            x: 0.0,
                            y: 0.0,
                            width: 64.0,
                            height: 64.0,
                        },
                        rgba: [0, 200, 0, 255],
                        clip: None,
                    },
                    SceneItem::PopLayer,
                ],
            };
            let stats = backend.submit_frame(&frame).unwrap();
            assert!(stats.draw_calls >= 8);
            let buf = backend.readback_rgba(None).unwrap();

            // 圆角外角仍是背景色,说明圆角真实生效。
            assert_eq!(pixel_at(&buf, 17, 17), [240, 240, 245, 255]);
            // 线性渐变两端颜色明显不同。
            let g_start = pixel_at(&buf, 28, 28);
            let g_end = pixel_at(&buf, 68, 52);
            assert!(g_start[0] > g_start[2] + 80, "start={g_start:?}");
            assert!(g_end[2] > g_end[0] + 80, "end={g_end:?}");
            // 描边像素比内部暗。
            let border_px = pixel_at(&buf, 48, 16);
            assert!(
                border_px[0] < 80 && border_px[2] < 80,
                "border={border_px:?}"
            );

            // 径向渐变中心偏黄,外缘偏蓝。
            let r_center = pixel_at(&buf, 128, 40);
            let r_edge = pixel_at(&buf, 104, 40);
            assert!(
                r_center[0] > 180 && r_center[1] > 180,
                "center={r_center:?}"
            );
            assert!(r_edge[2] > r_edge[0] + 60, "edge={r_edge:?}");

            // 阴影明显暗于背景。
            let shadow_px = pixel_at(&buf, 210, 42);
            assert!(shadow_px[0] < 200, "shadow={shadow_px:?}");

            // 图片四象限正确映射到目标矩形(左上红、右上绿、左下蓝、右下黄)。
            let tl = pixel_at(&buf, 30, 102);
            let tr = pixel_at(&buf, 66, 102);
            let bl = pixel_at(&buf, 30, 138);
            let br = pixel_at(&buf, 66, 138);
            assert!(tl[0] > 200 && tl[1] < 40, "tl={tl:?}");
            assert!(tr[1] > 200 && tr[0] < 40, "tr={tr:?}");
            assert!(bl[2] > 200 && bl[0] < 40, "bl={bl:?}");
            assert!(br[0] > 200 && br[1] > 200 && br[2] < 40, "br={br:?}");

            // 背景模糊边界 x=128 附近应被平滑成中间灰,而非硬跳 0->255。
            let blur_mid = pixel_at(&buf, 128, 120);
            assert!(
                blur_mid[0] > 60 && blur_mid[0] < 230,
                "blur edge should mix black and white, got {blur_mid:?}"
            );

            // 合成层:平移到 (180, 96),中心被 0.5 透明绿混合(介于背景 240 和纯绿之间)。
            let layer_center = pixel_at(&buf, 204, 120);
            assert!(
                layer_center[0] > 80 && layer_center[0] < 160 && layer_center[1] > 180,
                "layer_center={layer_center:?}"
            );
            // 裁剪外(右缘 x=235)未被绿色覆盖,圆角左上角 (181, 97) 也未被覆盖。
            assert_eq!(pixel_at(&buf, 235, 120), [240, 240, 245, 255]);
            assert_eq!(pixel_at(&buf, 181, 97), [240, 240, 245, 255]);
        }

        /// SPEC-03-AC2: 非零原点 `(120, 80, 64, 32)` 局部脏区重绘与全帧字节一致。
        #[test]
        fn cpu_and_gpu_damage_copy_nonzero_origin_matches_full_frame() {
            let make_frame = |accent: [u8; 4]| RecordedSceneFrame {
                frame_index: 0,
                items: vec![
                    SceneItem::Rect {
                        rect: Rect {
                            x: 0.0,
                            y: 0.0,
                            width: 240.0,
                            height: 160.0,
                        },
                        rgba: [24, 30, 40, 255],
                        clip: None,
                    },
                    // 左上角放一个鲜亮参照块,若误从 (0,0) 拷贝会被复制进脏区。
                    SceneItem::Rect {
                        rect: Rect {
                            x: 0.0,
                            y: 0.0,
                            width: 64.0,
                            height: 32.0,
                        },
                        rgba: [255, 0, 128, 255],
                        clip: None,
                    },
                    SceneItem::RoundedRect {
                        rect: Rect {
                            x: 120.0,
                            y: 80.0,
                            width: 64.0,
                            height: 32.0,
                        },
                        radii: [6.0, 6.0, 6.0, 6.0],
                        fill: Paint::Solid(accent),
                        border: Some(Stroke {
                            width: 1.5,
                            color: [255, 255, 255, 255],
                        }),
                        clip: None,
                    },
                ],
            };
            let damage = [Rect {
                x: 120.0,
                y: 80.0,
                width: 64.0,
                height: 32.0,
            }];
            let v1 = make_frame([40, 160, 80, 255]);
            let v2 = make_frame([40, 120, 240, 255]);

            let mut inc = CpuBackend::new(240, 160);
            inc.submit_frame(&v1).unwrap();
            inc.submit_frame_damaged(&v2, &damage).unwrap();
            let got = inc.readback_rgba(None).unwrap();

            let mut full = CpuBackend::new(240, 160);
            full.submit_frame(&v2).unwrap();
            let want = full.readback_rgba(None).unwrap();
            assert_eq!(got, want, "非零原点局部脏区必须与全帧重绘逐字节一致");

            #[cfg(feature = "gpu")]
            {
                assert_eq!(
                    crate::gpu_window::damage_copy_origins(damage[0], 240, 160),
                    Some((120, 80, 64, 32))
                );
                let mut scene = vello::Scene::new();
                let draws = crate::gpu::encode_items(&mut scene, &v2.items);
                assert_eq!(draws, 3);
            }
        }

        #[test]
        fn cpu_backend_reused_context_matches_fresh_byte_exact() {
            let frame_a = RecordedSceneFrame {
                frame_index: 0,
                items: vec![
                    SceneItem::PushLayer {
                        clip: Some(RoundedClip {
                            rect: Rect {
                                x: 10.0,
                                y: 10.0,
                                width: 100.0,
                                height: 80.0,
                            },
                            radii: [12.0; 4],
                        }),
                        opacity: 0.65,
                        transform: Affine2D([1.0, 0.0, 0.0, 1.0, 16.0, 8.0]),
                    },
                    SceneItem::RoundedRect {
                        rect: Rect {
                            x: 0.0,
                            y: 0.0,
                            width: 140.0,
                            height: 100.0,
                        },
                        radii: [16.0; 4],
                        fill: Paint::LinearGradient {
                            start: (0.0, 0.0),
                            end: (140.0, 100.0),
                            stops: vec![(0.0, [255, 80, 40, 255]), (1.0, [40, 80, 255, 255])],
                        },
                        border: Some(Stroke {
                            width: 3.0,
                            color: [10, 20, 30, 255],
                        }),
                        clip: None,
                    },
                    SceneItem::PopLayer,
                ],
            };
            let frame_b = RecordedSceneFrame {
                frame_index: 1,
                items: vec![
                    SceneItem::Rect {
                        rect: Rect {
                            x: 0.0,
                            y: 0.0,
                            width: 160.0,
                            height: 120.0,
                        },
                        rgba: [240, 242, 245, 255],
                        clip: None,
                    },
                    SceneItem::BoxShadow {
                        rect: Rect {
                            x: 24.0,
                            y: 24.0,
                            width: 80.0,
                            height: 60.0,
                        },
                        radii: [8.0; 4],
                        color: [0, 0, 0, 120],
                        blur: 10.0,
                        spread: 2.0,
                        offset: (2.0, 4.0),
                        clip: None,
                    },
                    SceneItem::Rect {
                        rect: Rect {
                            x: 40.0,
                            y: 36.0,
                            width: 48.0,
                            height: 36.0,
                        },
                        rgba: [30, 140, 90, 200],
                        clip: Some(Rect {
                            x: 40.0,
                            y: 36.0,
                            width: 32.0,
                            height: 32.0,
                        }),
                    },
                ],
            };

            let mut reused = CpuBackend::new(160, 120);
            reused.submit_frame(&frame_a).unwrap();
            reused.submit_frame(&frame_b).unwrap();
            let got = reused.readback_rgba(None).unwrap();

            let mut fresh = CpuBackend::new(160, 120);
            fresh.submit_frame(&frame_b).unwrap();
            let want = fresh.readback_rgba(None).unwrap();
            assert_eq!(
                got, want,
                "复用 RenderContext 后连续不同帧输出必须逐字节一致"
            );
        }

        #[test]
        fn cpu_backend_image_cache_invalidates_on_single_pixel_change() {
            let mut rgba = vec![0u8; 16 * 16 * 4];
            for px in rgba.as_chunks_mut::<4>().0 {
                px.copy_from_slice(&[20, 40, 200, 255]);
            }
            let make_frame = |pixels: Vec<u8>| RecordedSceneFrame {
                frame_index: 0,
                items: vec![SceneItem::Image {
                    rect: Rect {
                        x: 0.0,
                        y: 0.0,
                        width: 16.0,
                        height: 16.0,
                    },
                    image: ImageBuffer::with_id(16, 16, pixels, 0),
                    fit: ImageFit::Fill,
                    radii: [0.0; 4],
                    clip: None,
                }],
            };

            let mut backend = CpuBackend::new(16, 16);
            // 首次渲染填充缓存,第二次命中缓存。
            backend.submit_frame(&make_frame(rgba.clone())).unwrap();
            let first = backend.readback_rgba(None).unwrap();
            assert_eq!(pixel_at(&first, 7, 7), [20, 40, 200, 255]);
            assert_eq!(
                backend.scratch.get_mut().unwrap().image_cache.cache.len(),
                1
            );

            // 仅修改单一像素(7, 7)。
            let mut mutated = rgba;
            let off = (7 * 16 + 7) * 4;
            mutated[off..off + 4].copy_from_slice(&[250, 10, 10, 255]);
            backend.submit_frame(&make_frame(mutated)).unwrap();
            let second = backend.readback_rgba(None).unwrap();
            assert_eq!(
                pixel_at(&second, 7, 7),
                [250, 10, 10, 255],
                "单像素变更必须使图片缓存失效"
            );
            assert_eq!(
                backend.scratch.get_mut().unwrap().image_cache.cache.len(),
                2
            );

            // 验证字节预算 LRU 容量有界。
            let image_bytes = 4 * 4 * 4;
            let cap_images = 16usize;
            let mut bounded = ImageSourceCache::with_budget(cap_images * image_bytes);
            for i in 0..(cap_images + 8) {
                let mut img = vec![0u8; image_bytes];
                img[0] = (i & 0xFF) as u8;
                img[3] = 255;
                let _ = bounded.get_or_insert(&ImageBuffer::with_id(4, 4, img, 0));
            }
            assert_eq!(bounded.cache.len(), cap_images);
            assert_eq!(bounded.cache.bytes_used(), cap_images * image_bytes);
        }

        #[test]
        fn image_cache_reuses_content_id_in_o1_without_hashing() {
            let pixels = [40u8, 120, 240, 255].repeat(4);
            let buf = ImageBuffer::new(2, 2, pixels);
            assert_ne!(buf.content_id, 0);
            let clone = buf.clone();
            let mut cache = ImageSourceCache::default();
            let _first = cache.get_or_insert(&buf);
            assert_eq!(cache.cache.len(), 1);
            let id_key = ImageCacheKey {
                width: 2,
                height: 2,
                content_id: buf.content_id,
                hash: 0,
            };
            let id_entry = cache.cache.peek(&id_key).expect("content_id entry cached");
            assert_eq!(id_entry.content_id, buf.content_id);
            assert_eq!(id_entry.hash, 0, "content_id path skips byte hashing");
            let _second = cache.get_or_insert(&clone);
            assert_eq!(cache.cache.len(), 1);

            let zero_pixels = [10u8, 20, 30, 255].repeat(4);
            let zero_hash = common::hash_rgba_bytes(2, 2, &zero_pixels);
            let zero_id = ImageBuffer::with_id(2, 2, zero_pixels, 0);
            let _third = cache.get_or_insert(&zero_id);
            assert_eq!(cache.cache.len(), 2);
            let zero_key = ImageCacheKey {
                width: 2,
                height: 2,
                content_id: 0,
                hash: zero_hash,
            };
            let zero_entry = cache.cache.peek(&zero_key).expect("hash fallback cached");
            assert_eq!(zero_entry.content_id, 0);
            assert_ne!(zero_entry.hash, 0, "content_id==0 falls back to byte hash");
        }

        #[test]
        fn backdrop_blur_sliding_window_matches_naive_exact() {
            fn naive_h(src: &[[u8; 4]], dst: &mut [[u8; 4]], w: usize, h: usize, radius: usize) {
                let win = (radius * 2 + 1) as u32;
                let half = win / 2;
                for y in 0..h {
                    let row = y * w;
                    for x in 0..w {
                        let mut acc = [0u32; 4];
                        let x_start = x.saturating_sub(radius);
                        let x_end = (x + radius).min(w - 1);
                        let left_pad = radius.saturating_sub(x) as u32;
                        let right_pad = (x + radius).saturating_sub(w - 1) as u32;
                        let p_left = src[row];
                        let p_right = src[row + w - 1];
                        for ch in 0..4 {
                            acc[ch] += u32::from(p_left[ch]) * left_pad
                                + u32::from(p_right[ch]) * right_pad;
                        }
                        for ix in x_start..=x_end {
                            let p = src[row + ix];
                            for ch in 0..4 {
                                acc[ch] += u32::from(p[ch]);
                            }
                        }
                        dst[row + x] = [
                            ((acc[0] + half) / win).min(255) as u8,
                            ((acc[1] + half) / win).min(255) as u8,
                            ((acc[2] + half) / win).min(255) as u8,
                            ((acc[3] + half) / win).min(255) as u8,
                        ];
                    }
                }
            }
            fn naive_v(src: &[[u8; 4]], dst: &mut [[u8; 4]], w: usize, h: usize, radius: usize) {
                let win = (radius * 2 + 1) as u32;
                let half = win / 2;
                for y in 0..h {
                    let y_start = y.saturating_sub(radius);
                    let y_end = (y + radius).min(h - 1);
                    let top_pad = radius.saturating_sub(y) as u32;
                    let bot_pad = (y + radius).saturating_sub(h - 1) as u32;
                    for x in 0..w {
                        let mut acc = [0u32; 4];
                        let p_top = src[x];
                        let p_bot = src[(h - 1) * w + x];
                        for ch in 0..4 {
                            acc[ch] +=
                                u32::from(p_top[ch]) * top_pad + u32::from(p_bot[ch]) * bot_pad;
                        }
                        for iy in y_start..=y_end {
                            let p = src[iy * w + x];
                            for ch in 0..4 {
                                acc[ch] += u32::from(p[ch]);
                            }
                        }
                        dst[y * w + x] = [
                            ((acc[0] + half) / win).min(255) as u8,
                            ((acc[1] + half) / win).min(255) as u8,
                            ((acc[2] + half) / win).min(255) as u8,
                            ((acc[3] + half) / win).min(255) as u8,
                        ];
                    }
                }
            }

            for (w, h, radius) in [
                (1, 1, 3),
                (3, 5, 12),
                (17, 13, 4),
                (64, 48, 12),
                (40, 30, 24),
            ] {
                let src: Vec<[u8; 4]> = (0..w * h)
                    .map(|i| {
                        let v = (i * 73 + 19) as u32;
                        [
                            (v & 0xFF) as u8,
                            ((v * 3) & 0xFF) as u8,
                            ((v * 7) & 0xFF) as u8,
                            ((v * 11) & 0xFF) as u8,
                        ]
                    })
                    .collect();
                let mut fast_h = vec![[0u8; 4]; w * h];
                let mut ref_h = vec![[0u8; 4]; w * h];
                box_blur_h(&src, &mut fast_h, w, h, radius);
                naive_h(&src, &mut ref_h, w, h, radius);
                assert_eq!(fast_h, ref_h, "box_blur_h mismatch for {w}x{h} r={radius}");

                let mut fast_v = vec![[0u8; 4]; w * h];
                let mut ref_v = vec![[0u8; 4]; w * h];
                box_blur_v(&fast_h, &mut fast_v, w, h, radius);
                naive_v(&ref_h, &mut ref_v, w, h, radius);
                assert_eq!(fast_v, ref_v, "box_blur_v mismatch for {w}x{h} r={radius}");
            }
        }

        #[test]
        fn readback_rgba_opaque_and_transparent_exact() {
            let mut backend = CpuBackend::new(8, 4);
            let data = backend.pixmap.data_mut();
            // (0,0): opaque
            data[0] = PremulRgba8 {
                r: 12,
                g: 34,
                b: 56,
                a: 255,
            };
            // (1,0): transparent with garbage premul rgb must normalize to [0,0,0,0]
            data[1] = PremulRgba8 {
                r: 9,
                g: 8,
                b: 7,
                a: 0,
            };
            // (2,0): semi-transparent premultiplied (128, 64, 0, 128) -> (255, 128, 0, 128)
            data[2] = PremulRgba8 {
                r: 128,
                g: 64,
                b: 0,
                a: 128,
            };

            let full = backend.readback_rgba(None).unwrap();
            assert_eq!(pixel_at(&full, 0, 0), [12, 34, 56, 255]);
            assert_eq!(pixel_at(&full, 1, 0), [0, 0, 0, 0]);
            assert_eq!(pixel_at(&full, 2, 0), [255, 128, 0, 128]);

            let crop = backend
                .readback_rgba(Some(Rect {
                    x: 1.0,
                    y: 0.0,
                    width: 2.0,
                    height: 1.0,
                }))
                .unwrap();
            assert_eq!((crop.width, crop.height), (2, 1));
            assert_eq!(pixel_at(&crop, 0, 0), [0, 0, 0, 0]);
            assert_eq!(pixel_at(&crop, 1, 0), [255, 128, 0, 128]);
        }

        #[cfg(feature = "parallel")]
        #[test]
        fn parallel_render_matches_single_thread_byte_exact() {
            let mut items = vec![SceneItem::Rect {
                rect: Rect {
                    x: 0.0,
                    y: 0.0,
                    width: 320.0,
                    height: 240.0,
                },
                rgba: [244, 245, 248, 255],
                clip: None,
            }];
            for i in 0..16 {
                let x = 16.0 + (i % 4) as f32 * 72.0;
                let y = 16.0 + (i / 4) as f32 * 52.0;
                items.push(SceneItem::BoxShadow {
                    rect: Rect {
                        x,
                        y,
                        width: 60.0,
                        height: 40.0,
                    },
                    radii: [8.0; 4],
                    color: [15, 23, 42, 48],
                    blur: 8.0,
                    spread: 0.0,
                    offset: (0.0, 4.0),
                    clip: None,
                });
                items.push(SceneItem::RoundedRect {
                    rect: Rect {
                        x,
                        y,
                        width: 60.0,
                        height: 40.0,
                    },
                    radii: [8.0; 4],
                    fill: Paint::LinearGradient {
                        start: (x, y),
                        end: (x + 60.0, y + 40.0),
                        stops: vec![(0.0, [255, 100, 80, 255]), (1.0, [40, 100, 240, 255])],
                    },
                    border: Some(Stroke {
                        width: 1.5,
                        color: [20, 24, 32, 255],
                    }),
                    clip: None,
                });
            }
            let frame = RecordedSceneFrame {
                frame_index: 0,
                items,
            };

            let mut single = CpuBackend::new(320, 240);
            single.submit_frame(&frame).unwrap();
            let want = single.readback_rgba(None).unwrap();

            let mut parallel = CpuBackend {
                width: 320,
                height: 240,
                pixmap: Pixmap::new(320, 240),
                scratch: Mutex::new(CpuScratch {
                    ctx: make_render_context(320, 240, 4),
                    resources: Resources::new(),
                    damage_ctx: None,
                    damage_pixmap: None,
                    image_cache: ImageSourceCache::default(),
                    fonts: ByteBudgetLru::new(DEFAULT_FONT_CACHE_BUDGET_BYTES),
                    missing_font_count: 0,
                    deterministic_atlas: false,
                    deterministic_frame_sig: None,
                    active_atlas_map: ByteBudgetLru::new(
                        crate::cache::DEFAULT_ACTIVE_ATLAS_MAP_BUDGET_BYTES,
                    ),
                }),
                frames: 0,
                #[cfg(not(target_arch = "wasm32"))]
                subpixel_order: crate::subpixel::SubpixelOrder::Grayscale,
                texture_counters: forma_kernel::ExternalTextureCounters::new(),
            };
            parallel.submit_frame(&frame).unwrap();
            let got = parallel.readback_rgba(None).unwrap();
            assert_eq!(got, want, "parallel 模式输出必须与单线程逐字节一致");
        }

        #[test]
        fn draw_damaged_keeps_partial_path_for_disjoint_blur_and_layer() {
            use forma_kernel::RoundedClip;

            let bg = SceneItem::Rect {
                rect: Rect {
                    x: 0.0,
                    y: 0.0,
                    width: 320.0,
                    height: 160.0,
                },
                rgba: [240, 240, 245, 255],
                clip: None,
            };
            let left_box = SceneItem::Rect {
                rect: Rect {
                    x: 10.0,
                    y: 10.0,
                    width: 40.0,
                    height: 40.0,
                },
                rgba: [30, 120, 220, 255],
                clip: None,
            };
            let right_blur = SceneItem::BackdropBlur {
                rect: Rect {
                    x: 200.0,
                    y: 20.0,
                    width: 100.0,
                    height: 100.0,
                },
                radii: [8.0; 4],
                sigma: 4.0,
                tint: [255, 255, 255, 120],
                clip: None,
            };
            let right_layer = SceneItem::PushLayer {
                clip: Some(RoundedClip {
                    rect: Rect {
                        x: 210.0,
                        y: 30.0,
                        width: 80.0,
                        height: 60.0,
                    },
                    radii: [6.0; 4],
                }),
                opacity: 0.6,
                transform: forma_kernel::Affine2D::IDENTITY,
            };
            let layer_rect = SceneItem::Rect {
                rect: Rect {
                    x: 220.0,
                    y: 40.0,
                    width: 40.0,
                    height: 30.0,
                },
                rgba: [220, 40, 80, 255],
                clip: None,
            };
            let frame_v1 = RecordedSceneFrame {
                frame_index: 1,
                items: vec![
                    bg.clone(),
                    left_box,
                    right_blur.clone(),
                    right_layer.clone(),
                    layer_rect.clone(),
                    SceneItem::PopLayer,
                ],
            };
            let frame_v2 = RecordedSceneFrame {
                frame_index: 2,
                items: vec![
                    bg,
                    SceneItem::Rect {
                        rect: Rect {
                            x: 10.0,
                            y: 10.0,
                            width: 40.0,
                            height: 40.0,
                        },
                        rgba: [220, 90, 20, 255],
                        clip: None,
                    },
                    right_blur,
                    right_layer,
                    layer_rect,
                    SceneItem::PopLayer,
                ],
            };

            // Disjoint damage on left side: takes fast partial path (draw_calls == 2) & matches full.
            let mut full = CpuBackend::new(320, 160);
            full.submit_frame(&frame_v2).unwrap();
            let want = full.readback_rgba(None).unwrap();

            let mut partial = CpuBackend::new(320, 160);
            partial.submit_frame(&frame_v1).unwrap();
            let stats = partial
                .submit_frame_damaged(
                    &frame_v2,
                    &[Rect {
                        x: 0.0,
                        y: 0.0,
                        width: 80.0,
                        height: 80.0,
                    }],
                )
                .unwrap();
            assert_eq!(stats.draw_calls, 2, "only bg + left_box touch left damage");
            assert_eq!(partial.readback_rgba(None).unwrap(), want);

            // Overlapping damage touching blur: falls back to full & still matches byte-exact.
            let mut overlap = CpuBackend::new(320, 160);
            overlap.submit_frame(&frame_v1).unwrap();
            let stats_ov = overlap
                .submit_frame_damaged(
                    &frame_v2,
                    &[Rect {
                        x: 180.0,
                        y: 0.0,
                        width: 120.0,
                        height: 120.0,
                    }],
                )
                .unwrap();
            assert!(stats_ov.draw_calls >= 4);
            assert_eq!(overlap.readback_rgba(None).unwrap(), want);
        }

        #[test]
        fn damage_touches_blur_includes_read_halo_outside_clip_and_matches_box_radius() {
            let blur_clipped = SceneItem::BackdropBlur {
                rect: Rect {
                    x: 40.0,
                    y: 40.0,
                    width: 60.0,
                    height: 60.0,
                },
                radii: [0.0; 4],
                sigma: 4.0,
                tint: [255, 255, 255, 0],
                clip: Some(Rect {
                    x: 50.0,
                    y: 50.0,
                    width: 40.0,
                    height: 40.0,
                }),
            };
            // Damage sits strictly outside clip [50..90] but inside the 3*ceil(4)=12px read-halo [38..102].
            assert!(
                damage_touches_layer_or_blur(
                    std::slice::from_ref(&blur_clipped),
                    &[(40, 55, 48, 65)],
                ),
                "blur read-halo outside clip must trigger full repaint"
            );

            // Fractional sigma=0.2 rounds up to radius=1 (pad=3px), not 3*0.2=0.6px.
            let blur_frac = SceneItem::BackdropBlur {
                rect: Rect {
                    x: 50.0,
                    y: 50.0,
                    width: 20.0,
                    height: 20.0,
                },
                radii: [0.0; 4],
                sigma: 0.2,
                tint: [255, 255, 255, 0],
                clip: None,
            };
            assert!(
                damage_touches_layer_or_blur(&[blur_frac], &[(47, 55, 49, 60)]),
                "sigma=0.2 must use pad=3px matching apply_backdrop_blur"
            );

            // Large sigma=100 clamps radius to 24 (pad=72px), so damage 80px away stays disjoint.
            let blur_clamped = SceneItem::BackdropBlur {
                rect: Rect {
                    x: 100.0,
                    y: 50.0,
                    width: 20.0,
                    height: 20.0,
                },
                radii: [0.0; 4],
                sigma: 100.0,
                tint: [255, 255, 255, 0],
                clip: None,
            };
            assert!(
                !damage_touches_layer_or_blur(&[blur_clamped], &[(10, 55, 20, 65)]),
                "sigma=100 must clamp pad to 72px matching apply_backdrop_blur"
            );

            // End-to-end damaged repaint when a pixel in the halo outside clip changes must match full.
            let base = |bar_color: [u8; 4]| RecordedSceneFrame {
                frame_index: 1,
                items: vec![
                    SceneItem::Rect {
                        rect: Rect {
                            x: 0.0,
                            y: 0.0,
                            width: 140.0,
                            height: 140.0,
                        },
                        rgba: [20, 20, 20, 255],
                        clip: None,
                    },
                    SceneItem::Rect {
                        rect: Rect {
                            x: 42.0,
                            y: 50.0,
                            width: 6.0,
                            height: 40.0,
                        },
                        rgba: bar_color,
                        clip: None,
                    },
                    blur_clipped.clone(),
                ],
            };
            let v1 = base([0, 0, 0, 255]);
            let v2 = base([255, 255, 255, 255]);
            let mut full = CpuBackend::new(140, 140);
            full.submit_frame(&v2).unwrap();
            let mut damaged = CpuBackend::new(140, 140);
            damaged.submit_frame(&v1).unwrap();
            damaged
                .submit_frame_damaged(
                    &v2,
                    &[Rect {
                        x: 42.0,
                        y: 50.0,
                        width: 6.0,
                        height: 40.0,
                    }],
                )
                .unwrap();
            assert_eq!(
                damaged.readback_rgba(None).unwrap(),
                full.readback_rgba(None).unwrap()
            );
        }

        pub(crate) fn build_test_colr_font() -> Vec<u8> {
            let push_u16 = |out: &mut Vec<u8>, v: u16| out.extend_from_slice(&v.to_be_bytes());
            let push_i16 = |out: &mut Vec<u8>, v: i16| out.extend_from_slice(&v.to_be_bytes());
            let push_u32 = |out: &mut Vec<u8>, v: u32| out.extend_from_slice(&v.to_be_bytes());
            let rect_glyf = |x0: i16, y0: i16, x1: i16, y1: i16| -> Vec<u8> {
                let mut g = Vec::new();
                push_i16(&mut g, 1);
                push_i16(&mut g, x0);
                push_i16(&mut g, y0);
                push_i16(&mut g, x1);
                push_i16(&mut g, y1);
                push_u16(&mut g, 3);
                push_u16(&mut g, 0);
                g.extend_from_slice(&[1, 1, 1, 1]);
                push_i16(&mut g, x0);
                push_i16(&mut g, x1 - x0);
                push_i16(&mut g, 0);
                push_i16(&mut g, x0 - x1);
                push_i16(&mut g, y0);
                push_i16(&mut g, 0);
                push_i16(&mut g, y1 - y0);
                push_i16(&mut g, y0 - y1);
                while g.len() % 4 != 0 {
                    g.push(0);
                }
                g
            };
            let g2 = rect_glyf(0, 0, 500, 800);
            let g3 = rect_glyf(500, 0, 1000, 800);
            let mut glyf = Vec::new();
            glyf.extend_from_slice(&g2);
            let o3 = glyf.len() as u32;
            glyf.extend_from_slice(&g3);
            let o4 = glyf.len() as u32;
            let mut loca = Vec::new();
            for off in [0u32, 0, 0, o3, o4] {
                push_u32(&mut loca, off);
            }
            let mut head = vec![0u8; 54];
            head[0..4].copy_from_slice(&0x0001_0000u32.to_be_bytes());
            head[12..16].copy_from_slice(&0x5F0F_3CF5u32.to_be_bytes());
            head[18..20].copy_from_slice(&1000u16.to_be_bytes());
            head[40..42].copy_from_slice(&1000i16.to_be_bytes());
            head[42..44].copy_from_slice(&800i16.to_be_bytes());
            head[50..52].copy_from_slice(&1i16.to_be_bytes());
            let mut hhea = vec![0u8; 36];
            hhea[0..4].copy_from_slice(&0x0001_0000u32.to_be_bytes());
            hhea[4..6].copy_from_slice(&800i16.to_be_bytes());
            hhea[6..8].copy_from_slice(&(-200i16).to_be_bytes());
            hhea[34..36].copy_from_slice(&4u16.to_be_bytes());
            let mut maxp = Vec::new();
            push_u32(&mut maxp, 0x0001_0000);
            push_u16(&mut maxp, 4);
            maxp.resize(32, 0);
            let mut hmtx = Vec::new();
            for lsb in [0i16, 0, 0, 500] {
                push_u16(&mut hmtx, 1000);
                push_i16(&mut hmtx, lsb);
            }
            let mut cpal = Vec::new();
            push_u16(&mut cpal, 0);
            push_u16(&mut cpal, 2);
            push_u16(&mut cpal, 1);
            push_u16(&mut cpal, 2);
            push_u32(&mut cpal, 14);
            push_u16(&mut cpal, 0);
            cpal.extend_from_slice(&[0, 0, 255, 255]); // red (BGRA)
            cpal.extend_from_slice(&[255, 0, 0, 255]); // blue (BGRA)
            let mut colr = Vec::new();
            push_u16(&mut colr, 0);
            push_u16(&mut colr, 1);
            push_u32(&mut colr, 14);
            push_u32(&mut colr, 20);
            push_u16(&mut colr, 2);
            push_u16(&mut colr, 1);
            push_u16(&mut colr, 0);
            push_u16(&mut colr, 2);
            push_u16(&mut colr, 2);
            push_u16(&mut colr, 0);
            push_u16(&mut colr, 3);
            push_u16(&mut colr, 1);
            let tables: [(&[u8; 4], &[u8]); 8] = [
                (b"COLR", &colr),
                (b"CPAL", &cpal),
                (b"glyf", &glyf),
                (b"head", &head),
                (b"hhea", &hhea),
                (b"hmtx", &hmtx),
                (b"loca", &loca),
                (b"maxp", &maxp),
            ];
            let mut font = Vec::new();
            push_u32(&mut font, 0x0001_0000);
            push_u16(&mut font, tables.len() as u16);
            push_u16(&mut font, 128);
            push_u16(&mut font, 3);
            push_u16(&mut font, 0);
            let mut offset = 12 + tables.len() * 16;
            for (tag, data) in tables {
                font.extend_from_slice(tag);
                push_u32(&mut font, 0);
                push_u32(&mut font, offset as u32);
                push_u32(&mut font, data.len() as u32);
                offset += (data.len() + 3) & !3;
            }
            for (_, data) in tables {
                font.extend_from_slice(data);
                while font.len() % 4 != 0 {
                    font.push(0);
                }
            }
            font
        }

        #[test]
        fn cpu_backend_renders_glyph_run_and_skips_unknown_font() {
            let mut backend = CpuBackend::new(64, 64);
            let font_bytes: Arc<[u8]> = Arc::from(build_test_colr_font());
            backend.register_font_bytes(7, font_bytes).unwrap();
            assert!(
                backend
                    .register_font_bytes(8, Arc::from(b"garbage".as_slice()))
                    .is_err()
            );

            let valid_run = SceneItem::GlyphRun {
                run: forma_kernel::GlyphRunData {
                    font_id: 7,
                    font_index: 0,
                    font_size: 40.0,
                    rgba: [255, 255, 255, 255],
                    is_color: true,
                    variations: Vec::new(),
                    glyphs: vec![forma_kernel::PositionedGlyph {
                        glyph_id: 1,
                        x: 8.0,
                        y: 48.0,
                    }],
                },
                bounds: Rect {
                    x: 8.0,
                    y: 8.0,
                    width: 48.0,
                    height: 48.0,
                },
                clip: None,
            };
            let missing_run = SceneItem::GlyphRun {
                run: forma_kernel::GlyphRunData {
                    font_id: 999_999,
                    font_index: 0,
                    font_size: 20.0,
                    rgba: [0, 255, 0, 255],
                    is_color: false,
                    variations: Vec::new(),
                    glyphs: vec![forma_kernel::PositionedGlyph {
                        glyph_id: 1,
                        x: 4.0,
                        y: 24.0,
                    }],
                },
                bounds: Rect {
                    x: 4.0,
                    y: 4.0,
                    width: 24.0,
                    height: 24.0,
                },
                clip: None,
            };
            let frame = RecordedSceneFrame {
                frame_index: 0,
                items: vec![
                    SceneItem::Rect {
                        rect: Rect {
                            x: 0.0,
                            y: 0.0,
                            width: 64.0,
                            height: 64.0,
                        },
                        rgba: [20, 20, 20, 255],
                        clip: None,
                    },
                    valid_run,
                    missing_run,
                ],
            };
            let stats = backend.submit_frame(&frame).unwrap();
            assert_eq!(stats.draw_calls, 2);
            assert_eq!(backend.missing_font_count(), 1);
            let buf = backend.readback_rgba(None).unwrap();
            let mut saw_red = false;
            let mut saw_blue = false;
            for px in buf.rgba.as_chunks::<4>().0 {
                if px[0] > 180 && px[2] < 80 {
                    saw_red = true;
                }
                if px[2] > 180 && px[0] < 80 {
                    saw_blue = true;
                }
            }
            assert!(
                saw_red && saw_blue,
                "COLR glyph must render both red-dominant and blue-dominant pixels (saw_red={saw_red}, saw_blue={saw_blue})"
            );
        }

        #[test]
        fn register_font_bytes_preserves_stable_blob_id_for_atlas_cache() {
            let mut backend = CpuBackend::new(64, 64);
            let font_a: Arc<[u8]> = Arc::from(build_test_colr_font());
            let font_b: Arc<[u8]> = Arc::from(build_test_colr_font());

            backend.register_font_bytes(7, Arc::clone(&font_a)).unwrap();
            let first_id = backend
                .scratch
                .get_mut()
                .unwrap()
                .fonts
                .get(&7)
                .unwrap()
                .blob
                .id();

            // Re-registering the same Arc must reuse the existing Blob so glifo's atlas cache hits.
            backend.register_font_bytes(7, Arc::clone(&font_a)).unwrap();
            let same_arc_id = backend
                .scratch
                .get_mut()
                .unwrap()
                .fonts
                .get(&7)
                .unwrap()
                .blob
                .id();
            assert_eq!(first_id, same_arc_id);

            // Replacing a font_id with a distinct allocation must mint a new Blob id so stale glyphs are not served.
            backend.register_font_bytes(7, font_b).unwrap();
            let replaced_id = backend
                .scratch
                .get_mut()
                .unwrap()
                .fonts
                .get(&7)
                .unwrap()
                .blob
                .id();
            assert_ne!(first_id, replaced_id);
        }

        #[test]
        fn blur_and_font_caches_stay_bounded_over_1000_frames() {
            use crate::cache::{
                ByteBudgetLru, DEFAULT_BLUR_POOL_BUDGET_BYTES, rgba8_texture_bytes,
            };

            let mut blur_pool: ByteBudgetLru<(u32, u32, u32), ()> =
                ByteBudgetLru::new(DEFAULT_BLUR_POOL_BUDGET_BYTES);
            let font_budget = 128 * 1024;
            let mut backend = CpuBackend::with_font_budget(64, 64, font_budget);

            let base_font = build_test_colr_font();
            let mut padded_16k = base_font.clone();
            padded_16k.resize(16 * 1024, 0);
            let font_16k: Arc<[u8]> = Arc::from(padded_16k);
            let mut padded_160k = base_font;
            padded_160k.resize(160 * 1024, 0);
            let font_160k: Arc<[u8]> = Arc::from(padded_160k);

            let mip_sizes = [(1920u32, 1080u32), (2560u32, 1440u32), (3840u32, 2160u32)];
            let mut blur_samples = Vec::with_capacity(1000);
            let mut font_samples = Vec::with_capacity(1000);

            for frame in 0u32..1000 {
                // Keep one hot mip key touched every frame to verify LRU retention (no full-pool wipe).
                let hot_key = (640u32, 360u32, 0u32);
                if blur_pool.get(&hot_key).is_none() {
                    let _ = blur_pool.insert_with_bytes(
                        hot_key,
                        (),
                        rgba8_texture_bytes(hot_key.0, hot_key.1),
                    );
                }

                let (w, h) = mip_sizes[(frame as usize) % mip_sizes.len()];
                let level = frame % 3;
                let key = (w + (frame / 3) % 64, h, level);
                assert!(blur_pool.insert_with_bytes(key, (), rgba8_texture_bytes(key.0, key.1)));

                if frame % 125 == 0 {
                    // Oversized 8K texture (> 64 MiB) must be rejected cleanly without clearing pool.
                    assert!(!blur_pool.insert_with_bytes(
                        (7680, 4320, 0),
                        (),
                        rgba8_texture_bytes(7680, 4320),
                    ));
                }

                let font_id = u64::from(frame) + 1;
                backend
                    .register_font_bytes(font_id, Arc::clone(&font_16k))
                    .unwrap();
                if frame % 100 == 0 {
                    // Oversized 160 KiB font (> 128 KiB) must skip caching cleanly.
                    backend
                        .register_font_bytes(10_000 + u64::from(frame), Arc::clone(&font_160k))
                        .unwrap();
                }

                let blur_used = blur_pool.bytes_used();
                let font_used = backend.scratch.get_mut().unwrap().fonts.bytes_used();
                assert!(blur_used <= DEFAULT_BLUR_POOL_BUDGET_BYTES);
                assert!(font_used <= font_budget);
                blur_samples.push(blur_used);
                font_samples.push(font_used);
            }

            let blur_mid_peak = blur_samples[250..500].iter().copied().max().unwrap_or(0);
            let blur_tail_peak = blur_samples[500..1000].iter().copied().max().unwrap_or(0);
            assert!(blur_mid_peak >= DEFAULT_BLUR_POOL_BUDGET_BYTES / 2);
            assert!(
                (blur_tail_peak as u64) * 100 <= (blur_mid_peak as u64) * 101,
                "blur tail growth > 1%: mid_peak={blur_mid_peak} tail_peak={blur_tail_peak}"
            );
            assert!(
                blur_pool.peek(&(640, 360, 0)).is_some(),
                "hot mip must remain cached across LRU evictions (no full-pool wipe)"
            );

            let font_mid_peak = font_samples[250..500].iter().copied().max().unwrap_or(0);
            let font_tail_peak = font_samples[500..1000].iter().copied().max().unwrap_or(0);
            assert!(font_mid_peak >= font_budget / 2);
            assert!(
                (font_tail_peak as u64) * 100 <= (font_mid_peak as u64) * 101,
                "font tail growth > 1%: mid_peak={font_mid_peak} tail_peak={font_tail_peak}"
            );
            assert!(
                backend.scratch.get_mut().unwrap().fonts.len() > 1,
                "font cache must retain active entries instead of wiping pool"
            );
        }

        #[cfg(feature = "png")]
        #[test]
        fn decode_png_rejects_bombs_interlaced_indexed_and_non_8bit() {
            // Valid RGBA8 round-trip.
            let src = PixelBuffer {
                width: 2,
                height: 2,
                rgba: vec![255, 0, 0, 255, 0, 255, 0, 128, 0, 0, 255, 64, 10, 20, 30, 0],
            };
            let encoded = encode_png(&src).unwrap();
            let decoded = decode_png(&encoded, 4096, 64, 1024).unwrap();
            assert_eq!(decoded, src);

            // Valid RGB8 expands alpha to 255.
            let mut rgb_bytes = Vec::new();
            {
                let mut enc = png::Encoder::new(&mut rgb_bytes, 1, 1);
                enc.set_color(png::ColorType::Rgb);
                enc.set_depth(png::BitDepth::Eight);
                let mut w = enc.write_header().unwrap();
                w.write_image_data(&[12, 34, 56]).unwrap();
            }
            let decoded_rgb = decode_png(&rgb_bytes, 4096, 64, 1024).unwrap();
            assert_eq!(decoded_rgb.rgba, vec![12, 34, 56, 255]);

            // Valid Grayscale8 expands RGB=g, alpha=255.
            let mut gray_bytes = Vec::new();
            {
                let mut enc = png::Encoder::new(&mut gray_bytes, 1, 1);
                enc.set_color(png::ColorType::Grayscale);
                enc.set_depth(png::BitDepth::Eight);
                let mut w = enc.write_header().unwrap();
                w.write_image_data(&[99]).unwrap();
            }
            let decoded_gray = decode_png(&gray_bytes, 4096, 64, 1024).unwrap();
            assert_eq!(decoded_gray.rgba, vec![99, 99, 99, 255]);

            // Reject wire size exceeded.
            assert!(matches!(
                decode_png(&encoded, encoded.len() - 1, 64, 1024),
                Err(FormaError::InvalidOperation { .. })
            ));
            // Reject dim > max_dim (IHDR bomb).
            assert!(matches!(
                decode_png(&encoded, 4096, 1, 1024),
                Err(FormaError::InvalidOperation { .. })
            ));
            // Reject decoded bytes > max_bytes.
            assert!(matches!(
                decode_png(&encoded, 4096, 64, 12),
                Err(FormaError::InvalidOperation { .. })
            ));

            // Reject Indexed color type.
            let mut idx_bytes = Vec::new();
            {
                let mut enc = png::Encoder::new(&mut idx_bytes, 1, 1);
                enc.set_color(png::ColorType::Indexed);
                enc.set_depth(png::BitDepth::Eight);
                enc.set_palette(vec![255, 0, 0]);
                let mut w = enc.write_header().unwrap();
                w.write_image_data(&[0]).unwrap();
            }
            assert!(matches!(
                decode_png(&idx_bytes, 4096, 64, 1024),
                Err(FormaError::InvalidOperation { .. })
            ));

            // Reject GrayscaleAlpha.
            let mut ga_bytes = Vec::new();
            {
                let mut enc = png::Encoder::new(&mut ga_bytes, 1, 1);
                enc.set_color(png::ColorType::GrayscaleAlpha);
                enc.set_depth(png::BitDepth::Eight);
                let mut w = enc.write_header().unwrap();
                w.write_image_data(&[128, 255]).unwrap();
            }
            assert!(matches!(
                decode_png(&ga_bytes, 4096, 64, 1024),
                Err(FormaError::InvalidOperation { .. })
            ));

            // Reject 16-bit depth.
            let mut b16_bytes = Vec::new();
            {
                let mut enc = png::Encoder::new(&mut b16_bytes, 1, 1);
                enc.set_color(png::ColorType::Rgba);
                enc.set_depth(png::BitDepth::Sixteen);
                let mut w = enc.write_header().unwrap();
                w.write_image_data(&[0; 8]).unwrap();
            }
            assert!(matches!(
                decode_png(&b16_bytes, 4096, 64, 1024),
                Err(FormaError::InvalidOperation { .. })
            ));

            // Reject interlaced PNG (Adam7).
            let mut interlace_bytes = Vec::new();
            {
                let mut enc = png::Encoder::new(&mut interlace_bytes, 2, 2);
                enc.set_color(png::ColorType::Rgba);
                enc.set_depth(png::BitDepth::Eight);
                enc.set_source_gamma(png::ScaledFloat::new(1.0 / 2.2));
                let mut w = enc.write_header().unwrap();
                w.write_image_data(&[0; 16]).unwrap();
            }
            // Flip IHDR interlace byte (offset 8 sig + 4 len + 4 type + 12 = 28) and recompute CRC.
            interlace_bytes[28] = 1;
            let ihdr_crc = {
                let mut crc = 0xFFFF_FFFFu32;
                for &b in &interlace_bytes[12..29] {
                    crc ^= u32::from(b);
                    for _ in 0..8 {
                        crc = if (crc & 1) != 0 {
                            (crc >> 1) ^ 0xEDB8_8320
                        } else {
                            crc >> 1
                        };
                    }
                }
                !crc
            };
            interlace_bytes[29..33].copy_from_slice(&ihdr_crc.to_be_bytes());
            assert!(matches!(
                decode_png(&interlace_bytes, 4096, 64, 1024),
                Err(FormaError::InvalidOperation { .. })
            ));

            // Ancillary zTXt chunk is ignored safely (never decompressed) within max_wire_bytes,
            // while still rejected if it pushes the encoded PNG over max_wire_bytes.
            let mut ztxt_bytes = Vec::new();
            {
                let mut enc = png::Encoder::new(&mut ztxt_bytes, 1, 1);
                enc.set_color(png::ColorType::Rgba);
                enc.set_depth(png::BitDepth::Eight);
                enc.add_ztxt_chunk("bomb".to_owned(), "A".repeat(4096))
                    .unwrap();
                let mut w = enc.write_header().unwrap();
                w.write_image_data(&[1, 2, 3, 255]).unwrap();
            }
            let ztxt_decoded = decode_png(&ztxt_bytes, 16 * 1024, 64, 256).unwrap();
            assert_eq!(ztxt_decoded.rgba, vec![1, 2, 3, 255]);
            assert!(matches!(
                decode_png(&ztxt_bytes, ztxt_bytes.len() - 1, 64, 256),
                Err(FormaError::InvalidOperation { .. })
            ));
        }

        fn compute_ssim_rgba(a: &[u8], b: &[u8], width: usize, height: usize) -> f64 {
            assert_eq!(a.len(), width * height * 4);
            assert_eq!(b.len(), width * height * 4);
            let n = (width * height) as f64;
            let luma = |px: &[u8]| {
                0.299 * f64::from(px[0]) + 0.587 * f64::from(px[1]) + 0.114 * f64::from(px[2])
            };
            let mut mean_a = 0.0;
            let mut mean_b = 0.0;
            for i in 0..(width * height) {
                mean_a += luma(&a[i * 4..i * 4 + 4]);
                mean_b += luma(&b[i * 4..i * 4 + 4]);
            }
            mean_a /= n;
            mean_b /= n;
            let (mut var_a, mut var_b, mut cov) = (0.0, 0.0, 0.0);
            for i in 0..(width * height) {
                let da = luma(&a[i * 4..i * 4 + 4]) - mean_a;
                let db = luma(&b[i * 4..i * 4 + 4]) - mean_b;
                var_a += da * da;
                var_b += db * db;
                cov += da * db;
            }
            var_a /= n;
            var_b /= n;
            cov /= n;
            let c1 = (0.01_f64 * 255.0).powi(2);
            let c2 = (0.03_f64 * 255.0).powi(2);
            ((2.0 * mean_a * mean_b + c1) * (2.0 * cov + c2))
                / ((mean_a * mean_a + mean_b * mean_b + c1) * (var_a + var_b + c2))
        }

        #[test]
        fn native_view_rounded_clip_ssim() {
            use forma_kernel::{
                ImageBuffer, ImageFit, NativeViewId, NativeViewSlot, RecordedSceneFrame,
                RenderBackend,
            };

            let (w, h) = (128u16, 128u16);
            let (wu, hu) = (usize::from(w), usize::from(h));
            let mut bg_rgba = vec![0u8; wu * hu * 4];
            let mut native_rgba = vec![0u8; wu * hu * 4];
            for y in 0..hu {
                for x in 0..wu {
                    let i = (y * wu + x) * 4;
                    let checker = ((x / 8 + y / 8) % 2 == 0) as u8;
                    bg_rgba[i] = 28 + checker * 24;
                    bg_rgba[i + 1] = 36 + checker * 20;
                    bg_rgba[i + 2] = 64 + checker * 32;
                    bg_rgba[i + 3] = 255;

                    let stripe = ((x / 6) % 2 == 0) as u8;
                    native_rgba[i] = 220 - stripe * 140;
                    native_rgba[i + 1] = 60 + stripe * 150;
                    native_rgba[i + 2] = 40 + (y as u8 / 2);
                    native_rgba[i + 3] = 255;
                }
            }
            let bg_img = ImageBuffer::new(u32::from(w), u32::from(h), bg_rgba.clone());
            let slot_rect = Rect {
                x: 20.0,
                y: 20.0,
                width: 88.0,
                height: 88.0,
            };
            // Extract exact 1:1 pixel sub-region corresponding to slot_rect so reference Image
            // matches composite_native_view_preview without ImageFit::Fill rescaling.
            let (sx0, sy0, sw, sh) = (20usize, 20usize, 88usize, 88usize);
            let mut crop_rgba = Vec::with_capacity(sw * sh * 4);
            for row in sy0..(sy0 + sh) {
                let start = (row * wu + sx0) * 4;
                crop_rgba.extend_from_slice(&native_rgba[start..start + sw * 4]);
            }
            let nv_img = ImageBuffer::new(sw as u32, sh as u32, crop_rgba);
            let occ_rect = Rect {
                x: 52.0,
                y: 52.0,
                width: 28.0,
                height: 20.0,
            };
            let occ_color = [18u8, 200, 120, 255];

            for clip_rect in [
                Some(Rect {
                    x: 20.0,
                    y: 20.0,
                    width: 88.0,
                    height: 88.0,
                }),
                // Half-scrolled-off top edge: flat top clip, rounded bottom corners kept.
                Some(Rect {
                    x: 20.0,
                    y: 64.0,
                    width: 88.0,
                    height: 60.0,
                }),
            ] {
                let mut ref_backend = CpuBackend::new(w, h);
                ref_backend
                    .submit_frame(&RecordedSceneFrame {
                        frame_index: 1,
                        items: vec![
                            SceneItem::Image {
                                rect: Rect {
                                    x: 0.0,
                                    y: 0.0,
                                    width: f32::from(w),
                                    height: f32::from(h),
                                },
                                image: bg_img.clone(),
                                fit: ImageFit::Fill,
                                radii: [0.0; 4],
                                clip: None,
                            },
                            SceneItem::Image {
                                rect: slot_rect,
                                image: nv_img.clone(),
                                fit: ImageFit::Fill,
                                radii: [12.0; 4],
                                clip: clip_rect,
                            },
                            SceneItem::Rect {
                                rect: occ_rect,
                                rgba: occ_color,
                                clip: None,
                            },
                        ],
                    })
                    .unwrap();
                let ref_px = ref_backend.readback_rgba(None).unwrap();

                let mut base_backend = CpuBackend::new(w, h);
                base_backend
                    .submit_frame(&RecordedSceneFrame {
                        frame_index: 1,
                        items: vec![
                            SceneItem::Image {
                                rect: Rect {
                                    x: 0.0,
                                    y: 0.0,
                                    width: f32::from(w),
                                    height: f32::from(h),
                                },
                                image: bg_img.clone(),
                                fit: ImageFit::Fill,
                                radii: [0.0; 4],
                                clip: None,
                            },
                            SceneItem::Rect {
                                rect: occ_rect,
                                rgba: occ_color,
                                clip: None,
                            },
                        ],
                    })
                    .unwrap();
                let mut dst = base_backend.readback_rgba(None).unwrap().rgba;
                let slot = NativeViewSlot {
                    view_id: NativeViewId {
                        index: 1,
                        generation: 1,
                    },
                    rect: slot_rect,
                    clip_radius: 12.0,
                    clip_rect,
                    z_order: 0,
                    occluding_rects: vec![occ_rect],
                };
                crate::common::composite_native_view_preview(
                    &mut dst,
                    u32::from(w),
                    u32::from(h),
                    &slot,
                    &native_rgba,
                )
                .unwrap();
                let ssim = compute_ssim_rgba(&ref_px.rgba, &dst, wu, hu);
                assert!(
                    ssim >= 0.99,
                    "expected native view rounded clip SSIM >= 0.99, got {ssim:.5} for clip={clip_rect:?}"
                );
            }
        }

        #[test]
        fn video_texture_zero_cpu_readback_cpu_probe() {
            use forma_kernel::RenderBackend;
            let mut cpu = CpuBackend::new(16, 16);
            assert_eq!(cpu.external_texture_probe().read_pixels_calls, 0);
            let _ = cpu.readback_rgba(None).unwrap();
            let probe = cpu.external_texture_probe();
            assert_eq!(probe.read_pixels_calls, 1);
            assert_eq!(probe.cpu_memcpy_bytes, 16 * 16 * 4);
        }

        #[test]
        fn non_atlas_glyph_run_renders_crisp_text_with_bounded_parity() {
            use forma_kernel::{GlyphRunData, PositionedGlyph, RenderBackend};
            const NOTO_SANS_TTF: &[u8] =
                include_bytes!("../../forma-text/assets/NotoSans-Regular.ttf");

            let font: Arc<[u8]> = Arc::from(NOTO_SANS_TTF);
            let (w, h) = (160u16, 64u16);
            let frame = RecordedSceneFrame {
                frame_index: 0,
                items: vec![
                    SceneItem::Rect {
                        rect: Rect {
                            x: 0.0,
                            y: 0.0,
                            width: f32::from(w),
                            height: f32::from(h),
                        },
                        rgba: [255, 255, 255, 255],
                        clip: None,
                    },
                    SceneItem::GlyphRun {
                        run: GlyphRunData {
                            font_id: 1,
                            font_index: 0,
                            font_size: 16.0,
                            rgba: [15, 23, 42, 255],
                            glyphs: vec![
                                PositionedGlyph {
                                    glyph_id: 41, // 'F'
                                    x: 10.0,
                                    y: 36.0,
                                },
                                PositionedGlyph {
                                    glyph_id: 82, // 'o'
                                    x: 19.3,
                                    y: 36.0,
                                },
                                PositionedGlyph {
                                    glyph_id: 85, // 'r'
                                    x: 28.6,
                                    y: 36.0,
                                },
                                PositionedGlyph {
                                    glyph_id: 80, // 'm'
                                    x: 34.2,
                                    y: 36.0,
                                },
                                PositionedGlyph {
                                    glyph_id: 68, // 'a'
                                    x: 49.7,
                                    y: 36.0,
                                },
                            ],
                            variations: Vec::new(),
                            is_color: false,
                        },
                        bounds: Rect {
                            x: 8.0,
                            y: 16.0,
                            width: 64.0,
                            height: 28.0,
                        },
                        clip: None,
                    },
                ],
            };

            let mut direct = CpuBackend::new(w, h);
            assert!(!direct.deterministic_atlas());
            direct.register_font_bytes(1, Arc::clone(&font)).unwrap();
            direct.submit_frame(&frame).unwrap();
            let direct_px = direct.readback_rgba(None).unwrap();

            let ink_pixels = direct_px
                .rgba
                .as_chunks::<4>()
                .0
                .iter()
                .filter(|px| px[0] < 200 || px[1] < 200 || px[2] < 200)
                .count();
            assert!(
                ink_pixels >= 20,
                "expected crisp non-blank glyphs, got {ink_pixels} ink pixels"
            );

            let mut atlas = CpuBackend::new(w, h);
            atlas.set_deterministic_atlas(true);
            atlas.register_font_bytes(1, font).unwrap();
            atlas.submit_frame(&frame).unwrap();
            let atlas_px = atlas.readback_rgba(None).unwrap();

            let ssim = compute_ssim_rgba(
                &atlas_px.rgba,
                &direct_px.rgba,
                usize::from(w),
                usize::from(h),
            );
            let max_diff = atlas_px
                .rgba
                .iter()
                .zip(direct_px.rgba.iter())
                .map(|(a, b)| a.abs_diff(*b))
                .max()
                .unwrap_or(0);
            assert!(
                ssim >= 0.995,
                "atlas_cache(false) vs deterministic_atlas SSIM {ssim:.6} < 0.995 (max_diff={max_diff})"
            );
            assert!(
                max_diff <= 64,
                "atlas_cache(false) vs deterministic_atlas max_diff {max_diff} > 64 (ssim={ssim:.6})"
            );
        }
    }
}

#[cfg(feature = "vello-cpu")]
pub use common::composite_native_view_preview;
#[cfg(feature = "vello-cpu")]
pub use cpu_backend::{CpuBackend, gpu_env_requested, make_backend, make_backend_named};
#[cfg(all(feature = "vello-cpu", feature = "png"))]
pub use cpu_backend::{decode_png, encode_png};
#[cfg(feature = "vello-cpu")]
pub use glyph_atlas::{
    GlyphAtlasKey, GlyphAtlasSnapshot, MAX_CACHED_FONT_SIZE, PackedGlyphSlot, SUBPIXEL_BITMAP,
    SUBPIXEL_COLR,
};
