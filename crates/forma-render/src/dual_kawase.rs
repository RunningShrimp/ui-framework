//! Dual-Kawase 多级降/升采样模糊管线（`SPEC-V3-01-R4`, `SPEC-V4-06-R2`）。
//!
//! 供离屏 [`super::gpu::GpuBackend`] 与窗口 [`super::gpu_window::GpuWindowBackend`]
//! 复用同一套 WGSL 着色器、双 bank 乒乓 `(width, height, level, bank)` 纹理池、
//! 有界分段 `overlay_pool` 与单 `CommandEncoder` 编排入口 [`DualKawasePipelines::encode_all`]。

use crate::cache::{ByteBudgetLru, DEFAULT_BLUR_POOL_BUDGET_BYTES, rgba8_texture_bytes};

/// Per-frame hard cap for blur uniform slots (grow-on-demand, zero modulo wrap; 32 B/UBO = 8 KiB).
const MAX_BLUR_UNIFORM_BUFFERS_PER_FRAME: usize = 256;

/// Per-frame hard cap for composite uniform slots (grow-on-demand, zero modulo wrap; 64 B/UBO = 4 KiB).
const MAX_COMP_UNIFORM_BUFFERS_PER_FRAME: usize = 64;

/// Hard cap on simultaneously buffered vector overlay segments per frame.
pub(crate) const MAX_OVERLAY_SEGMENTS: usize = 8;

/// Byte budget capping resident segment overlay textures (`64 MiB`).
pub(crate) const DEFAULT_OVERLAY_POOL_BUDGET_BYTES: usize = 64 * 1024 * 1024;

/// Blur composite descriptor consumed by [`DualKawasePipelines::encode_all`].
#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) struct BlurOp {
    pub(crate) rect: forma_kernel::Rect,
    pub(crate) radii: [f32; 4],
    pub(crate) sigma: f32,
    pub(crate) tint: [u8; 4],
    pub(crate) clip: Option<forma_kernel::Rect>,
    /// `0` = top-level, `>= 1` = nested (selects ping-pong bank `(depth & 1) as u8`).
    pub(crate) depth: u32,
}

/// Ordered external-texture composite descriptor consumed by [`DualKawasePipelines::encode_all`].
#[derive(Clone, Debug, PartialEq)]
pub(crate) struct ExternalTextureOp {
    pub(crate) view_id: forma_kernel::NativeViewId,
    pub(crate) rect: forma_kernel::Rect,
    pub(crate) clip_rect: forma_kernel::Rect,
    pub(crate) clip_radius: f32,
    pub(crate) occluding_rects: Vec<forma_kernel::Rect>,
}

/// Ordered wide-gamut / HDR rounded rectangle descriptor for `Rgba16Float` targets.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) struct WideRectOp {
    pub(crate) rect: forma_kernel::Rect,
    pub(crate) radii: [f32; 4],
    pub(crate) color: forma_kernel::WideColor,
    pub(crate) clip: forma_kernel::Rect,
}

/// Ordered GPU composite op executed inside the single Forma `CommandEncoder`.
#[derive(Clone, Debug, PartialEq)]
pub(crate) enum FrameCompositeOp {
    /// Base vector segment (`seg0`): replaces target (`blend: None`, optional dirty scissor).
    BlitOpaque {
        seg_idx: usize,
        scissor: Option<(u32, u32, u32, u32)>,
    },
    /// Subsequent vector segment (`seg1..`): straight-alpha `SrcOver`.
    BlitOver {
        seg_idx: usize,
        scissor: Option<(u32, u32, u32, u32)>,
    },
    /// Dual-Kawase backdrop blur sampling the composited target at this point in draw order.
    Blur(BlurOp),
    /// Direct zero-copy external GPU texture composite (`SPEC-V5-06-R2`).
    ExternalTexture(ExternalTextureOp),
    /// Coalesced batch of adjacent `SceneItem::WideRect` draws on `Rgba16Float` targets.
    WideRectBatch { start: usize, len: usize },
}

/// 将 `blur_sigma` 映射为 Dual-Kawase 降/升采样迭代级数（夹取 `1..=5`；SPEC-V3-01-R4）。
#[must_use]
pub(crate) fn dual_kawase_iterations(sigma: f32) -> u32 {
    if !sigma.is_finite() || sigma <= 0.0 {
        return 1;
    }
    (sigma / 4.0).ceil().clamp(1.0, 5.0) as u32
}

#[inline]
fn dual_kawase_offset(sigma: f32, iterations: u32) -> f32 {
    if sigma.is_finite() && sigma > 0.0 {
        (sigma / f32::from(iterations as u16) * 0.5).clamp(0.5, 4.0)
    } else {
        0.0
    }
}

/// Exact Dual-Kawase support radius in pixels: `(2.5 * offset + 1.5) * (2^k - 1)`.
///
/// - `sigma = 4.0` (`k = 1, offset = 2.0`): `6.5 -> 7.0 px`
/// - `sigma = 20.0` (`k = 5, offset = 2.0`): `201.5 -> 202.0 px`
/// - `sigma = 100.0` (`k = 5, offset = 4.0`): `356.5 -> 357.0 px`
#[must_use]
pub(crate) fn dual_kawase_halo_px(sigma: f32) -> f32 {
    let k = dual_kawase_iterations(sigma);
    let offset = dual_kawase_offset(sigma, k);
    let scale = ((1u32 << k) - 1) as f32;
    ((2.5 * offset + 1.5) * scale).ceil().max(2.0)
}

const DUAL_KAWASE_WGSL: &str = r#"
struct VsOut {
    @builtin(position) pos: vec4<f32>,
    @location(0) uv: vec2<f32>,
};

@vertex
fn vs_main(@builtin(vertex_index) idx: u32) -> VsOut {
    var out: VsOut;
    let x = f32((idx << 1u) & 2u) * 2.0 - 1.0;
    let y = f32(idx & 2u) * 2.0 - 1.0;
    out.pos = vec4<f32>(x, y, 0.0, 1.0);
    out.uv = vec2<f32>(x * 0.5 + 0.5, 1.0 - (y * 0.5 + 0.5));
    return out;
}

struct BlurParams {
    halfpixel: vec2<f32>,
    offset: f32,
    _pad: f32,
    uv_bounds: vec4<f32>,
};

@group(0) @binding(0) var src_tex: texture_2d<f32>;
@group(0) @binding(1) var src_samp: sampler;
@group(0) @binding(2) var<uniform> params: BlurParams;

fn clamped_sample(uv: vec2<f32>) -> vec4<f32> {
    return textureSample(src_tex, src_samp, clamp(uv, params.uv_bounds.xy, params.uv_bounds.zw));
}

@fragment
fn fs_downsample(in: VsOut) -> @location(0) vec4<f32> {
    let hp = params.halfpixel * params.offset;
    var sum = clamped_sample(in.uv) * 4.0;
    sum += clamped_sample(in.uv - hp);
    sum += clamped_sample(in.uv + hp);
    sum += clamped_sample(in.uv + vec2<f32>(hp.x, -hp.y));
    sum += clamped_sample(in.uv - vec2<f32>(hp.x, -hp.y));
    return sum / 8.0;
}

@fragment
fn fs_upsample(in: VsOut) -> @location(0) vec4<f32> {
    let hp = params.halfpixel * params.offset;
    var sum = clamped_sample(in.uv + vec2<f32>(-hp.x * 2.0, 0.0));
    sum += clamped_sample(in.uv + vec2<f32>(-hp.x, hp.y)) * 2.0;
    sum += clamped_sample(in.uv + vec2<f32>(0.0, hp.y * 2.0));
    sum += clamped_sample(in.uv + vec2<f32>(hp.x, hp.y)) * 2.0;
    sum += clamped_sample(in.uv + vec2<f32>(hp.x * 2.0, 0.0));
    sum += clamped_sample(in.uv + vec2<f32>(hp.x, -hp.y)) * 2.0;
    sum += clamped_sample(in.uv + vec2<f32>(0.0, -hp.y * 2.0));
    sum += clamped_sample(in.uv + vec2<f32>(-hp.x, -hp.y)) * 2.0;
    return sum / 12.0;
}

@fragment
fn fs_blit(in: VsOut) -> @location(0) vec4<f32> {
    return textureSample(src_tex, src_samp, in.uv);
}

@fragment
fn fs_blit_srgb_to_linear_p3(in: VsOut) -> @location(0) vec4<f32> {
    let c = textureSample(src_tex, src_samp, in.uv);
    return vec4<f32>(linear_srgb_to_linear_p3(srgb_to_linear3(c.rgb)), c.a);
}

struct CompositeParams {
    rect: vec4<f32>,
    radii: vec4<f32>,
    clip: vec4<f32>,
    tint: vec4<f32>,
};

@group(0) @binding(2) var<uniform> comp: CompositeParams;
@group(0) @binding(3) var orig_tex: texture_2d<f32>;

fn rrect_coverage(px: vec2<f32>, rect: vec4<f32>, radii: vec4<f32>) -> f32 {
    let half_size = rect.zw * 0.5;
    let q = px - (rect.xy + half_size);
    let max_r = max(min(half_size.x, half_size.y), 0.0);
    var r = radii.x;
    if q.x >= 0.0 && q.y < 0.0 {
        r = radii.y;
    } else if q.x >= 0.0 && q.y >= 0.0 {
        r = radii.z;
    } else if q.x < 0.0 && q.y >= 0.0 {
        r = radii.w;
    }
    r = clamp(r, 0.0, max_r);
    let d = abs(q) - (half_size - vec2<f32>(r, r));
    let outside = length(max(d, vec2<f32>(0.0, 0.0)));
    let inside = min(max(d.x, d.y), 0.0);
    let sd = outside + inside - r;
    return clamp(0.5 - sd, 0.0, 1.0);
}

@fragment
fn fs_composite(in: VsOut) -> @location(0) vec4<f32> {
    let p = in.pos.xy;
    if p.x < comp.clip.x || p.y < comp.clip.y || p.x > comp.clip.z || p.y > comp.clip.w {
        discard;
    }
    let cov = rrect_coverage(p, comp.rect, comp.radii);
    if cov <= 0.0 {
        discard;
    }
    let blurred = textureSample(src_tex, src_samp, in.uv);
    let dims = vec2<i32>(textureDimensions(orig_tex));
    let coord = clamp(vec2<i32>(floor(p)), vec2<i32>(0), dims - vec2<i32>(1));
    let orig = textureLoad(orig_tex, coord, 0);
    let tint_a = comp.tint.a;
    let out_pm = comp.tint.rgb * tint_a + blurred.rgb * (1.0 - tint_a);
    let out_a = tint_a + blurred.a * (1.0 - tint_a);
    // Lerp directly against the pre-blur snapshot by rounded-rect coverage so
    // translucent glass does not double-blend sharp unblurred pixels underneath.
    let inv = 1.0 - cov;
    return vec4<f32>(out_pm * cov + orig.rgb * inv, out_a * cov + orig.a * inv);
}
"#;

#[inline]
fn clear_texture_once(encoder: &mut wgpu::CommandEncoder, texture: &wgpu::Texture) {
    // Use a 1-time LoadOp::Clear render pass instead of `encoder.clear_texture` because
    // `wgpu::Features::CLEAR_TEXTURE` is not enabled on `GpuBackend` / `GpuWindowBackend`.
    let view = texture.create_view(&wgpu::TextureViewDescriptor::default());
    let _rpass = encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
        label: Some("forma-dk-init-clear"),
        color_attachments: &[Some(wgpu::RenderPassColorAttachment {
            view: &view,
            depth_slice: None,
            resolve_target: None,
            ops: wgpu::Operations {
                load: wgpu::LoadOp::Clear(wgpu::Color::TRANSPARENT),
                store: wgpu::StoreOp::Store,
            },
        })],
        depth_stencil_attachment: None,
        timestamp_writes: None,
        occlusion_query_set: None,
        multiview_mask: None,
    });
}

#[inline]
fn clamp_pixel_rect(
    x0: f32,
    y0: f32,
    x1: f32,
    y1: f32,
    w: u32,
    h: u32,
) -> Option<(u32, u32, u32, u32)> {
    let ix0 = (x0.floor().max(0.0) as u32).min(w);
    let iy0 = (y0.floor().max(0.0) as u32).min(h);
    let ix1 = (x1.ceil().max(0.0) as u32).min(w);
    let iy1 = (y1.ceil().max(0.0) as u32).min(h);
    (ix1 > ix0 && iy1 > iy0).then_some((ix0, iy0, ix1, iy1))
}

#[inline]
fn uv_bounds_for_rect(rect: (u32, u32, u32, u32), w: u32, h: u32) -> [f32; 4] {
    let fw = w.max(1) as f32;
    let fh = h.max(1) as f32;
    let min_u = (rect.0 as f32 + 0.5) / fw;
    let min_v = (rect.1 as f32 + 0.5) / fh;
    let max_u = (rect.2 as f32 - 0.5).max(rect.0 as f32 + 0.5) / fw;
    let max_v = (rect.3 as f32 - 0.5).max(rect.1 as f32 + 0.5) / fh;
    [min_u, min_v, max_u, max_v]
}

/// 可复用的 Dual-Kawase 模糊与分段合成管线集合。
pub(crate) struct DualKawasePipelines {
    target_format: wgpu::TextureFormat,
    sampler: wgpu::Sampler,
    blur_bgl: wgpu::BindGroupLayout,
    comp_bgl: wgpu::BindGroupLayout,
    downsample: wgpu::RenderPipeline,
    upsample: wgpu::RenderPipeline,
    blit_opaque: wgpu::RenderPipeline,
    blit_over: wgpu::RenderPipeline,
    composite: wgpu::RenderPipeline,
    /// Two-level ping-pong LRU mip pool keyed by `(width, height, level, bank)`.
    pool: ByteBudgetLru<(u32, u32, u32, u8), wgpu::Texture>,
    /// Bounded vector overlay textures rendered by `vello` before Forma's single encoder.
    /// Always `Rgba8Unorm | STORAGE_BINDING` because `vello 0.9.0` cannot render `Rgba16Float`.
    pub(crate) overlay_pool: Vec<wgpu::Texture>,
    /// Pre-blur target snapshots for bank `0` (top-level/even) and bank `1` (nested/odd).
    orig_tex: [Option<wgpu::Texture>; 2],
    /// Grow-on-demand per-frame blur UBO slots (`32 B` each, zero modulo wrap).
    blur_uniforms: Vec<wgpu::Buffer>,
    /// Grow-on-demand per-frame composite UBO slots (`64 B` each, zero modulo wrap).
    comp_uniforms: Vec<wgpu::Buffer>,
    /// Static zero-initialized `32 B` UBO dedicated to segment blits so blits never touch blur slots.
    blit_ubo: wgpu::Buffer,
}

/// Counts of composite ops actually encoded into the caller's `CommandEncoder`.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(crate) struct EncodeAllCounts {
    pub(crate) blurs: u32,
    pub(crate) ext_textures: u32,
    pub(crate) wide_rects: u32,
}

impl DualKawasePipelines {
    /// 构建针对 `Rgba8Unorm` 目标的 Dual-Kawase 管线。
    #[cfg(test)]
    pub(crate) fn new(device: &wgpu::Device) -> Self {
        Self::new_for_format(device, wgpu::TextureFormat::Rgba8Unorm)
    }

    /// 构建针对指定目标格式（`Rgba8Unorm` 或 `Rgba16Float`）的 Dual-Kawase 管线。
    pub(crate) fn new_for_format(
        device: &wgpu::Device,
        target_format: wgpu::TextureFormat,
    ) -> Self {
        let source = format!("{}\n{}", crate::common::COLOR_MATH_WGSL, DUAL_KAWASE_WGSL);
        let shader = device.create_shader_module(wgpu::ShaderModuleDescriptor {
            label: Some("forma-dual-kawase-shader"),
            source: wgpu::ShaderSource::Wgsl(source.into()),
        });
        let sampler = device.create_sampler(&wgpu::SamplerDescriptor {
            label: Some("forma-dual-kawase-sampler"),
            address_mode_u: wgpu::AddressMode::ClampToEdge,
            address_mode_v: wgpu::AddressMode::ClampToEdge,
            address_mode_w: wgpu::AddressMode::ClampToEdge,
            mag_filter: wgpu::FilterMode::Linear,
            min_filter: wgpu::FilterMode::Linear,
            mipmap_filter: wgpu::MipmapFilterMode::Linear,
            ..Default::default()
        });
        let make_bgl = |label, min_binding_size| {
            device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
                label: Some(label),
                entries: &[
                    wgpu::BindGroupLayoutEntry {
                        binding: 0,
                        visibility: wgpu::ShaderStages::FRAGMENT,
                        ty: wgpu::BindingType::Texture {
                            sample_type: wgpu::TextureSampleType::Float { filterable: true },
                            view_dimension: wgpu::TextureViewDimension::D2,
                            multisampled: false,
                        },
                        count: None,
                    },
                    wgpu::BindGroupLayoutEntry {
                        binding: 1,
                        visibility: wgpu::ShaderStages::FRAGMENT,
                        ty: wgpu::BindingType::Sampler(wgpu::SamplerBindingType::Filtering),
                        count: None,
                    },
                    wgpu::BindGroupLayoutEntry {
                        binding: 2,
                        visibility: wgpu::ShaderStages::FRAGMENT,
                        ty: wgpu::BindingType::Buffer {
                            ty: wgpu::BufferBindingType::Uniform,
                            has_dynamic_offset: false,
                            min_binding_size: core::num::NonZeroU64::new(min_binding_size),
                        },
                        count: None,
                    },
                ],
            })
        };
        let blur_bgl = make_bgl("forma-dual-kawase-blur-bgl", 32);
        let comp_bgl = device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
            label: Some("forma-dual-kawase-comp-bgl"),
            entries: &[
                wgpu::BindGroupLayoutEntry {
                    binding: 0,
                    visibility: wgpu::ShaderStages::FRAGMENT,
                    ty: wgpu::BindingType::Texture {
                        sample_type: wgpu::TextureSampleType::Float { filterable: true },
                        view_dimension: wgpu::TextureViewDimension::D2,
                        multisampled: false,
                    },
                    count: None,
                },
                wgpu::BindGroupLayoutEntry {
                    binding: 1,
                    visibility: wgpu::ShaderStages::FRAGMENT,
                    ty: wgpu::BindingType::Sampler(wgpu::SamplerBindingType::Filtering),
                    count: None,
                },
                wgpu::BindGroupLayoutEntry {
                    binding: 2,
                    visibility: wgpu::ShaderStages::FRAGMENT,
                    ty: wgpu::BindingType::Buffer {
                        ty: wgpu::BufferBindingType::Uniform,
                        has_dynamic_offset: false,
                        min_binding_size: core::num::NonZeroU64::new(64),
                    },
                    count: None,
                },
                wgpu::BindGroupLayoutEntry {
                    binding: 3,
                    visibility: wgpu::ShaderStages::FRAGMENT,
                    ty: wgpu::BindingType::Texture {
                        sample_type: wgpu::TextureSampleType::Float { filterable: true },
                        view_dimension: wgpu::TextureViewDimension::D2,
                        multisampled: false,
                    },
                    count: None,
                },
            ],
        });
        let make_pipe = |label, bgl: &wgpu::BindGroupLayout, entry: &str, blend| {
            let layout = device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor {
                label: Some(label),
                bind_group_layouts: &[Some(bgl)],
                immediate_size: 0,
            });
            device.create_render_pipeline(&wgpu::RenderPipelineDescriptor {
                label: Some(label),
                layout: Some(&layout),
                vertex: wgpu::VertexState {
                    module: &shader,
                    entry_point: Some("vs_main"),
                    compilation_options: wgpu::PipelineCompilationOptions::default(),
                    buffers: &[],
                },
                fragment: Some(wgpu::FragmentState {
                    module: &shader,
                    entry_point: Some(entry),
                    compilation_options: wgpu::PipelineCompilationOptions::default(),
                    targets: &[Some(wgpu::ColorTargetState {
                        format: target_format,
                        blend,
                        write_mask: wgpu::ColorWrites::ALL,
                    })],
                }),
                primitive: wgpu::PrimitiveState::default(),
                depth_stencil: None,
                multisample: wgpu::MultisampleState::default(),
                multiview_mask: None,
                cache: None,
            })
        };
        let blit_entry = if target_format == wgpu::TextureFormat::Rgba16Float {
            "fs_blit_srgb_to_linear_p3"
        } else {
            "fs_blit"
        };
        let downsample = make_pipe("forma-dk-down", &blur_bgl, "fs_downsample", None);
        let upsample = make_pipe("forma-dk-up", &blur_bgl, "fs_upsample", None);
        let blit_opaque = make_pipe("forma-dk-blit-opaque", &blur_bgl, blit_entry, None);
        // `vello 0.9.0` unpremultiplies before storing to `Rgba8Unorm`
        // (`vello_shaders-0.9.0/shader/fine.wgsl:1393-1395`), so overlay segments hold
        // straight RGBA over an opaque base (`dst.a == 1.0`).
        let blit_over = make_pipe(
            "forma-dk-blit-over",
            &blur_bgl,
            blit_entry,
            Some(wgpu::BlendState::ALPHA_BLENDING),
        );
        let composite = make_pipe("forma-dk-comp", &comp_bgl, "fs_composite", None);
        let blit_ubo = device.create_buffer(&wgpu::BufferDescriptor {
            label: Some("forma-dk-blit-ubo"),
            size: 32,
            usage: wgpu::BufferUsages::UNIFORM | wgpu::BufferUsages::COPY_DST,
            mapped_at_creation: false,
        });
        Self {
            target_format,
            sampler,
            blur_bgl,
            comp_bgl,
            downsample,
            upsample,
            blit_opaque,
            blit_over,
            composite,
            pool: ByteBudgetLru::new(DEFAULT_BLUR_POOL_BUDGET_BYTES),
            overlay_pool: Vec::new(),
            orig_tex: [None, None],
            blur_uniforms: Vec::new(),
            comp_uniforms: Vec::new(),
            blit_ubo,
        }
    }

    /// Returns the maximum segment count allowed for `(width, height)` within the `64 MiB` overlay budget.
    #[must_use]
    pub(crate) fn max_overlay_segments(width: u32, height: u32) -> usize {
        let seg_bytes = rgba8_texture_bytes(width, height).max(1);
        let by_budget = DEFAULT_OVERLAY_POOL_BUDGET_BYTES / seg_bytes;
        by_budget.clamp(1, MAX_OVERLAY_SEGMENTS)
    }

    /// Returns a reusable `(width, height)` overlay segment texture at `seg_idx`, allocating if needed.
    pub(crate) fn ensure_overlay_texture(
        &mut self,
        device: &wgpu::Device,
        width: u32,
        height: u32,
        seg_idx: usize,
    ) -> wgpu::Texture {
        if self
            .overlay_pool
            .first()
            .is_some_and(|t| t.width() != width || t.height() != height)
        {
            self.overlay_pool.clear();
        }
        while self.overlay_pool.len() <= seg_idx {
            let t = crate::common::create_offscreen_texture(
                device,
                width,
                height,
                "forma-gpu-overlay-seg",
            );
            self.overlay_pool.push(t);
        }
        self.overlay_pool[seg_idx].clone()
    }

    /// 释放全部缓存纹理（尺寸变化或窗口缩放时调用）。
    pub(crate) fn clear_pool(&mut self) {
        self.overlay_pool.clear();
        self.orig_tex = [None, None];
        self.pool.clear();
    }

    /// Live GPU bytes allocated by blur mip pool, overlay segments, snapshot textures, and uniform buffers.
    #[must_use]
    pub(crate) fn allocated_bytes(&self) -> u64 {
        let mut total = (self.pool.bytes_used() as u64).saturating_add(self.blit_ubo.size());
        for t in &self.overlay_pool {
            total = total.saturating_add(rgba8_texture_bytes(t.width(), t.height()) as u64);
        }
        for t in self.orig_tex.iter().flatten() {
            total = total.saturating_add(crate::common::texture_bytes(
                t.width(),
                t.height(),
                self.target_format,
            ) as u64);
        }
        for buf in &self.blur_uniforms {
            total = total.saturating_add(buf.size());
        }
        for buf in &self.comp_uniforms {
            total = total.saturating_add(buf.size());
        }
        total
    }

    fn pool_texture(
        &mut self,
        device: &wgpu::Device,
        encoder: &mut wgpu::CommandEncoder,
        w: u32,
        h: u32,
        level: u32,
        bank: u8,
    ) -> wgpu::Texture {
        let key = (w.max(1), h.max(1), level, bank);
        if let Some(tex) = self.pool.get(&key) {
            return tex.clone();
        }
        let tex = device.create_texture(&wgpu::TextureDescriptor {
            label: Some("forma-dk-mip"),
            size: wgpu::Extent3d {
                width: key.0,
                height: key.1,
                depth_or_array_layers: 1,
            },
            mip_level_count: 1,
            sample_count: 1,
            dimension: wgpu::TextureDimension::D2,
            format: self.target_format,
            usage: wgpu::TextureUsages::RENDER_ATTACHMENT
                | wgpu::TextureUsages::TEXTURE_BINDING
                | wgpu::TextureUsages::COPY_SRC
                | wgpu::TextureUsages::COPY_DST,
            view_formats: &[],
        });
        clear_texture_once(encoder, &tex);
        let _ = self.pool.insert_with_bytes(
            key,
            tex.clone(),
            crate::common::texture_bytes(key.0, key.1, self.target_format),
        );
        tex
    }

    fn orig_texture(
        &mut self,
        device: &wgpu::Device,
        encoder: &mut wgpu::CommandEncoder,
        w: u32,
        h: u32,
        bank: usize,
    ) -> wgpu::Texture {
        if let Some(t) = self.orig_tex[bank].as_ref()
            && t.width() == w
            && t.height() == h
        {
            return t.clone();
        }
        let t = device.create_texture(&wgpu::TextureDescriptor {
            label: Some("forma-dk-orig"),
            size: wgpu::Extent3d {
                width: w,
                height: h,
                depth_or_array_layers: 1,
            },
            mip_level_count: 1,
            sample_count: 1,
            dimension: wgpu::TextureDimension::D2,
            format: self.target_format,
            usage: wgpu::TextureUsages::RENDER_ATTACHMENT
                | wgpu::TextureUsages::COPY_DST
                | wgpu::TextureUsages::TEXTURE_BINDING,
            view_formats: &[],
        });
        clear_texture_once(encoder, &t);
        self.orig_tex[bank] = Some(t.clone());
        t
    }

    fn ensure_blur_uniform(
        &mut self,
        device: &wgpu::Device,
        queue: &wgpu::Queue,
        slot: usize,
        vals: [f32; 8],
    ) -> wgpu::Buffer {
        while self.blur_uniforms.len() <= slot {
            self.blur_uniforms
                .push(device.create_buffer(&wgpu::BufferDescriptor {
                    label: Some("forma-dk-blur-ubo"),
                    size: 32,
                    usage: wgpu::BufferUsages::UNIFORM | wgpu::BufferUsages::COPY_DST,
                    mapped_at_creation: false,
                }));
        }
        let mut bytes = [0u8; 32];
        for (i, v) in vals.iter().enumerate() {
            bytes[i * 4..(i + 1) * 4].copy_from_slice(&v.to_le_bytes());
        }
        queue.write_buffer(&self.blur_uniforms[slot], 0, &bytes);
        self.blur_uniforms[slot].clone()
    }

    fn ensure_comp_uniform(
        &mut self,
        device: &wgpu::Device,
        queue: &wgpu::Queue,
        slot: usize,
        vals: [f32; 16],
    ) -> wgpu::Buffer {
        while self.comp_uniforms.len() <= slot {
            self.comp_uniforms
                .push(device.create_buffer(&wgpu::BufferDescriptor {
                    label: Some("forma-dk-comp-ubo"),
                    size: 64,
                    usage: wgpu::BufferUsages::UNIFORM | wgpu::BufferUsages::COPY_DST,
                    mapped_at_creation: false,
                }));
        }
        let mut bytes = [0u8; 64];
        for (i, v) in vals.iter().enumerate() {
            bytes[i * 4..(i + 1) * 4].copy_from_slice(&v.to_le_bytes());
        }
        queue.write_buffer(&self.comp_uniforms[slot], 0, &bytes);
        self.comp_uniforms[slot].clone()
    }

    fn encode_blit(
        &self,
        device: &wgpu::Device,
        encoder: &mut wgpu::CommandEncoder,
        src: &wgpu::Texture,
        dst: &wgpu::Texture,
        scissor: Option<(u32, u32, u32, u32)>,
        opaque: bool,
    ) {
        let (dst_w, dst_h) = (dst.width(), dst.height());
        if dst_w == 0 || dst_h == 0 {
            return;
        }
        let (load_op, clamped_scissor) = match scissor {
            Some((x, y, rw, rh)) => {
                let x0 = x.min(dst_w);
                let y0 = y.min(dst_h);
                let x1 = x.saturating_add(rw).min(dst_w);
                let y1 = y.saturating_add(rh).min(dst_h);
                if x1 <= x0 || y1 <= y0 {
                    return;
                }
                let is_full = x0 == 0 && y0 == 0 && x1 == dst_w && y1 == dst_h;
                let load = if opaque && is_full {
                    wgpu::LoadOp::Clear(wgpu::Color::TRANSPARENT)
                } else {
                    wgpu::LoadOp::Load
                };
                (load, Some((x0, y0, x1 - x0, y1 - y0)))
            }
            None => (
                if opaque {
                    wgpu::LoadOp::Clear(wgpu::Color::TRANSPARENT)
                } else {
                    wgpu::LoadOp::Load
                },
                None,
            ),
        };
        let src_view = src.create_view(&wgpu::TextureViewDescriptor::default());
        let dst_view = dst.create_view(&wgpu::TextureViewDescriptor::default());
        let bg = device.create_bind_group(&wgpu::BindGroupDescriptor {
            label: Some("forma-dk-blit-bg"),
            layout: &self.blur_bgl,
            entries: &[
                wgpu::BindGroupEntry {
                    binding: 0,
                    resource: wgpu::BindingResource::TextureView(&src_view),
                },
                wgpu::BindGroupEntry {
                    binding: 1,
                    resource: wgpu::BindingResource::Sampler(&self.sampler),
                },
                wgpu::BindGroupEntry {
                    binding: 2,
                    resource: self.blit_ubo.as_entire_binding(),
                },
            ],
        });
        let mut rpass = encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
            label: Some("forma-dk-blit-pass"),
            color_attachments: &[Some(wgpu::RenderPassColorAttachment {
                view: &dst_view,
                depth_slice: None,
                resolve_target: None,
                ops: wgpu::Operations {
                    load: load_op,
                    store: wgpu::StoreOp::Store,
                },
            })],
            depth_stencil_attachment: None,
            timestamp_writes: None,
            occlusion_query_set: None,
            multiview_mask: None,
        });
        rpass.set_pipeline(if opaque {
            &self.blit_opaque
        } else {
            &self.blit_over
        });
        rpass.set_bind_group(0, &bg, &[]);
        if let Some((cx, cy, cw, ch)) = clamped_scissor {
            rpass.set_scissor_rect(cx, cy, cw, ch);
        }
        rpass.draw(0..3, 0..1);
    }

    #[allow(clippy::too_many_arguments)]
    fn encode_blur_op(
        &mut self,
        device: &wgpu::Device,
        queue: &wgpu::Queue,
        encoder: &mut wgpu::CommandEncoder,
        target: &wgpu::Texture,
        op: BlurOp,
        dirty_rect: Option<forma_kernel::Rect>,
        blur_slot_cursor: &mut usize,
        comp_slot_cursor: &mut usize,
    ) -> bool {
        if !crate::common::is_valid_rect(op.rect) {
            return false;
        }
        let effective = match op.clip {
            Some(c) => match op.rect.intersect(c) {
                Some(r) => r,
                None => return false,
            },
            None => op.rect,
        };
        if !crate::common::is_valid_rect(effective) {
            return false;
        }
        let comp_effective = match dirty_rect {
            Some(d) => match effective.intersect(d) {
                Some(r) => r,
                None => return false,
            },
            None => effective,
        };
        let (w, h) = (target.width(), target.height());
        if w == 0 || h == 0 {
            return false;
        }
        let Some(comp_px) = clamp_pixel_rect(
            comp_effective.x,
            comp_effective.y,
            comp_effective.x + comp_effective.width,
            comp_effective.y + comp_effective.height,
            w,
            h,
        ) else {
            return false;
        };

        let iterations = dual_kawase_iterations(op.sigma);
        let needed_blur_slots = (iterations as usize).saturating_mul(2);
        // Upfront uniform capacity guard prevents recording partial blur passes or modulo wrapping.
        if blur_slot_cursor.saturating_add(needed_blur_slots) > MAX_BLUR_UNIFORM_BUFFERS_PER_FRAME
            || *comp_slot_cursor >= MAX_COMP_UNIFORM_BUFFERS_PER_FRAME
        {
            return false;
        }
        let offset = dual_kawase_offset(op.sigma, iterations);
        let halo_px = dual_kawase_halo_px(op.sigma);
        let Some(copy_rect) = clamp_pixel_rect(
            comp_effective.x - halo_px,
            comp_effective.y - halo_px,
            comp_effective.x + comp_effective.width + halo_px,
            comp_effective.y + comp_effective.height + halo_px,
            w,
            h,
        ) else {
            return false;
        };
        let (cx0, cy0, cx1, cy1) = copy_rect;
        let bank = (op.depth & 1) as u8;
        let mut mips: Vec<(wgpu::Texture, u32, u32)> = Vec::with_capacity(iterations as usize + 1);
        mips.push((self.pool_texture(device, encoder, w, h, 0, bank), w, h));
        for lvl in 1..=iterations {
            let mw = (w >> lvl).max(1);
            let mh = (h >> lvl).max(1);
            mips.push((
                self.pool_texture(device, encoder, mw, mh, lvl, bank),
                mw,
                mh,
            ));
        }

        // Compute per-level valid write rects bottom-up so every upsample tap stays strictly inside
        // the region written by the previous pass (zero stale texel bleed under `LoadOp::Load`).
        let apron = (offset + 2.0).ceil() as u32;
        let mut write_rects: Vec<(u32, u32, u32, u32)> = vec![(0, 0, 1, 1); mips.len()];
        let base_r = clamp_pixel_rect(
            comp_effective.x - 1.0,
            comp_effective.y - 1.0,
            comp_effective.x + comp_effective.width + 1.0,
            comp_effective.y + comp_effective.height + 1.0,
            w,
            h,
        )
        .unwrap_or(comp_px);
        write_rects[0] = base_r;
        for lvl in 0..iterations as usize {
            let (sw, sh) = (mips[lvl].1, mips[lvl].2);
            let (dw, dh) = (mips[lvl + 1].1, mips[lvl + 1].2);
            let (px0, py0, px1, py1) = write_rects[lvl];
            let sx = dw as f32 / sw.max(1) as f32;
            let sy = dh as f32 / sh.max(1) as f32;
            let dx0 = ((px0 as f32 * sx).floor() as u32)
                .saturating_sub(apron)
                .min(dw.saturating_sub(1));
            let dy0 = ((py0 as f32 * sy).floor() as u32)
                .saturating_sub(apron)
                .min(dh.saturating_sub(1));
            let dx1 = ((px1 as f32 * sx).ceil() as u32)
                .saturating_add(apron)
                .max(dx0 + 1)
                .min(dw);
            let dy1 = ((py1 as f32 * sy).ceil() as u32)
                .saturating_add(apron)
                .max(dy0 + 1)
                .min(dh);
            write_rects[lvl + 1] = (dx0, dy0, dx1, dy1);
        }

        let orig_tex = self.orig_texture(device, encoder, w, h, bank as usize);
        let texel = |texture, origin| wgpu::TexelCopyTextureInfo {
            texture,
            mip_level: 0,
            origin,
            aspect: wgpu::TextureAspect::All,
        };
        let copy_origin = wgpu::Origin3d {
            x: cx0,
            y: cy0,
            z: 0,
        };
        encoder.copy_texture_to_texture(
            texel(target, copy_origin),
            texel(&orig_tex, copy_origin),
            wgpu::Extent3d {
                width: cx1 - cx0,
                height: cy1 - cy0,
                depth_or_array_layers: 1,
            },
        );

        let run_blur_pass = |blur_bgl: &wgpu::BindGroupLayout,
                             sampler: &wgpu::Sampler,
                             encoder: &mut wgpu::CommandEncoder,
                             pipe: &wgpu::RenderPipeline,
                             src_tex: &wgpu::Texture,
                             dst_tex: &wgpu::Texture,
                             ubo: &wgpu::Buffer,
                             dst_rect: (u32, u32, u32, u32)| {
            let src_view = src_tex.create_view(&wgpu::TextureViewDescriptor::default());
            let dst_view = dst_tex.create_view(&wgpu::TextureViewDescriptor::default());
            let bg = device.create_bind_group(&wgpu::BindGroupDescriptor {
                label: Some("forma-dk-bg"),
                layout: blur_bgl,
                entries: &[
                    wgpu::BindGroupEntry {
                        binding: 0,
                        resource: wgpu::BindingResource::TextureView(&src_view),
                    },
                    wgpu::BindGroupEntry {
                        binding: 1,
                        resource: wgpu::BindingResource::Sampler(sampler),
                    },
                    wgpu::BindGroupEntry {
                        binding: 2,
                        resource: ubo.as_entire_binding(),
                    },
                ],
            });
            let mut rpass = encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
                label: Some("forma-dk-pass"),
                color_attachments: &[Some(wgpu::RenderPassColorAttachment {
                    view: &dst_view,
                    depth_slice: None,
                    resolve_target: None,
                    ops: wgpu::Operations {
                        // Never use LoadOp::Clear under scissor (Clear ignores scissor in WebGPU/Metal/Vulkan).
                        load: wgpu::LoadOp::Load,
                        store: wgpu::StoreOp::Store,
                    },
                })],
                depth_stencil_attachment: None,
                timestamp_writes: None,
                occlusion_query_set: None,
                multiview_mask: None,
            });
            rpass.set_pipeline(pipe);
            rpass.set_bind_group(0, &bg, &[]);
            rpass.set_scissor_rect(
                dst_rect.0,
                dst_rect.1,
                dst_rect.2 - dst_rect.0,
                dst_rect.3 - dst_rect.1,
            );
            rpass.draw(0..3, 0..1);
        };

        for lvl in 0..iterations as usize {
            let (src_tex, sw, sh, src_valid) = if lvl == 0 {
                (&orig_tex, w, h, copy_rect)
            } else {
                (&mips[lvl].0, mips[lvl].1, mips[lvl].2, write_rects[lvl])
            };
            let dst_tex = &mips[lvl + 1].0;
            let uv_bounds = uv_bounds_for_rect(src_valid, sw, sh);
            let ubo = self.ensure_blur_uniform(
                device,
                queue,
                *blur_slot_cursor,
                [
                    0.5 / sw as f32,
                    0.5 / sh as f32,
                    offset,
                    0.0,
                    uv_bounds[0],
                    uv_bounds[1],
                    uv_bounds[2],
                    uv_bounds[3],
                ],
            );
            *blur_slot_cursor += 1;
            run_blur_pass(
                &self.blur_bgl,
                &self.sampler,
                encoder,
                &self.downsample,
                src_tex,
                dst_tex,
                &ubo,
                write_rects[lvl + 1],
            );
        }

        for lvl in (1..=iterations as usize).rev() {
            let (src_tex, sw, sh) = (&mips[lvl].0, mips[lvl].1, mips[lvl].2);
            let dst_tex = &mips[lvl - 1].0;
            let uv_bounds = uv_bounds_for_rect(write_rects[lvl], sw, sh);
            let ubo = self.ensure_blur_uniform(
                device,
                queue,
                *blur_slot_cursor,
                [
                    0.5 / sw as f32,
                    0.5 / sh as f32,
                    offset,
                    0.0,
                    uv_bounds[0],
                    uv_bounds[1],
                    uv_bounds[2],
                    uv_bounds[3],
                ],
            );
            *blur_slot_cursor += 1;
            run_blur_pass(
                &self.blur_bgl,
                &self.sampler,
                encoder,
                &self.upsample,
                src_tex,
                dst_tex,
                &ubo,
                write_rects[lvl - 1],
            );
        }

        let tint_f = if self.target_format == wgpu::TextureFormat::Rgba16Float {
            let lin = forma_kernel::color::linear_srgb_to_linear_p3(
                forma_kernel::color::srgb_to_linear(f32::from(op.tint[0]) / 255.0),
                forma_kernel::color::srgb_to_linear(f32::from(op.tint[1]) / 255.0),
                forma_kernel::color::srgb_to_linear(f32::from(op.tint[2]) / 255.0),
            );
            [lin[0], lin[1], lin[2], f32::from(op.tint[3]) / 255.0]
        } else {
            [
                f32::from(op.tint[0]) / 255.0,
                f32::from(op.tint[1]) / 255.0,
                f32::from(op.tint[2]) / 255.0,
                f32::from(op.tint[3]) / 255.0,
            ]
        };
        let comp_ubo = self.ensure_comp_uniform(
            device,
            queue,
            *comp_slot_cursor,
            [
                op.rect.x,
                op.rect.y,
                op.rect.width,
                op.rect.height,
                op.radii[0],
                op.radii[1],
                op.radii[2],
                op.radii[3],
                comp_effective.x,
                comp_effective.y,
                comp_effective.x + comp_effective.width,
                comp_effective.y + comp_effective.height,
                tint_f[0],
                tint_f[1],
                tint_f[2],
                tint_f[3],
            ],
        );
        *comp_slot_cursor += 1;
        let src_view = mips[0]
            .0
            .create_view(&wgpu::TextureViewDescriptor::default());
        let orig_view = orig_tex.create_view(&wgpu::TextureViewDescriptor::default());
        let dst_view = target.create_view(&wgpu::TextureViewDescriptor::default());
        let bg = device.create_bind_group(&wgpu::BindGroupDescriptor {
            label: Some("forma-dk-comp-bg"),
            layout: &self.comp_bgl,
            entries: &[
                wgpu::BindGroupEntry {
                    binding: 0,
                    resource: wgpu::BindingResource::TextureView(&src_view),
                },
                wgpu::BindGroupEntry {
                    binding: 1,
                    resource: wgpu::BindingResource::Sampler(&self.sampler),
                },
                wgpu::BindGroupEntry {
                    binding: 2,
                    resource: comp_ubo.as_entire_binding(),
                },
                wgpu::BindGroupEntry {
                    binding: 3,
                    resource: wgpu::BindingResource::TextureView(&orig_view),
                },
            ],
        });
        let mut rpass = encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
            label: Some("forma-dk-comp-pass"),
            color_attachments: &[Some(wgpu::RenderPassColorAttachment {
                view: &dst_view,
                depth_slice: None,
                resolve_target: None,
                ops: wgpu::Operations {
                    load: wgpu::LoadOp::Load,
                    store: wgpu::StoreOp::Store,
                },
            })],
            depth_stencil_attachment: None,
            timestamp_writes: None,
            occlusion_query_set: None,
            multiview_mask: None,
        });
        rpass.set_pipeline(&self.composite);
        rpass.set_bind_group(0, &bg, &[]);
        rpass.set_scissor_rect(
            comp_px.0,
            comp_px.1,
            comp_px.2 - comp_px.0,
            comp_px.3 - comp_px.1,
        );
        rpass.draw(0..3, 0..1);
        true
    }

    /// Encodes all interleaved segment blits, Dual-Kawase blur ops, external textures, and
    /// `WideRect` batches into the caller's single `CommandEncoder`, preserving painter's order
    /// with zero `overlay_pool.clone()` (`SPEC-V4-06-R2`, `SPEC-V5-06-R2`).
    #[allow(clippy::too_many_arguments)]
    pub(crate) fn encode_all(
        &mut self,
        device: &wgpu::Device,
        queue: &wgpu::Queue,
        encoder: &mut wgpu::CommandEncoder,
        target: &wgpu::Texture,
        ops: &[FrameCompositeOp],
        dirty_rect: Option<forma_kernel::Rect>,
        blur_slot_cursor: &mut usize,
        comp_slot_cursor: &mut usize,
        mut ext: Option<(
            &mut crate::gpu::ExternalTexturePipeline,
            &crate::gpu::ExternalTextureTable,
        )>,
        mut wide: Option<(&mut crate::gpu::WideColorPipeline, &[WideRectOp])>,
    ) -> EncodeAllCounts {
        let mut counts = EncodeAllCounts::default();
        let mut ext_slot_cursor = 0usize;
        let mut wide_slot_cursor = 0usize;
        for op in ops {
            match op {
                FrameCompositeOp::BlitOpaque { seg_idx, scissor } => {
                    if let Some(src) = self.overlay_pool.get(*seg_idx) {
                        self.encode_blit(device, encoder, src, target, *scissor, true);
                    }
                }
                FrameCompositeOp::BlitOver { seg_idx, scissor } => {
                    if let Some(src) = self.overlay_pool.get(*seg_idx) {
                        self.encode_blit(device, encoder, src, target, *scissor, false);
                    }
                }
                FrameCompositeOp::Blur(blur_op) => {
                    if self.encode_blur_op(
                        device,
                        queue,
                        encoder,
                        target,
                        *blur_op,
                        dirty_rect,
                        blur_slot_cursor,
                        comp_slot_cursor,
                    ) {
                        counts.blurs = counts.blurs.saturating_add(1);
                    }
                }
                FrameCompositeOp::ExternalTexture(ext_op) => {
                    if let Some((pipe, table)) = ext.as_mut()
                        && pipe.encode_op(
                            device,
                            queue,
                            encoder,
                            target,
                            self.target_format,
                            table,
                            ext_op,
                            dirty_rect,
                            &mut ext_slot_cursor,
                        )
                    {
                        counts.ext_textures = counts.ext_textures.saturating_add(1);
                    }
                }
                FrameCompositeOp::WideRectBatch { start, len } => {
                    if let Some((pipe, batch_ops)) = wide.as_mut()
                        && let Some(slice) = batch_ops.get(*start..start.saturating_add(*len))
                    {
                        counts.wide_rects = counts.wide_rects.saturating_add(pipe.encode_batch(
                            device,
                            queue,
                            encoder,
                            target,
                            self.target_format,
                            slice,
                            dirty_rect,
                            &mut wide_slot_cursor,
                        ));
                    }
                }
            }
        }
        counts
    }
}
