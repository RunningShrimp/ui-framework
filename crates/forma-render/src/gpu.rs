//! GPU 渲染后端骨架(ADR-011,`gpu` 特性,默认关闭)。
//!
//! core-engine §6.2 降级阶梯 Level 0/1 的执行体:wgpu surface + vello 场景
//! 渲染。M0 只落「阶梯层级 → 后端类型」的纯映射与就绪探针;设备创建(M1)、
//! 场景接线(M2)、EI-02 采样闭环(M3)按 ADR-011 里程碑推进。
//!
//! 红线对齐:无 `unsafe`(wgpu 安全封装);错误统一 `FormaError`;依赖仅在
//! `gpu` 特性下编译,默认特性零感知。

use std::collections::HashMap;
use std::sync::Arc;

use forma_kernel::FormaError;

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
    let tint_a = comp.tint.a;
    let out_pm = comp.tint.rgb * tint_a + blurred.rgb * (1.0 - tint_a);
    let out_a = tint_a + blurred.a * (1.0 - tint_a);
    return vec4<f32>(out_pm * cov, out_a * cov);
}
"#;

struct DualKawasePipelines {
    sampler: wgpu::Sampler,
    blur_bgl: wgpu::BindGroupLayout,
    comp_bgl: wgpu::BindGroupLayout,
    downsample: wgpu::RenderPipeline,
    upsample: wgpu::RenderPipeline,
    blit: wgpu::RenderPipeline,
    composite: wgpu::RenderPipeline,
    /// 按 `(width, height, level)` 复用的中间降/升采样纹理池。
    pool: HashMap<(u32, u32, u32), wgpu::Texture>,
    /// 叠加分段用透明临时纹理。
    overlay_tex: Option<wgpu::Texture>,
    /// 复用 uniform 缓冲（每 Pass 槽位独立，防止同 Encoder 内 `write_buffer` 相互覆盖）。
    blur_uniforms: Vec<wgpu::Buffer>,
    comp_uniforms: Vec<wgpu::Buffer>,
}

impl DualKawasePipelines {
    fn new(device: &wgpu::Device) -> Self {
        let shader = device.create_shader_module(wgpu::ShaderModuleDescriptor {
            label: Some("forma-dual-kawase-shader"),
            source: wgpu::ShaderSource::Wgsl(DualKawasePipelines::wgsl_source().into()),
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
        let comp_bgl = make_bgl("forma-dual-kawase-comp-bgl", 64);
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
        let composite = make_pipe(
            "forma-dk-comp",
            &comp_bgl,
            "fs_composite",
            Some(wgpu::BlendState::PREMULTIPLIED_ALPHA_BLENDING),
        );
        Self {
            sampler,
            blur_bgl,
            comp_bgl,
            downsample,
            upsample,
            blit,
            composite,
            pool: HashMap::new(),
            overlay_tex: None,
            blur_uniforms: Vec::new(),
            comp_uniforms: Vec::new(),
        }
    }

    const fn wgsl_source() -> &'static str {
        DUAL_KAWASE_WGSL
    }

    fn pool_texture(&mut self, device: &wgpu::Device, w: u32, h: u32, level: u32) -> wgpu::Texture {
        let key = (w.max(1), h.max(1), level);
        self.pool
            .entry(key)
            .or_insert_with(|| {
                device.create_texture(&wgpu::TextureDescriptor {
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
                })
            })
            .clone()
    }

    fn ensure_blur_uniform(
        &mut self,
        device: &wgpu::Device,
        queue: &wgpu::Queue,
        slot: usize,
        vals: [f32; 4],
    ) -> wgpu::Buffer {
        while self.blur_uniforms.len() <= slot {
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

    #[allow(clippy::too_many_arguments)]
    fn apply_backdrop_blur(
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

        let mut encoder = device.create_command_encoder(&wgpu::CommandEncoderDescriptor {
            label: Some("forma-dk-encoder"),
        });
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

        // Downsample: target -> mip[1] -> ... -> mip[iterations]
        for lvl in 0..iterations as usize {
            let (src_tex, sw, sh) = if lvl == 0 {
                (target, w, h)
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
            *blur_slot_cursor += 1;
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

        // Upsample: mip[iterations] -> ... -> mip[0]
        for lvl in (1..=iterations as usize).rev() {
            let (src_tex, sw, sh) = (&mips[lvl].0, mips[lvl].1, mips[lvl].2);
            let dst_tex = &mips[lvl - 1].0;
            let ubo = self.ensure_blur_uniform(
                device,
                queue,
                *blur_slot_cursor,
                [0.5 / sw as f32, 0.5 / sh as f32, offset, 0.0],
            );
            *blur_slot_cursor += 1;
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

        // Composite mip[0] back onto target with rounded-rect SDF + clip + tint.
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

    fn blit_over(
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

/// GPU 后端就绪探针(M1):枚举主后端(Metal/Vulkan/GL)适配器,
/// 有可用适配器才报告就绪——CI 无 GPU 环境如实返回 false,
/// 阶梯决策(`ladder::decide`)据此落 Level 2,不 panic、不误报。
#[must_use]
pub fn gpu_available() -> bool {
    let instance = crate::common::create_wgpu_instance();
    !pollster::block_on(instance.enumerate_adapters(wgpu::Backends::PRIMARY)).is_empty()
}

/// 惰性 GPU→CPU 回读缓存(`submit_frame` 仅置 `dirty`,避免同步 stall)。
struct ReadbackCache {
    dirty: bool,
    latest: Option<forma_kernel::PixelBuffer>,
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
    fonts: HashMap<u64, Arc<[u8]>>,
    missing_font_count: u64,
    blur: DualKawasePipelines,
}

/// 场景项闭集 → vello 场景(§5.2 + SPEC-03-R1 / SPEC-V3-01-R2 Paint IR)。
#[cfg_attr(not(test), allow(dead_code))]
pub(crate) fn encode_items(scene: &mut vello::Scene, items: &[forma_kernel::SceneItem]) -> u32 {
    let empty = HashMap::new();
    let mut missing = 0u64;
    encode_items_with_bounds(scene, items, (16_384.0, 16_384.0), &empty, &mut missing)
}

/// 携带字体表与缺失计数器的场景编码（`gpu_window` / `gpu` 共用）。
pub(crate) fn encode_items_with_fonts(
    scene: &mut vello::Scene,
    items: &[forma_kernel::SceneItem],
    viewport: (f64, f64),
    fonts: &HashMap<u64, Arc<[u8]>>,
    missing_font_count: &mut u64,
) -> u32 {
    encode_items_with_bounds(scene, items, viewport, fonts, missing_font_count)
}

/// 携带视口尺寸的场景编码(无裁剪 `PushLayer` 使用准确视口矩形作为合成边界)。
pub(crate) fn encode_items_with_bounds(
    scene: &mut vello::Scene,
    items: &[forma_kernel::SceneItem],
    viewport: (f64, f64),
    fonts: &HashMap<u64, Arc<[u8]>>,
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
                // GPU 编码路径近似:半透明着色磨砂圆角背板(不阻塞回读/多 pass)。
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
                    data: crate::common::shared_blob(&image.rgba),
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
                    || run.rgba[3] == 0
                {
                    continue;
                }
                let Some(bytes) = fonts.get(&run.font_id) else {
                    *missing_font_count = missing_font_count.saturating_add(1);
                    continue;
                };
                if !crate::common::is_valid_font_bytes(bytes, run.font_index) {
                    *missing_font_count = missing_font_count.saturating_add(1);
                    continue;
                }
                let font =
                    vello::peniko::FontData::new(crate::common::shared_blob(bytes), run.font_index);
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

impl GpuBackend {
    /// 构造 Level 0/1 执行体(构造期一次 `block_on`:adapter+device+Renderer)。
    ///
    /// # Errors
    /// 无 GPU 适配器 / 设备或渲染器创建失败时返回 `FormaError`。
    pub fn new(width: u16, height: u16) -> Result<Self, FormaError> {
        let instance = crate::common::create_wgpu_instance();
        let adapter = pollster::block_on(instance.request_adapter(&wgpu::RequestAdapterOptions {
            power_preference: wgpu::PowerPreference::LowPower,
            compatible_surface: None,
            force_fallback_adapter: false,
        }))
        .map_err(|e| FormaError::CapabilityDenied {
            extension: String::from("render-gpu"),
            reason: format!("adapter request failed: {e}"),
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
            fonts: HashMap::new(),
            missing_font_count: 0,
            blur,
        })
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
        self.fonts.insert(font_id, bytes);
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
        use forma_kernel::SceneItem;
        use vello::peniko::Color;
        use vello::{AaConfig, RenderParams};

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

        let mut draw_calls = 0u32;
        let mut rendered_any = false;
        let mut depth = 0usize;
        let mut seg_start = 0usize;
        let mut blur_slot = 0usize;
        let mut comp_slot = 0usize;
        let viewport = (f64::from(width), f64::from(height));

        let flush_segment = |scene: &mut vello::Scene,
                             renderer_mtx: &std::sync::Mutex<vello::Renderer>,
                             blur: &mut DualKawasePipelines,
                             device: &wgpu::Device,
                             queue: &wgpu::Queue,
                             target: &wgpu::Texture,
                             fonts: &HashMap<u64, Arc<[u8]>>,
                             missing: &mut u64,
                             items: &[SceneItem],
                             rendered_any: &mut bool,
                             blur_slot: &mut usize|
         -> Result<u32, FormaError> {
            scene.reset();
            let dc = encode_items_with_bounds(scene, items, viewport, fonts, missing);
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
                let mut renderer =
                    renderer_mtx
                        .lock()
                        .map_err(|_| FormaError::CapabilityDenied {
                            extension: String::from("render-gpu"),
                            reason: "renderer mutex poisoned".to_string(),
                        })?;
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
                        extension: String::from("render-gpu"),
                        reason: format!("render failed: {e}"),
                    })?;
            }
            if *rendered_any {
                blur.blit_over(device, queue, &dst_tex, target, *blur_slot);
                *blur_slot += 1;
            }
            *rendered_any = true;
            Ok(dc)
        };

        for (idx, item) in frame.items.iter().enumerate() {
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
                            &mut self.scene,
                            &self.renderer,
                            &mut self.blur,
                            &self.device,
                            &self.queue,
                            &texture,
                            &self.fonts,
                            &mut self.missing_font_count,
                            &frame.items[seg_start..idx],
                            &mut rendered_any,
                            &mut blur_slot,
                        )?);
                    }
                    self.blur.apply_backdrop_blur(
                        &self.device,
                        &self.queue,
                        &texture,
                        *rect,
                        *radii,
                        *sigma,
                        *tint,
                        *clip,
                        &mut blur_slot,
                        comp_slot,
                    );
                    comp_slot += 1;
                    seg_start = idx + 1;
                    draw_calls = draw_calls.saturating_add(1);
                }
                _ => {}
            }
        }
        if seg_start < frame.items.len() || !rendered_any {
            draw_calls = draw_calls.saturating_add(flush_segment(
                &mut self.scene,
                &self.renderer,
                &mut self.blur,
                &self.device,
                &self.queue,
                &texture,
                &self.fonts,
                &mut self.missing_font_count,
                &frame.items[seg_start..],
                &mut rendered_any,
                &mut blur_slot,
            )?);
        }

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

impl forma_kernel::RenderBackend for GpuBackend {
    fn backend_kind(&self) -> forma_kernel::BackendKind {
        forma_kernel::BackendKind::WgpuGpu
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
        if self.width != width || self.height != height {
            self.width = width;
            self.height = height;
            self.offscreen = None;
            self.staging = None;
            self.blur.overlay_tex = None;
            self.blur.pool.clear();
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
        // 探测必须不 panic 且结果即真相:mac 门禁机必有 Metal(必 true);
        // Linux CI 容器可能无 GPU(false 合法),不做双向断言。
        let ready = gpu_available();
        #[cfg(target_os = "macos")]
        assert!(ready, "macOS gate machine must expose a Metal adapter");
        #[cfg(not(target_os = "macos"))]
        let _ = ready;
    }

    #[test]
    fn m3_gpu_backend_roundtrips_rect() {
        use forma_kernel::{RecordedSceneFrame, Rect, SceneItem};

        if !super::gpu_available() {
            return;
        }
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

        if !super::gpu_available() {
            return;
        }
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

        if !super::gpu_available() {
            return;
        }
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
        if !super::gpu_available() {
            return;
        }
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

        if !super::gpu_available() {
            return;
        }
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

        if !super::gpu_available() {
            return;
        }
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
    }

    #[test]
    fn gpu_backend_encodes_glyph_run_without_path_fallback() {
        use forma_kernel::{GlyphRunData, PositionedGlyph, RecordedSceneFrame, Rect, SceneItem};
        use std::collections::HashMap;
        use std::sync::Arc;

        let font_bytes = {
            let mut f = vec![0u8; 12 + 16];
            f[0..4].copy_from_slice(&0x0001_0000u32.to_be_bytes());
            f[4..6].copy_from_slice(&1u16.to_be_bytes());
            f[12..16].copy_from_slice(b"head");
            f[20..24].copy_from_slice(&28u32.to_be_bytes());
            f[24..28].copy_from_slice(&0u32.to_be_bytes());
            f
        };
        let mut fonts = HashMap::new();
        fonts.insert(11u64, Arc::<[u8]>::from(font_bytes));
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
            &[unknown],
            (64.0, 64.0),
            &fonts,
            &mut missing,
        );
        assert_eq!(dc, 0);
        assert_eq!(missing, 1);

        if !super::gpu_available() {
            return;
        }
        let mut gpu = super::GpuBackend::new(64, 64).expect("device");
        let valid = SceneItem::GlyphRun {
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
        let frame = RecordedSceneFrame {
            frame_index: 0,
            items: vec![valid],
        };
        let stats = gpu.submit_frame(&frame).expect("submit");
        assert_eq!(stats.draw_calls, 0);
        assert_eq!(gpu.missing_font_count(), 1);
    }

    #[test]
    fn dual_kawase_blur_reduces_checkerboard_variance() {
        use forma_kernel::{RecordedSceneFrame, Rect, SceneItem};

        assert_eq!(super::dual_kawase_iterations(0.0), 1);
        assert_eq!(super::dual_kawase_iterations(-5.0), 1);
        assert_eq!(super::dual_kawase_iterations(f32::NAN), 1);
        assert_eq!(super::dual_kawase_iterations(8.0), 2);
        assert_eq!(super::dual_kawase_iterations(100.0), 5);

        if !super::gpu_available() {
            return;
        }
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
}
