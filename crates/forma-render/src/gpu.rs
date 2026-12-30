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
use crate::dual_kawase::{BlurOp, DualKawasePipelines, FrameCompositeOp, dual_kawase_halo_px};
use forma_kernel::FormaError;

/// Honest per-frame GPU pass counters separating Forma-owned passes from `vello 0.9.0` internals (`SPEC-V4-06-R2`, Ruling 9).
///
/// `vello 0.9.0`'s `Renderer::render_to_texture` creates and submits its own private `CommandEncoder`
/// inside `wgpu_engine::run_recording` (`UPSTREAM-VELLO-0.9-ENCODER`). Forma consolidates all
/// Forma-owned passes (blur pyramids, nested ping-pong, interleaved segment blits, and present blit)
/// into 1 `CommandEncoder` + 1 `queue.submit`, and reports `vello`'s internal submits separately.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct GpuFrameCounters {
    /// Actual `device.create_command_encoder` calls performed by `forma-render` in the last frame.
    pub command_encoders_per_frame: u32,
    /// Actual `queue.submit` calls performed by `forma-render` in the last frame.
    pub queue_submits_per_frame: u32,
    /// Actual `vello::Renderer::render_to_texture` calls (`UPSTREAM-VELLO-0.9-ENCODER`).
    pub vello_internal_submits_per_frame: u32,
    /// Dual-Kawase blur ops encoded after dirty-rect / validity / capacity culling.
    pub encoded_blurs_per_frame: u32,
}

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
    damage_offscreen: Option<wgpu::Texture>,
    staging: Option<wgpu::Buffer>,
    readback: std::sync::Mutex<ReadbackCache>,
    last_draw_calls: u32,
    last_frame_counters: GpuFrameCounters,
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
#[cfg_attr(not(test), allow(dead_code))]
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
    encode_items_with_bounds_inner(
        scene,
        items,
        viewport,
        fonts,
        image_cache,
        missing_font_count,
        0,
        false,
    )
}

#[allow(clippy::too_many_arguments)]
pub(crate) fn encode_items_with_bounds_inner(
    scene: &mut vello::Scene,
    items: &[forma_kernel::SceneItem],
    viewport: (f64, f64),
    fonts: &mut ByteBudgetLru<u64, CachedFont>,
    image_cache: &mut ImageBlobCache,
    missing_font_count: &mut u64,
    initial_layer_depth: usize,
    skip_blurs: bool,
) -> u32 {
    use forma_kernel::{ImageFit, Paint, SceneItem};
    use vello::peniko::kurbo::{Affine, Rect as KRect, Stroke as KurboStroke};
    use vello::peniko::{Brush, Fill, ImageAlphaType, ImageBrush, ImageData, ImageFormat};

    let viewport_rect = KRect::new(0.0, 0.0, viewport.0.max(1.0), viewport.1.max(1.0));
    let mut layer_depth = initial_layer_depth;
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
                if skip_blurs || !crate::common::is_valid_rect(*rect) {
                    continue;
                }
                // Fallback approximation for blurs that cannot split into Dual-Kawase passes
                // (e.g., rotated/skewed/translucent ancestor, multiple distinct rounded clips,
                // or overlay segment budget exhaustion).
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

#[derive(Clone, Copy, Debug)]
struct LayerFrame {
    transform: forma_kernel::Affine2D,
    clip: Option<forma_kernel::RoundedClip>,
    opacity: f32,
    world_dx: f64,
    world_dy: f64,
    world_clip: Option<forma_kernel::RoundedClip>,
    non_axis_aligned: bool,
}

#[inline]
fn pure_translation(t: &forma_kernel::Affine2D) -> Option<(f64, f64)> {
    let [a, b, c, d, e, f] = t.0;
    if a.is_finite()
        && b.is_finite()
        && c.is_finite()
        && d.is_finite()
        && e.is_finite()
        && f.is_finite()
        && (a - 1.0).abs() < 1e-5
        && b.abs() < 1e-5
        && c.abs() < 1e-5
        && (d - 1.0).abs() < 1e-5
    {
        Some((e, f))
    } else {
        None
    }
}

#[inline]
fn translate_rect(r: forma_kernel::Rect, dx: f64, dy: f64) -> forma_kernel::Rect {
    forma_kernel::Rect {
        x: (f64::from(r.x) + dx) as f32,
        y: (f64::from(r.y) + dy) as f32,
        width: r.width,
        height: r.height,
    }
}

/// Exact convexity check: a rectangle lies inside a rounded rect iff all 4 corners have `sd <= 0`.
fn rect_inside_rounded_rect(
    inner: forma_kernel::Rect,
    outer: forma_kernel::Rect,
    radii: [f32; 4],
) -> bool {
    let half_w = outer.width * 0.5;
    let half_h = outer.height * 0.5;
    let cx = outer.x + half_w;
    let cy = outer.y + half_h;
    let max_r = half_w.min(half_h).max(0.0);
    let corners = [
        (inner.x, inner.y),
        (inner.x + inner.width, inner.y),
        (inner.x, inner.y + inner.height),
        (inner.x + inner.width, inner.y + inner.height),
    ];
    for (px, py) in corners {
        let qx = px - cx;
        let qy = py - cy;
        let mut r = if qx >= 0.0 && qy < 0.0 {
            radii[1]
        } else if qx >= 0.0 && qy >= 0.0 {
            radii[2]
        } else if qx < 0.0 && qy >= 0.0 {
            radii[3]
        } else {
            radii[0]
        };
        r = if r.is_finite() {
            r.clamp(0.0, max_r)
        } else {
            0.0
        };
        let dx = qx.abs() - (half_w - r);
        let dy = qy.abs() - (half_h - r);
        let outside = (dx.max(0.0).powi(2) + dy.max(0.0).powi(2)).sqrt();
        let inside = dx.max(dy).min(0.0);
        let signed_dist = outside + inside - r;
        if !matches!(
            signed_dist.partial_cmp(&0.01),
            Some(std::cmp::Ordering::Less | std::cmp::Ordering::Equal)
        ) {
            return false;
        }
    }
    true
}

fn push_layer_to_stack(
    stack: &mut Vec<LayerFrame>,
    clip: Option<forma_kernel::RoundedClip>,
    opacity: f32,
    transform: forma_kernel::Affine2D,
) {
    let alpha = if opacity.is_finite() {
        opacity.clamp(0.0, 1.0)
    } else {
        1.0
    };
    let parent = stack.last().copied();
    let (prev_dx, prev_dy, parent_non_aa) = parent.map_or((0.0, 0.0, false), |p| {
        (p.world_dx, p.world_dy, p.non_axis_aligned)
    });
    let (world_dx, world_dy, non_axis_aligned) = if parent_non_aa {
        (0.0, 0.0, true)
    } else if let Some((tx, ty)) = pure_translation(&transform) {
        (prev_dx + tx, prev_dy + ty, false)
    } else {
        (0.0, 0.0, true)
    };
    let world_clip = if non_axis_aligned {
        None
    } else {
        clip.map(|rc| forma_kernel::RoundedClip {
            rect: translate_rect(rc.rect, world_dx, world_dy),
            radii: rc.radii,
        })
    };
    stack.push(LayerFrame {
        transform,
        clip,
        opacity: alpha,
        world_dx,
        world_dy,
        world_clip,
        non_axis_aligned,
    });
}

/// Promotes a `BackdropBlur` into a world-space [`BlurOp`] when its ancestor layer stack is
/// axis-aligned, opaque, and cleanly representable in `fs_composite`. Returns `None` to fall back
/// cleanly to a tinted rounded rect inside `vello`.
fn classify_blur_op(
    stack: &[LayerFrame],
    rect: forma_kernel::Rect,
    radii: [f32; 4],
    sigma: f32,
    tint: [u8; 4],
    clip: Option<forma_kernel::Rect>,
) -> Option<BlurOp> {
    if !crate::common::is_valid_rect(rect) {
        return None;
    }
    let mut dx = 0.0f64;
    let mut dy = 0.0f64;
    for frame in stack {
        if frame.non_axis_aligned || frame.opacity < 0.999 {
            return None;
        }
        dx = frame.world_dx;
        dy = frame.world_dy;
    }
    let world_rect = translate_rect(rect, dx, dy);
    let mut eff = match clip {
        Some(c) => world_rect.intersect(translate_rect(c, dx, dy))?,
        None => world_rect,
    };
    for frame in stack {
        if let Some(wc) = frame.world_clip {
            eff = eff.intersect(wc.rect)?;
        }
    }
    if !crate::common::is_valid_rect(eff) {
        return None;
    }
    let mut cutting_rounded: Vec<forma_kernel::RoundedClip> = Vec::new();
    for frame in stack {
        if let Some(wc) = frame.world_clip
            && crate::common::has_nonzero_radius(wc.radii)
            && !rect_inside_rounded_rect(eff, wc.rect, wc.radii)
        {
            cutting_rounded.push(wc);
        }
    }
    let depth = u32::try_from(stack.len()).unwrap_or(u32::MAX);
    match cutting_rounded.len() {
        0 => Some(BlurOp {
            rect: world_rect,
            radii,
            sigma,
            tint,
            clip: Some(eff),
            depth,
        }),
        1 => {
            let parent_rc = cutting_rounded[0];
            if !crate::common::has_nonzero_radius(radii) {
                Some(BlurOp {
                    rect: parent_rc.rect,
                    radii: parent_rc.radii,
                    sigma,
                    tint,
                    clip: Some(eff),
                    depth,
                })
            } else if world_rect == parent_rc.rect && radii == parent_rc.radii {
                Some(BlurOp {
                    rect: world_rect,
                    radii,
                    sigma,
                    tint,
                    clip: Some(eff),
                    depth,
                })
            } else {
                // Distinct rounded blur inside a distinct rounded parent clip: fall back cleanly
                // to a tinted rounded rect inside `vello` so corners never bleed outside the parent.
                None
            }
        }
        _ => None,
    }
}

#[inline]
fn union_rect(a: forma_kernel::Rect, b: forma_kernel::Rect) -> forma_kernel::Rect {
    let x0 = a.x.min(b.x);
    let y0 = a.y.min(b.y);
    let x1 = (a.x + a.width).max(b.x + b.width);
    let y1 = (a.y + a.height).max(b.y + b.height);
    forma_kernel::Rect {
        x: x0,
        y: y0,
        width: (x1 - x0).max(0.0),
        height: (y1 - y0).max(0.0),
    }
}

pub(crate) fn blur_read_halo(op: &BlurOp) -> Option<forma_kernel::Rect> {
    if !crate::common::is_valid_rect(op.rect) {
        return None;
    }
    let eff = match op.clip {
        Some(c) => op.rect.intersect(c)?,
        None => op.rect,
    };
    if !crate::common::is_valid_rect(eff) {
        return None;
    }
    let halo = dual_kawase_halo_px(op.sigma);
    Some(forma_kernel::Rect {
        x: eff.x - halo,
        y: eff.y - halo,
        width: eff.width + halo * 2.0,
        height: eff.height + halo * 2.0,
    })
}

/// Fixed-point transitive dirty-rect expansion across chained Dual-Kawase blurs (`SPEC-V4-06-R2`).
pub(crate) fn expand_dirty_for_blurs(
    initial_bbox: forma_kernel::Rect,
    blurs: &[BlurOp],
) -> (forma_kernel::Rect, bool) {
    let mut bbox = initial_bbox;
    let mut any_hit = false;
    let mut active = vec![false; blurs.len()];
    loop {
        let mut changed = false;
        for (i, op) in blurs.iter().enumerate() {
            if active[i] {
                continue;
            }
            let Some(halo) = blur_read_halo(op) else {
                continue;
            };
            if halo.intersect(bbox).is_some() {
                active[i] = true;
                any_hit = true;
                if let Some(eff) = op.clip.map_or(Some(op.rect), |c| op.rect.intersect(c)) {
                    let next = union_rect(bbox, eff);
                    if next != bbox {
                        bbox = next;
                        changed = true;
                    }
                }
            }
        }
        if !changed {
            break;
        }
    }
    (bbox, any_hit)
}

pub(crate) fn collect_blur_ops(items: &[forma_kernel::SceneItem]) -> Vec<BlurOp> {
    use forma_kernel::SceneItem;
    let mut stack = Vec::new();
    let mut out = Vec::new();
    for item in items {
        match *item {
            SceneItem::PushLayer {
                clip,
                opacity,
                transform,
            } => push_layer_to_stack(&mut stack, clip, opacity, transform),
            SceneItem::PopLayer => {
                let _ = stack.pop();
            }
            SceneItem::BackdropBlur {
                rect,
                radii,
                sigma,
                tint,
                clip,
            } => {
                if let Some(op) = classify_blur_op(&stack, rect, radii, sigma, tint, clip) {
                    out.push(op);
                }
            }
            _ => {}
        }
    }
    out
}

fn slice_has_drawable(items: &[forma_kernel::SceneItem]) -> bool {
    items.iter().any(|item| {
        !matches!(
            item,
            forma_kernel::SceneItem::PushLayer { .. }
                | forma_kernel::SceneItem::PopLayer
                | forma_kernel::SceneItem::NativeViewSlot(_)
        )
    })
}

fn push_layer_frame(
    scene: &mut vello::Scene,
    frame: &LayerFrame,
    viewport_rect: vello::peniko::kurbo::Rect,
) {
    use vello::peniko::kurbo::Affine;
    use vello::peniko::{Fill, Mix};
    let affine = Affine::new(frame.transform.0);
    if let Some(rc) = frame.clip {
        let rrect = crate::common::to_rounded_rect(rc.rect, rc.radii);
        scene.push_layer(Fill::NonZero, Mix::Normal, frame.opacity, affine, &rrect);
    } else {
        scene.push_layer(
            Fill::NonZero,
            Mix::Normal,
            frame.opacity,
            affine,
            &viewport_rect,
        );
    }
}

/// Creates a `wgpu::CommandEncoder` and increments `counters.command_encoders_per_frame`.
pub(crate) fn create_counted_encoder(
    device: &wgpu::Device,
    label: &str,
    counters: &mut GpuFrameCounters,
) -> wgpu::CommandEncoder {
    counters.command_encoders_per_frame = counters.command_encoders_per_frame.saturating_add(1);
    device.create_command_encoder(&wgpu::CommandEncoderDescriptor { label: Some(label) })
}

/// Submits `encoder` on `queue` and increments `counters.queue_submits_per_frame`.
pub(crate) fn submit_counted_encoder(
    queue: &wgpu::Queue,
    encoder: wgpu::CommandEncoder,
    counters: &mut GpuFrameCounters,
) {
    queue.submit([encoder.finish()]);
    counters.queue_submits_per_frame = counters.queue_submits_per_frame.saturating_add(1);
}

/// Invokes `vello::Renderer::render_to_texture` and increments `counters.vello_internal_submits_per_frame`.
#[allow(clippy::too_many_arguments)]
pub(crate) fn render_to_texture_counted(
    renderer: &mut vello::Renderer,
    device: &wgpu::Device,
    queue: &wgpu::Queue,
    scene: &vello::Scene,
    view: &wgpu::TextureView,
    params: &vello::RenderParams,
    counters: &mut GpuFrameCounters,
    extension: &str,
) -> Result<(), FormaError> {
    counters.vello_internal_submits_per_frame =
        counters.vello_internal_submits_per_frame.saturating_add(1);
    renderer
        .render_to_texture(device, queue, scene, view, params)
        .map_err(|e| FormaError::CapabilityDenied {
            extension: String::from(extension),
            reason: format!("render failed: {e}"),
        })
}

pub(crate) struct PreparedCompositePlan {
    pub(crate) ops: Vec<FrameCompositeOp>,
    pub(crate) draw_calls: u32,
}

/// Phase 1: split vector segments at promoted top-level/nested `BackdropBlur`s, rasterize each
/// non-empty segment into `blur.overlay_pool` via `vello`, and emit ordered [`FrameCompositeOp`]s
/// for Phase 2's single Forma `CommandEncoder`.
#[allow(clippy::too_many_arguments)]
pub(crate) fn prepare_composite_plan(
    scene: &mut vello::Scene,
    renderer_mtx: &std::sync::Mutex<vello::Renderer>,
    blur: &mut DualKawasePipelines,
    device: &wgpu::Device,
    queue: &wgpu::Queue,
    width: u32,
    height: u32,
    fonts: &mut ByteBudgetLru<u64, CachedFont>,
    image_cache: &mut ImageBlobCache,
    missing_font_count: &mut u64,
    items: &[forma_kernel::SceneItem],
    dirty_scissor: Option<(u32, u32, u32, u32)>,
    counters: &mut GpuFrameCounters,
    extension: &str,
) -> Result<PreparedCompositePlan, FormaError> {
    use forma_kernel::SceneItem;
    use vello::peniko::Color;
    use vello::peniko::kurbo::Rect as KRect;
    use vello::{AaConfig, RenderParams};

    let viewport = (f64::from(width), f64::from(height));
    let viewport_rect = KRect::new(0.0, 0.0, viewport.0.max(1.0), viewport.1.max(1.0));
    let max_segments = DualKawasePipelines::max_overlay_segments(width, height);

    let mut stack: Vec<LayerFrame> = Vec::new();
    let mut seg_open_layers: Vec<LayerFrame> = Vec::new();
    let mut seg_start = 0usize;
    let mut seg_count = 0usize;
    let mut ops: Vec<FrameCompositeOp> = Vec::new();
    let mut draw_calls = 0u32;

    let mut flush_segment = |scene: &mut vello::Scene,
                             blur: &mut DualKawasePipelines,
                             image_cache: &mut ImageBlobCache,
                             missing: &mut u64,
                             seg_items: &[SceneItem],
                             open_layers: &[LayerFrame],
                             seg_count: &mut usize,
                             ops: &mut Vec<FrameCompositeOp>,
                             counters: &mut GpuFrameCounters|
     -> Result<u32, FormaError> {
        let is_base = *seg_count == 0;
        if !is_base && !slice_has_drawable(seg_items) {
            return Ok(0);
        }
        let seg_idx = *seg_count;
        let dst_tex = blur.ensure_overlay_texture(device, width, height, seg_idx);
        scene.reset();
        for layer in open_layers {
            push_layer_frame(scene, layer, viewport_rect);
        }
        let dc = encode_items_with_bounds_inner(
            scene,
            seg_items,
            viewport,
            fonts,
            image_cache,
            missing,
            open_layers.len(),
            false,
        );
        let base_color = if is_base {
            Color::from_rgb8(0, 0, 0)
        } else {
            Color::TRANSPARENT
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
            render_to_texture_counted(
                &mut renderer,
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
                counters,
                extension,
            )?;
        }
        *seg_count = seg_count.saturating_add(1);
        if is_base {
            ops.push(FrameCompositeOp::BlitOpaque {
                seg_idx,
                scissor: dirty_scissor,
            });
        } else {
            ops.push(FrameCompositeOp::BlitOver {
                seg_idx,
                scissor: dirty_scissor,
            });
        }
        Ok(dc)
    };

    for (idx, item) in items.iter().enumerate() {
        match *item {
            SceneItem::PushLayer {
                clip,
                opacity,
                transform,
            } => push_layer_to_stack(&mut stack, clip, opacity, transform),
            SceneItem::PopLayer => {
                let _ = stack.pop();
            }
            SceneItem::BackdropBlur {
                rect,
                radii,
                sigma,
                tint,
                clip,
            } => {
                let Some(blur_op) = classify_blur_op(&stack, rect, radii, sigma, tint, clip) else {
                    continue;
                };
                // Reserve segment capacity cleanly: if emitting this split plus a future trailing
                // segment would exceed `max_segments`, keep the blur inside the current vector segment.
                let need_new_seg = seg_count == 0 || slice_has_drawable(&items[seg_start..idx]);
                let projected_segs = seg_count + usize::from(need_new_seg);
                let has_more_drawable = slice_has_drawable(&items[idx + 1..]);
                let total_needed = projected_segs + usize::from(has_more_drawable);
                if total_needed > max_segments {
                    continue;
                }
                if need_new_seg {
                    draw_calls = draw_calls.saturating_add(flush_segment(
                        scene,
                        blur,
                        image_cache,
                        missing_font_count,
                        &items[seg_start..idx],
                        &seg_open_layers,
                        &mut seg_count,
                        &mut ops,
                        counters,
                    )?);
                }
                ops.push(FrameCompositeOp::Blur(blur_op));
                seg_start = idx + 1;
                seg_open_layers.clone_from(&stack);
                draw_calls = draw_calls.saturating_add(1);
            }
            _ => {}
        }
    }

    if seg_start < items.len() || seg_count == 0 {
        draw_calls = draw_calls.saturating_add(flush_segment(
            scene,
            blur,
            image_cache,
            missing_font_count,
            &items[seg_start..],
            &seg_open_layers,
            &mut seg_count,
            &mut ops,
            counters,
        )?);
    }

    Ok(PreparedCompositePlan { ops, draw_calls })
}

/// Phase 1 + Phase 2 batched renderer: executes all Forma-owned blits and Dual-Kawase blurs
/// inside 1 `CommandEncoder` and 1 `queue.submit` (`SPEC-V4-06-R2`, Ruling 9).
#[allow(clippy::too_many_arguments)]
pub(crate) fn render_items_with_blur_batched(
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
    dirty_rect: Option<forma_kernel::Rect>,
    extension: &str,
) -> Result<(u32, GpuFrameCounters), FormaError> {
    let dirty_scissor = dirty_rect.and_then(|r| {
        let x0 = (r.x.floor().max(0.0) as u32).min(width);
        let y0 = (r.y.floor().max(0.0) as u32).min(height);
        let x1 = ((r.x + r.width).ceil().max(0.0) as u32).min(width);
        let y1 = ((r.y + r.height).ceil().max(0.0) as u32).min(height);
        (x1 > x0 && y1 > y0).then_some((x0, y0, x1 - x0, y1 - y0))
    });
    let mut counters = GpuFrameCounters::default();
    let plan = prepare_composite_plan(
        scene,
        renderer_mtx,
        blur,
        device,
        queue,
        width,
        height,
        fonts,
        image_cache,
        missing_font_count,
        items,
        dirty_scissor,
        &mut counters,
        extension,
    )?;
    let mut encoder = create_counted_encoder(device, "forma-gpu-frame-enc", &mut counters);
    let overlay_snapshot = blur.overlay_pool.clone();
    let mut blur_slot = 0usize;
    let mut comp_slot = 0usize;
    counters.encoded_blurs_per_frame = blur.encode_all(
        device,
        queue,
        &mut encoder,
        target,
        &overlay_snapshot,
        &plan.ops,
        dirty_rect,
        &mut blur_slot,
        &mut comp_slot,
    );
    submit_counted_encoder(queue, encoder, &mut counters);
    Ok((plan.draw_calls, counters))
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
            damage_offscreen: None,
            staging: None,
            readback: std::sync::Mutex::new(ReadbackCache {
                dirty: false,
                latest: None,
            }),
            last_draw_calls: 0,
            last_frame_counters: GpuFrameCounters::default(),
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

        let (draw_calls, counters) = render_items_with_blur_batched(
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
            None,
            "render-gpu",
        )?;

        self.last_draw_calls = draw_calls;
        self.last_frame_counters = counters;
        let cache = self
            .readback
            .get_mut()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        cache.dirty = true;
        cache.latest = None;
        Ok(())
    }

    fn render_offscreen_damaged(
        &mut self,
        frame: &forma_kernel::RecordedSceneFrame,
        damage: &[forma_kernel::Rect],
    ) -> Result<(), FormaError> {
        let width = u32::from(self.width);
        let height = u32::from(self.height);
        let offscreen_ready = matches!(
            self.offscreen.as_ref(),
            Some(t) if t.width() == width && t.height() == height
        );
        if !offscreen_ready {
            return self.render_offscreen(frame);
        }
        let regions = crate::gpu_window::clipped_damage(damage, width, height);
        let Some((bx, by, bw, bh)) = crate::gpu_window::union_bbox(&regions) else {
            self.last_draw_calls = 0;
            self.last_frame_counters = GpuFrameCounters::default();
            return Ok(());
        };
        let initial_bbox = forma_kernel::Rect {
            x: bx as f32,
            y: by as f32,
            width: bw as f32,
            height: bh as f32,
        };
        let blurs = collect_blur_ops(&frame.items);
        let (expanded_bbox, any_hit) = expand_dirty_for_blurs(initial_bbox, &blurs);
        let offscreen =
            self.offscreen
                .as_ref()
                .cloned()
                .ok_or_else(|| FormaError::CapabilityDenied {
                    extension: String::from("render-gpu"),
                    reason: "offscreen texture missing".to_string(),
                })?;
        if any_hit {
            let (draw_calls, counters) = render_items_with_blur_batched(
                &mut self.scene,
                &self.renderer,
                &mut self.blur,
                &self.device,
                &self.queue,
                &offscreen,
                width,
                height,
                &mut self.fonts,
                &mut self.image_cache,
                &mut self.missing_font_count,
                &frame.items,
                Some(expanded_bbox),
                "render-gpu",
            )?;
            self.last_draw_calls = draw_calls;
            self.last_frame_counters = counters;
        } else {
            let temp = match self.damage_offscreen.as_ref() {
                Some(t) if t.width() == bw && t.height() == bh => t.clone(),
                _ => {
                    let t = crate::common::create_offscreen_texture(
                        &self.device,
                        bw,
                        bh,
                        "forma-gpu-damage-temp",
                    );
                    self.damage_offscreen = Some(t.clone());
                    t
                }
            };
            let view = temp.create_view(&wgpu::TextureViewDescriptor::default());
            let mut child = vello::Scene::new();
            // Keep `skip_blurs = false`: every promoted blur has `eff ⊂ halo` disjoint from `bbox`
            // (so it is clipped out by `(0, 0, bw, bh)`), while non-promoted fallback blurs
            // (translucent/rotated/distinct rounded-in-rounded) must still paint their tinted rect.
            let draw_calls = encode_items_with_bounds_inner(
                &mut child,
                &frame.items,
                (f64::from(width), f64::from(height)),
                &mut self.fonts,
                &mut self.image_cache,
                &mut self.missing_font_count,
                0,
                false,
            );
            self.scene.reset();
            {
                use vello::kurbo::{Affine, Rect as KRect};
                use vello::peniko::{BlendMode, Compose, Fill, Mix};
                self.scene.push_layer(
                    Fill::NonZero,
                    BlendMode::new(Mix::Normal, Compose::SrcOver),
                    1.0,
                    Affine::IDENTITY,
                    &KRect::new(0.0, 0.0, f64::from(bw), f64::from(bh)),
                );
                // `push_layer`'s transform only applies to the clip shape in vello 0.9; use `append`
                // to translate all child draw commands and nested clips into `(bw, bh)` local space.
                self.scene.append(
                    &child,
                    Some(Affine::translate((-f64::from(bx), -f64::from(by)))),
                );
                self.scene.pop_layer();
            }
            let mut counters = GpuFrameCounters::default();
            {
                use vello::peniko::Color;
                let mut renderer =
                    self.renderer
                        .lock()
                        .map_err(|_| FormaError::CapabilityDenied {
                            extension: String::from("render-gpu"),
                            reason: "renderer mutex poisoned".to_string(),
                        })?;
                self.image_cache
                    .mark_all_dirty_if_patchless(&self.scene, &mut renderer);
                render_to_texture_counted(
                    &mut renderer,
                    &self.device,
                    &self.queue,
                    &self.scene,
                    &view,
                    &vello::RenderParams {
                        base_color: Color::from_rgb8(0, 0, 0),
                        width: bw,
                        height: bh,
                        antialiasing_method: vello::AaConfig::Area,
                    },
                    &mut counters,
                    "render-gpu",
                )?;
            }
            let mut encoder =
                create_counted_encoder(&self.device, "forma-gpu-frame-damaged", &mut counters);
            crate::gpu_window::copy_region_at(
                &mut encoder,
                &temp,
                (0, 0),
                &offscreen,
                (bx, by),
                (bw, bh),
            );
            submit_counted_encoder(&self.queue, encoder, &mut counters);
            self.last_draw_calls = draw_calls;
            self.last_frame_counters = counters;
        }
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
    /// Live `wgpu` GPU bytes allocated by offscreen, damage, staging, and Dual-Kawase blur resources.
    #[must_use]
    pub fn allocated_bytes(&self) -> u64 {
        let offscreen = self.offscreen.as_ref().map_or(0u64, |t| {
            crate::cache::rgba8_texture_bytes(t.width(), t.height()) as u64
        });
        let damage = self.damage_offscreen.as_ref().map_or(0u64, |t| {
            crate::cache::rgba8_texture_bytes(t.width(), t.height()) as u64
        });
        let staging = self.staging.as_ref().map_or(0u64, wgpu::Buffer::size);
        offscreen
            .saturating_add(damage)
            .saturating_add(staging)
            .saturating_add(self.blur.allocated_bytes())
    }

    /// Actual GPU pass/submit counters from the most recently submitted frame (`SPEC-V4-06-R2`, Ruling 9).
    #[must_use]
    pub fn last_frame_counters(&self) -> GpuFrameCounters {
        self.last_frame_counters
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
        damage: &[forma_kernel::Rect],
    ) -> Result<forma_kernel::FrameStats, FormaError> {
        self.render_offscreen_damaged(frame, damage)?;
        Ok(forma_kernel::FrameStats {
            raster_time_ns: 0,
            draw_calls: self.last_draw_calls,
            gpu_time_ns: 0,
        })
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
        let mut blur_slot = 0usize;
        let mut comp_slot = 0usize;
        let mut encoder = gpu
            .device
            .create_command_encoder(&wgpu::CommandEncoderDescriptor {
                label: Some("dk-alpha-test-enc"),
            });
        let encoded = blur.encode_all(
            &gpu.device,
            &gpu.queue,
            &mut encoder,
            &target,
            &[],
            &[crate::dual_kawase::FrameCompositeOp::Blur(
                crate::dual_kawase::BlurOp {
                    rect: Rect {
                        x: 0.0,
                        y: 0.0,
                        width: 16.0,
                        height: 16.0,
                    },
                    radii: [0.0; 4],
                    sigma: 4.0,
                    tint: [0, 0, 0, 0],
                    clip: None,
                    depth: 0,
                },
            )],
            None,
            &mut blur_slot,
            &mut comp_slot,
        );
        assert_eq!(encoded, 1);
        gpu.queue.submit([encoder.finish()]);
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
        // Static zero-initialized 32 B `blit_ubo` is allocated once in `DualKawasePipelines::new`.
        assert_eq!(gpu.allocated_bytes(), 32);
        assert_eq!(gpu.gpu_memory_bytes(), Some(32));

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

    #[test]
    fn three_blurs_including_nested_encode_in_single_command_encoder() {
        use forma_kernel::{
            Affine2D, RecordedSceneFrame, Rect, RenderBackend, RoundedClip, SceneItem,
        };

        if !super::gpu_available() {
            eprintln!(
                "PENDING-HARDWARE-GPU: skipping three_blurs_including_nested_encode_in_single_command_encoder"
            );
            return;
        }
        let mut bg_items = Vec::new();
        // High-contrast 8x8 checkerboard across the entire 256x256 canvas, including behind nested PushLayer.
        for row in 0..32u32 {
            for col in 0..32u32 {
                let c = if (row + col) % 2 == 0 { 240u8 } else { 16u8 };
                bg_items.push(SceneItem::Rect {
                    rect: Rect {
                        x: (col * 8) as f32,
                        y: (row * 8) as f32,
                        width: 8.0,
                        height: 8.0,
                    },
                    rgba: [c, c, c, 255],
                    clip: None,
                });
            }
        }
        let raw_frame = RecordedSceneFrame {
            frame_index: 0,
            items: bg_items.clone(),
        };

        let mut items = bg_items;
        // Top-level blur 1 (sigma=20 -> 5 down + 5 up = 10 passes)
        items.push(SceneItem::BackdropBlur {
            rect: Rect {
                x: 8.0,
                y: 8.0,
                width: 64.0,
                height: 64.0,
            },
            radii: [4.0; 4],
            sigma: 20.0,
            tint: [255, 255, 255, 16],
            clip: None,
        });
        // Interleaved vector rect between Blur 1 and Blur 2 proves real painter's-order
        // segmentation (`BlitOpaque(seg0) -> Blur(1) -> BlitOver(seg1) -> Blur(2) -> Blur(3)`)
        // and proves `vello_internal_submits_per_frame` is honestly counted (2, not hardcoded 1).
        items.push(SceneItem::Rect {
            rect: Rect {
                x: 220.0,
                y: 12.0,
                width: 8.0,
                height: 8.0,
            },
            rgba: [0, 220, 120, 255],
            clip: None,
        });
        // Top-level blur 2 (sigma=20 -> 10 passes; together > old 16-slot UBO ring!)
        items.push(SceneItem::BackdropBlur {
            rect: Rect {
                x: 80.0,
                y: 8.0,
                width: 64.0,
                height: 64.0,
            },
            radii: [4.0; 4],
            sigma: 20.0,
            tint: [255, 255, 255, 16],
            clip: None,
        });
        // Nested blur 3 inside a rounded-clip translated PushLayer (sigma=20 -> 10 passes; 30 total!)
        // Blur rect (20,20,64,64) fits inside parent rounded clip (0,0,104,104,r=12) corners.
        items.push(SceneItem::PushLayer {
            clip: Some(RoundedClip {
                rect: Rect {
                    x: 0.0,
                    y: 0.0,
                    width: 104.0,
                    height: 104.0,
                },
                radii: [12.0; 4],
            }),
            opacity: 1.0,
            transform: Affine2D([1.0, 0.0, 0.0, 1.0, 128.0, 128.0]),
        });
        items.push(SceneItem::BackdropBlur {
            rect: Rect {
                x: 20.0,
                y: 20.0,
                width: 64.0,
                height: 64.0,
            },
            radii: [0.0; 4],
            sigma: 20.0,
            tint: [255, 255, 255, 16],
            clip: None,
        });
        items.push(SceneItem::PopLayer);

        let mut gpu = super::GpuBackend::new(256, 256).expect("device");
        gpu.submit_frame(&raw_frame).expect("raw frame");
        let raw_px = gpu.readback_rgba(None).expect("raw rb");

        let region_var = |buf: &forma_kernel::PixelBuffer, x0: u32, y0: u32, x1: u32, y1: u32| {
            let mut vals = Vec::new();
            for y in y0..y1 {
                for x in x0..x1 {
                    let i = ((y * buf.width + x) * 4) as usize;
                    vals.push(f64::from(buf.rgba[i]));
                }
            }
            let mean = vals.iter().sum::<f64>() / vals.len() as f64;
            let var = vals.iter().map(|v| (v - mean).powi(2)).sum::<f64>() / vals.len() as f64;
            (mean, var)
        };
        let (_raw_nested_mean, raw_nested_var) = region_var(&raw_px, 156, 156, 204, 204);

        let mut vello_submits_seen = 0u32;
        for frame_index in 1..=1000u64 {
            let frame = RecordedSceneFrame {
                frame_index,
                items: items.clone(),
            };
            gpu.submit_frame(&frame).expect("stress frame");
            let counters = gpu.last_frame_counters();
            assert_eq!(
                counters.command_encoders_per_frame, 1,
                "frame {frame_index} created {} Forma command encoders",
                counters.command_encoders_per_frame
            );
            assert_eq!(
                counters.queue_submits_per_frame, 1,
                "frame {frame_index} issued {} Forma queue submits",
                counters.queue_submits_per_frame
            );
            assert_eq!(
                counters.encoded_blurs_per_frame, 3,
                "frame {frame_index} encoded {} blurs",
                counters.encoded_blurs_per_frame
            );
            assert_eq!(
                counters.vello_internal_submits_per_frame, 2,
                "expected honest vello internal submit count == 2 (seg0 + interleaved seg1), got {}",
                counters.vello_internal_submits_per_frame
            );
            vello_submits_seen = counters.vello_internal_submits_per_frame;
        }
        eprintln!(
            "W41-T2 1000-frame counters: forma_encoders=1 forma_submits=1 encoded_blurs=3 vello_internal_submits={vello_submits_seen}"
        );

        let blur_px = gpu.readback_rgba(None).expect("blur rb");
        let (nested_mean, nested_var) = region_var(&blur_px, 156, 156, 204, 204);
        assert!(
            nested_var < raw_nested_var * 0.25,
            "nested blur variance ({nested_var}) must drop steeply vs raw ({raw_nested_var})"
        );
        assert!(
            nested_mean > 40.0 && nested_mean < 220.0,
            "nested blur mean={nested_mean} must preserve blurred checkerboard luminance"
        );
        // Outside parent rounded clip (e.g., top-left corner outside r=12 of (128,128,104,104)) stays identical to raw.
        let corner_idx = ((129 * blur_px.width + 129) * 4) as usize;
        assert_eq!(
            &blur_px.rgba[corner_idx..corner_idx + 4],
            &raw_px.rgba[corner_idx..corner_idx + 4],
            "pixel outside rounded parent clip must remain unblurred"
        );
        // Interleaved seg1 rect survived painter's-order BlitOver.
        let seg1_idx = ((16 * blur_px.width + 224) * 4) as usize;
        assert_eq!(&blur_px.rgba[seg1_idx..seg1_idx + 4], &[0, 220, 120, 255]);
    }

    #[test]
    fn dirty_rect_outside_blur_halo_skips_blur_passes() {
        use forma_kernel::{RecordedSceneFrame, Rect, RenderBackend, SceneItem};

        assert_eq!(crate::dual_kawase::dual_kawase_halo_px(20.0), 202.0);
        assert!(crate::dual_kawase::dual_kawase_halo_px(20.0) >= 160.0);
        assert_eq!(crate::dual_kawase::dual_kawase_halo_px(4.0), 7.0);

        let b1 = crate::dual_kawase::BlurOp {
            rect: Rect {
                x: 10.0,
                y: 10.0,
                width: 40.0,
                height: 40.0,
            },
            radii: [0.0; 4],
            sigma: 4.0,
            tint: [255, 255, 255, 16],
            clip: None,
            depth: 0,
        };
        let b2 = crate::dual_kawase::BlurOp {
            rect: Rect {
                x: 54.0,
                y: 10.0,
                width: 40.0,
                height: 40.0,
            },
            radii: [0.0; 4],
            sigma: 4.0,
            tint: [255, 255, 255, 16],
            clip: None,
            depth: 0,
        };
        // Disjoint rect outside 7px halo of b1 and b2.
        let (exp_miss, hit_miss) = super::expand_dirty_for_blurs(
            Rect {
                x: 200.0,
                y: 200.0,
                width: 16.0,
                height: 16.0,
            },
            &[b1, b2],
        );
        assert!(!hit_miss);
        assert_eq!(exp_miss.x, 200.0);

        // Rect at x=52 hits b1 halo (50+7=57) and b2 halo (54-7=47), transitively pulling both blurs.
        let (exp_chain, hit_chain) = super::expand_dirty_for_blurs(
            Rect {
                x: 52.0,
                y: 20.0,
                width: 16.0,
                height: 16.0,
            },
            &[b1, b2],
        );
        assert!(hit_chain);
        assert!(exp_chain.x <= 10.0 && exp_chain.x + exp_chain.width >= 94.0);

        let _adapter = crate::common::assert_gpu_adapter_available(
            "dirty_rect_outside_blur_halo_skips_blur_passes",
        );
        let mut gpu = super::GpuBackend::new(256, 256).expect("device");
        let base_items = vec![
            SceneItem::Rect {
                rect: Rect {
                    x: 0.0,
                    y: 0.0,
                    width: 256.0,
                    height: 256.0,
                },
                rgba: [20, 40, 80, 255],
                clip: None,
            },
            SceneItem::BackdropBlur {
                rect: Rect {
                    x: 10.0,
                    y: 10.0,
                    width: 40.0,
                    height: 40.0,
                },
                radii: [0.0; 4],
                sigma: 4.0,
                tint: [255, 255, 255, 32],
                clip: None,
            },
        ];
        gpu.submit_frame(&RecordedSceneFrame {
            frame_index: 0,
            items: base_items.clone(),
        })
        .expect("initial full frame");
        let before = gpu.readback_rgba(None).expect("before rb");

        // Update far pixel outside blur halo -> 0 blurs encoded, outside unchanged.
        let mut updated_far = base_items.clone();
        updated_far.push(SceneItem::Rect {
            rect: Rect {
                x: 200.0,
                y: 200.0,
                width: 16.0,
                height: 16.0,
            },
            rgba: [255, 0, 0, 255],
            clip: None,
        });
        gpu.submit_frame_damaged(
            &RecordedSceneFrame {
                frame_index: 1,
                items: updated_far,
            },
            &[Rect {
                x: 200.0,
                y: 200.0,
                width: 16.0,
                height: 16.0,
            }],
        )
        .expect("damaged outside halo");
        let far_counters = gpu.last_frame_counters();
        assert_eq!(far_counters.encoded_blurs_per_frame, 0);
        assert_eq!(far_counters.command_encoders_per_frame, 1);
        assert_eq!(far_counters.queue_submits_per_frame, 1);
        let after_far = gpu.readback_rgba(None).expect("after far rb");
        let hit_idx = ((208 * 256 + 208) * 4) as usize;
        assert_eq!(&after_far.rgba[hit_idx..hit_idx + 4], &[255, 0, 0, 255]);
        let miss_idx = ((20 * 256 + 20) * 4) as usize;
        assert_eq!(
            &after_far.rgba[miss_idx..miss_idx + 4],
            &before.rgba[miss_idx..miss_idx + 4]
        );

        // Update rect at (52, 20, 16, 16) inside 7px halo of blur at (10,10,40,40) -> 1 blur encoded, far untouched.
        let mut updated_halo = base_items;
        updated_halo.push(SceneItem::Rect {
            rect: Rect {
                x: 52.0,
                y: 20.0,
                width: 16.0,
                height: 16.0,
            },
            rgba: [0, 255, 0, 255],
            clip: None,
        });
        gpu.submit_frame_damaged(
            &RecordedSceneFrame {
                frame_index: 2,
                items: updated_halo,
            },
            &[Rect {
                x: 52.0,
                y: 20.0,
                width: 16.0,
                height: 16.0,
            }],
        )
        .expect("damaged inside halo");
        let halo_counters = gpu.last_frame_counters();
        assert_eq!(halo_counters.encoded_blurs_per_frame, 1);
        assert_eq!(halo_counters.command_encoders_per_frame, 1);
        assert_eq!(halo_counters.queue_submits_per_frame, 1);
        let after_halo = gpu.readback_rgba(None).expect("after halo rb");
        assert_eq!(
            &after_halo.rgba[hit_idx..hit_idx + 4],
            &after_far.rgba[hit_idx..hit_idx + 4],
            "seg0 must respect expanded_bbox scissor and preserve untouched far pixels"
        );
    }

    #[test]
    fn damaged_frame_preserves_fallback_backdrop_blur() {
        use forma_kernel::{
            Affine2D, RecordedSceneFrame, Rect, RenderBackend, RoundedClip, SceneItem,
        };

        let _adapter = crate::common::assert_gpu_adapter_available(
            "damaged_frame_preserves_fallback_backdrop_blur",
        );
        let mut gpu = super::GpuBackend::new(128, 128).expect("device");
        let fallback_items = vec![
            SceneItem::Rect {
                rect: Rect {
                    x: 0.0,
                    y: 0.0,
                    width: 128.0,
                    height: 128.0,
                },
                rgba: [20, 40, 80, 255],
                clip: None,
            },
            // Translucent PushLayer forces `classify_blur_op` to return `None` (tinted rounded-rect fallback).
            SceneItem::PushLayer {
                clip: Some(RoundedClip {
                    rect: Rect {
                        x: 16.0,
                        y: 16.0,
                        width: 64.0,
                        height: 64.0,
                    },
                    radii: [8.0; 4],
                }),
                opacity: 0.5,
                transform: Affine2D([1.0, 0.0, 0.0, 1.0, 0.0, 0.0]),
            },
            SceneItem::BackdropBlur {
                rect: Rect {
                    x: 24.0,
                    y: 24.0,
                    width: 48.0,
                    height: 48.0,
                },
                radii: [4.0; 4],
                sigma: 8.0,
                tint: [220, 120, 40, 180],
                clip: None,
            },
            SceneItem::PopLayer,
        ];
        gpu.submit_frame(&RecordedSceneFrame {
            frame_index: 0,
            items: fallback_items.clone(),
        })
        .expect("full frame");
        let full_px = gpu.readback_rgba(None).expect("full rb");

        let damage = [Rect {
            x: 24.0,
            y: 24.0,
            width: 48.0,
            height: 48.0,
        }];
        gpu.submit_frame_damaged(
            &RecordedSceneFrame {
                frame_index: 1,
                items: fallback_items,
            },
            &damage,
        )
        .expect("damaged fallback blur frame");
        let counters = gpu.last_frame_counters();
        assert_eq!(counters.encoded_blurs_per_frame, 0);
        assert_eq!(counters.command_encoders_per_frame, 1);
        assert_eq!(counters.queue_submits_per_frame, 1);
        assert_eq!(counters.vello_internal_submits_per_frame, 1);

        let damaged_px = gpu.readback_rgba(None).expect("damaged rb");
        let idx = ((48 * 128 + 48) * 4) as usize;
        assert_ne!(
            &damaged_px.rgba[idx..idx + 4],
            &[20, 40, 80, 255],
            "fallback BackdropBlur must not be erased to raw background on damaged frames"
        );
        assert_eq!(
            &damaged_px.rgba[idx..idx + 4],
            &full_px.rgba[idx..idx + 4],
            "damaged fallback BackdropBlur pixel must match full-frame fallback render"
        );
    }
}
