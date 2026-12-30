//! GPU 渲染后端骨架(ADR-011,`gpu` 特性,默认关闭)。
//!
//! core-engine §6.2 降级阶梯 Level 0/1 的执行体:wgpu surface + vello 场景
//! 渲染。M0 只落「阶梯层级 → 后端类型」的纯映射与就绪探针;设备创建(M1)、
//! 场景接线(M2)、EI-02 采样闭环(M3)按 ADR-011 里程碑推进。
//!
//! 红线对齐:无 `unsafe`(wgpu 安全封装);错误统一 `FormaError`;依赖仅在
//! `gpu` 特性下编译,默认特性零感知。

use std::sync::Arc;

use crate::cache::{
    ByteBudgetLru, DEFAULT_FONT_CACHE_BUDGET_BYTES, DEFAULT_IMAGE_CACHE_BUDGET_BYTES, ImageCacheKey,
};
use crate::dual_kawase::DualKawasePipelines;
use forma_kernel::FormaError;

/// 根据 `gles` 可用性与目标平台(`wasm32`)选择启用的 `wgpu::Backends`（`SPEC-V4-03-R3`）。
///
/// - `wasm32`: 优先纳入 `BROWSER_WEBGPU`；`gles_enabled == true` 时同时纳入 `GL`（WebGL2）。
/// - 原生平台: 保留 `PRIMARY`（Vulkan / Metal / DX12）；`gles_enabled == true` 时同时纳入 `GL`。
#[must_use]
pub const fn selected_backends(gles_enabled: bool, is_wasm: bool) -> wgpu::Backends {
    if is_wasm {
        if gles_enabled {
            wgpu::Backends::BROWSER_WEBGPU.union(wgpu::Backends::GL)
        } else {
            wgpu::Backends::BROWSER_WEBGPU
        }
    } else if gles_enabled {
        wgpu::Backends::PRIMARY.union(wgpu::Backends::GL)
    } else {
        wgpu::Backends::PRIMARY
    }
}

/// GPU 后端就绪探针(M1):按 [`selected_backends`] 枚举适配器
/// (原生 Vulkan/Metal/DX12/GL,`wasm32` WebGPU/WebGL2)，
/// 有可用适配器才报告就绪——CI 无 GPU 环境如实返回 false,
/// 阶梯决策(`ladder::decide`)据此落 Level 2,不 panic、不误报。
#[must_use]
pub fn gpu_available() -> bool {
    let instance = crate::common::create_wgpu_instance();
    let backends = selected_backends(true, cfg!(target_arch = "wasm32"));
    !pollster::block_on(instance.enumerate_adapters(backends)).is_empty()
}

/// 惰性 GPU→CPU 回读缓存(`submit_frame` 仅置 `dirty`,避免同步 stall)。
struct ReadbackCache {
    dirty: bool,
    latest: Option<forma_kernel::PixelBuffer>,
}

/// 缓存原始字节与稳定 `Blob` 句柄,避免每次绘制 `GlyphRun` 分配新 `Blob::id()` 击穿图集缓存。
#[derive(Debug)]
pub(crate) struct CachedFont {
    bytes: Arc<[u8]>,
    blob: vello::peniko::Blob<u8>,
}

#[cfg(test)]
impl CachedFont {
    pub(crate) fn blob_id(&self) -> u64 {
        self.blob.id()
    }
}

fn resolve_cached_font(
    fonts: &mut ByteBudgetLru<u64, CachedFont>,
    font_id: u64,
    font_index: u32,
) -> Option<vello::peniko::FontData> {
    let cached = fonts.get(&font_id)?;
    if !crate::common::is_valid_font_bytes(&cached.bytes, font_index) {
        return None;
    }
    Some(vello::peniko::FontData::new(
        cached.blob.clone(),
        font_index,
    ))
}

pub(crate) fn insert_cached_font(
    fonts: &mut ByteBudgetLru<u64, CachedFont>,
    font_id: u64,
    bytes: Arc<[u8]>,
) {
    if fonts
        .get(&font_id)
        .is_some_and(|existing| Arc::ptr_eq(&existing.bytes, &bytes))
    {
        return;
    }
    let blob = crate::common::shared_blob(&bytes);
    let len = bytes.len();
    let _ = fonts.insert_with_bytes(font_id, CachedFont { bytes, blob }, len);
}

#[derive(Debug)]
struct CachedImageBlob {
    width: u32,
    height: u32,
    blob: vello::peniko::Blob<u8>,
}

/// Byte-budgeted LRU cache of `peniko::Blob<u8>` handles keyed by `ImageBuffer::content_id`
/// (with full-byte hash fallback when `content_id == 0`) so GPU frames reuse stable `Blob::id()`.
#[derive(Debug)]
pub(crate) struct ImageBlobCache {
    cache: ByteBudgetLru<ImageCacheKey, CachedImageBlob>,
}

impl Default for ImageBlobCache {
    fn default() -> Self {
        Self {
            cache: ByteBudgetLru::new(DEFAULT_IMAGE_CACHE_BUDGET_BYTES),
        }
    }
}

impl ImageBlobCache {
    pub(crate) fn get_or_insert(
        &mut self,
        image: &forma_kernel::ImageBuffer,
    ) -> vello::peniko::Blob<u8> {
        let hash = if image.content_id == 0 {
            crate::common::hash_rgba_bytes(image.width, image.height, &image.rgba)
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
            return entry.blob.clone();
        }
        let blob = crate::common::shared_blob(&image.rgba);
        let _ = self.cache.insert_with_bytes(
            key,
            CachedImageBlob {
                width: image.width,
                height: image.height,
                blob: blob.clone(),
            },
            image.rgba.len(),
        );
        blob
    }

    /// Work around `vello` 0.9 freeing its persistent 1024x1024 image atlas whenever a
    /// `render_to_texture` pass has empty `resources.patches`, leaving resident cache entries
    /// marked clean (`dirty = false`) so later frames sample an uninitialized recreated atlas.
    pub(crate) fn mark_all_dirty_if_patchless(
        &self,
        scene: &vello::Scene,
        renderer: &mut vello::Renderer,
    ) {
        if !scene.encoding().resources.patches.is_empty() {
            return;
        }
        use vello::peniko::{ImageAlphaType, ImageData, ImageFormat};
        self.cache.for_each_value(|entry| {
            let img = ImageData {
                data: entry.blob.clone(),
                format: ImageFormat::Rgba8,
                alpha_type: ImageAlphaType::Alpha,
                width: entry.width,
                height: entry.height,
            };
            renderer.mark_override_image_dirty(&img);
        });
    }
}

/// Level 0/1 执行体(ADR-011 M3):`RenderBackend` 的 GPU 适配器。
///
/// 复用持久离屏纹理与 staging buffer(SPEC-03-R1.4),仅在尺寸变化时重建。
pub struct GpuBackend {
    device: wgpu::Device,
    queue: wgpu::Queue,
    renderer: std::sync::Mutex<vello::Renderer>,
    scene: vello::Scene,
    width: u16,
    height: u16,
    offscreen: Option<wgpu::Texture>,
    staging: Option<wgpu::Buffer>,
    readback: std::sync::Mutex<ReadbackCache>,
    last_draw_calls: u32,
    fonts: ByteBudgetLru<u64, CachedFont>,
    image_cache: ImageBlobCache,
    missing_font_count: u64,
    blur: DualKawasePipelines,
    texture_counters: forma_kernel::ExternalTextureCounters,
}

/// 场景项闭集 → vello 场景(§5.2 + SPEC-03-R1 / SPEC-V3-01-R2 Paint IR)。
#[cfg_attr(not(test), allow(dead_code))]
pub(crate) fn encode_items(scene: &mut vello::Scene, items: &[forma_kernel::SceneItem]) -> u32 {
    let mut empty = ByteBudgetLru::new(0);
    let mut image_cache = ImageBlobCache::default();
    let mut missing = 0u64;
    encode_items_with_bounds(
        scene,
        items,
        (16_384.0, 16_384.0),
        &mut empty,
        &mut image_cache,
        &mut missing,
    )
}

/// 携带字体表、图像 Blob 缓存与缺失计数器的场景编码（`gpu_window` / `gpu` 共用）。
pub(crate) fn encode_items_with_fonts(
    scene: &mut vello::Scene,
    items: &[forma_kernel::SceneItem],
    viewport: (f64, f64),
    fonts: &mut ByteBudgetLru<u64, CachedFont>,
    image_cache: &mut ImageBlobCache,
    missing_font_count: &mut u64,
) -> u32 {
    encode_items_with_bounds(
        scene,
        items,
        viewport,
        fonts,
        image_cache,
        missing_font_count,
    )
}

/// 携带视口尺寸的场景编码(无裁剪 `PushLayer` 使用准确视口矩形作为合成边界)。
pub(crate) fn encode_items_with_bounds(
    scene: &mut vello::Scene,
    items: &[forma_kernel::SceneItem],
    viewport: (f64, f64),
    fonts: &mut ByteBudgetLru<u64, CachedFont>,
    image_cache: &mut ImageBlobCache,
    missing_font_count: &mut u64,
) -> u32 {
    use forma_kernel::{ImageFit, Paint, SceneItem};
    use vello::peniko::kurbo::{Affine, Rect as KRect, Stroke as KurboStroke};
    use vello::peniko::{Brush, Fill, ImageAlphaType, ImageBrush, ImageData, ImageFormat};

    let viewport_rect = KRect::new(0.0, 0.0, viewport.0.max(1.0), viewport.1.max(1.0));
    let mut layer_depth = 0usize;
    let mut draw_calls = 0u32;

    for item in items {
        match item {
            SceneItem::Rect { rect, rgba, clip } => {
                if !crate::common::is_valid_rect(*rect) || rgba[3] == 0 {
                    continue;
                }
                if let Some(c) = clip {
                    scene.push_clip_layer(
                        Fill::NonZero,
                        Affine::IDENTITY,
                        &crate::common::to_kurbo_rect(*c),
                    );
                }
                scene.fill(
                    Fill::NonZero,
                    Affine::IDENTITY,
                    crate::common::to_color(*rgba),
                    None,
                    &crate::common::to_kurbo_rect(*rect),
                );
                if clip.is_some() {
                    scene.pop_layer();
                }
                draw_calls = draw_calls.saturating_add(1);
            }
            SceneItem::Path { path, rgba, clip } => {
                if rgba[3] == 0 || path.is_empty() {
                    continue;
                }
                let bez = crate::common::bez_path_from_commands(path);
                if bez.is_empty() {
                    continue;
                }
                if let Some(c) = clip {
                    scene.push_clip_layer(
                        Fill::NonZero,
                        Affine::IDENTITY,
                        &crate::common::to_kurbo_rect(*c),
                    );
                }
                scene.fill(
                    Fill::NonZero,
                    Affine::IDENTITY,
                    crate::common::to_color(*rgba),
                    None,
                    &bez,
                );
                if clip.is_some() {
                    scene.pop_layer();
                }
                draw_calls = draw_calls.saturating_add(1);
            }
            SceneItem::RoundedRect {
                rect,
                radii,
                fill,
                border,
                clip,
            } => {
                if !crate::common::is_valid_rect(*rect) {
                    continue;
                }
                let rrect = crate::common::to_rounded_rect(*rect, *radii);
                if let Some(c) = clip {
                    scene.push_clip_layer(
                        Fill::NonZero,
                        Affine::IDENTITY,
                        &crate::common::to_kurbo_rect(*c),
                    );
                }
                let mut drew = false;
                match fill {
                    Paint::Solid(rgba) if rgba[3] > 0 => {
                        scene.fill(
                            Fill::NonZero,
                            Affine::IDENTITY,
                            crate::common::to_color(*rgba),
                            None,
                            &rrect,
                        );
                        drew = true;
                    }
                    Paint::LinearGradient { .. } | Paint::RadialGradient { .. } => {
                        if let Some(gradient) = crate::common::build_peniko_gradient(fill) {
                            let brush: Brush = gradient.into();
                            scene.fill(Fill::NonZero, Affine::IDENTITY, &brush, None, &rrect);
                            drew = true;
                        }
                    }
                    Paint::Solid(_) => {}
                }
                if let Some(stroke) = border
                    && stroke.width.is_finite()
                    && stroke.width > 0.0
                    && stroke.color[3] > 0
                {
                    scene.stroke(
                        &KurboStroke::new(f64::from(stroke.width)),
                        Affine::IDENTITY,
                        crate::common::to_color(stroke.color),
                        None,
                        &rrect,
                    );
                    drew = true;
                }
                if clip.is_some() {
                    scene.pop_layer();
                }
                if drew {
                    draw_calls = draw_calls.saturating_add(1);
                }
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
                    continue;
                }
                let Some((shadow_rect, radius, std_dev)) =
                    crate::common::shadow_geometry(*rect, *radii, *blur, *spread, *offset)
                else {
                    continue;
                };
                if let Some(c) = clip {
                    scene.push_clip_layer(
                        Fill::NonZero,
                        Affine::IDENTITY,
                        &crate::common::to_kurbo_rect(*c),
                    );
                }
                if std_dev <= 0.01 {
                    let rrect = crate::common::to_rounded_rect(shadow_rect, [radius as f32; 4]);
                    scene.fill(
                        Fill::NonZero,
                        Affine::IDENTITY,
                        crate::common::to_color(*color),
                        None,
                        &rrect,
                    );
                } else {
                    scene.draw_blurred_rounded_rect(
                        Affine::IDENTITY,
                        crate::common::to_kurbo_rect(shadow_rect),
                        crate::common::to_color(*color),
                        radius,
                        f64::from(std_dev),
                    );
                }
                if clip.is_some() {
                    scene.pop_layer();
                }
                draw_calls = draw_calls.saturating_add(1);
            }
            SceneItem::BackdropBlur {
                rect,
                radii,
                tint,
                clip,
                ..
            } => {
                // Nested `depth > 0` `PushLayer` fallback: Dual-Kawase samples the resolved
                // backdrop texture and cannot split an active `vello::Scene` layer stack without
                // full offscreen layer flattening, so nested blurs approximate with a tinted rounded rect.
                if !crate::common::is_valid_rect(*rect) {
                    continue;
                }
                let approx_alpha = tint[3].max(96);
                let approx_color =
                    crate::common::to_color([tint[0], tint[1], tint[2], approx_alpha]);
                let rrect = crate::common::to_rounded_rect(*rect, *radii);
                if let Some(c) = clip {
                    scene.push_clip_layer(
                        Fill::NonZero,
                        Affine::IDENTITY,
                        &crate::common::to_kurbo_rect(*c),
                    );
                }
                scene.fill(Fill::NonZero, Affine::IDENTITY, approx_color, None, &rrect);
                if clip.is_some() {
                    scene.pop_layer();
                }
                draw_calls = draw_calls.saturating_add(1);
            }
            SceneItem::Image {
                rect,
                image,
                fit,
                radii,
                clip,
            } => {
                if !crate::common::is_valid_image(image) {
                    continue;
                }
                let Some((_draw_rect, transform)) =
                    crate::common::compute_image_placement(*rect, image.width, image.height, *fit)
                else {
                    continue;
                };
                if let Some(c) = clip {
                    scene.push_clip_layer(
                        Fill::NonZero,
                        Affine::IDENTITY,
                        &crate::common::to_kurbo_rect(*c),
                    );
                }
                let rounded = crate::common::has_nonzero_radius(*radii);
                if rounded {
                    let rrect = crate::common::to_rounded_rect(*rect, *radii);
                    scene.push_clip_layer(Fill::NonZero, Affine::IDENTITY, &rrect);
                } else if *fit == ImageFit::Cover {
                    scene.push_clip_layer(
                        Fill::NonZero,
                        Affine::IDENTITY,
                        &crate::common::to_kurbo_rect(*rect),
                    );
                }
                let img_data = ImageData {
                    data: image_cache.get_or_insert(image),
                    format: ImageFormat::Rgba8,
                    alpha_type: ImageAlphaType::Alpha,
                    width: image.width,
                    height: image.height,
                };
                let brush = ImageBrush::new(img_data);
                scene.draw_image(&brush, transform);
                if rounded || *fit == ImageFit::Cover {
                    scene.pop_layer();
                }
                if clip.is_some() {
                    scene.pop_layer();
                }
                draw_calls = draw_calls.saturating_add(1);
            }
            SceneItem::GlyphRun { run, bounds, clip } => {
                if !crate::common::is_valid_rect(*bounds)
                    || run.glyphs.is_empty()
                    || !run.font_size.is_finite()
                    || run.font_size <= 0.0
                    || (!run.is_color && run.rgba[3] == 0)
                {
                    continue;
                }
                let Some(font) = resolve_cached_font(fonts, run.font_id, run.font_index) else {
                    *missing_font_count = missing_font_count.saturating_add(1);
                    continue;
                };
                let coords = crate::common::to_normalized_coords(&run.variations);
                let glyphs: Vec<vello::Glyph> = run
                    .glyphs
                    .iter()
                    .filter(|g| g.x.is_finite() && g.y.is_finite())
                    .map(|g| vello::Glyph {
                        id: g.glyph_id,
                        x: g.x,
                        y: g.y,
                    })
                    .collect();
                if glyphs.is_empty() {
                    continue;
                }
                if let Some(c) = clip {
                    scene.push_clip_layer(
                        Fill::NonZero,
                        Affine::IDENTITY,
                        &crate::common::to_kurbo_rect(*c),
                    );
                }
                scene
                    .draw_glyphs(&font)
                    .font_size(run.font_size)
                    .normalized_coords(&coords)
                    .brush(crate::common::to_color(run.rgba))
                    .draw(Fill::NonZero, glyphs.into_iter());
                if clip.is_some() {
                    scene.pop_layer();
                }
                draw_calls = draw_calls.saturating_add(1);
            }
            SceneItem::PushLayer {
                clip,
                opacity,
                transform,
            } => {
                let alpha = if opacity.is_finite() {
                    opacity.clamp(0.0, 1.0)
                } else {
                    1.0
                };
                let affine = Affine::new(transform.0);
                if let Some(rc) = clip {
                    let rrect = crate::common::to_rounded_rect(rc.rect, rc.radii);
                    scene.push_layer(
                        Fill::NonZero,
                        vello::peniko::Mix::Normal,
                        alpha,
                        affine,
                        &rrect,
                    );
                } else {
                    scene.push_layer(
                        Fill::NonZero,
                        vello::peniko::Mix::Normal,
                        alpha,
                        affine,
                        &viewport_rect,
                    );
                }
                layer_depth += 1;
            }
            SceneItem::NativeViewSlot(_) => continue,
            SceneItem::PopLayer => {
                if layer_depth > 0 {
                    scene.pop_layer();
                    layer_depth -= 1;
                }
            }
        }
    }
    while layer_depth > 0 {
        scene.pop_layer();
        layer_depth -= 1;
    }
    draw_calls
}

/// 将场景项分段渲染至 `target`；顶层 `BackdropBlur` 走 Dual-Kawase WGSL Pass（离屏与窗口复用）。
///
/// 嵌套在 `PushLayer`（`depth > 0`）内的 `BackdropBlur` 由 [`encode_items_with_bounds`]
/// 以半透明圆角着色背板近似，避免在未展平层栈时破坏 `vello::Scene` 层语义。
#[allow(clippy::too_many_arguments)]
pub(crate) fn render_items_with_blur(
    scene: &mut vello::Scene,
    renderer_mtx: &std::sync::Mutex<vello::Renderer>,
    blur: &mut DualKawasePipelines,
    device: &wgpu::Device,
    queue: &wgpu::Queue,
    target: &wgpu::Texture,
    width: u32,
    height: u32,
    fonts: &mut ByteBudgetLru<u64, CachedFont>,
    image_cache: &mut ImageBlobCache,
    missing_font_count: &mut u64,
    items: &[forma_kernel::SceneItem],
    extension: &str,
) -> Result<u32, FormaError> {
    use forma_kernel::SceneItem;
    use vello::peniko::Color;
    use vello::{AaConfig, RenderParams};

    let mut draw_calls = 0u32;
    let mut rendered_any = false;
    let mut depth = 0usize;
    let mut seg_start = 0usize;
    let mut blur_slot = 0usize;
    let mut comp_slot = 0usize;
    let viewport = (f64::from(width), f64::from(height));

    let mut flush_segment = |scene: &mut vello::Scene,
                             blur: &mut DualKawasePipelines,
                             image_cache: &mut ImageBlobCache,
                             missing: &mut u64,
                             seg_items: &[SceneItem],
                             rendered_any: &mut bool,
                             blur_slot: &mut usize|
     -> Result<u32, FormaError> {
        scene.reset();
        let dc = encode_items_with_bounds(scene, seg_items, viewport, fonts, image_cache, missing);
        let dst_tex = if *rendered_any {
            match blur.overlay_tex.as_ref() {
                Some(t) if t.width() == width && t.height() == height => t.clone(),
                _ => {
                    let t = crate::common::create_offscreen_texture(
                        device,
                        width,
                        height,
                        "forma-gpu-overlay-seg",
                    );
                    blur.overlay_tex = Some(t.clone());
                    t
                }
            }
        } else {
            target.clone()
        };
        let base_color = if *rendered_any {
            Color::TRANSPARENT
        } else {
            Color::from_rgb8(0, 0, 0)
        };
        let view = dst_tex.create_view(&wgpu::TextureViewDescriptor::default());
        {
            let mut renderer = renderer_mtx
                .lock()
                .map_err(|_| FormaError::CapabilityDenied {
                    extension: String::from(extension),
                    reason: "renderer mutex poisoned".to_string(),
                })?;
            image_cache.mark_all_dirty_if_patchless(scene, &mut renderer);
            renderer
                .render_to_texture(
                    device,
                    queue,
                    scene,
                    &view,
                    &RenderParams {
                        base_color,
                        width,
                        height,
                        antialiasing_method: AaConfig::Area,
                    },
                )
                .map_err(|e| FormaError::CapabilityDenied {
                    extension: String::from(extension),
                    reason: format!("render failed: {e}"),
                })?;
        }
        if *rendered_any {
            blur.blit_over(device, queue, &dst_tex, target, *blur_slot);
            *blur_slot = blur_slot.wrapping_add(1);
        }
        *rendered_any = true;
        Ok(dc)
    };

    for (idx, item) in items.iter().enumerate() {
        match item {
            SceneItem::PushLayer { .. } => depth = depth.saturating_add(1),
            SceneItem::PopLayer => depth = depth.saturating_sub(1),
            SceneItem::BackdropBlur {
                rect,
                radii,
                sigma,
                tint,
                clip,
            } if depth == 0 => {
                if !crate::common::is_valid_rect(*rect) {
                    continue;
                }
                if seg_start < idx || !rendered_any {
                    draw_calls = draw_calls.saturating_add(flush_segment(
                        scene,
                        blur,
                        image_cache,
                        missing_font_count,
                        &items[seg_start..idx],
                        &mut rendered_any,
                        &mut blur_slot,
                    )?);
                }
                blur.apply_backdrop_blur(
                    device,
                    queue,
                    target,
                    *rect,
                    *radii,
                    *sigma,
                    *tint,
                    *clip,
                    &mut blur_slot,
                    comp_slot,
                );
                comp_slot = comp_slot.wrapping_add(1);
                seg_start = idx + 1;
                draw_calls = draw_calls.saturating_add(1);
            }
            _ => {}
        }
    }
    if seg_start < items.len() || !rendered_any {
        draw_calls = draw_calls.saturating_add(flush_segment(
            scene,
            blur,
            image_cache,
            missing_font_count,
            &items[seg_start..],
            &mut rendered_any,
            &mut blur_slot,
        )?);
    }
    Ok(draw_calls)
}

impl GpuBackend {
    /// 构造 Level 0/1 执行体(构造期一次 `block_on`:adapter+device+Renderer)。
    ///
    /// # Errors
    /// 无 GPU 适配器 / 设备或渲染器创建失败时返回 `FormaError`。
    pub fn new(width: u16, height: u16) -> Result<Self, FormaError> {
        if width == 0 || height == 0 {
            return Err(FormaError::InvalidOperation {
                reason: format!("GPU backend size must be non-zero, got {width}x{height}"),
            });
        }
        let instance = crate::common::create_wgpu_instance();
        let adapter = crate::common::request_adapter_with_fallback(&instance).map_err(|e| {
            FormaError::CapabilityDenied {
                extension: String::from("render-gpu"),
                reason: format!("adapter request failed: {e}"),
            }
        })?;
        let (device, queue) = pollster::block_on(adapter.request_device(&wgpu::DeviceDescriptor {
            label: Some("forma-gpu-backend"),
            required_features: wgpu::Features::empty(),
            // vello 计算管线需要每着色阶段 ≥5 个 storage buffer(见 M2c)。
            required_limits: wgpu::Limits::default(),
            experimental_features: wgpu::ExperimentalFeatures::disabled(),
            memory_hints: wgpu::MemoryHints::default(),
            trace: wgpu::Trace::Off,
        }))
        .map_err(|e| FormaError::CapabilityDenied {
            extension: String::from("render-gpu"),
            reason: format!("device request failed: {e}"),
        })?;
        let renderer =
            std::sync::Mutex::new(crate::common::init_vello_renderer(&device, "render-gpu")?);
        let blur = DualKawasePipelines::new(&device);
        Ok(Self {
            device,
            queue,
            renderer,
            scene: vello::Scene::new(),
            width,
            height,
            offscreen: None,
            staging: None,
            readback: std::sync::Mutex::new(ReadbackCache {
                dirty: false,
                latest: None,
            }),
            last_draw_calls: 0,
            fonts: ByteBudgetLru::new(DEFAULT_FONT_CACHE_BUDGET_BYTES),
            image_cache: ImageBlobCache::default(),
            missing_font_count: 0,
            blur,
            texture_counters: forma_kernel::ExternalTextureCounters::new(),
        })
    }

    /// Register a zero-copy external GPU texture import for compositor overlay tracking (`SPEC-V4-06-AC2`).
    ///
    /// Performs zero CPU `readPixels`, `write_texture`, `copy_texture_to_buffer`, or `memcpy`;
    /// final layer compositing is owned by the platform `HybridSurfaceHost` overlay.
    ///
    /// # Errors
    /// Returns [`FormaError::StaleNode`] if `view_id.generation == 0`, or
    /// [`FormaError::InvalidOperation`] if `texture` lacks `TEXTURE_BINDING`.
    pub fn register_external_texture_import(
        &self,
        view_id: forma_kernel::NativeViewId,
        texture: &wgpu::Texture,
    ) -> Result<(), FormaError> {
        if view_id.generation == 0 {
            return Err(FormaError::StaleNode);
        }
        if !texture
            .usage()
            .contains(wgpu::TextureUsages::TEXTURE_BINDING)
        {
            return Err(FormaError::InvalidOperation {
                reason: String::from("external texture must include TEXTURE_BINDING usage"),
            });
        }
        self.texture_counters.record_gpu_import();
        Ok(())
    }

    /// Snapshot of external video/texture zero-copy GPU counters (`SPEC-V4-06-AC2`).
    #[must_use]
    pub fn external_texture_probe(&self) -> forma_kernel::ExternalTextureProbe {
        self.texture_counters.snapshot()
    }

    /// 注册字体字节供 `SceneItem::GlyphRun` 通过 `vello::Scene::draw_glyphs` 直接编码。
    ///
    /// # Errors
    /// `font_id == 0` 或字节不是合法 SFNT/TTC 字体时返回 [`FormaError::InvalidOperation`]。
    pub fn register_font_bytes(
        &mut self,
        font_id: u64,
        bytes: Arc<[u8]>,
    ) -> Result<(), FormaError> {
        if font_id == 0 || !crate::common::is_valid_font_bytes(&bytes, 0) {
            return Err(FormaError::InvalidOperation {
                reason: format!("invalid font bytes for font_id={font_id}"),
            });
        }
        insert_cached_font(&mut self.fonts, font_id, bytes);
        Ok(())
    }

    /// 因缺失 `font_id` 而跳过的 `GlyphRun` 累计次数（诊断计数，SPEC-V3-01-R2）。
    #[must_use]
    pub fn missing_font_count(&self) -> u64 {
        self.missing_font_count
    }

    /// 渲染一帧到持久离屏纹理(顶层 `BackdropBlur` 经 Dual-Kawase WGSL Pass 合成)。
    fn render_offscreen(
        &mut self,
        frame: &forma_kernel::RecordedSceneFrame,
    ) -> Result<(), FormaError> {
        let width = u32::from(self.width);
        let height = u32::from(self.height);
        let bytes_per_row = (width * 4).next_multiple_of(256);
        let staging_size = u64::from(bytes_per_row) * u64::from(height);

        let mut reallocated = false;
        let texture = match self.offscreen.as_ref() {
            Some(t) if t.width() == width && t.height() == height => t.clone(),
            _ => {
                reallocated = true;
                let t = crate::common::create_offscreen_texture(
                    &self.device,
                    width,
                    height,
                    "forma-gpu-frame-target",
                );
                self.offscreen = Some(t.clone());
                t
            }
        };
        if !matches!(self.staging.as_ref(), Some(b) if b.size() == staging_size) {
            reallocated = true;
            self.staging = Some(crate::common::create_readback_buffer(
                &self.device,
                width,
                height,
                "forma-gpu-frame-readback",
            ));
        }
        if reallocated {
            let cache = self
                .readback
                .get_mut()
                .unwrap_or_else(std::sync::PoisonError::into_inner);
            cache.dirty = true;
            cache.latest = None;
        }

        let draw_calls = render_items_with_blur(
            &mut self.scene,
            &self.renderer,
            &mut self.blur,
            &self.device,
            &self.queue,
            &texture,
            width,
            height,
            &mut self.fonts,
            &mut self.image_cache,
            &mut self.missing_font_count,
            &frame.items,
            "render-gpu",
        )?;

        self.last_draw_calls = draw_calls;
        let cache = self
            .readback
            .get_mut()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        cache.dirty = true;
        cache.latest = None;
        Ok(())
    }

    /// Ensures the CPU pixel buffer matches the latest submitted frame before invoking `f`.
    fn with_readback<R>(
        &self,
        f: impl FnOnce(&forma_kernel::PixelBuffer) -> R,
    ) -> Result<R, FormaError> {
        let texture = self
            .offscreen
            .as_ref()
            .ok_or_else(|| FormaError::CapabilityDenied {
                extension: String::from("render-gpu"),
                reason: "no frame submitted".to_string(),
            })?;
        let staging = self
            .staging
            .as_ref()
            .ok_or_else(|| FormaError::CapabilityDenied {
                extension: String::from("render-gpu"),
                reason: "readback staging buffer missing".to_string(),
            })?;
        let mut cache = self
            .readback
            .lock()
            .map_err(|_| FormaError::CapabilityDenied {
                extension: String::from("render-gpu"),
                reason: "readback mutex poisoned".to_string(),
            })?;
        if cache.dirty {
            let width = u32::from(self.width);
            let height = u32::from(self.height);
            let rgba = crate::common::readback_texture(
                &self.device,
                &self.queue,
                texture,
                width,
                height,
                staging,
                "render-gpu",
            )?;
            self.texture_counters.record_readback(rgba.len() as u64);
            cache.latest = Some(forma_kernel::PixelBuffer {
                width,
                height,
                rgba,
            });
            cache.dirty = false;
        }
        let buf = cache
            .latest
            .as_ref()
            .ok_or_else(|| FormaError::CapabilityDenied {
                extension: String::from("render-gpu"),
                reason: "no frame submitted".to_string(),
            })?;
        Ok(f(buf))
    }
}

impl GpuBackend {
    /// Live `wgpu` GPU bytes allocated by offscreen, staging, and Dual-Kawase blur resources.
    #[must_use]
    pub fn allocated_bytes(&self) -> u64 {
        let offscreen = self.offscreen.as_ref().map_or(0u64, |t| {
            crate::cache::rgba8_texture_bytes(t.width(), t.height()) as u64
        });
        let staging = self.staging.as_ref().map_or(0u64, wgpu::Buffer::size);
        offscreen
            .saturating_add(staging)
            .saturating_add(self.blur.allocated_bytes())
    }
}

impl forma_kernel::RenderBackend for GpuBackend {
    fn backend_kind(&self) -> forma_kernel::BackendKind {
        forma_kernel::BackendKind::WgpuGpu
    }

    fn gpu_memory_bytes(&self) -> Option<u64> {
        Some(self.allocated_bytes())
    }

    fn capabilities(&self) -> forma_kernel::RenderCapabilities {
        forma_kernel::RenderCapabilities {
            supports_readback: true,
            max_layers: 32,
        }
    }

    fn submit_frame(
        &mut self,
        frame: &forma_kernel::RecordedSceneFrame,
    ) -> Result<forma_kernel::FrameStats, FormaError> {
        self.render_offscreen(frame)?;
        Ok(forma_kernel::FrameStats {
            raster_time_ns: 0,
            draw_calls: self.last_draw_calls,
            gpu_time_ns: 0,
        })
    }

    fn submit_frame_damaged(
        &mut self,
        frame: &forma_kernel::RecordedSceneFrame,
        _damage: &[forma_kernel::Rect],
    ) -> Result<forma_kernel::FrameStats, FormaError> {
        // GPU 增量提交属后续里程碑;damage 语义退化为整帧重绘(与 readback 一致)。
        self.submit_frame(frame)
    }

    fn readback_rgba(
        &mut self,
        region: Option<forma_kernel::Rect>,
    ) -> Result<forma_kernel::PixelBuffer, FormaError> {
        self.with_readback(|buf| {
            let Some(r) = region else {
                return Ok(buf.clone());
            };
            let x0 = r.x.max(0.0) as u32;
            let y0 = r.y.max(0.0) as u32;
            let x1 = ((r.x + r.width).max(0.0) as u32).min(buf.width);
            let y1 = ((r.y + r.height).max(0.0) as u32).min(buf.height);
            if x1 <= x0 || y1 <= y0 {
                return Err(FormaError::CapabilityDenied {
                    extension: String::from("render-gpu"),
                    reason: "empty readback region".to_string(),
                });
            }
            let mut rgba = Vec::with_capacity(((x1 - x0) * (y1 - y0) * 4) as usize);
            for y in y0..y1 {
                let row = ((y * buf.width + x0) * 4) as usize;
                let take = ((x1 - x0) * 4) as usize;
                rgba.extend_from_slice(&buf.rgba[row..row + take]);
            }
            Ok(forma_kernel::PixelBuffer {
                width: x1 - x0,
                height: y1 - y0,
                rgba,
            })
        })?
    }

    fn on_resize(&mut self, width: u16, height: u16) {
        if width == 0 || height == 0 {
            return;
        }
        if self.width != width || self.height != height {
            self.width = width;
            self.height = height;
            self.offscreen = None;
            self.staging = None;
            self.blur.clear_pool();
            let cache = self
                .readback
                .get_mut()
                .unwrap_or_else(std::sync::PoisonError::into_inner);
            cache.dirty = false;
            cache.latest = None;
        }
    }

    fn register_font_bytes(&mut self, font_id: u64, bytes: Arc<[u8]>) -> Result<(), FormaError> {
        GpuBackend::register_font_bytes(self, font_id, bytes)
    }

    fn sample_luminance_stats(
        &self,
        region: forma_kernel::Rect,
    ) -> Option<forma_kernel::LuminanceStats> {
        self.with_readback(|buf| {
            crate::common::sample_luminance_stats_rgba(&buf.rgba, buf.width, buf.height, region)
        })
        .ok()
        .flatten()
    }
}

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used, clippy::expect_used)]

    use super::gpu_available;
    use forma_kernel::{BackendKind, FormaError, RenderBackend};

    #[test]
    fn m1_probe_reports_truth_per_environment() {
        let _adapter =
            crate::common::assert_gpu_adapter_available("m1_probe_reports_truth_per_environment");
        assert!(
            gpu_available(),
            "gpu_available() must report true when a PRIMARY adapter is present"
        );
    }

    #[test]
    fn m3_gpu_backend_roundtrips_rect() {
        use forma_kernel::{RecordedSceneFrame, Rect, SceneItem};

        let _adapter =
            crate::common::assert_gpu_adapter_available("m3_gpu_backend_roundtrips_rect");
        let mut backend = super::GpuBackend::new(64, 64).expect("device");
        let frame = RecordedSceneFrame {
            frame_index: 0,
            items: vec![SceneItem::Rect {
                rect: Rect {
                    x: 16.0,
                    y: 16.0,
                    width: 32.0,
                    height: 32.0,
                },
                rgba: [255, 0, 0, 255],
                clip: None,
            }],
        };
        let stats = backend.submit_frame(&frame).expect("submit");
        assert_eq!(stats.draw_calls, 1);
        assert_eq!(backend.backend_kind(), BackendKind::WgpuGpu);
        let px = backend
            .readback_rgba(Some(Rect {
                x: 31.0,
                y: 31.0,
                width: 1.0,
                height: 1.0,
            }))
            .expect("readback");
        assert!(
            px.rgba[0] > 200,
            "rect centre must be red, got {:?}",
            px.rgba
        );
        let corner = backend
            .readback_rgba(Some(Rect {
                x: 0.0,
                y: 0.0,
                width: 1.0,
                height: 1.0,
            }))
            .expect("readback");
        assert!(
            corner.rgba[0] < 50,
            "corner must stay dark, got {:?}",
            corner.rgba
        );
    }

    #[test]
    fn m3_gpu_luminance_matches_cpu_within_tolerance() {
        use forma_kernel::{RecordedSceneFrame, Rect, SceneItem};

        let _adapter = crate::common::assert_gpu_adapter_available(
            "m3_gpu_luminance_matches_cpu_within_tolerance",
        );
        let frame = RecordedSceneFrame {
            frame_index: 0,
            items: vec![SceneItem::Rect {
                rect: Rect {
                    x: 0.0,
                    y: 0.0,
                    width: 64.0,
                    height: 64.0,
                },
                rgba: [200, 200, 200, 255],
                clip: None,
            }],
        };
        let mut gpu = super::GpuBackend::new(64, 64).expect("device");
        gpu.submit_frame(&frame).expect("submit");
        let region = Rect {
            x: 8.0,
            y: 8.0,
            width: 48.0,
            height: 48.0,
        };
        let g = gpu.sample_luminance_stats(region).expect("gpu stats");
        // CPU 对照:同一帧 vello_cpu 渲染后同区域采样(灰度实色,滤波边界外应几乎一致)。
        let mut cpu = crate::CpuBackend::new(64, 64);
        cpu.submit_frame(&frame).expect("cpu submit");
        let c = cpu.sample_luminance_stats(region).expect("cpu stats");
        assert!(
            (g.mean - c.mean).abs() < 0.02,
            "mean gpu={:?} cpu={:?}",
            g,
            c
        );
        assert!(
            (g.contrast - c.contrast).abs() < 0.02,
            "contrast gpu={:?} cpu={:?}",
            g,
            c
        );
    }

    #[test]
    fn m3_gpu_scrim_alpha_blend_matches_cpu() {
        use forma_kernel::{RecordedSceneFrame, Rect, SceneItem};

        let _adapter =
            crate::common::assert_gpu_adapter_available("m3_gpu_scrim_alpha_blend_matches_cpu");
        // Scrim = 黑底上 32% 白遮罩(SCRAM_ALPHA,extension.rs);GPU 与 CPU
        // 同帧渲染,中心像素逐通道容差一致(ADR-011 M3 收口,详设
        // PHASE-8-GPU-M3-CLOSEOUT.md)。
        let scrim_alpha = (forma_kernel::SCRIM_ALPHA * 255.0).round() as u8;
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
                    rgba: [0, 0, 0, 255],
                    clip: None,
                },
                SceneItem::Rect {
                    rect: Rect {
                        x: 0.0,
                        y: 0.0,
                        width: 64.0,
                        height: 64.0,
                    },
                    rgba: [255, 255, 255, scrim_alpha],
                    clip: None,
                },
            ],
        };
        let mut gpu = super::GpuBackend::new(64, 64).expect("device");
        gpu.submit_frame(&frame).expect("gpu submit");
        let mut cpu = crate::CpuBackend::new(64, 64);
        cpu.submit_frame(&frame).expect("cpu submit");
        let gp = gpu.readback_rgba(None).expect("gpu readback");
        let cp = cpu.readback_rgba(None).expect("cpu readback");
        let idx = (((gp.height / 2) * gp.width + gp.width / 2) * 4) as usize;
        for ch in 0..3usize {
            let g = gp.rgba[idx + ch];
            let c = cp.rgba[idx + ch];
            assert!(
                g.abs_diff(c) <= 2,
                "channel {ch}: gpu={g} cpu={c} (scrim alpha blend mismatch)"
            );
            // 遮罩后应明显离开纯黑:32% 白 ≈ 82。
            assert!(g > 60, "channel {ch}: scrim did not lighten (gpu={g})");
        }
    }

    #[test]
    fn m3_gpu_backend_requires_submitted_frame_for_readback() {
        let _adapter = crate::common::assert_gpu_adapter_available(
            "m3_gpu_backend_requires_submitted_frame_for_readback",
        );
        let mut backend = super::GpuBackend::new(16, 16).expect("device");
        match backend.readback_rgba(None) {
            Err(FormaError::CapabilityDenied { .. }) => {}
            other => panic!("empty readback must be denied, got {other:?}"),
        }
    }

    #[test]
    fn m4_make_backend_false_prefers_cpu() {
        let b = crate::make_backend(8, 8, false);
        assert_eq!(
            b.backend_kind(),
            forma_kernel::BackendKind::VelloCpuHeadless
        );
    }

    #[test]
    fn gpu_submit_frame_defers_readback_until_requested() {
        use forma_kernel::{RecordedSceneFrame, Rect, SceneItem};

        let _adapter = crate::common::assert_gpu_adapter_available(
            "gpu_submit_frame_defers_readback_until_requested",
        );
        let mut backend = super::GpuBackend::new(32, 32).expect("device");
        let frame = RecordedSceneFrame {
            frame_index: 0,
            items: vec![SceneItem::Rect {
                rect: Rect {
                    x: 4.0,
                    y: 4.0,
                    width: 24.0,
                    height: 24.0,
                },
                rgba: [12, 200, 90, 255],
                clip: None,
            }],
        };
        backend.submit_frame(&frame).expect("submit");
        {
            let cache = backend.readback.get_mut().unwrap();
            assert!(cache.dirty, "submit_frame must defer GPU->CPU readback");
            assert!(cache.latest.is_none());
        }
        let px = backend
            .readback_rgba(Some(Rect {
                x: 16.0,
                y: 16.0,
                width: 1.0,
                height: 1.0,
            }))
            .expect("readback");
        assert!(px.rgba[1] > 180, "expected green center, got {:?}", px.rgba);
        {
            let cache = backend.readback.get_mut().unwrap();
            assert!(!cache.dirty);
            assert!(cache.latest.is_some());
        }
    }

    #[test]
    fn paint_ir_gpu_renders_all_variants_and_reuses_buffers() {
        use forma_kernel::{
            Affine2D, ImageBuffer, ImageFit, Paint, RecordedSceneFrame, Rect, RoundedClip,
            SceneItem, Stroke,
        };

        let _adapter = crate::common::assert_gpu_adapter_available(
            "paint_ir_gpu_renders_all_variants_and_reuses_buffers",
        );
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
                SceneItem::Rect {
                    rect: Rect {
                        x: 0.0,
                        y: 0.0,
                        width: 128.0,
                        height: 96.0,
                    },
                    rgba: [240, 240, 245, 255],
                    clip: None,
                },
                SceneItem::RoundedRect {
                    rect: Rect {
                        x: 8.0,
                        y: 8.0,
                        width: 48.0,
                        height: 32.0,
                    },
                    radii: [8.0, 8.0, 8.0, 8.0],
                    fill: Paint::LinearGradient {
                        start: (8.0, 8.0),
                        end: (56.0, 40.0),
                        stops: vec![(0.0, [255, 64, 64, 255]), (1.0, [64, 64, 255, 255])],
                    },
                    border: Some(Stroke {
                        width: 2.0,
                        color: [16, 16, 16, 255],
                    }),
                    clip: None,
                },
                SceneItem::BoxShadow {
                    rect: Rect {
                        x: 68.0,
                        y: 12.0,
                        width: 40.0,
                        height: 24.0,
                    },
                    radii: [6.0, 6.0, 6.0, 6.0],
                    color: [0, 0, 0, 140],
                    blur: 8.0,
                    spread: 1.0,
                    offset: (3.0, 3.0),
                    clip: None,
                },
                SceneItem::Image {
                    rect: Rect {
                        x: 8.0,
                        y: 48.0,
                        width: 32.0,
                        height: 32.0,
                    },
                    image: img,
                    fit: ImageFit::Fill,
                    radii: [4.0, 4.0, 4.0, 4.0],
                    clip: None,
                },
                SceneItem::BackdropBlur {
                    rect: Rect {
                        x: 48.0,
                        y: 48.0,
                        width: 32.0,
                        height: 32.0,
                    },
                    radii: [6.0, 6.0, 6.0, 6.0],
                    sigma: 4.0,
                    tint: [180, 200, 255, 120],
                    clip: None,
                },
                SceneItem::PushLayer {
                    clip: Some(RoundedClip {
                        rect: Rect {
                            x: 0.0,
                            y: 0.0,
                            width: 28.0,
                            height: 28.0,
                        },
                        radii: [8.0, 8.0, 8.0, 8.0],
                    }),
                    opacity: 0.5,
                    transform: Affine2D([1.0, 0.0, 0.0, 1.0, 90.0, 50.0]),
                },
                SceneItem::Rect {
                    rect: Rect {
                        x: 0.0,
                        y: 0.0,
                        width: 40.0,
                        height: 40.0,
                    },
                    rgba: [0, 200, 0, 255],
                    clip: None,
                },
                SceneItem::PopLayer,
            ],
        };
        let mut gpu = super::GpuBackend::new(128, 96).expect("device");
        let stats1 = gpu.submit_frame(&frame).expect("submit 1");
        assert_eq!(stats1.draw_calls, 6);
        let tex_usage = gpu.offscreen.as_ref().expect("offscreen").usage();
        assert!(tex_usage.contains(wgpu::TextureUsages::COPY_DST));
        let off1 = gpu.offscreen.as_ref().expect("offscreen").clone();
        let stg1 = gpu.staging.as_ref().expect("staging").clone();
        // 第二帧同尺寸应复用持久纹理与 staging buffer。
        let _stats2 = gpu.submit_frame(&frame).expect("submit 2");
        assert_eq!(gpu.offscreen.as_ref().expect("offscreen"), &off1);
        assert_eq!(gpu.staging.as_ref().expect("staging"), &stg1);
        let px = gpu.readback_rgba(None).expect("readback");
        // 图片左上象限应明显偏红。
        let idx = ((54 * 128 + 14) * 4) as usize;
        assert!(
            px.rgba[idx] > 180 && px.rgba[idx + 1] < 60,
            "tl={:?}",
            &px.rgba[idx..idx + 4]
        );
        // Submitting a patchless frame in between must not lose cached image pixels on the next frame.
        let rect_only = RecordedSceneFrame {
            frame_index: 1,
            items: vec![SceneItem::Rect {
                rect: Rect {
                    x: 0.0,
                    y: 0.0,
                    width: 128.0,
                    height: 96.0,
                },
                rgba: [10, 10, 10, 255],
                clip: None,
            }],
        };
        gpu.submit_frame(&rect_only).expect("rect only");
        gpu.submit_frame(&frame).expect("submit 3");
        let px3 = gpu.readback_rgba(None).expect("readback 3");
        assert!(
            px3.rgba[idx] > 180 && px3.rgba[idx + 1] < 60,
            "cached image must survive patchless frame, tl={:?}",
            &px3.rgba[idx..idx + 4]
        );
    }

    #[test]
    fn gpu_backend_tracks_missing_font_id() {
        use forma_kernel::{GlyphRunData, PositionedGlyph, RecordedSceneFrame, Rect, SceneItem};

        let mut fonts = crate::cache::ByteBudgetLru::new(0);
        let mut image_cache = super::ImageBlobCache::default();
        let mut missing = 0u64;
        let mut scene = vello::Scene::new();
        let unknown = SceneItem::GlyphRun {
            run: GlyphRunData {
                font_id: 999_999,
                font_index: 0,
                font_size: 16.0,
                rgba: [255, 255, 255, 255],
                is_color: false,
                variations: Vec::new(),
                glyphs: vec![PositionedGlyph {
                    glyph_id: 1,
                    x: 4.0,
                    y: 20.0,
                }],
            },
            bounds: Rect {
                x: 4.0,
                y: 4.0,
                width: 20.0,
                height: 20.0,
            },
            clip: None,
        };
        let dc = super::encode_items_with_bounds(
            &mut scene,
            std::slice::from_ref(&unknown),
            (64.0, 64.0),
            &mut fonts,
            &mut image_cache,
            &mut missing,
        );
        assert_eq!(dc, 0);
        assert_eq!(missing, 1);

        let _adapter =
            crate::common::assert_gpu_adapter_available("gpu_backend_tracks_missing_font_id");
        let mut gpu = super::GpuBackend::new(64, 64).expect("device");
        let stats = gpu
            .submit_frame(&RecordedSceneFrame {
                frame_index: 0,
                items: vec![unknown],
            })
            .expect("submit");
        assert_eq!(stats.draw_calls, 0);
        assert_eq!(gpu.missing_font_count(), 1);
    }

    #[test]
    fn gpu_backend_encodes_glyph_run_without_path_fallback() {
        use forma_kernel::{GlyphRunData, PositionedGlyph, RecordedSceneFrame, Rect, SceneItem};
        use std::sync::Arc;

        let font_bytes: Arc<[u8]> = Arc::from(crate::cpu_backend::build_test_colr_font());
        let mut fonts =
            crate::cache::ByteBudgetLru::new(crate::cache::DEFAULT_FONT_CACHE_BUDGET_BYTES);
        super::insert_cached_font(&mut fonts, 11u64, Arc::clone(&font_bytes));
        let mut image_cache = super::ImageBlobCache::default();
        let mut missing = 0u64;
        let mut scene = vello::Scene::new();
        let valid = SceneItem::GlyphRun {
            run: GlyphRunData {
                font_id: 11,
                font_index: 0,
                font_size: 40.0,
                rgba: [255, 255, 255, 255],
                is_color: false,
                variations: Vec::new(),
                glyphs: vec![PositionedGlyph {
                    glyph_id: 2,
                    x: 8.0,
                    y: 48.0,
                }],
            },
            bounds: Rect {
                x: 0.0,
                y: 0.0,
                width: 64.0,
                height: 64.0,
            },
            clip: None,
        };
        let dc = super::encode_items_with_bounds(
            &mut scene,
            std::slice::from_ref(&valid),
            (64.0, 64.0),
            &mut fonts,
            &mut image_cache,
            &mut missing,
        );
        assert_eq!(dc, 1, "registered valid SFNT font must encode GlyphRun");
        assert_eq!(missing, 0);

        let _adapter = crate::common::assert_gpu_adapter_available(
            "gpu_backend_encodes_glyph_run_without_path_fallback",
        );
        let mut gpu = super::GpuBackend::new(64, 64).expect("device");
        gpu.register_font_bytes(11, font_bytes)
            .expect("register font");
        let stats = gpu
            .submit_frame(&RecordedSceneFrame {
                frame_index: 0,
                items: vec![valid],
            })
            .expect("submit");
        assert_eq!(stats.draw_calls, 1);
        assert_eq!(gpu.missing_font_count(), 0);
        let px = gpu.readback_rgba(None).expect("readback");
        let lit_pixels = px
            .rgba
            .as_chunks::<4>()
            .0
            .iter()
            .filter(|p| p[0] > 180 && p[1] > 180 && p[2] > 180)
            .count();
        assert!(
            lit_pixels > 0,
            "encoded glyph run must rasterize visible pixels on GPU"
        );
    }

    #[test]
    fn gpu_image_blob_cache_reuses_content_id_and_invalidates_on_change() {
        use forma_kernel::ImageBuffer;

        let mut cache = super::ImageBlobCache::default();
        let img_a = ImageBuffer::new(2, 1, vec![255, 0, 0, 255, 0, 255, 0, 255]);
        let id1 = cache.get_or_insert(&img_a).id();
        let id2 = cache.get_or_insert(&img_a).id();
        assert_eq!(id1, id2, "same content_id must reuse cached Blob::id()");

        let img_b = ImageBuffer::new(2, 1, vec![255, 0, 0, 255, 0, 0, 255, 255]);
        let id3 = cache.get_or_insert(&img_b).id();
        assert_ne!(id1, id3, "distinct content_id must mint a new Blob::id()");

        let uncached_a = ImageBuffer::with_id(1, 1, vec![10, 20, 30, 255], 0);
        let uncached_b = ImageBuffer::with_id(1, 1, vec![10, 20, 31, 255], 0);
        let u1 = cache.get_or_insert(&uncached_a).id();
        let u2 = cache.get_or_insert(&uncached_a).id();
        let u3 = cache.get_or_insert(&uncached_b).id();
        assert_eq!(u1, u2);
        assert_ne!(u1, u3);
    }

    #[test]
    fn dual_kawase_blur_reduces_checkerboard_variance() {
        use forma_kernel::{RecordedSceneFrame, Rect, SceneItem};

        assert_eq!(crate::dual_kawase::dual_kawase_iterations(0.0), 1);
        assert_eq!(crate::dual_kawase::dual_kawase_iterations(-5.0), 1);
        assert_eq!(crate::dual_kawase::dual_kawase_iterations(f32::NAN), 1);
        assert_eq!(crate::dual_kawase::dual_kawase_iterations(8.0), 2);
        assert_eq!(crate::dual_kawase::dual_kawase_iterations(100.0), 5);

        let _adapter = crate::common::assert_gpu_adapter_available(
            "dual_kawase_blur_reduces_checkerboard_variance",
        );
        let mut items = Vec::new();
        let tile = 8.0_f32;
        for gy in 0..8 {
            for gx in 0..8 {
                let c = if (gx + gy) % 2 == 0 { 0 } else { 255 };
                items.push(SceneItem::Rect {
                    rect: Rect {
                        x: gx as f32 * tile,
                        y: gy as f32 * tile,
                        width: tile,
                        height: tile,
                    },
                    rgba: [c, c, c, 255],
                    clip: None,
                });
            }
        }
        let raw_frame = RecordedSceneFrame {
            frame_index: 0,
            items: items.clone(),
        };
        let mut blur_items = items;
        // Zero-area rect should safely no-op.
        blur_items.push(SceneItem::BackdropBlur {
            rect: Rect {
                x: 8.0,
                y: 8.0,
                width: 0.0,
                height: 32.0,
            },
            radii: [0.0; 4],
            sigma: 8.0,
            tint: [0, 0, 0, 0],
            clip: None,
        });
        blur_items.push(SceneItem::BackdropBlur {
            rect: Rect {
                x: 8.0,
                y: 8.0,
                width: 48.0,
                height: 48.0,
            },
            radii: [0.0; 4],
            sigma: 8.0,
            tint: [255, 255, 255, 16],
            clip: None,
        });
        let blur_frame = RecordedSceneFrame {
            frame_index: 1,
            items: blur_items,
        };
        let stats_pair = |buf: &forma_kernel::PixelBuffer| -> (f64, f64) {
            let mut vals = Vec::new();
            for y in 16..48u32 {
                for x in 16..48u32 {
                    let i = ((y * buf.width + x) * 4) as usize;
                    vals.push(f64::from(buf.rgba[i]));
                }
            }
            let mean = vals.iter().sum::<f64>() / vals.len() as f64;
            let var = vals.iter().map(|v| (v - mean).powi(2)).sum::<f64>() / vals.len() as f64;
            (mean, var)
        };
        let mut gpu = super::GpuBackend::new(64, 64).expect("device");
        gpu.submit_frame(&raw_frame).expect("raw");
        let raw_px = gpu.readback_rgba(None).expect("raw rb");
        let (_raw_mean, raw_var) = stats_pair(&raw_px);

        gpu.submit_frame(&blur_frame).expect("blur");
        let blur_px = gpu.readback_rgba(None).expect("blur rb");
        let (blur_mean, blur_var) = stats_pair(&blur_px);

        assert!(
            blur_mean > 20.0 && blur_mean < 235.0,
            "mean={blur_mean} must lie strictly between black and white"
        );
        assert!(
            blur_var <= raw_var * 0.60,
            "expected variance drop >= 40%: raw_var={raw_var} blur_var={blur_var}"
        );
    }

    #[test]
    fn gpu_cached_font_preserves_stable_blob_id_for_atlas_cache() {
        use std::sync::Arc;

        let make_font = || -> Arc<[u8]> {
            let mut f = vec![0u8; 12 + 16];
            f[0..4].copy_from_slice(&0x0001_0000u32.to_be_bytes());
            f[4..6].copy_from_slice(&1u16.to_be_bytes());
            f[12..16].copy_from_slice(b"head");
            f[20..24].copy_from_slice(&28u32.to_be_bytes());
            f[24..28].copy_from_slice(&0u32.to_be_bytes());
            Arc::from(f)
        };

        let font_a = make_font();
        let font_b = make_font();
        let mut cache =
            crate::cache::ByteBudgetLru::new(crate::cache::DEFAULT_FONT_CACHE_BUDGET_BYTES);
        super::insert_cached_font(&mut cache, 7, Arc::clone(&font_a));
        let first_id = cache.get(&7).unwrap().blob.id();

        // Re-inserting the same Arc must reuse the existing Blob so GPU atlas caches hit.
        super::insert_cached_font(&mut cache, 7, Arc::clone(&font_a));
        let same_arc_id = cache.get(&7).unwrap().blob.id();
        assert_eq!(first_id, same_arc_id);

        // Replacing a font_id with a distinct allocation must mint a new Blob id.
        super::insert_cached_font(&mut cache, 7, Arc::clone(&font_b));
        let replaced_id = cache.get(&7).unwrap().blob.id();
        assert_ne!(first_id, replaced_id);

        let _adapter = crate::common::assert_gpu_adapter_available(
            "gpu_cached_font_preserves_stable_blob_id_for_atlas_cache",
        );
        let mut gpu = super::GpuBackend::new(64, 64).expect("device");
        gpu.register_font_bytes(7, Arc::clone(&font_a)).unwrap();
        let gpu_first_id = gpu.fonts.get(&7).unwrap().blob.id();
        gpu.register_font_bytes(7, Arc::clone(&font_a)).unwrap();
        assert_eq!(gpu_first_id, gpu.fonts.get(&7).unwrap().blob.id());
        gpu.register_font_bytes(7, font_b).unwrap();
        assert_ne!(gpu_first_id, gpu.fonts.get(&7).unwrap().blob.id());
    }

    #[test]
    fn gpu_backend_rejects_zero_dimensions_without_panic() {
        assert!(matches!(
            super::GpuBackend::new(0, 16),
            Err(FormaError::InvalidOperation { .. })
        ));
        assert!(matches!(
            super::GpuBackend::new(16, 0),
            Err(FormaError::InvalidOperation { .. })
        ));
        assert!(matches!(
            super::GpuBackend::new(0, 0),
            Err(FormaError::InvalidOperation { .. })
        ));
        let _adapter = crate::common::assert_gpu_adapter_available(
            "gpu_backend_rejects_zero_dimensions_without_panic",
        );
        let mut gpu = super::GpuBackend::new(32, 32).expect("device");
        gpu.on_resize(0, 0);
        assert_eq!(gpu.width, 32);
        assert_eq!(gpu.height, 32);
    }

    #[test]
    fn dual_kawase_translucent_composite_preserves_alpha_without_double_blend() {
        use forma_kernel::Rect;

        let _adapter = crate::common::assert_gpu_adapter_available(
            "dual_kawase_translucent_composite_preserves_alpha_without_double_blend",
        );
        let gpu = super::GpuBackend::new(16, 16).expect("device");
        let target = crate::common::create_offscreen_texture(&gpu.device, 16, 16, "dk-alpha-test");
        let staging = crate::common::create_readback_buffer(&gpu.device, 16, 16, "dk-alpha-rb");
        // Fill target uniformly with premultiplied RGBA (0, 64, 0, 128) (~0.5 alpha).
        let px = [0u8, 64, 0, 128];
        let buf: Vec<u8> = px.iter().copied().cycle().take(16 * 16 * 4).collect();
        gpu.queue.write_texture(
            wgpu::TexelCopyTextureInfo {
                texture: &target,
                mip_level: 0,
                origin: wgpu::Origin3d::ZERO,
                aspect: wgpu::TextureAspect::All,
            },
            &buf,
            wgpu::TexelCopyBufferLayout {
                offset: 0,
                bytes_per_row: Some(16 * 4),
                rows_per_image: None,
            },
            wgpu::Extent3d {
                width: 16,
                height: 16,
                depth_or_array_layers: 1,
            },
        );
        let mut blur = crate::dual_kawase::DualKawasePipelines::new(&gpu.device);
        let mut slot = 0usize;
        blur.apply_backdrop_blur(
            &gpu.device,
            &gpu.queue,
            &target,
            Rect {
                x: 0.0,
                y: 0.0,
                width: 16.0,
                height: 16.0,
            },
            [0.0; 4],
            4.0,
            [0, 0, 0, 0],
            None,
            &mut slot,
            0,
        );
        let out = crate::common::readback_texture(
            &gpu.device,
            &gpu.queue,
            &target,
            16,
            16,
            &staging,
            "dk-alpha-test",
        )
        .expect("readback");
        let i = (8 * 16 + 8) * 4;
        assert!(
            out[i + 3].abs_diff(128) <= 3,
            "translucent glass must preserve alpha ~128 without double-blending, got {:?}",
            &out[i..i + 4]
        );
        assert!(
            out[i + 1].abs_diff(64) <= 3,
            "translucent glass must preserve green ~64 without double-blending, got {:?}",
            &out[i..i + 4]
        );
    }

    #[test]
    fn selected_backends_enables_webgl2_and_webgpu_on_wasm() {
        use super::selected_backends;

        let wasm_gles = selected_backends(true, true);
        assert!(wasm_gles.contains(wgpu::Backends::BROWSER_WEBGPU));
        assert!(wasm_gles.contains(wgpu::Backends::GL));
        assert_eq!(
            wasm_gles,
            wgpu::Backends::BROWSER_WEBGPU | wgpu::Backends::GL
        );

        let wasm_no_gles = selected_backends(false, true);
        assert!(wasm_no_gles.contains(wgpu::Backends::BROWSER_WEBGPU));
        assert!(!wasm_no_gles.contains(wgpu::Backends::GL));

        let native_gles = selected_backends(true, false);
        assert!(native_gles.contains(wgpu::Backends::PRIMARY));
        assert!(native_gles.contains(wgpu::Backends::GL));

        let native_no_gles = selected_backends(false, false);
        assert_eq!(native_no_gles, wgpu::Backends::PRIMARY);
        assert!(!native_no_gles.contains(wgpu::Backends::GL));
    }

    #[test]
    fn gpu_backend_allocated_bytes_reports_live_vram() {
        use forma_kernel::RenderBackend;

        if !super::gpu_available() {
            return;
        }
        let mut gpu = super::GpuBackend::new(64, 64).expect("device");
        assert_eq!(gpu.allocated_bytes(), 0);
        assert_eq!(gpu.gpu_memory_bytes(), Some(0));

        let frame = forma_kernel::RecordedSceneFrame {
            frame_index: 1,
            items: vec![forma_kernel::SceneItem::Rect {
                rect: forma_kernel::Rect {
                    x: 0.0,
                    y: 0.0,
                    width: 64.0,
                    height: 64.0,
                },
                rgba: [10, 20, 30, 255],
                clip: None,
            }],
        };
        gpu.submit_frame(&frame).expect("submit");
        let allocated = gpu.allocated_bytes();
        let min_expected = 64u64 * 64 * 4 * 2;
        assert!(
            allocated >= min_expected,
            "expected offscreen + staging >= {min_expected}, got {allocated}"
        );
        assert_eq!(gpu.gpu_memory_bytes(), Some(allocated));
    }

    #[test]
    fn video_texture_zero_cpu_readback() {
        use forma_kernel::{NativeViewId, NativeViewSlot, RecordedSceneFrame, Rect, RenderBackend};

        if !super::gpu_available() {
            eprintln!("PENDING-HARDWARE-GPU: skipping video_texture_zero_cpu_readback");
            return;
        }
        let mut gpu = super::GpuBackend::new(64, 64).expect("device");
        let ext_tex = gpu.device.create_texture(&wgpu::TextureDescriptor {
            label: Some("external-video-test"),
            size: wgpu::Extent3d {
                width: 64,
                height: 64,
                depth_or_array_layers: 1,
            },
            mip_level_count: 1,
            sample_count: 1,
            dimension: wgpu::TextureDimension::D2,
            format: wgpu::TextureFormat::Rgba8Unorm,
            usage: wgpu::TextureUsages::TEXTURE_BINDING,
            view_formats: &[],
        });
        let nv_id = NativeViewId {
            index: 0,
            generation: 1,
        };
        assert!(
            gpu.register_external_texture_import(
                NativeViewId {
                    index: 0,
                    generation: 0,
                },
                &ext_tex,
            )
            .is_err()
        );
        let non_binding = gpu.device.create_texture(&wgpu::TextureDescriptor {
            label: Some("no-binding"),
            size: wgpu::Extent3d {
                width: 4,
                height: 4,
                depth_or_array_layers: 1,
            },
            mip_level_count: 1,
            sample_count: 1,
            dimension: wgpu::TextureDimension::D2,
            format: wgpu::TextureFormat::Rgba8Unorm,
            usage: wgpu::TextureUsages::COPY_SRC,
            view_formats: &[],
        });
        assert!(
            gpu.register_external_texture_import(nv_id, &non_binding)
                .is_err()
        );
        gpu.register_external_texture_import(nv_id, &ext_tex)
            .expect("import");

        gpu.submit_frame(&RecordedSceneFrame {
            frame_index: 1,
            items: vec![forma_kernel::SceneItem::NativeViewSlot(NativeViewSlot {
                view_id: nv_id,
                rect: Rect {
                    x: 0.0,
                    y: 0.0,
                    width: 64.0,
                    height: 64.0,
                },
                clip_radius: 8.0,
                clip_rect: None,
                z_order: 0,
                occluding_rects: Vec::new(),
            })],
        })
        .expect("submit");
        let probe = gpu.external_texture_probe();
        assert_eq!(probe.gpu_imports, 1);
        assert_eq!(probe.read_pixels_calls, 0);
        assert_eq!(probe.cpu_memcpy_bytes, 0);

        // Negative control: calling readback_rgba must record readback & memcpy honesty counters.
        let _ = gpu.readback_rgba(None).expect("readback");
        let after = gpu.external_texture_probe();
        assert_eq!(after.read_pixels_calls, 1);
        assert!(after.cpu_memcpy_bytes > 0);
        // Cached second readback must not double-count.
        let _ = gpu.readback_rgba(None).expect("cached readback");
        assert_eq!(gpu.external_texture_probe().read_pixels_calls, 1);
    }
}
