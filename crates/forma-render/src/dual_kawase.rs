//! Dual-Kawase 多级降/升采样模糊管线（`SPEC-V3-01-R4`）。
//!
//! 供离屏 [`super::gpu::GpuBackend`] 与窗口 [`super::gpu_window::GpuWindowBackend`]
//! 复用同一套 WGSL 着色器、管线与有界 `(width, height, level)` 中间纹理池，
//! 避免每帧重建 `wgpu::Texture` 并消除 `BackdropBlur` 纯色占位。

use crate::cache::{ByteBudgetLru, DEFAULT_BLUR_POOL_BUDGET_BYTES, rgba8_texture_bytes};

/// Ring cap for blur uniform buffers (`>= 2 * MAX_ITERATIONS (5)` passes per encoder).
const MAX_BLUR_UNIFORM_BUFFERS: usize = 16;

/// Ring cap for composite uniform buffers (`>= 1` pass per encoder).
const MAX_COMP_UNIFORM_BUFFERS: usize = 8;

/// 将 `blur_sigma` 映射为 Dual-Kawase 降/升采样迭代级数（夹取 `1..=5`；SPEC-V3-01-R4）。
#[must_use]
pub(crate) fn dual_kawase_iterations(sigma: f32) -> u32 {
    if !sigma.is_finite() || sigma <= 0.0 {
        return 1;
    }
    (sigma / 4.0).ceil().clamp(1.0, 5.0) as u32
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
};

@group(0) @binding(0) var src_tex: texture_2d<f32>;
@group(0) @binding(1) var src_samp: sampler;
@group(0) @binding(2) var<uniform> params: BlurParams;

@fragment
fn fs_downsample(in: VsOut) -> @location(0) vec4<f32> {
    let hp = params.halfpixel * params.offset;
    var sum = textureSample(src_tex, src_samp, in.uv) * 4.0;
    sum += textureSample(src_tex, src_samp, in.uv - hp);
    sum += textureSample(src_tex, src_samp, in.uv + hp);
    sum += textureSample(src_tex, src_samp, in.uv + vec2<f32>(hp.x, -hp.y));
    sum += textureSample(src_tex, src_samp, in.uv - vec2<f32>(hp.x, -hp.y));
    return sum / 8.0;
}

@fragment
fn fs_upsample(in: VsOut) -> @location(0) vec4<f32> {
    let hp = params.halfpixel * params.offset;
    var sum = textureSample(src_tex, src_samp, in.uv + vec2<f32>(-hp.x * 2.0, 0.0));
    sum += textureSample(src_tex, src_samp, in.uv + vec2<f32>(-hp.x, hp.y)) * 2.0;
    sum += textureSample(src_tex, src_samp, in.uv + vec2<f32>(0.0, hp.y * 2.0));
    sum += textureSample(src_tex, src_samp, in.uv + vec2<f32>(hp.x, hp.y)) * 2.0;
    sum += textureSample(src_tex, src_samp, in.uv + vec2<f32>(hp.x * 2.0, 0.0));
    sum += textureSample(src_tex, src_samp, in.uv + vec2<f32>(hp.x, -hp.y)) * 2.0;
    sum += textureSample(src_tex, src_samp, in.uv + vec2<f32>(0.0, -hp.y * 2.0));
    sum += textureSample(src_tex, src_samp, in.uv + vec2<f32>(-hp.x, -hp.y)) * 2.0;
    return sum / 12.0;
}

@fragment
fn fs_blit(in: VsOut) -> @location(0) vec4<f32> {
    return textureSample(src_tex, src_samp, in.uv);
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

/// 可复用的 Dual-Kawase 模糊与分段合成管线集合。
pub(crate) struct DualKawasePipelines {
    sampler: wgpu::Sampler,
    blur_bgl: wgpu::BindGroupLayout,
    comp_bgl: wgpu::BindGroupLayout,
    downsample: wgpu::RenderPipeline,
    upsample: wgpu::RenderPipeline,
    blit: wgpu::RenderPipeline,
    composite: wgpu::RenderPipeline,
    /// 按 `(width, height, level)` 复用的字节预算 LRU 中间降/升采样纹理池。
    pool: ByteBudgetLru<(u32, u32, u32), wgpu::Texture>,
    /// 叠加分段用透明临时纹理。
    pub(crate) overlay_tex: Option<wgpu::Texture>,
    /// 模糊前目标快照纹理（用于按圆角覆盖率精确 lerp，避免半透明玻璃二次混合锐利背景）。
    orig_tex: Option<wgpu::Texture>,
    /// 复用 uniform 缓冲（每 Pass 槽位独立，防止同 Encoder 内 `write_buffer` 相互覆盖）。
    blur_uniforms: Vec<wgpu::Buffer>,
    comp_uniforms: Vec<wgpu::Buffer>,
}

impl DualKawasePipelines {
    /// 构建 Dual-Kawase 管线。
    pub(crate) fn new(device: &wgpu::Device) -> Self {
        let shader = device.create_shader_module(wgpu::ShaderModuleDescriptor {
            label: Some("forma-dual-kawase-shader"),
            source: wgpu::ShaderSource::Wgsl(DUAL_KAWASE_WGSL.into()),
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
        let blur_bgl = make_bgl("forma-dual-kawase-blur-bgl", 16);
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
                        format: wgpu::TextureFormat::Rgba8Unorm,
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
        let downsample = make_pipe("forma-dk-down", &blur_bgl, "fs_downsample", None);
        let upsample = make_pipe("forma-dk-up", &blur_bgl, "fs_upsample", None);
        let blit = make_pipe(
            "forma-dk-blit",
            &blur_bgl,
            "fs_blit",
            Some(wgpu::BlendState::PREMULTIPLIED_ALPHA_BLENDING),
        );
        let composite = make_pipe("forma-dk-comp", &comp_bgl, "fs_composite", None);
        Self {
            sampler,
            blur_bgl,
            comp_bgl,
            downsample,
            upsample,
            blit,
            composite,
            pool: ByteBudgetLru::new(DEFAULT_BLUR_POOL_BUDGET_BYTES),
            overlay_tex: None,
            orig_tex: None,
            blur_uniforms: Vec::new(),
            comp_uniforms: Vec::new(),
        }
    }

    /// 释放全部缓存纹理（尺寸变化或窗口缩放时调用）。
    pub(crate) fn clear_pool(&mut self) {
        self.overlay_tex = None;
        self.orig_tex = None;
        self.pool.clear();
    }

    /// Live GPU bytes allocated by blur mip pool, temporary textures, and uniform buffers.
    #[must_use]
    pub(crate) fn allocated_bytes(&self) -> u64 {
        let mut total = self.pool.bytes_used() as u64;
        if let Some(t) = &self.overlay_tex {
            total = total.saturating_add(rgba8_texture_bytes(t.width(), t.height()) as u64);
        }
        if let Some(t) = &self.orig_tex {
            total = total.saturating_add(rgba8_texture_bytes(t.width(), t.height()) as u64);
        }
        for buf in &self.blur_uniforms {
            total = total.saturating_add(buf.size());
        }
        for buf in &self.comp_uniforms {
            total = total.saturating_add(buf.size());
        }
        total
    }

    fn pool_texture(&mut self, device: &wgpu::Device, w: u32, h: u32, level: u32) -> wgpu::Texture {
        let key = (w.max(1), h.max(1), level);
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
            format: wgpu::TextureFormat::Rgba8Unorm,
            usage: wgpu::TextureUsages::RENDER_ATTACHMENT
                | wgpu::TextureUsages::TEXTURE_BINDING
                | wgpu::TextureUsages::COPY_SRC
                | wgpu::TextureUsages::COPY_DST,
            view_formats: &[],
        });
        let _ = self
            .pool
            .insert_with_bytes(key, tex.clone(), rgba8_texture_bytes(key.0, key.1));
        tex
    }

    fn ensure_blur_uniform(
        &mut self,
        device: &wgpu::Device,
        queue: &wgpu::Queue,
        slot: usize,
        vals: [f32; 4],
    ) -> wgpu::Buffer {
        let idx = slot % MAX_BLUR_UNIFORM_BUFFERS;
        while self.blur_uniforms.len() <= idx {
            self.blur_uniforms
                .push(device.create_buffer(&wgpu::BufferDescriptor {
                    label: Some("forma-dk-blur-ubo"),
                    size: 16,
                    usage: wgpu::BufferUsages::UNIFORM | wgpu::BufferUsages::COPY_DST,
                    mapped_at_creation: false,
                }));
        }
        let mut bytes = [0u8; 16];
        for (i, v) in vals.iter().enumerate() {
            bytes[i * 4..(i + 1) * 4].copy_from_slice(&v.to_le_bytes());
        }
        queue.write_buffer(&self.blur_uniforms[idx], 0, &bytes);
        self.blur_uniforms[idx].clone()
    }

    fn ensure_comp_uniform(
        &mut self,
        device: &wgpu::Device,
        queue: &wgpu::Queue,
        slot: usize,
        vals: [f32; 16],
    ) -> wgpu::Buffer {
        let idx = slot % MAX_COMP_UNIFORM_BUFFERS;
        while self.comp_uniforms.len() <= idx {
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
        queue.write_buffer(&self.comp_uniforms[idx], 0, &bytes);
        self.comp_uniforms[idx].clone()
    }

    #[allow(clippy::too_many_arguments)]
    pub(crate) fn apply_backdrop_blur(
        &mut self,
        device: &wgpu::Device,
        queue: &wgpu::Queue,
        target: &wgpu::Texture,
        rect: forma_kernel::Rect,
        radii: [f32; 4],
        sigma: f32,
        tint: [u8; 4],
        clip: Option<forma_kernel::Rect>,
        blur_slot_cursor: &mut usize,
        comp_slot: usize,
    ) {
        if !crate::common::is_valid_rect(rect) {
            return;
        }
        let effective = match clip {
            Some(c) => match rect.intersect(c) {
                Some(r) => r,
                None => return,
            },
            None => rect,
        };
        if !crate::common::is_valid_rect(effective) {
            return;
        }
        let w = target.width();
        let h = target.height();
        if w == 0 || h == 0 {
            return;
        }
        let iterations = dual_kawase_iterations(sigma);
        let offset = if sigma.is_finite() && sigma > 0.0 {
            (sigma / f32::from(iterations as u16) * 0.5).clamp(0.5, 4.0)
        } else {
            0.0
        };
        let mut mips: Vec<(wgpu::Texture, u32, u32)> = Vec::with_capacity(iterations as usize + 1);
        mips.push((self.pool_texture(device, w, h, 0), w, h));
        for lvl in 1..=iterations {
            let mw = (w >> lvl).max(1);
            let mh = (h >> lvl).max(1);
            mips.push((self.pool_texture(device, mw, mh, lvl), mw, mh));
        }

        let orig_tex = match self.orig_tex.as_ref() {
            Some(t) if t.width() == w && t.height() == h => t.clone(),
            _ => {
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
                    format: wgpu::TextureFormat::Rgba8Unorm,
                    usage: wgpu::TextureUsages::COPY_DST | wgpu::TextureUsages::TEXTURE_BINDING,
                    view_formats: &[],
                });
                self.orig_tex = Some(t.clone());
                t
            }
        };
        let mut encoder = device.create_command_encoder(&wgpu::CommandEncoderDescriptor {
            label: Some("forma-dk-encoder"),
        });
        encoder.copy_texture_to_texture(
            target.as_image_copy(),
            orig_tex.as_image_copy(),
            wgpu::Extent3d {
                width: w,
                height: h,
                depth_or_array_layers: 1,
            },
        );
        let run_blur_pass = |blur_bgl: &wgpu::BindGroupLayout,
                             sampler: &wgpu::Sampler,
                             encoder: &mut wgpu::CommandEncoder,
                             pipe: &wgpu::RenderPipeline,
                             src_tex: &wgpu::Texture,
                             dst_tex: &wgpu::Texture,
                             ubo: &wgpu::Buffer| {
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
                        load: wgpu::LoadOp::Clear(wgpu::Color::TRANSPARENT),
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
            rpass.draw(0..3, 0..1);
        };

        for lvl in 0..iterations as usize {
            let (src_tex, sw, sh) = if lvl == 0 {
                (&orig_tex, w, h)
            } else {
                (&mips[lvl].0, mips[lvl].1, mips[lvl].2)
            };
            let dst_tex = &mips[lvl + 1].0;
            let ubo = self.ensure_blur_uniform(
                device,
                queue,
                *blur_slot_cursor,
                [0.5 / sw as f32, 0.5 / sh as f32, offset, 0.0],
            );
            *blur_slot_cursor = blur_slot_cursor.wrapping_add(1);
            run_blur_pass(
                &self.blur_bgl,
                &self.sampler,
                &mut encoder,
                &self.downsample,
                src_tex,
                dst_tex,
                &ubo,
            );
        }

        for lvl in (1..=iterations as usize).rev() {
            let (src_tex, sw, sh) = (&mips[lvl].0, mips[lvl].1, mips[lvl].2);
            let dst_tex = &mips[lvl - 1].0;
            let ubo = self.ensure_blur_uniform(
                device,
                queue,
                *blur_slot_cursor,
                [0.5 / sw as f32, 0.5 / sh as f32, offset, 0.0],
            );
            *blur_slot_cursor = blur_slot_cursor.wrapping_add(1);
            run_blur_pass(
                &self.blur_bgl,
                &self.sampler,
                &mut encoder,
                &self.upsample,
                src_tex,
                dst_tex,
                &ubo,
            );
        }

        let tint_f = [
            f32::from(tint[0]) / 255.0,
            f32::from(tint[1]) / 255.0,
            f32::from(tint[2]) / 255.0,
            f32::from(tint[3]) / 255.0,
        ];
        let comp_ubo = self.ensure_comp_uniform(
            device,
            queue,
            comp_slot,
            [
                rect.x,
                rect.y,
                rect.width,
                rect.height,
                radii[0],
                radii[1],
                radii[2],
                radii[3],
                effective.x,
                effective.y,
                effective.x + effective.width,
                effective.y + effective.height,
                tint_f[0],
                tint_f[1],
                tint_f[2],
                tint_f[3],
            ],
        );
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
        {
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
            rpass.draw(0..3, 0..1);
        }
        queue.submit([encoder.finish()]);
    }

    pub(crate) fn blit_over(
        &mut self,
        device: &wgpu::Device,
        queue: &wgpu::Queue,
        src: &wgpu::Texture,
        dst: &wgpu::Texture,
        ubo_slot: usize,
    ) {
        let ubo = self.ensure_blur_uniform(device, queue, ubo_slot, [0.0, 0.0, 0.0, 0.0]);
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
                    resource: ubo.as_entire_binding(),
                },
            ],
        });
        let mut encoder = device.create_command_encoder(&wgpu::CommandEncoderDescriptor {
            label: Some("forma-dk-blit-enc"),
        });
        {
            let mut rpass = encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
                label: Some("forma-dk-blit-pass"),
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
            rpass.set_pipeline(&self.blit);
            rpass.set_bind_group(0, &bg, &[]);
            rpass.draw(0..3, 0..1);
        }
        queue.submit([encoder.finish()]);
    }
}
