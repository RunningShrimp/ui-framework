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
    ByteBudgetLru, DEFAULT_ACTIVE_ATLAS_MAP_BUDGET_BYTES, DEFAULT_FONT_CACHE_BUDGET_BYTES,
    DEFAULT_IMAGE_CACHE_BUDGET_BYTES, ImageCacheKey,
};
use crate::dual_kawase::{
    BlurOp, DualKawasePipelines, ExternalTextureOp, FrameCompositeOp, WideRectOp,
    dual_kawase_halo_px,
};
use forma_kernel::FormaError;

/// Hard cap on simultaneously registered live external textures (DoS/VRAM bound).
pub(crate) const MAX_EXTERNAL_TEXTURES: usize = 256;
/// Hard cap on total tracked slot entries including retired generation tombstones.
pub(crate) const MAX_EXTERNAL_TEXTURE_SLOTS: usize = 1024;
/// Number of oldest evictable (`generation < u32::MAX`) tombstones evicted per reclaim pass.
const TOMBSTONE_RECLAIM_BATCH: usize = 128;
/// Matches `forma_kernel::MAX_OCCLUDING_RECTS` (`128 * 16 B + 64 B header = 2,112 B`).
const MAX_SHADER_OCCLUDERS: usize = forma_kernel::MAX_OCCLUDING_RECTS;
/// Per-frame hard cap for external-texture composite UBO slots (`2,112 B` each).
const MAX_EXT_DRAW_UNIFORMS: usize = 64;
/// Per-frame hard cap for `WideRect` UBO slots (`80 B` each).
const MAX_WIDE_COLOR_UNIFORMS: usize = 256;
const EXT_TEX_UBO_BYTES: u64 = 64 + (MAX_SHADER_OCCLUDERS as u64) * 16;
const WIDE_COLOR_UBO_BYTES: u64 = 80;

/// Required offscreen texture usages for promoting to `Rgba16Float` (deliberately excludes
/// `STORAGE_BINDING` because `vello 0.9.0` renders into `Rgba8Unorm` `overlay_pool`).
pub(crate) const REQUIRED_OFFSCREEN_HDR_USAGES: wgpu::TextureUsages =
    wgpu::TextureUsages::RENDER_ATTACHMENT
        .union(wgpu::TextureUsages::TEXTURE_BINDING)
        .union(wgpu::TextureUsages::COPY_SRC)
        .union(wgpu::TextureUsages::COPY_DST);

/// Probes whether `Rgba16Float` is filterable and supports [`REQUIRED_OFFSCREEN_HDR_USAGES`].
pub(crate) fn rgba16f_format_usable(adapter: &wgpu::Adapter) -> (bool, bool) {
    let features = adapter.get_texture_format_features(wgpu::TextureFormat::Rgba16Float);
    let filterable = features
        .flags
        .contains(wgpu::TextureFormatFeatureFlags::FILTERABLE);
    let usable = filterable
        && features
            .allowed_usages
            .contains(REQUIRED_OFFSCREEN_HDR_USAGES);
    (filterable, usable)
}

/// Configuration passed to [`GpuBackend::new_with_config`] (`SPEC-V5-06-R2`).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct GpuBackendConfig {
    /// Desired offscreen working color space (`SdrSrgb` -> `Rgba8Unorm`;
    /// `HdrExtendedLinear` / `DisplayP3` -> `Rgba16Float` when filterable/renderable, else `Rgba8Unorm`).
    pub color_space: crate::gpu_window::ColorSpacePreference,
}

/// Source format encoding category matching `ExtTexParams.flags.z` in `EXT_TEX_WGSL`:
///
/// | `flags.y` (target) | `flags.z` (source) | Transform |
/// |---|---|---|
/// | `0` (`Rgba8Unorm`, sRGB) | `0` (`Rgba8Unorm`/`Bgra8Unorm`/`Rgb10a2Unorm`) | passthrough |
/// | `0` (`Rgba8Unorm`, sRGB) | `1` (`Rgba8UnormSrgb`/`Bgra8UnormSrgb`, HW linearized) | `linear_to_srgb3(rgb)` |
/// | `0` (`Rgba8Unorm`, sRGB) | `2` (`Rgba16Float`, linear Display P3) | `linear_to_srgb3(clamp(linear_p3_to_linear_srgb(rgb), 0, 1))` |
/// | `1` (`Rgba16Float`, linear P3) | `0` (`Rgba8Unorm`/`Bgra8Unorm`/`Rgb10a2Unorm`) | `linear_srgb_to_linear_p3(srgb_to_linear3(rgb))` |
/// | `1` (`Rgba16Float`, linear P3) | `1` (`Rgba8UnormSrgb`/`Bgra8UnormSrgb`, HW linearized) | `linear_srgb_to_linear_p3(rgb)` |
/// | `1` (`Rgba16Float`, linear P3) | `2` (`Rgba16Float`, linear Display P3) | passthrough |
fn external_source_kind(format: wgpu::TextureFormat) -> Option<u32> {
    match format {
        wgpu::TextureFormat::Rgba8Unorm
        | wgpu::TextureFormat::Bgra8Unorm
        | wgpu::TextureFormat::Rgb10a2Unorm => Some(0),
        wgpu::TextureFormat::Rgba8UnormSrgb | wgpu::TextureFormat::Bgra8UnormSrgb => Some(1),
        wgpu::TextureFormat::Rgba16Float => Some(2),
        _ => None,
    }
}

pub(crate) struct ExternalTextureEntry {
    pub(crate) generation: u32,
    pub(crate) _texture: wgpu::Texture,
    pub(crate) _view: wgpu::TextureView,
    pub(crate) bind_group: wgpu::BindGroup,
    pub(crate) src_kind: u32,
}

struct ExternalTextureSlot {
    /// Highest generation ever registered or unregistered for this `index`.
    generation: u32,
    /// `0` while live; monotonically assigned (`>= 1`) when transitioned to a tombstone.
    retired_seq: u64,
    /// `None` = tombstone for a dropped generation (prevents stale resurrection).
    entry: Option<ExternalTextureEntry>,
}

/// Generation-guarded external texture registry (`SPEC-V5-06-R2`, `SPEC-V6-02-R2`).
///
/// Index-recycling & bounded tombstone policy:
/// - Slots are keyed by `NativeViewId.index` inside a bounded `HashMap`
///   (`<= MAX_EXTERNAL_TEXTURE_SLOTS = 1024`, live entries `<= MAX_EXTERNAL_TEXTURES = 256`).
/// - Unregistering sets `entry = None` and assigns a monotonically increasing `retired_seq`
///   so stale/dropped IDs at `<= generation` deterministically fail with [`FormaError::StaleNode`].
/// - When inserting an absent `index` at full slot capacity (`live_count < MAX_EXTERNAL_TEXTURES`),
///   up to `TOMBSTONE_RECLAIM_BATCH` oldest tombstones with `generation < u32::MAX` are evicted;
///   `u32::MAX` tombstones stay pinned per-index (matching `NativeViewArena::release`) so they
///   never poison `retired_floor_generation` to `u32::MAX`.
/// - Evicted generations are bounded by `(retired_floor_generation, evicted_index_range)`.
///   Lookups check live/tombstoned `slots` first (preserving long-lived low-gen live slots);
///   absent indices return [`FormaError::StaleNode`] iff `index` lies inside
///   `[min_evicted_idx, max_evicted_idx]` and `generation <= retired_floor_generation`.
/// - Interleaved OS-owned overlay slots whose `index` lies inside
///   `[min_evicted_idx, max_evicted_idx]` with `generation <= retired_floor_generation`
///   fail closed with [`FormaError::StaleNode`]; fresh `NativeViewArena::allocate()` indices
///   above `max_evicted_idx` continue to work at `generation = 1`.
#[derive(Default)]
pub(crate) struct ExternalTextureTable {
    slots: std::collections::HashMap<u32, ExternalTextureSlot>,
    live_count: usize,
    /// Pre-incremented on every `unregister` (first retired slot gets `1`, live stays `0`).
    next_retired_seq: u64,
    /// Monotonic high-water mark of evicted generations (always `< u32::MAX` due to pinning).
    retired_floor_generation: u32,
    /// Inclusive `(min_index, max_index)` interval containing all evicted slot indices.
    evicted_index_range: Option<(u32, u32)>,
}

impl ExternalTextureTable {
    fn is_evicted_by_floor(&self, view_id: forma_kernel::NativeViewId) -> bool {
        self.evicted_index_range.is_some_and(|(min, max)| {
            view_id.index >= min
                && view_id.index <= max
                && view_id.generation <= self.retired_floor_generation
        })
    }

    fn has_evictable_tombstone(&self) -> bool {
        // Tombstones at `u32::MAX` stay pinned permanently to prevent global floor poisoning.
        self.slots
            .values()
            .any(|slot| slot.entry.is_none() && slot.generation < u32::MAX)
    }

    pub(crate) fn precheck_register(
        &self,
        view_id: forma_kernel::NativeViewId,
    ) -> Result<(), FormaError> {
        if view_id.generation == 0 {
            return Err(FormaError::StaleNode);
        }
        if let Some(slot) = self.slots.get(&view_id.index) {
            if view_id.generation < slot.generation
                || (view_id.generation == slot.generation && slot.entry.is_none())
            {
                return Err(FormaError::StaleNode);
            }
            let replacing_live = slot.entry.is_some();
            if !replacing_live && self.live_count >= MAX_EXTERNAL_TEXTURES {
                return Err(FormaError::InvalidOperation {
                    reason: format!("external texture limit exceeded ({MAX_EXTERNAL_TEXTURES})"),
                });
            }
            return Ok(());
        }
        if self.is_evicted_by_floor(view_id) {
            return Err(FormaError::StaleNode);
        }
        if self.live_count >= MAX_EXTERNAL_TEXTURES {
            return Err(FormaError::InvalidOperation {
                reason: format!("external texture limit exceeded ({MAX_EXTERNAL_TEXTURES})"),
            });
        }
        if self.slots.len() >= MAX_EXTERNAL_TEXTURE_SLOTS && !self.has_evictable_tombstone() {
            return Err(FormaError::InvalidOperation {
                reason: format!(
                    "external texture slot limit exceeded ({MAX_EXTERNAL_TEXTURE_SLOTS})"
                ),
            });
        }
        Ok(())
    }

    fn reclaim_oldest_tombstones_if_needed(&mut self) -> Result<(), FormaError> {
        if self.slots.len() < MAX_EXTERNAL_TEXTURE_SLOTS || self.live_count >= MAX_EXTERNAL_TEXTURES
        {
            return Ok(());
        }
        let mut tombstones: Vec<(u64, u32)> = self
            .slots
            .iter()
            .filter_map(|(&index, slot)| {
                (slot.entry.is_none() && slot.generation < u32::MAX)
                    .then_some((slot.retired_seq, index))
            })
            .collect();
        if tombstones.is_empty() {
            return Err(FormaError::InvalidOperation {
                reason: format!(
                    "external texture slot limit exceeded ({MAX_EXTERNAL_TEXTURE_SLOTS}): all tombstones pinned at u32::MAX"
                ),
            });
        }
        tombstones.sort_unstable();
        let evict_count = TOMBSTONE_RECLAIM_BATCH.min(tombstones.len());
        for (_, index) in tombstones.into_iter().take(evict_count) {
            if let Some(evicted) = self.slots.remove(&index) {
                self.retired_floor_generation =
                    self.retired_floor_generation.max(evicted.generation);
                self.evicted_index_range = Some(match self.evicted_index_range {
                    Some((min, max)) => (min.min(index), max.max(index)),
                    None => (index, index),
                });
            }
        }
        Ok(())
    }

    pub(crate) fn commit_register(
        &mut self,
        view_id: forma_kernel::NativeViewId,
        entry: ExternalTextureEntry,
    ) -> Result<(), FormaError> {
        self.precheck_register(view_id)?;
        if let Some(slot) = self.slots.get_mut(&view_id.index) {
            let was_live = slot.entry.is_some();
            slot.generation = view_id.generation;
            slot.retired_seq = 0;
            slot.entry = Some(entry);
            if !was_live {
                self.live_count = self.live_count.saturating_add(1);
            }
        } else {
            self.reclaim_oldest_tombstones_if_needed()?;
            self.slots.insert(
                view_id.index,
                ExternalTextureSlot {
                    generation: view_id.generation,
                    retired_seq: 0,
                    entry: Some(entry),
                },
            );
            self.live_count = self.live_count.saturating_add(1);
        }
        Ok(())
    }

    pub(crate) fn unregister(
        &mut self,
        view_id: forma_kernel::NativeViewId,
    ) -> Result<(), FormaError> {
        if view_id.generation == 0 {
            return Err(FormaError::StaleNode);
        }
        let Some(slot) = self.slots.get_mut(&view_id.index) else {
            return Err(FormaError::StaleNode);
        };
        if slot.generation != view_id.generation || slot.entry.is_none() {
            return Err(FormaError::StaleNode);
        }
        self.next_retired_seq = self.next_retired_seq.saturating_add(1);
        slot.entry = None;
        slot.retired_seq = self.next_retired_seq;
        self.live_count = self.live_count.saturating_sub(1);
        Ok(())
    }

    /// Validate a `NativeViewId` against the registry.
    ///
    /// Returns `Ok(true)` if live and registered, `Ok(false)` if never registered (OS-owned
    /// `HybridSurfaceHost` overlay slot outside the evicted floor range), or `Err(StaleNode)`
    /// if `gen == 0`, stale, dropped, or evicted under the floor range.
    pub(crate) fn lookup_status(
        &self,
        view_id: forma_kernel::NativeViewId,
    ) -> Result<bool, FormaError> {
        if view_id.generation == 0 {
            return Err(FormaError::StaleNode);
        }
        if let Some(slot) = self.slots.get(&view_id.index) {
            if view_id.generation < slot.generation {
                return Err(FormaError::StaleNode);
            }
            if view_id.generation == slot.generation {
                return match slot.entry.as_ref() {
                    Some(entry) if entry.generation == view_id.generation => Ok(true),
                    _ => Err(FormaError::StaleNode),
                };
            }
            return Ok(false);
        }
        if self.is_evicted_by_floor(view_id) {
            return Err(FormaError::StaleNode);
        }
        Ok(false)
    }

    pub(crate) fn get_live(
        &self,
        view_id: forma_kernel::NativeViewId,
    ) -> Option<&ExternalTextureEntry> {
        let slot = self.slots.get(&view_id.index)?;
        let entry = slot.entry.as_ref()?;
        (slot.generation == view_id.generation && entry.generation == view_id.generation)
            .then_some(entry)
    }

    /// Drops all live GPU textures/bind groups after device loss while preserving tombstones
    /// and `(retired_floor_generation, evicted_index_range)` so pre-loss `NativeViewId`s
    /// deterministically return `Err(FormaError::StaleNode)`. Returns the dropped entry count.
    pub(crate) fn clear_for_device_lost(&mut self) -> usize {
        let mut dropped = 0usize;
        let mut batch_seq: Option<u64> = None;
        for slot in self.slots.values_mut() {
            if slot.entry.take().is_some() {
                let seq = *batch_seq.get_or_insert_with(|| {
                    self.next_retired_seq = self.next_retired_seq.saturating_add(1);
                    self.next_retired_seq
                });
                slot.retired_seq = seq;
                dropped = dropped.saturating_add(1);
            }
        }
        self.live_count = 0;
        dropped
    }

    /// Sum of resident bytes for all currently live imported external textures.
    pub(crate) fn allocated_bytes(&self) -> u64 {
        self.slots
            .values()
            .filter_map(|slot| slot.entry.as_ref())
            .map(|entry| {
                crate::common::texture_bytes(
                    entry._texture.width(),
                    entry._texture.height(),
                    entry._texture.format(),
                ) as u64
            })
            .fold(0u64, u64::saturating_add)
    }
}

const EXT_TEX_WGSL: &str = r#"
struct VsOut {
    @builtin(position) pos: vec4<f32>,
};

@vertex
fn vs_main(@builtin(vertex_index) idx: u32) -> VsOut {
    var out: VsOut;
    let x = f32((idx << 1u) & 2u) * 2.0 - 1.0;
    let y = f32(idx & 2u) * 2.0 - 1.0;
    out.pos = vec4<f32>(x, y, 0.0, 1.0);
    return out;
}

struct ExtTexParams {
    rect: vec4<f32>,
    clip: vec4<f32>,
    radii: vec4<f32>,
    // x = occluder_count, y = target_is_hdr_p3 (0/1), z = src_kind (0=srgb_raw, 1=hw_linear_srgb, 2=linear_p3), w = 0
    flags: vec4<u32>,
    occluders: array<vec4<f32>, 128>,
};

@group(0) @binding(0) var ext_tex: texture_2d<f32>;
@group(0) @binding(1) var ext_samp: sampler;
@group(1) @binding(0) var<uniform> params: ExtTexParams;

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
fn fs_external_tex(in: VsOut) -> @location(0) vec4<f32> {
    let p = in.pos.xy;
    if p.x < params.clip.x || p.y < params.clip.y || p.x > params.clip.z || p.y > params.clip.w {
        discard;
    }
    let count = min(params.flags.x, 128u);
    for (var i: u32 = 0u; i < count; i = i + 1u) {
        let occ = params.occluders[i];
        if p.x >= occ.x && p.x < occ.x + occ.z && p.y >= occ.y && p.y < occ.y + occ.w {
            discard;
        }
    }
    let cov = rrect_coverage(p, params.rect, params.radii);
    if cov <= 0.0 {
        discard;
    }
    let uv = clamp((p - params.rect.xy) / max(params.rect.zw, vec2<f32>(1.0)), vec2<f32>(0.0), vec2<f32>(1.0));
    let sampled = textureSampleLevel(ext_tex, ext_samp, uv, 0.0);
    var rgb = sampled.rgb;
    if params.flags.y == 0u {
        if params.flags.z == 1u {
            rgb = linear_to_srgb3(rgb);
        } else if params.flags.z == 2u {
            rgb = linear_to_srgb3(clamp(linear_p3_to_linear_srgb(rgb), vec3<f32>(0.0), vec3<f32>(1.0)));
        }
    } else {
        if params.flags.z == 0u {
            rgb = linear_srgb_to_linear_p3(srgb_to_linear3(rgb));
        } else if params.flags.z == 1u {
            rgb = linear_srgb_to_linear_p3(rgb);
        }
    }
    return vec4<f32>(rgb, sampled.a * cov);
}
"#;

/// Lazily initialized WGSL composite pipeline for retained external GPU textures (`SPEC-V5-06-R2`).
pub(crate) struct ExternalTexturePipeline {
    ext_bgl: wgpu::BindGroupLayout,
    sampler: wgpu::Sampler,
    params_bgl: wgpu::BindGroupLayout,
    pipeline_sdr: Option<wgpu::RenderPipeline>,
    pipeline_hdr: Option<wgpu::RenderPipeline>,
    uniforms: Vec<wgpu::Buffer>,
}

impl ExternalTexturePipeline {
    pub(crate) fn new(device: &wgpu::Device) -> Self {
        let ext_bgl = device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
            label: Some("forma-ext-tex-bgl"),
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
            ],
        });
        let sampler = device.create_sampler(&wgpu::SamplerDescriptor {
            label: Some("forma-ext-tex-sampler"),
            address_mode_u: wgpu::AddressMode::ClampToEdge,
            address_mode_v: wgpu::AddressMode::ClampToEdge,
            address_mode_w: wgpu::AddressMode::ClampToEdge,
            mag_filter: wgpu::FilterMode::Linear,
            min_filter: wgpu::FilterMode::Linear,
            mipmap_filter: wgpu::MipmapFilterMode::Nearest,
            ..Default::default()
        });
        let params_bgl = device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
            label: Some("forma-ext-tex-params-bgl"),
            entries: &[wgpu::BindGroupLayoutEntry {
                binding: 0,
                visibility: wgpu::ShaderStages::FRAGMENT,
                ty: wgpu::BindingType::Buffer {
                    ty: wgpu::BufferBindingType::Uniform,
                    has_dynamic_offset: false,
                    min_binding_size: core::num::NonZeroU64::new(EXT_TEX_UBO_BYTES),
                },
                count: None,
            }],
        });
        Self {
            ext_bgl,
            sampler,
            params_bgl,
            pipeline_sdr: None,
            pipeline_hdr: None,
            uniforms: Vec::new(),
        }
    }

    fn create_entry_bind_group(
        &self,
        device: &wgpu::Device,
        view: &wgpu::TextureView,
    ) -> wgpu::BindGroup {
        device.create_bind_group(&wgpu::BindGroupDescriptor {
            label: Some("forma-ext-tex-bg"),
            layout: &self.ext_bgl,
            entries: &[
                wgpu::BindGroupEntry {
                    binding: 0,
                    resource: wgpu::BindingResource::TextureView(view),
                },
                wgpu::BindGroupEntry {
                    binding: 1,
                    resource: wgpu::BindingResource::Sampler(&self.sampler),
                },
            ],
        })
    }

    fn ensure_pipeline(&mut self, device: &wgpu::Device, target_format: wgpu::TextureFormat) {
        let is_hdr = target_format == wgpu::TextureFormat::Rgba16Float;
        let slot = if is_hdr {
            &mut self.pipeline_hdr
        } else {
            &mut self.pipeline_sdr
        };
        if slot.is_some() {
            return;
        }
        let source = format!("{}\n{}", crate::common::COLOR_MATH_WGSL, EXT_TEX_WGSL);
        let shader = device.create_shader_module(wgpu::ShaderModuleDescriptor {
            label: Some("forma-ext-tex-shader"),
            source: wgpu::ShaderSource::Wgsl(source.into()),
        });
        let layout = device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor {
            label: Some("forma-ext-tex-pl"),
            bind_group_layouts: &[Some(&self.ext_bgl), Some(&self.params_bgl)],
            immediate_size: 0,
        });
        *slot = Some(
            device.create_render_pipeline(&wgpu::RenderPipelineDescriptor {
                label: Some("forma-ext-tex-pipe"),
                layout: Some(&layout),
                vertex: wgpu::VertexState {
                    module: &shader,
                    entry_point: Some("vs_main"),
                    compilation_options: wgpu::PipelineCompilationOptions::default(),
                    buffers: &[],
                },
                fragment: Some(wgpu::FragmentState {
                    module: &shader,
                    entry_point: Some("fs_external_tex"),
                    compilation_options: wgpu::PipelineCompilationOptions::default(),
                    targets: &[Some(wgpu::ColorTargetState {
                        format: target_format,
                        blend: Some(wgpu::BlendState::ALPHA_BLENDING),
                        write_mask: wgpu::ColorWrites::ALL,
                    })],
                }),
                primitive: wgpu::PrimitiveState::default(),
                depth_stencil: None,
                multisample: wgpu::MultisampleState::default(),
                multiview_mask: None,
                cache: None,
            }),
        );
    }

    pub(crate) fn allocated_bytes(&self) -> u64 {
        self.uniforms
            .iter()
            .fold(0u64, |acc, buf| acc.saturating_add(buf.size()))
    }

    #[allow(clippy::too_many_arguments)]
    pub(crate) fn encode_op(
        &mut self,
        device: &wgpu::Device,
        queue: &wgpu::Queue,
        encoder: &mut wgpu::CommandEncoder,
        target: &wgpu::Texture,
        target_format: wgpu::TextureFormat,
        table: &ExternalTextureTable,
        op: &ExternalTextureOp,
        dirty_rect: Option<forma_kernel::Rect>,
        slot_cursor: &mut usize,
    ) -> bool {
        if *slot_cursor >= MAX_EXT_DRAW_UNIFORMS {
            return false;
        }
        let Some(entry) = table.get_live(op.view_id) else {
            return false;
        };
        let eff_clip = match dirty_rect {
            Some(d) => match op.clip_rect.intersect(d) {
                Some(c) => c,
                None => return false,
            },
            None => op.clip_rect,
        };
        let (w, h) = (target.width(), target.height());
        if w == 0 || h == 0 {
            return false;
        }
        let x0 = (eff_clip.x.floor().max(0.0) as u32).min(w);
        let y0 = (eff_clip.y.floor().max(0.0) as u32).min(h);
        let x1 = ((eff_clip.x + eff_clip.width).ceil().max(0.0) as u32).min(w);
        let y1 = ((eff_clip.y + eff_clip.height).ceil().max(0.0) as u32).min(h);
        if x1 <= x0 || y1 <= y0 {
            return false;
        }
        let slot = *slot_cursor;
        *slot_cursor += 1;
        while self.uniforms.len() <= slot {
            self.uniforms
                .push(device.create_buffer(&wgpu::BufferDescriptor {
                    label: Some("forma-ext-tex-ubo"),
                    size: EXT_TEX_UBO_BYTES,
                    usage: wgpu::BufferUsages::UNIFORM | wgpu::BufferUsages::COPY_DST,
                    mapped_at_creation: false,
                }));
        }
        let mut bytes = vec![0u8; EXT_TEX_UBO_BYTES as usize];
        let write_vec4 = |buf: &mut [u8], off: usize, v: [f32; 4]| {
            for (i, f) in v.iter().enumerate() {
                buf[off + i * 4..off + (i + 1) * 4].copy_from_slice(&f.to_le_bytes());
            }
        };
        write_vec4(
            &mut bytes,
            0,
            [op.rect.x, op.rect.y, op.rect.width, op.rect.height],
        );
        write_vec4(
            &mut bytes,
            16,
            [
                eff_clip.x,
                eff_clip.y,
                eff_clip.x + eff_clip.width,
                eff_clip.y + eff_clip.height,
            ],
        );
        write_vec4(&mut bytes, 32, [op.clip_radius; 4]);
        let occ_count = op.occluding_rects.len().min(MAX_SHADER_OCCLUDERS);
        let target_is_hdr = u32::from(target_format == wgpu::TextureFormat::Rgba16Float);
        let meta = [occ_count as u32, target_is_hdr, entry.src_kind, 0u32];
        for (i, m) in meta.iter().enumerate() {
            bytes[48 + i * 4..48 + (i + 1) * 4].copy_from_slice(&m.to_le_bytes());
        }
        for (i, occ) in op.occluding_rects.iter().take(occ_count).enumerate() {
            write_vec4(
                &mut bytes,
                64 + i * 16,
                [occ.x, occ.y, occ.width, occ.height],
            );
        }
        queue.write_buffer(&self.uniforms[slot], 0, &bytes);
        let params_bg = device.create_bind_group(&wgpu::BindGroupDescriptor {
            label: Some("forma-ext-tex-params-bg"),
            layout: &self.params_bgl,
            entries: &[wgpu::BindGroupEntry {
                binding: 0,
                resource: self.uniforms[slot].as_entire_binding(),
            }],
        });
        self.ensure_pipeline(device, target_format);
        let Some(pipe) = (if target_is_hdr == 1 {
            self.pipeline_hdr.as_ref()
        } else {
            self.pipeline_sdr.as_ref()
        }) else {
            return false;
        };
        let dst_view = target.create_view(&wgpu::TextureViewDescriptor::default());
        let mut rpass = encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
            label: Some("forma-ext-tex-pass"),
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
        rpass.set_pipeline(pipe);
        rpass.set_bind_group(0, &entry.bind_group, &[]);
        rpass.set_bind_group(1, &params_bg, &[]);
        rpass.set_scissor_rect(x0, y0, x1 - x0, y1 - y0);
        rpass.draw(0..3, 0..1);
        true
    }
}

const WIDE_COLOR_WGSL: &str = r#"
struct VsOut {
    @builtin(position) pos: vec4<f32>,
};

@vertex
fn vs_main(@builtin(vertex_index) idx: u32) -> VsOut {
    var out: VsOut;
    let x = f32((idx << 1u) & 2u) * 2.0 - 1.0;
    let y = f32(idx & 2u) * 2.0 - 1.0;
    out.pos = vec4<f32>(x, y, 0.0, 1.0);
    return out;
}

struct WideRectParams {
    rect: vec4<f32>,
    radii: vec4<f32>,
    clip: vec4<f32>,
    color: vec4<f32>,
    // x = ColorSpace (0=Srgb, 1=SrgbLinear, 2=DisplayP3, 3=ExtendedLinear)
    flags: vec4<u32>,
};

@group(0) @binding(0) var<uniform> params: WideRectParams;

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
fn fs_wide_rect(in: VsOut) -> @location(0) vec4<f32> {
    let p = in.pos.xy;
    if p.x < params.clip.x || p.y < params.clip.y || p.x > params.clip.z || p.y > params.clip.w {
        discard;
    }
    let cov = rrect_coverage(p, params.rect, params.radii);
    if cov <= 0.0 {
        discard;
    }
    var rgb = params.color.rgb;
    if params.flags.x == 0u {
        rgb = linear_srgb_to_linear_p3(srgb_to_linear3(rgb));
    } else if params.flags.x == 1u {
        rgb = linear_srgb_to_linear_p3(rgb);
    } else if params.flags.x == 2u {
        rgb = srgb_to_linear3(rgb);
    }
    return vec4<f32>(rgb, clamp(params.color.a, 0.0, 1.0) * cov);
}
"#;

/// Lazily initialized HDR/wide-gamut rounded-rect pipeline targeting `Rgba16Float` (`SPEC-V5-06-R2`).
#[derive(Default)]
pub(crate) struct WideColorPipeline {
    bgl: Option<wgpu::BindGroupLayout>,
    pipeline: Option<wgpu::RenderPipeline>,
    uniforms: Vec<wgpu::Buffer>,
}

impl WideColorPipeline {
    fn ensure_pipeline(&mut self, device: &wgpu::Device, target_format: wgpu::TextureFormat) {
        if self.pipeline.is_some() {
            return;
        }
        let bgl = device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
            label: Some("forma-wide-color-bgl"),
            entries: &[wgpu::BindGroupLayoutEntry {
                binding: 0,
                visibility: wgpu::ShaderStages::FRAGMENT,
                ty: wgpu::BindingType::Buffer {
                    ty: wgpu::BufferBindingType::Uniform,
                    has_dynamic_offset: false,
                    min_binding_size: core::num::NonZeroU64::new(WIDE_COLOR_UBO_BYTES),
                },
                count: None,
            }],
        });
        let source = format!("{}\n{}", crate::common::COLOR_MATH_WGSL, WIDE_COLOR_WGSL);
        let shader = device.create_shader_module(wgpu::ShaderModuleDescriptor {
            label: Some("forma-wide-color-shader"),
            source: wgpu::ShaderSource::Wgsl(source.into()),
        });
        let layout = device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor {
            label: Some("forma-wide-color-pl"),
            bind_group_layouts: &[Some(&bgl)],
            immediate_size: 0,
        });
        let pipe = device.create_render_pipeline(&wgpu::RenderPipelineDescriptor {
            label: Some("forma-wide-color-pipe"),
            layout: Some(&layout),
            vertex: wgpu::VertexState {
                module: &shader,
                entry_point: Some("vs_main"),
                compilation_options: wgpu::PipelineCompilationOptions::default(),
                buffers: &[],
            },
            fragment: Some(wgpu::FragmentState {
                module: &shader,
                entry_point: Some("fs_wide_rect"),
                compilation_options: wgpu::PipelineCompilationOptions::default(),
                targets: &[Some(wgpu::ColorTargetState {
                    format: target_format,
                    blend: Some(wgpu::BlendState::ALPHA_BLENDING),
                    write_mask: wgpu::ColorWrites::ALL,
                })],
            }),
            primitive: wgpu::PrimitiveState::default(),
            depth_stencil: None,
            multisample: wgpu::MultisampleState::default(),
            multiview_mask: None,
            cache: None,
        });
        self.bgl = Some(bgl);
        self.pipeline = Some(pipe);
    }

    pub(crate) fn allocated_bytes(&self) -> u64 {
        self.uniforms
            .iter()
            .fold(0u64, |acc, buf| acc.saturating_add(buf.size()))
    }

    #[allow(clippy::too_many_arguments)]
    pub(crate) fn encode_batch(
        &mut self,
        device: &wgpu::Device,
        queue: &wgpu::Queue,
        encoder: &mut wgpu::CommandEncoder,
        target: &wgpu::Texture,
        target_format: wgpu::TextureFormat,
        ops: &[WideRectOp],
        dirty_rect: Option<forma_kernel::Rect>,
        slot_cursor: &mut usize,
    ) -> u32 {
        let (w, h) = (target.width(), target.height());
        if ops.is_empty() || w == 0 || h == 0 {
            return 0;
        }
        self.ensure_pipeline(device, target_format);
        let (Some(bgl), Some(pipe)) = (self.bgl.as_ref(), self.pipeline.as_ref()) else {
            return 0;
        };
        let mut prepared: Vec<(wgpu::BindGroup, (u32, u32, u32, u32))> =
            Vec::with_capacity(ops.len());
        for op in ops {
            if *slot_cursor >= MAX_WIDE_COLOR_UNIFORMS {
                break;
            }
            let eff_clip = match dirty_rect {
                Some(d) => match op.clip.intersect(d) {
                    Some(c) => c,
                    None => continue,
                },
                None => op.clip,
            };
            let x0 = (eff_clip.x.floor().max(0.0) as u32).min(w);
            let y0 = (eff_clip.y.floor().max(0.0) as u32).min(h);
            let x1 = ((eff_clip.x + eff_clip.width).ceil().max(0.0) as u32).min(w);
            let y1 = ((eff_clip.y + eff_clip.height).ceil().max(0.0) as u32).min(h);
            if x1 <= x0 || y1 <= y0 {
                continue;
            }
            let slot = *slot_cursor;
            *slot_cursor += 1;
            while self.uniforms.len() <= slot {
                self.uniforms
                    .push(device.create_buffer(&wgpu::BufferDescriptor {
                        label: Some("forma-wide-color-ubo"),
                        size: WIDE_COLOR_UBO_BYTES,
                        usage: wgpu::BufferUsages::UNIFORM | wgpu::BufferUsages::COPY_DST,
                        mapped_at_creation: false,
                    }));
            }
            let space_id = match op.color.space {
                forma_kernel::ColorSpace::Srgb => 0u32,
                forma_kernel::ColorSpace::SrgbLinear => 1u32,
                forma_kernel::ColorSpace::DisplayP3 => 2u32,
                forma_kernel::ColorSpace::ExtendedLinear => 3u32,
            };
            let mut bytes = [0u8; WIDE_COLOR_UBO_BYTES as usize];
            let write_vec4 = |buf: &mut [u8], off: usize, v: [f32; 4]| {
                for (i, f) in v.iter().enumerate() {
                    buf[off + i * 4..off + (i + 1) * 4].copy_from_slice(&f.to_le_bytes());
                }
            };
            write_vec4(
                &mut bytes,
                0,
                [op.rect.x, op.rect.y, op.rect.width, op.rect.height],
            );
            write_vec4(&mut bytes, 16, op.radii);
            write_vec4(
                &mut bytes,
                32,
                [
                    eff_clip.x,
                    eff_clip.y,
                    eff_clip.x + eff_clip.width,
                    eff_clip.y + eff_clip.height,
                ],
            );
            write_vec4(
                &mut bytes,
                48,
                [op.color.r, op.color.g, op.color.b, op.color.alpha],
            );
            bytes[64..68].copy_from_slice(&space_id.to_le_bytes());
            queue.write_buffer(&self.uniforms[slot], 0, &bytes);
            let bg = device.create_bind_group(&wgpu::BindGroupDescriptor {
                label: Some("forma-wide-color-bg"),
                layout: bgl,
                entries: &[wgpu::BindGroupEntry {
                    binding: 0,
                    resource: self.uniforms[slot].as_entire_binding(),
                }],
            });
            prepared.push((bg, (x0, y0, x1 - x0, y1 - y0)));
        }
        if prepared.is_empty() {
            return 0;
        }
        let dst_view = target.create_view(&wgpu::TextureViewDescriptor::default());
        let mut rpass = encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
            label: Some("forma-wide-color-batch-pass"),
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
        rpass.set_pipeline(pipe);
        for (bg, (sx, sy, sw, sh)) in &prepared {
            rpass.set_bind_group(0, bg, &[]);
            rpass.set_scissor_rect(*sx, *sy, *sw, *sh);
            rpass.draw(0..3, 0..1);
        }
        prepared.len() as u32
    }
}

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
    /// External GPU texture composite draws actually encoded in the last frame.
    pub encoded_ext_textures: u32,
    /// `SceneItem::WideRect` draws actually encoded through `WideColorPipeline` in the last frame.
    pub encoded_wide_rects: u32,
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
    dirty_f32: bool,
    latest: Option<forma_kernel::PixelBuffer>,
    latest_f32: Option<Vec<f32>>,
}

impl ReadbackCache {
    fn invalidate(&mut self) {
        self.dirty = true;
        self.dirty_f32 = true;
        self.latest = None;
        self.latest_f32 = None;
    }

    fn reset_clean(&mut self) {
        self.dirty = false;
        self.dirty_f32 = false;
        self.latest = None;
        self.latest_f32 = None;
    }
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
    blob: vello::peniko::Blob<u8>,
}

/// Byte-budgeted LRU cache of `peniko::Blob<u8>` handles keyed by `ImageBuffer::content_id`
/// (with full-byte hash fallback when `content_id == 0`) so GPU frames reuse stable `Blob::id()`.
#[derive(Debug)]
pub(crate) struct ImageBlobCache {
    cache: ByteBudgetLru<ImageCacheKey, CachedImageBlob>,
    atlas_active: bool,
    keepalive_patches_emitted: u64,
    #[cfg(test)]
    dirty_marks_emitted: u64,
}

impl Default for ImageBlobCache {
    fn default() -> Self {
        Self {
            cache: ByteBudgetLru::new(DEFAULT_IMAGE_CACHE_BUDGET_BYTES),
            atlas_active: false,
            keepalive_patches_emitted: 0,
            #[cfg(test)]
            dirty_marks_emitted: 0,
        }
    }
}

impl ImageBlobCache {
    pub(crate) fn get_or_insert(
        &mut self,
        image: &forma_kernel::ImageBuffer,
    ) -> vello::peniko::Blob<u8> {
        self.atlas_active = true;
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
            CachedImageBlob { blob: blob.clone() },
            image.rgba.len(),
        );
        blob
    }

    /// Emit one offscreen transparent 2-stop ramp (`Patch::Ramp`, `vello_encoding::encoding:531`)
    /// when `resources.patches` is empty and cached images are resident, keeping `vello 0.9`'s
    /// persistent 1024x1024 image atlas alive without per-frame O(N) dirty storms.
    pub(crate) fn preserve_atlas_if_patchless(&mut self, scene: &mut vello::Scene) {
        if !self.atlas_active
            || self.cache.is_empty()
            || !scene.encoding().resources.patches.is_empty()
        {
            return;
        }
        use vello::peniko::kurbo::{Affine, Rect as KRect};
        use vello::peniko::{Brush, Color, ColorStop, Fill, Gradient};
        let grad = Gradient::new_linear((-10.0, -10.0), (-9.0, -9.0)).with_stops([
            ColorStop {
                offset: 0.0,
                color: Color::TRANSPARENT.into(),
            },
            ColorStop {
                offset: 1.0,
                color: Color::TRANSPARENT.into(),
            },
        ]);
        let brush: Brush = grad.into();
        scene.fill(
            Fill::NonZero,
            Affine::IDENTITY,
            &brush,
            None,
            &KRect::new(-10.0, -10.0, -9.0, -9.0),
        );
        self.keepalive_patches_emitted = self.keepalive_patches_emitted.saturating_add(1);
    }

    #[cfg(test)]
    pub(crate) fn keepalive_patches_emitted(&self) -> u64 {
        self.keepalive_patches_emitted
    }

    #[cfg(test)]
    pub(crate) fn dirty_marks_emitted(&self) -> u64 {
        self.dirty_marks_emitted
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
    offscreen_format: wgpu::TextureFormat,
    rgba16f_filterable: bool,
    offscreen: Option<wgpu::Texture>,
    damage_offscreen: Option<wgpu::Texture>,
    staging: Option<wgpu::Buffer>,
    readback: std::sync::Mutex<ReadbackCache>,
    last_draw_calls: u32,
    last_frame_counters: GpuFrameCounters,
    fonts: ByteBudgetLru<u64, CachedFont>,
    image_cache: ImageBlobCache,
    missing_font_count: u64,
    deterministic_atlas: bool,
    deterministic_frame_sig: Option<(usize, u64)>,
    active_atlas_map: ByteBudgetLru<crate::glyph_atlas::GlyphAtlasKey, [u8; 4]>,
    blur: DualKawasePipelines,
    external_textures: std::sync::Mutex<ExternalTextureTable>,
    external_pipeline: ExternalTexturePipeline,
    wide_pipeline: WideColorPipeline,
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
            SceneItem::WideRect {
                rect,
                radii,
                color,
                clip,
            } => {
                if !crate::common::is_valid_rect(*rect) {
                    continue;
                }
                let Ok(rgba) = color.to_srgb_rgba8() else {
                    continue;
                };
                if rgba[3] == 0 {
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
                scene.fill(
                    Fill::NonZero,
                    Affine::IDENTITY,
                    crate::common::to_color(rgba),
                    None,
                    &rrect,
                );
                if clip.is_some() {
                    scene.pop_layer();
                }
                draw_calls = draw_calls.saturating_add(1);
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

fn classify_external_texture_op(
    stack: &[LayerFrame],
    slot: &forma_kernel::NativeViewSlot,
) -> Result<Option<ExternalTextureOp>, FormaError> {
    if !crate::common::is_valid_rect(slot.rect) {
        return Ok(None);
    }
    let mut dx = 0.0f64;
    let mut dy = 0.0f64;
    for frame in stack {
        if frame.non_axis_aligned || frame.opacity < 0.999 {
            return Err(FormaError::InvalidOperation {
                reason: String::from(
                    "external texture inside non-axis-aligned or translucent PushLayer is unsupported",
                ),
            });
        }
        dx = frame.world_dx;
        dy = frame.world_dy;
    }
    let world_rect = translate_rect(slot.rect, dx, dy);
    let mut eff = match slot.clip_rect {
        Some(c) => match world_rect.intersect(translate_rect(c, dx, dy)) {
            Some(r) => r,
            None => return Ok(None),
        },
        None => world_rect,
    };
    for frame in stack {
        if let Some(wc) = frame.world_clip {
            if crate::common::has_nonzero_radius(wc.radii)
                && !rect_inside_rounded_rect(eff, wc.rect, wc.radii)
            {
                return Err(FormaError::InvalidOperation {
                    reason: String::from(
                        "external texture inside cutting rounded PushLayer clip is unsupported",
                    ),
                });
            }
            eff = match eff.intersect(wc.rect) {
                Some(r) => r,
                None => return Ok(None),
            };
        }
    }
    if !crate::common::is_valid_rect(eff) {
        return Ok(None);
    }
    let occluding_rects = slot
        .occluding_rects
        .iter()
        .take(MAX_SHADER_OCCLUDERS)
        .copied()
        .map(|r| translate_rect(r, dx, dy))
        .collect();
    Ok(Some(ExternalTextureOp {
        view_id: slot.view_id,
        rect: world_rect,
        clip_rect: eff,
        clip_radius: slot.clip_radius,
        occluding_rects,
    }))
}

fn classify_wide_rect_op(
    stack: &[LayerFrame],
    rect: forma_kernel::Rect,
    radii: [f32; 4],
    color: forma_kernel::WideColor,
    clip: Option<forma_kernel::Rect>,
) -> Result<Option<WideRectOp>, FormaError> {
    if !crate::common::is_valid_rect(rect)
        || !color.r.is_finite()
        || !color.g.is_finite()
        || !color.b.is_finite()
        || !color.alpha.is_finite()
    {
        return Ok(None);
    }
    let mut dx = 0.0f64;
    let mut dy = 0.0f64;
    let mut alpha = color.alpha.clamp(0.0, 1.0);
    for frame in stack {
        if frame.non_axis_aligned {
            return Err(FormaError::InvalidOperation {
                reason: String::from(
                    "WideRect on Rgba16Float inside non-axis-aligned PushLayer is unsupported",
                ),
            });
        }
        dx = frame.world_dx;
        dy = frame.world_dy;
        alpha *= frame.opacity;
    }
    if alpha <= 0.0 {
        return Ok(None);
    }
    let world_rect = translate_rect(rect, dx, dy);
    let mut eff = match clip {
        Some(c) => match world_rect.intersect(translate_rect(c, dx, dy)) {
            Some(r) => r,
            None => return Ok(None),
        },
        None => world_rect,
    };
    for frame in stack {
        if let Some(wc) = frame.world_clip {
            if crate::common::has_nonzero_radius(wc.radii)
                && !rect_inside_rounded_rect(eff, wc.rect, wc.radii)
            {
                return Err(FormaError::InvalidOperation {
                    reason: String::from(
                        "WideRect on Rgba16Float inside cutting rounded PushLayer clip is unsupported",
                    ),
                });
            }
            eff = match eff.intersect(wc.rect) {
                Some(r) => r,
                None => return Ok(None),
            };
        }
    }
    if !crate::common::is_valid_rect(eff) {
        return Ok(None);
    }
    Ok(Some(WideRectOp {
        rect: world_rect,
        radii,
        color: forma_kernel::WideColor { alpha, ..color },
        clip: eff,
    }))
}

pub(crate) struct PreparedCompositePlan {
    pub(crate) ops: Vec<FrameCompositeOp>,
    pub(crate) wide_ops: Vec<WideRectOp>,
    pub(crate) draw_calls: u32,
}

/// Phase 1: split vector segments at promoted `BackdropBlur`, live `ExternalTexture`, and (on
/// `Rgba16Float`) `WideRect` items, rasterize each non-empty vector segment into `blur.overlay_pool`
/// via `vello`, and emit ordered [`FrameCompositeOp`]s for Phase 2's single Forma `CommandEncoder`.
#[allow(clippy::too_many_arguments)]
pub(crate) fn prepare_composite_plan(
    scene: &mut vello::Scene,
    renderer_mtx: &std::sync::Mutex<vello::Renderer>,
    blur: &mut DualKawasePipelines,
    device: &wgpu::Device,
    queue: &wgpu::Queue,
    width: u32,
    height: u32,
    target_format: wgpu::TextureFormat,
    ext_table: Option<&ExternalTextureTable>,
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
    let is_hdr = target_format == wgpu::TextureFormat::Rgba16Float;

    let mut stack: Vec<LayerFrame> = Vec::new();
    let mut seg_open_layers: Vec<LayerFrame> = Vec::new();
    let mut seg_start = 0usize;
    let mut seg_count = 0usize;
    let mut ops: Vec<FrameCompositeOp> = Vec::new();
    let mut wide_ops: Vec<WideRectOp> = Vec::new();
    let mut ext_draws = 0usize;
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
        if *seg_count >= max_segments {
            return Err(FormaError::InvalidOperation {
                reason: format!("overlay segment budget exceeded ({max_segments})"),
            });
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
        image_cache.preserve_atlas_if_patchless(scene);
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
        match item {
            SceneItem::PushLayer {
                clip,
                opacity,
                transform,
            } => push_layer_to_stack(&mut stack, *clip, *opacity, *transform),
            SceneItem::PopLayer => {
                let _ = stack.pop();
            }
            SceneItem::NativeViewSlot(slot) => {
                let is_live = match ext_table {
                    Some(table) => table.lookup_status(slot.view_id)?,
                    None => {
                        if slot.view_id.generation == 0 {
                            return Err(FormaError::StaleNode);
                        }
                        false
                    }
                };
                if !is_live {
                    continue;
                }
                let Some(ext_op) = classify_external_texture_op(&stack, slot)? else {
                    continue;
                };
                if ext_draws >= MAX_EXT_DRAW_UNIFORMS {
                    return Err(FormaError::InvalidOperation {
                        reason: format!(
                            "external texture uniform budget exceeded ({MAX_EXT_DRAW_UNIFORMS})"
                        ),
                    });
                }
                let need_new_seg = seg_count == 0 || slice_has_drawable(&items[seg_start..idx]);
                let projected_segs = seg_count + usize::from(need_new_seg);
                let has_more_drawable = slice_has_drawable(&items[idx + 1..]);
                let total_needed = projected_segs + usize::from(has_more_drawable);
                if total_needed > max_segments {
                    return Err(FormaError::InvalidOperation {
                        reason: format!(
                            "overlay segment budget exceeded for external texture ({total_needed} > {max_segments})"
                        ),
                    });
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
                ops.push(FrameCompositeOp::ExternalTexture(ext_op));
                ext_draws += 1;
                seg_start = idx + 1;
                seg_open_layers.clone_from(&stack);
                draw_calls = draw_calls.saturating_add(1);
            }
            SceneItem::WideRect {
                rect,
                radii,
                color,
                clip,
            } if is_hdr => {
                let Some(wop) = classify_wide_rect_op(&stack, *rect, *radii, *color, *clip)? else {
                    seg_start = if seg_start == idx { idx + 1 } else { seg_start };
                    continue;
                };
                if wide_ops.len() >= MAX_WIDE_COLOR_UNIFORMS {
                    return Err(FormaError::InvalidOperation {
                        reason: format!(
                            "WideRect uniform budget exceeded ({MAX_WIDE_COLOR_UNIFORMS})"
                        ),
                    });
                }
                // Do not split adjacent WideRects on Rgba16Float — coalesce into one render pass batch.
                let seg_has_drawable = slice_has_drawable(&items[seg_start..idx]);
                if seg_count > 0
                    && !seg_has_drawable
                    && let Some(FrameCompositeOp::WideRectBatch { len, .. }) = ops.last_mut()
                {
                    wide_ops.push(wop);
                    *len += 1;
                    seg_start = idx + 1;
                    seg_open_layers.clone_from(&stack);
                    draw_calls = draw_calls.saturating_add(1);
                    continue;
                }
                let need_new_seg = seg_count == 0 || seg_has_drawable;
                let projected_segs = seg_count + usize::from(need_new_seg);
                let has_more_drawable = slice_has_drawable(&items[idx + 1..]);
                let total_needed = projected_segs + usize::from(has_more_drawable);
                if total_needed > max_segments {
                    return Err(FormaError::InvalidOperation {
                        reason: format!(
                            "overlay segment budget exceeded for WideRect on Rgba16Float ({total_needed} > {max_segments})"
                        ),
                    });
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
                let start = wide_ops.len();
                wide_ops.push(wop);
                ops.push(FrameCompositeOp::WideRectBatch { start, len: 1 });
                seg_start = idx + 1;
                seg_open_layers.clone_from(&stack);
                draw_calls = draw_calls.saturating_add(1);
            }
            SceneItem::BackdropBlur {
                rect,
                radii,
                sigma,
                tint,
                clip,
            } => {
                let Some(blur_op) = classify_blur_op(&stack, *rect, *radii, *sigma, *tint, *clip)
                else {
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

    if (seg_start < items.len() && slice_has_drawable(&items[seg_start..])) || seg_count == 0 {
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

    Ok(PreparedCompositePlan {
        ops,
        wide_ops,
        draw_calls,
    })
}

/// Phase 1 + Phase 2 batched renderer: executes all Forma-owned blits, Dual-Kawase blurs,
/// external textures, and HDR `WideRect` batches inside 1 `CommandEncoder` and 1 `queue.submit`.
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
    target_format: wgpu::TextureFormat,
    ext_table: Option<&ExternalTextureTable>,
    ext_pipeline: Option<&mut ExternalTexturePipeline>,
    wide_pipeline: Option<&mut WideColorPipeline>,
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
        target_format,
        ext_table,
        fonts,
        image_cache,
        missing_font_count,
        items,
        dirty_scissor,
        &mut counters,
        extension,
    )?;
    let mut encoder = create_counted_encoder(device, "forma-gpu-frame-enc", &mut counters);
    let mut blur_slot = 0usize;
    let mut comp_slot = 0usize;
    let ext_arg = ext_pipeline.zip(ext_table);
    let wide_arg = wide_pipeline.map(|p| (p, plan.wide_ops.as_slice()));
    let encoded = blur.encode_all(
        device,
        queue,
        &mut encoder,
        target,
        &plan.ops,
        dirty_rect,
        &mut blur_slot,
        &mut comp_slot,
        ext_arg,
        wide_arg,
    );
    counters.encoded_blurs_per_frame = encoded.blurs;
    counters.encoded_ext_textures = encoded.ext_textures;
    counters.encoded_wide_rects = encoded.wide_rects;
    submit_counted_encoder(queue, encoder, &mut counters);
    Ok((plan.draw_calls, counters))
}

/// Validates and registers a zero-copy external GPU texture inside a `wgpu` validation scope
/// while keeping `ext_table` unlocked across `pollster::block_on(scope.pop())`.
#[allow(clippy::too_many_arguments)]
pub(crate) fn register_external_texture_checked(
    device: &wgpu::Device,
    ext_table: &std::sync::Mutex<ExternalTextureTable>,
    ext_pipeline: &ExternalTexturePipeline,
    rgba16f_filterable: bool,
    texture_counters: &forma_kernel::ExternalTextureCounters,
    view_id: forma_kernel::NativeViewId,
    texture: &wgpu::Texture,
) -> Result<(), FormaError> {
    if view_id.generation == 0 {
        return Err(FormaError::StaleNode);
    }
    if texture.width() == 0 || texture.height() == 0 {
        return Err(FormaError::InvalidOperation {
            reason: String::from("external texture dimensions must be non-zero"),
        });
    }
    if texture.dimension() != wgpu::TextureDimension::D2 {
        return Err(FormaError::InvalidOperation {
            reason: String::from("external texture must be 2D"),
        });
    }
    if !texture
        .usage()
        .contains(wgpu::TextureUsages::TEXTURE_BINDING)
    {
        return Err(FormaError::InvalidOperation {
            reason: String::from("external texture must include TEXTURE_BINDING usage"),
        });
    }
    let format = texture.format();
    let Some(src_kind) = external_source_kind(format) else {
        return Err(FormaError::InvalidOperation {
            reason: format!("unsupported external texture format: {format:?}"),
        });
    };
    if format == wgpu::TextureFormat::Rgba16Float && !rgba16f_filterable {
        return Err(FormaError::InvalidOperation {
            reason: String::from("Rgba16Float external texture is not filterable on adapter"),
        });
    }
    {
        let guard = ext_table.lock().map_err(|_| FormaError::InvalidOperation {
            reason: String::from("external texture registry mutex poisoned"),
        })?;
        guard.precheck_register(view_id)?;
    }
    // Create view + bind group outside the mutex so `pollster::block_on(scope.pop())` never holds a lock.
    let scope = device.push_error_scope(wgpu::ErrorFilter::Validation);
    let view = texture.create_view(&wgpu::TextureViewDescriptor {
        label: Some("forma-ext-tex-view"),
        format: Some(format),
        dimension: Some(wgpu::TextureViewDimension::D2),
        aspect: wgpu::TextureAspect::All,
        base_mip_level: 0,
        mip_level_count: Some(1),
        base_array_layer: 0,
        array_layer_count: Some(1),
        usage: None,
    });
    let bind_group = ext_pipeline.create_entry_bind_group(device, &view);
    if let Some(err) = pollster::block_on(scope.pop()) {
        return Err(FormaError::InvalidOperation {
            reason: format!("external texture validation failed: {err}"),
        });
    }
    {
        let mut guard = ext_table.lock().map_err(|_| FormaError::InvalidOperation {
            reason: String::from("external texture registry mutex poisoned"),
        })?;
        guard.commit_register(
            view_id,
            ExternalTextureEntry {
                generation: view_id.generation,
                _texture: texture.clone(),
                _view: view,
                bind_group,
                src_kind,
            },
        )?;
    }
    texture_counters.record_gpu_import();
    Ok(())
}

/// Scans all `NativeViewSlot` items against `ext_table` and returns whether any live external
/// texture intersects `initial_bbox`. Always finishes the scan so later tombstoned slots still
/// fail closed with [`FormaError::StaleNode`].
pub(crate) fn damage_touches_live_ext_texture(
    items: &[forma_kernel::SceneItem],
    ext_table: &ExternalTextureTable,
    initial_bbox: forma_kernel::Rect,
) -> Result<bool, FormaError> {
    let mut layer_stack = Vec::new();
    let mut hit = false;
    for item in items {
        match item {
            forma_kernel::SceneItem::PushLayer {
                clip,
                opacity,
                transform,
            } => push_layer_to_stack(&mut layer_stack, *clip, *opacity, *transform),
            forma_kernel::SceneItem::PopLayer => {
                let _ = layer_stack.pop();
            }
            forma_kernel::SceneItem::NativeViewSlot(slot) => {
                if ext_table.lookup_status(slot.view_id)?
                    && let Some(ext_op) = classify_external_texture_op(&layer_stack, slot)?
                    && ext_op.clip_rect.intersect(initial_bbox).is_some()
                {
                    hit = true;
                }
            }
            _ => {}
        }
    }
    Ok(hit)
}

impl GpuBackend {
    /// 构造 Level 0/1 执行体（默认 SDR `Rgba8Unorm` 离屏目标）。
    ///
    /// # Errors
    /// 无 GPU 适配器 / 设备或渲染器创建失败时返回 `FormaError`。
    pub fn new(width: u16, height: u16) -> Result<Self, FormaError> {
        Self::new_with_config(width, height, GpuBackendConfig::default())
    }

    /// Construct with explicit color-space configuration (`SPEC-V5-06-R2`).
    ///
    /// Checks `adapter.get_texture_format_features(Rgba16Float)` for render/sample/copy usages
    /// (never `STORAGE_BINDING`) and `FILTERABLE` before promoting to `Rgba16Float`.
    ///
    /// # Errors
    /// Returns [`FormaError::InvalidOperation`] for zero dimensions or [`FormaError::CapabilityDenied`]
    /// if no adapter/device/renderer can be created.
    pub fn new_with_config(
        width: u16,
        height: u16,
        config: GpuBackendConfig,
    ) -> Result<Self, FormaError> {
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
        let (rgba16f_filterable, rgba16f_usable) = rgba16f_format_usable(&adapter);
        let wants_hdr = matches!(
            config.color_space,
            crate::gpu_window::ColorSpacePreference::HdrExtendedLinear
                | crate::gpu_window::ColorSpacePreference::DisplayP3
        );
        let offscreen_format = if wants_hdr && rgba16f_usable {
            wgpu::TextureFormat::Rgba16Float
        } else {
            wgpu::TextureFormat::Rgba8Unorm
        };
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
        let blur = DualKawasePipelines::new_for_format(&device, offscreen_format);
        let external_pipeline = ExternalTexturePipeline::new(&device);
        Ok(Self {
            device,
            queue,
            renderer,
            scene: vello::Scene::new(),
            width,
            height,
            offscreen_format,
            rgba16f_filterable,
            offscreen: None,
            damage_offscreen: None,
            staging: None,
            readback: std::sync::Mutex::new(ReadbackCache {
                dirty: false,
                dirty_f32: false,
                latest: None,
                latest_f32: None,
            }),
            last_draw_calls: 0,
            last_frame_counters: GpuFrameCounters::default(),
            fonts: ByteBudgetLru::new(DEFAULT_FONT_CACHE_BUDGET_BYTES),
            image_cache: ImageBlobCache::default(),
            missing_font_count: 0,
            deterministic_atlas: false,
            deterministic_frame_sig: None,
            active_atlas_map: ByteBudgetLru::new(DEFAULT_ACTIVE_ATLAS_MAP_BUDGET_BYTES),
            blur,
            external_textures: std::sync::Mutex::new(ExternalTextureTable::default()),
            external_pipeline,
            wide_pipeline: WideColorPipeline::default(),
            texture_counters: forma_kernel::ExternalTextureCounters::new(),
        })
    }

    /// Actual offscreen texture format (`Rgba8Unorm` or `Rgba16Float`).
    #[must_use]
    pub fn offscreen_format(&self) -> wgpu::TextureFormat {
        self.offscreen_format
    }

    /// Returns `Some(Rgba16Float)` when the offscreen target is HDR floating-point, else `None`.
    #[must_use]
    pub fn hdr_target_format(&self) -> Option<wgpu::TextureFormat> {
        (self.offscreen_format == wgpu::TextureFormat::Rgba16Float)
            .then_some(wgpu::TextureFormat::Rgba16Float)
    }

    /// Enable or disable strictly history-independent glyph atlas key ordering (`SPEC-V4-06-R3`, `SPEC-V5-06-R2`).
    ///
    /// Note: `vello 0.9` caches vector glyph outlines rather than a pixel shelf atlas; on GPU,
    /// deterministic packing is materialized via bounded `active_atlas_map` + [`Self::glyph_atlas_snapshot`].
    pub fn set_deterministic_atlas(&mut self, enabled: bool) {
        if enabled && !self.deterministic_atlas {
            self.active_atlas_map.clear();
            self.deterministic_frame_sig = None;
        }
        self.deterministic_atlas = enabled;
    }

    /// Whether deterministic glyph atlas tracking is enabled.
    #[must_use]
    pub fn deterministic_atlas(&self) -> bool {
        self.deterministic_atlas
    }

    /// Number of resident entries tracked in the bounded `active_atlas_map` LRU.
    #[must_use]
    pub fn active_atlas_map_len(&self) -> usize {
        self.active_atlas_map.len()
    }

    /// Resident byte footprint tracked in the bounded `active_atlas_map` LRU.
    #[must_use]
    pub fn active_atlas_map_bytes(&self) -> usize {
        self.active_atlas_map.bytes_used()
    }

    /// Build an owned deterministic glyph atlas snapshot from the retained `active_atlas_map`.
    ///
    /// # Errors
    /// Returns [`FormaError::InvalidOperation`] if `width`/`height` is zero or the atlas overflows.
    pub fn glyph_atlas_snapshot(
        &mut self,
        width: u16,
        height: u16,
    ) -> Result<crate::glyph_atlas::GlyphAtlasSnapshot, FormaError> {
        let ordered = crate::glyph_atlas::active_atlas_map_to_btree(&self.active_atlas_map);
        let fonts = &mut self.fonts;
        crate::glyph_atlas::build_snapshot_with(
            &ordered,
            |font_id, font_index| resolve_cached_font(fonts, font_id, font_index),
            width,
            height,
        )
    }

    fn update_active_atlas_map(&mut self, frame: &forma_kernel::RecordedSceneFrame) {
        let fonts = &mut self.fonts;
        let frame_map = crate::glyph_atlas::collect_sorted_glyph_keys_with(frame, |id, idx| {
            fonts
                .get(&id)
                .is_some_and(|cached| crate::common::is_valid_font_bytes(&cached.bytes, idx))
        });
        if self.deterministic_atlas {
            let sig = crate::glyph_atlas::deterministic_atlas_signature(&frame_map);
            let unchanged = if frame_map.len() <= crate::cache::DEFAULT_ACTIVE_ATLAS_MAX_ENTRIES
                && self.active_atlas_map.len() == frame_map.len()
            {
                self.deterministic_frame_sig == Some(sig)
                    && frame_map
                        .iter()
                        .all(|(k, _)| self.active_atlas_map.peek(k).is_some())
            } else {
                self.deterministic_frame_sig == Some(sig)
            };
            if !unchanged {
                self.active_atlas_map.clear();
                for (k, v) in frame_map {
                    let cost = crate::cache::glyph_atlas_entry_bytes(k.variations.len());
                    let _ = self.active_atlas_map.insert_with_bytes(k, v, cost);
                }
                self.deterministic_frame_sig = Some(sig);
            }
        } else {
            for (k, v) in frame_map {
                if self.active_atlas_map.get(&k).is_none() {
                    let cost = crate::cache::glyph_atlas_entry_bytes(k.variations.len());
                    let _ = self.active_atlas_map.insert_with_bytes(k, v, cost);
                }
            }
        }
    }

    /// Retain a zero-copy external GPU texture + view + bind group for direct compositing (`SPEC-V5-06-R2`).
    ///
    /// Callers must call [`Self::unregister_external_texture`] before invoking `wgpu::Texture::destroy()`
    /// on an imported texture. Performs zero CPU `readPixels`, `write_texture`, `copy_texture_to_buffer`,
    /// or `memcpy`.
    ///
    /// # Errors
    /// - [`FormaError::StaleNode`] if `view_id.generation == 0`, `< slot.generation`, tombstoned,
    ///   or absent inside `[min_evicted_idx, max_evicted_idx]` at `generation <= retired_floor_generation`.
    /// - [`FormaError::InvalidOperation`] if dimensions are zero, dimension != D2, `TEXTURE_BINDING`
    ///   is missing, format is unsupported/non-filterable, table cap is exceeded, or `wgpu` reports
    ///   a validation error (e.g., cross-device or already-destroyed texture).
    pub fn register_external_texture_import(
        &self,
        view_id: forma_kernel::NativeViewId,
        texture: &wgpu::Texture,
    ) -> Result<(), FormaError> {
        register_external_texture_checked(
            &self.device,
            &self.external_textures,
            &self.external_pipeline,
            self.rgba16f_filterable,
            &self.texture_counters,
            view_id,
            texture,
        )
    }

    /// Detach and drop the retained texture for `view_id`, leaving a generation tombstone (`SPEC-V5-06-R2`).
    ///
    /// # Errors
    /// Returns [`FormaError::StaleNode`] if `view_id.generation == 0`, slot is absent,
    /// generation mismatches, or slot is already tombstoned.
    pub fn unregister_external_texture(
        &self,
        view_id: forma_kernel::NativeViewId,
    ) -> Result<(), FormaError> {
        let mut guard =
            self.external_textures
                .lock()
                .map_err(|_| FormaError::InvalidOperation {
                    reason: String::from("external texture registry mutex poisoned"),
                })?;
        guard.unregister(view_id)
    }

    /// Raw extended-linear Display P3 RGBA floats read back from the offscreen target
    /// (`width * height * 4` floats, zero 8-bit clamping on `Rgba16Float`).
    ///
    /// # Errors
    /// Returns [`FormaError::CapabilityDenied`] if no frame was submitted or readback fails.
    pub fn readback_rgba_f32(&self) -> Result<Vec<f32>, FormaError> {
        self.with_readback_f32(<[f32]>::to_vec)
    }

    fn with_readback_f32<R>(&self, f: impl FnOnce(&[f32]) -> R) -> Result<R, FormaError> {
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
        if cache.dirty_f32 {
            let width = u32::from(self.width);
            let height = u32::from(self.height);
            let bpp = crate::common::texture_format_bpp(self.offscreen_format);
            let raw = crate::common::readback_texture_raw(
                &self.device,
                &self.queue,
                texture,
                width,
                height,
                bpp,
                staging,
                "render-gpu",
            )?;
            self.texture_counters.record_readback(raw.len() as u64);
            let floats = if self.offscreen_format == wgpu::TextureFormat::Rgba16Float {
                raw.as_chunks::<2>()
                    .0
                    .iter()
                    .map(|pair| crate::common::f16_to_f32(u16::from_le_bytes(*pair)))
                    .collect()
            } else {
                let mut out = Vec::with_capacity((width * height * 4) as usize);
                for px in raw.as_chunks::<4>().0 {
                    let lin = forma_kernel::color::linear_srgb_to_linear_p3(
                        forma_kernel::color::srgb_to_linear(f32::from(px[0]) / 255.0),
                        forma_kernel::color::srgb_to_linear(f32::from(px[1]) / 255.0),
                        forma_kernel::color::srgb_to_linear(f32::from(px[2]) / 255.0),
                    );
                    out.extend_from_slice(&[lin[0], lin[1], lin[2], f32::from(px[3]) / 255.0]);
                }
                out
            };
            cache.latest_f32 = Some(floats);
            cache.dirty_f32 = false;
        }
        let buf = cache
            .latest_f32
            .as_deref()
            .ok_or_else(|| FormaError::CapabilityDenied {
                extension: String::from("render-gpu"),
                reason: "no frame submitted".to_string(),
            })?;
        Ok(f(buf))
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

    /// 渲染一帧到持久离屏纹理(顶层 `BackdropBlur`、外部纹理与 HDR `WideRect` 经单编码器合成)。
    fn render_offscreen(
        &mut self,
        frame: &forma_kernel::RecordedSceneFrame,
    ) -> Result<(), FormaError> {
        let width = u32::from(self.width);
        let height = u32::from(self.height);
        if width == 0 || height == 0 {
            self.last_draw_calls = 0;
            self.last_frame_counters = GpuFrameCounters::default();
            return Ok(());
        }
        let bpp = crate::common::texture_format_bpp(self.offscreen_format);
        let bytes_per_row = (width * bpp).next_multiple_of(256);
        let staging_size = u64::from(bytes_per_row) * u64::from(height);

        let mut reallocated = false;
        let texture = match self.offscreen.as_ref() {
            Some(t)
                if t.width() == width
                    && t.height() == height
                    && t.format() == self.offscreen_format =>
            {
                t.clone()
            }
            _ => {
                reallocated = true;
                let t = crate::common::create_offscreen_texture_with_format(
                    &self.device,
                    width,
                    height,
                    self.offscreen_format,
                    "forma-gpu-frame-target",
                );
                self.offscreen = Some(t.clone());
                t
            }
        };
        if !matches!(self.staging.as_ref(), Some(b) if b.size() == staging_size) {
            reallocated = true;
            self.staging = Some(crate::common::create_readback_buffer_with_bpp(
                &self.device,
                width,
                height,
                bpp,
                "forma-gpu-frame-readback",
            ));
        }
        if reallocated {
            self.readback
                .get_mut()
                .unwrap_or_else(std::sync::PoisonError::into_inner)
                .invalidate();
        }
        self.update_active_atlas_map(frame);

        let ext_table = self
            .external_textures
            .get_mut()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        let (draw_calls, counters) = render_items_with_blur_batched(
            &mut self.scene,
            &self.renderer,
            &mut self.blur,
            &self.device,
            &self.queue,
            &texture,
            width,
            height,
            self.offscreen_format,
            Some(&*ext_table),
            Some(&mut self.external_pipeline),
            (self.offscreen_format == wgpu::TextureFormat::Rgba16Float)
                .then_some(&mut self.wide_pipeline),
            &mut self.fonts,
            &mut self.image_cache,
            &mut self.missing_font_count,
            &frame.items,
            None,
            "render-gpu",
        )?;

        self.last_draw_calls = draw_calls;
        self.last_frame_counters = counters;
        self.readback
            .get_mut()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .invalidate();
        Ok(())
    }

    fn render_offscreen_damaged(
        &mut self,
        frame: &forma_kernel::RecordedSceneFrame,
        damage: &[forma_kernel::Rect],
    ) -> Result<(), FormaError> {
        let width = u32::from(self.width);
        let height = u32::from(self.height);
        if width == 0 || height == 0 {
            self.last_draw_calls = 0;
            self.last_frame_counters = GpuFrameCounters::default();
            return Ok(());
        }
        let offscreen_ready = matches!(
            self.offscreen.as_ref(),
            Some(t)
                if t.width() == width
                    && t.height() == height
                    && t.format() == self.offscreen_format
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
        let is_hdr = self.offscreen_format == wgpu::TextureFormat::Rgba16Float;
        let touches_special = {
            let ext_table = self
                .external_textures
                .get_mut()
                .unwrap_or_else(std::sync::PoisonError::into_inner);
            is_hdr || damage_touches_live_ext_texture(&frame.items, ext_table, initial_bbox)?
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
        self.update_active_atlas_map(frame);
        if any_hit || touches_special {
            let ext_table = self
                .external_textures
                .get_mut()
                .unwrap_or_else(std::sync::PoisonError::into_inner);
            let (draw_calls, counters) = render_items_with_blur_batched(
                &mut self.scene,
                &self.renderer,
                &mut self.blur,
                &self.device,
                &self.queue,
                &offscreen,
                width,
                height,
                self.offscreen_format,
                Some(&*ext_table),
                Some(&mut self.external_pipeline),
                is_hdr.then_some(&mut self.wide_pipeline),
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
            self.image_cache
                .preserve_atlas_if_patchless(&mut self.scene);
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
        self.readback
            .get_mut()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .invalidate();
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
            let rgba = if self.offscreen_format == wgpu::TextureFormat::Rgba16Float {
                let floats = if !cache.dirty_f32 {
                    cache.latest_f32.clone()
                } else {
                    let raw = crate::common::readback_texture_raw(
                        &self.device,
                        &self.queue,
                        texture,
                        width,
                        height,
                        8,
                        staging,
                        "render-gpu",
                    )?;
                    self.texture_counters.record_readback(raw.len() as u64);
                    let decoded: Vec<f32> = raw
                        .as_chunks::<2>()
                        .0
                        .iter()
                        .map(|pair| crate::common::f16_to_f32(u16::from_le_bytes(*pair)))
                        .collect();
                    cache.latest_f32 = Some(decoded.clone());
                    cache.dirty_f32 = false;
                    Some(decoded)
                };
                let mut sdr = Vec::with_capacity((width * height * 4) as usize);
                if let Some(f32_buf) = floats {
                    for px in f32_buf.as_chunks::<4>().0 {
                        let wc = forma_kernel::WideColor {
                            space: forma_kernel::ColorSpace::ExtendedLinear,
                            r: px[0],
                            g: px[1],
                            b: px[2],
                            alpha: px[3],
                        };
                        let mapped = wc.to_srgb_rgba8().unwrap_or([0, 0, 0, 255]);
                        sdr.extend_from_slice(&mapped);
                    }
                }
                sdr
            } else {
                let bytes = crate::common::readback_texture(
                    &self.device,
                    &self.queue,
                    texture,
                    width,
                    height,
                    staging,
                    "render-gpu",
                )?;
                self.texture_counters.record_readback(bytes.len() as u64);
                bytes
            };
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
    /// Live `wgpu` GPU bytes allocated by offscreen, damage, staging, blur, external, and wide-color resources.
    #[must_use]
    pub fn allocated_bytes(&self) -> u64 {
        let offscreen = self.offscreen.as_ref().map_or(0u64, |t| {
            crate::common::texture_bytes(t.width(), t.height(), t.format()) as u64
        });
        let damage = self.damage_offscreen.as_ref().map_or(0u64, |t| {
            crate::common::texture_bytes(t.width(), t.height(), t.format()) as u64
        });
        let staging = self.staging.as_ref().map_or(0u64, wgpu::Buffer::size);
        offscreen
            .saturating_add(damage)
            .saturating_add(staging)
            .saturating_add(self.blur.allocated_bytes())
            .saturating_add(self.external_pipeline.allocated_bytes())
            .saturating_add(self.wide_pipeline.allocated_bytes())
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
            self.damage_offscreen = None;
            self.blur.clear_pool();
            self.readback
                .get_mut()
                .unwrap_or_else(std::sync::PoisonError::into_inner)
                .invalidate();
            return;
        }
        if self.width != width || self.height != height {
            self.width = width;
            self.height = height;
            self.offscreen = None;
            self.damage_offscreen = None;
            self.staging = None;
            self.blur.clear_pool();
            self.readback
                .get_mut()
                .unwrap_or_else(std::sync::PoisonError::into_inner)
                .reset_clean();
        }
    }

    fn register_font_bytes(&mut self, font_id: u64, bytes: Arc<[u8]>) -> Result<(), FormaError> {
        GpuBackend::register_font_bytes(self, font_id, bytes)
    }

    fn sample_luminance_stats(
        &self,
        region: forma_kernel::Rect,
    ) -> Option<forma_kernel::LuminanceStats> {
        if self.offscreen_format == wgpu::TextureFormat::Rgba16Float {
            self.with_readback_f32(|buf| {
                crate::common::sample_luminance_stats_rgba_f32(
                    buf,
                    u32::from(self.width),
                    u32::from(self.height),
                    region,
                )
            })
            .ok()
            .flatten()
        } else {
            self.with_readback(|buf| {
                crate::common::sample_luminance_stats_rgba(&buf.rgba, buf.width, buf.height, region)
            })
            .ok()
            .flatten()
        }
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
            None,
            None,
        );
        assert_eq!(encoded.blurs, 1);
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

        let _adapter = crate::common::assert_gpu_adapter_available(
            "gpu_backend_allocated_bytes_reports_live_vram",
        );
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

        let _adapter =
            crate::common::assert_gpu_adapter_available("video_texture_zero_cpu_readback");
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

        let _adapter = crate::common::assert_gpu_adapter_available(
            "three_blurs_including_nested_encode_in_single_command_encoder",
        );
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

    fn run_compute_mismatch_count(
        device: &wgpu::Device,
        queue: &wgpu::Queue,
        tex_a: &wgpu::Texture,
        tex_b: &wgpu::Texture,
        region: [u32; 4], // x0, y0, x1, y1
        tolerance: f32,
    ) -> u32 {
        let shader = device.create_shader_module(wgpu::ShaderModuleDescriptor {
            label: Some("ext-tex-cmp-wgsl"),
            source: wgpu::ShaderSource::Wgsl(
                r#"
struct CmpParams {
    region: vec4<u32>,
    tol: vec4<f32>,
};
@group(0) @binding(0) var tex_a: texture_2d<f32>;
@group(0) @binding(1) var tex_b: texture_2d<f32>;
@group(0) @binding(2) var<uniform> params: CmpParams;
@group(0) @binding(3) var<storage, read_write> mismatches: atomic<u32>;

@compute @workgroup_size(8, 8, 1)
fn main(@builtin(global_invocation_id) gid: vec3<u32>) {
    let x = params.region.x + gid.x;
    let y = params.region.y + gid.y;
    if x >= params.region.z || y >= params.region.w {
        return;
    }
    let a = textureLoad(tex_a, vec2<i32>(i32(x), i32(y)), 0);
    let b = textureLoad(tex_b, vec2<i32>(i32(x), i32(y)), 0);
    let diff = max(max(abs(a.r - b.r), abs(a.g - b.g)), max(abs(a.b - b.b), abs(a.a - b.a)));
    if diff > params.tol.x {
        atomicAdd(&mismatches, 1u);
    }
}
"#
                .into(),
            ),
        });
        let bgl = device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
            label: Some("ext-tex-cmp-bgl"),
            entries: &[
                wgpu::BindGroupLayoutEntry {
                    binding: 0,
                    visibility: wgpu::ShaderStages::COMPUTE,
                    ty: wgpu::BindingType::Texture {
                        sample_type: wgpu::TextureSampleType::Float { filterable: false },
                        view_dimension: wgpu::TextureViewDimension::D2,
                        multisampled: false,
                    },
                    count: None,
                },
                wgpu::BindGroupLayoutEntry {
                    binding: 1,
                    visibility: wgpu::ShaderStages::COMPUTE,
                    ty: wgpu::BindingType::Texture {
                        sample_type: wgpu::TextureSampleType::Float { filterable: false },
                        view_dimension: wgpu::TextureViewDimension::D2,
                        multisampled: false,
                    },
                    count: None,
                },
                wgpu::BindGroupLayoutEntry {
                    binding: 2,
                    visibility: wgpu::ShaderStages::COMPUTE,
                    ty: wgpu::BindingType::Buffer {
                        ty: wgpu::BufferBindingType::Uniform,
                        has_dynamic_offset: false,
                        min_binding_size: core::num::NonZeroU64::new(32),
                    },
                    count: None,
                },
                wgpu::BindGroupLayoutEntry {
                    binding: 3,
                    visibility: wgpu::ShaderStages::COMPUTE,
                    ty: wgpu::BindingType::Buffer {
                        ty: wgpu::BufferBindingType::Storage { read_only: false },
                        has_dynamic_offset: false,
                        min_binding_size: core::num::NonZeroU64::new(4),
                    },
                    count: None,
                },
            ],
        });
        let layout = device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor {
            label: Some("ext-tex-cmp-pl"),
            bind_group_layouts: &[Some(&bgl)],
            immediate_size: 0,
        });
        let pipe = device.create_compute_pipeline(&wgpu::ComputePipelineDescriptor {
            label: Some("ext-tex-cmp-pipe"),
            layout: Some(&layout),
            module: &shader,
            entry_point: Some("main"),
            compilation_options: wgpu::PipelineCompilationOptions::default(),
            cache: None,
        });
        let mut param_bytes = [0u8; 32];
        for (i, v) in region.iter().enumerate() {
            param_bytes[i * 4..(i + 1) * 4].copy_from_slice(&v.to_le_bytes());
        }
        param_bytes[16..20].copy_from_slice(&tolerance.to_le_bytes());
        let param_buf = device.create_buffer(&wgpu::BufferDescriptor {
            label: Some("ext-tex-cmp-params"),
            size: 32,
            usage: wgpu::BufferUsages::UNIFORM | wgpu::BufferUsages::COPY_DST,
            mapped_at_creation: false,
        });
        queue.write_buffer(&param_buf, 0, &param_bytes);
        let counter_buf = device.create_buffer(&wgpu::BufferDescriptor {
            label: Some("ext-tex-cmp-counter"),
            size: 4,
            usage: wgpu::BufferUsages::STORAGE
                | wgpu::BufferUsages::COPY_SRC
                | wgpu::BufferUsages::COPY_DST,
            mapped_at_creation: false,
        });
        queue.write_buffer(&counter_buf, 0, &0u32.to_le_bytes());
        let read_buf = device.create_buffer(&wgpu::BufferDescriptor {
            label: Some("ext-tex-cmp-read"),
            size: 4,
            usage: wgpu::BufferUsages::COPY_DST | wgpu::BufferUsages::MAP_READ,
            mapped_at_creation: false,
        });
        let view_a = tex_a.create_view(&wgpu::TextureViewDescriptor::default());
        let view_b = tex_b.create_view(&wgpu::TextureViewDescriptor::default());
        let bg = device.create_bind_group(&wgpu::BindGroupDescriptor {
            label: Some("ext-tex-cmp-bg"),
            layout: &bgl,
            entries: &[
                wgpu::BindGroupEntry {
                    binding: 0,
                    resource: wgpu::BindingResource::TextureView(&view_a),
                },
                wgpu::BindGroupEntry {
                    binding: 1,
                    resource: wgpu::BindingResource::TextureView(&view_b),
                },
                wgpu::BindGroupEntry {
                    binding: 2,
                    resource: param_buf.as_entire_binding(),
                },
                wgpu::BindGroupEntry {
                    binding: 3,
                    resource: counter_buf.as_entire_binding(),
                },
            ],
        });
        let mut enc = device.create_command_encoder(&wgpu::CommandEncoderDescriptor {
            label: Some("ext-tex-cmp-enc"),
        });
        {
            let mut pass = enc.begin_compute_pass(&wgpu::ComputePassDescriptor {
                label: Some("ext-tex-cmp-pass"),
                timestamp_writes: None,
            });
            pass.set_pipeline(&pipe);
            pass.set_bind_group(0, &bg, &[]);
            let rw = region[2].saturating_sub(region[0]);
            let rh = region[3].saturating_sub(region[1]);
            pass.dispatch_workgroups(rw.div_ceil(8), rh.div_ceil(8), 1);
        }
        enc.copy_buffer_to_buffer(&counter_buf, 0, &read_buf, 0, 4);
        queue.submit([enc.finish()]);
        let (tx, rx) = std::sync::mpsc::channel();
        read_buf.slice(..).map_async(wgpu::MapMode::Read, move |r| {
            let _ = tx.send(r);
        });
        let _ = device.poll(wgpu::PollType::Wait {
            submission_index: None,
            timeout: None,
        });
        rx.recv().unwrap().unwrap();
        let data = read_buf.slice(..).get_mapped_range();
        let count = u32::from_le_bytes([data[0], data[1], data[2], data[3]]);
        drop(data);
        read_buf.unmap();
        count
    }

    fn make_quadrant_texture(
        device: &wgpu::Device,
        queue: &wgpu::Queue,
        w: u32,
        h: u32,
        invert: bool,
    ) -> wgpu::Texture {
        // Ruling 1: TEXTURE_BINDING | COPY_DST only — zero COPY_SRC, zero CPU readback.
        let tex = device.create_texture(&wgpu::TextureDescriptor {
            label: Some("ext-quadrant-tex"),
            size: wgpu::Extent3d {
                width: w,
                height: h,
                depth_or_array_layers: 1,
            },
            mip_level_count: 1,
            sample_count: 1,
            dimension: wgpu::TextureDimension::D2,
            format: wgpu::TextureFormat::Rgba8Unorm,
            usage: wgpu::TextureUsages::TEXTURE_BINDING | wgpu::TextureUsages::COPY_DST,
            view_formats: &[],
        });
        let mut pixels = vec![0u8; (w * h * 4) as usize];
        for y in 0..h {
            for x in 0..w {
                let base = match (x >= w / 2, y >= h / 2) {
                    (false, false) => [220u8, 40, 40, 255],
                    (true, false) => [40, 210, 60, 255],
                    (false, true) => [50, 90, 230, 255],
                    (true, true) => [240, 210, 30, 255],
                };
                let c = if invert {
                    [255 - base[0], 255 - base[1], 255 - base[2], 255]
                } else {
                    base
                };
                let i = ((y * w + x) * 4) as usize;
                pixels[i..i + 4].copy_from_slice(&c);
            }
        }
        queue.write_texture(
            wgpu::TexelCopyTextureInfo {
                texture: &tex,
                mip_level: 0,
                origin: wgpu::Origin3d::ZERO,
                aspect: wgpu::TextureAspect::All,
            },
            &pixels,
            wgpu::TexelCopyBufferLayout {
                offset: 0,
                bytes_per_row: Some(w * 4),
                rows_per_image: None,
            },
            wgpu::Extent3d {
                width: w,
                height: h,
                depth_or_array_layers: 1,
            },
        );
        tex
    }

    #[test]
    fn external_texture_composite_pixel_equality_zero_cpu_readback() {
        use forma_kernel::{NativeViewId, NativeViewSlot, RecordedSceneFrame, Rect, RenderBackend};

        let _adapter = crate::common::assert_gpu_adapter_available(
            "external_texture_composite_pixel_equality_zero_cpu_readback",
        );
        let mut gpu = super::GpuBackend::new(64, 64).expect("device");
        let ext_tex = make_quadrant_texture(&gpu.device, &gpu.queue, 64, 64, false);
        let inv_tex = make_quadrant_texture(&gpu.device, &gpu.queue, 64, 64, true);
        let nv_id = NativeViewId {
            index: 0,
            generation: 1,
        };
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
                clip_radius: 0.0,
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

        let offscreen = gpu.offscreen.as_ref().expect("offscreen");
        let mismatches = run_compute_mismatch_count(
            &gpu.device,
            &gpu.queue,
            offscreen,
            &ext_tex,
            [0, 0, 64, 64],
            1.5 / 255.0,
        );
        assert_eq!(
            mismatches, 0,
            "composited external texture must match source pixels with zero CPU readback"
        );
        let neg_mismatches = run_compute_mismatch_count(
            &gpu.device,
            &gpu.queue,
            offscreen,
            &inv_tex,
            [0, 0, 64, 64],
            1.5 / 255.0,
        );
        assert!(
            neg_mismatches > 0,
            "negative control vs inverted texture must report mismatches"
        );
        let probe_after = gpu.external_texture_probe();
        assert_eq!(probe_after.read_pixels_calls, 0);
        assert_eq!(probe_after.cpu_memcpy_bytes, 0);
    }

    #[test]
    fn external_texture_stale_and_dropped_generation_returns_err() {
        use forma_kernel::{NativeViewId, NativeViewSlot, RecordedSceneFrame, Rect, RenderBackend};

        let _adapter = crate::common::assert_gpu_adapter_available(
            "external_texture_stale_and_dropped_generation_returns_err",
        );
        let mut gpu = super::GpuBackend::new(32, 32).expect("device");
        let ext_tex = make_quadrant_texture(&gpu.device, &gpu.queue, 16, 16, false);

        assert!(matches!(
            gpu.register_external_texture_import(
                NativeViewId {
                    index: 0,
                    generation: 0
                },
                &ext_tex
            ),
            Err(FormaError::StaleNode)
        ));
        gpu.register_external_texture_import(
            NativeViewId {
                index: 0,
                generation: 2,
            },
            &ext_tex,
        )
        .expect("register gen 2");
        assert!(matches!(
            gpu.register_external_texture_import(
                NativeViewId {
                    index: 0,
                    generation: 1
                },
                &ext_tex
            ),
            Err(FormaError::StaleNode)
        ));
        gpu.unregister_external_texture(NativeViewId {
            index: 0,
            generation: 2,
        })
        .expect("unregister gen 2");
        assert!(matches!(
            gpu.register_external_texture_import(
                NativeViewId {
                    index: 0,
                    generation: 2
                },
                &ext_tex
            ),
            Err(FormaError::StaleNode)
        ));
        assert!(matches!(
            gpu.submit_frame(&RecordedSceneFrame {
                frame_index: 1,
                items: vec![forma_kernel::SceneItem::NativeViewSlot(NativeViewSlot {
                    view_id: NativeViewId {
                        index: 0,
                        generation: 2,
                    },
                    rect: Rect {
                        x: 0.0,
                        y: 0.0,
                        width: 32.0,
                        height: 32.0,
                    },
                    clip_radius: 0.0,
                    clip_rect: None,
                    z_order: 0,
                    occluding_rects: Vec::new(),
                })],
            }),
            Err(FormaError::StaleNode)
        ));
        gpu.register_external_texture_import(
            NativeViewId {
                index: 0,
                generation: 3,
            },
            &ext_tex,
        )
        .expect("re-register gen 3");

        let uint_tex = gpu.device.create_texture(&wgpu::TextureDescriptor {
            label: Some("uint-invalid"),
            size: wgpu::Extent3d {
                width: 4,
                height: 4,
                depth_or_array_layers: 1,
            },
            mip_level_count: 1,
            sample_count: 1,
            dimension: wgpu::TextureDimension::D2,
            format: wgpu::TextureFormat::Rgba32Uint,
            usage: wgpu::TextureUsages::TEXTURE_BINDING,
            view_formats: &[],
        });
        assert!(matches!(
            gpu.register_external_texture_import(
                NativeViewId {
                    index: 1,
                    generation: 1
                },
                &uint_tex
            ),
            Err(FormaError::InvalidOperation { .. })
        ));
        for i in 0..super::MAX_EXTERNAL_TEXTURE_SLOTS as u32 {
            let _ = gpu.register_external_texture_import(
                NativeViewId {
                    index: i + 10,
                    generation: 1,
                },
                &ext_tex,
            );
        }
        assert!(matches!(
            gpu.register_external_texture_import(
                NativeViewId {
                    index: u32::MAX,
                    generation: 1
                },
                &ext_tex
            ),
            Err(FormaError::InvalidOperation { .. })
        ));
    }

    fn make_test_ext_entry(
        gpu: &super::GpuBackend,
        tex: &wgpu::Texture,
        generation: u32,
    ) -> super::ExternalTextureEntry {
        let view = tex.create_view(&wgpu::TextureViewDescriptor {
            label: Some("forma-test-ext-tex-view"),
            format: Some(tex.format()),
            dimension: Some(wgpu::TextureViewDimension::D2),
            aspect: wgpu::TextureAspect::All,
            base_mip_level: 0,
            mip_level_count: Some(1),
            base_array_layer: 0,
            array_layer_count: Some(1),
            usage: None,
        });
        let bind_group = gpu
            .external_pipeline
            .create_entry_bind_group(&gpu.device, &view);
        super::ExternalTextureEntry {
            generation,
            _texture: tex.clone(),
            _view: view,
            bind_group,
            src_kind: super::external_source_kind(tex.format()).expect("supported"),
        }
    }

    #[test]
    fn external_texture_table_reclaims_tombstones_without_resurrection() {
        use forma_kernel::NativeViewId;

        let _adapter = crate::common::assert_gpu_adapter_available(
            "external_texture_table_reclaims_tombstones_without_resurrection",
        );
        let gpu = super::GpuBackend::new(32, 32).expect("device");
        let ext_tex = make_quadrant_texture(&gpu.device, &gpu.queue, 4, 4, false);
        let live_id = NativeViewId {
            index: 0,
            generation: 1,
        };
        gpu.register_external_texture_import(live_id, &ext_tex)
            .expect("register long-lived texture");

        for i in 1..=2048u32 {
            let id = NativeViewId {
                index: i,
                generation: i + 1,
            };
            gpu.register_external_texture_import(id, &ext_tex)
                .unwrap_or_else(|e| panic!("register failed at i={i}: {e:?}"));
            gpu.unregister_external_texture(id)
                .unwrap_or_else(|e| panic!("unregister failed at i={i}: {e:?}"));
            let table = gpu.external_textures.lock().expect("lock");
            assert!(
                table.slots.len() <= super::MAX_EXTERNAL_TEXTURE_SLOTS,
                "slot cap exceeded at i={i}: {}",
                table.slots.len()
            );
        }

        let floor = {
            let table = gpu.external_textures.lock().expect("lock");
            assert_eq!(table.lookup_status(live_id), Ok(true));
            assert!(table.get_live(live_id).is_some());
            assert!(table.retired_floor_generation >= 2);
            assert_eq!(table.evicted_index_range, Some((1, 1152)));
            for evicted in [
                NativeViewId {
                    index: 1,
                    generation: 2,
                },
                NativeViewId {
                    index: 1,
                    generation: 3,
                },
            ] {
                assert!(matches!(
                    table.lookup_status(evicted),
                    Err(FormaError::StaleNode)
                ));
            }
            table.retired_floor_generation
        };
        for evicted in [
            NativeViewId {
                index: 1,
                generation: 2,
            },
            NativeViewId {
                index: 1,
                generation: 3,
            },
        ] {
            assert!(matches!(
                gpu.register_external_texture_import(evicted, &ext_tex),
                Err(FormaError::StaleNode)
            ));
            assert!(matches!(
                gpu.unregister_external_texture(evicted),
                Err(FormaError::StaleNode)
            ));
        }
        gpu.register_external_texture_import(
            NativeViewId {
                index: 1,
                generation: floor + 1,
            },
            &ext_tex,
        )
        .expect("gen above retired floor succeeds");
    }

    #[test]
    fn external_texture_table_failed_validation_leaves_state_unchanged() {
        use forma_kernel::NativeViewId;

        let _adapter = crate::common::assert_gpu_adapter_available(
            "external_texture_table_failed_validation_leaves_state_unchanged",
        );
        let gpu = super::GpuBackend::new(16, 16).expect("primary device");
        let own_tex = make_quadrant_texture(&gpu.device, &gpu.queue, 4, 4, false);
        // Multisampled D2 passes CPU prechecks (`sample_count` unchecked) and fails `create_bind_group`
        // inside `wgpu::ErrorFilter::Validation` (single-device, no wgpu-core cross-device storage panic).
        let msaa_tex = gpu.device.create_texture(&wgpu::TextureDescriptor {
            label: Some("ext-msaa-invalid"),
            size: wgpu::Extent3d {
                width: 4,
                height: 4,
                depth_or_array_layers: 1,
            },
            mip_level_count: 1,
            sample_count: 4,
            dimension: wgpu::TextureDimension::D2,
            format: wgpu::TextureFormat::Rgba8Unorm,
            usage: wgpu::TextureUsages::TEXTURE_BINDING | wgpu::TextureUsages::RENDER_ATTACHMENT,
            view_formats: &[],
        });
        {
            let mut table = gpu.external_textures.lock().expect("lock");
            for i in 0..super::MAX_EXTERNAL_TEXTURE_SLOTS as u32 {
                let id = NativeViewId {
                    index: i,
                    generation: i + 1,
                };
                table
                    .commit_register(id, make_test_ext_entry(&gpu, &own_tex, id.generation))
                    .expect("fill");
                table.unregister(id).expect("retire");
            }
            assert_eq!(table.slots.len(), super::MAX_EXTERNAL_TEXTURE_SLOTS);
            assert_eq!(table.retired_floor_generation, 0);
            assert_eq!(table.evicted_index_range, None);
        }

        assert!(matches!(
            gpu.register_external_texture_import(
                NativeViewId {
                    index: 5000,
                    generation: 5001,
                },
                &msaa_tex
            ),
            Err(FormaError::InvalidOperation { .. })
        ));
        let table = gpu.external_textures.lock().expect("lock");
        assert_eq!(table.slots.len(), super::MAX_EXTERNAL_TEXTURE_SLOTS);
        assert_eq!(table.retired_floor_generation, 0);
        assert_eq!(table.evicted_index_range, None);
    }

    #[test]
    fn external_texture_table_live_cap_rejection_does_not_evict() {
        use forma_kernel::NativeViewId;

        let _adapter = crate::common::assert_gpu_adapter_available(
            "external_texture_table_live_cap_rejection_does_not_evict",
        );
        let gpu = super::GpuBackend::new(16, 16).expect("device");
        let tex = make_quadrant_texture(&gpu.device, &gpu.queue, 4, 4, false);
        let mut table = super::ExternalTextureTable::default();
        for i in super::MAX_EXTERNAL_TEXTURES as u32..super::MAX_EXTERNAL_TEXTURE_SLOTS as u32 {
            let id = NativeViewId {
                index: i,
                generation: 1,
            };
            table
                .commit_register(id, make_test_ext_entry(&gpu, &tex, id.generation))
                .expect("tombstone fill");
            table.unregister(id).expect("retire");
        }
        for i in 0..super::MAX_EXTERNAL_TEXTURES as u32 {
            let id = NativeViewId {
                index: i,
                generation: 1,
            };
            table
                .commit_register(id, make_test_ext_entry(&gpu, &tex, id.generation))
                .expect("live fill");
        }
        assert_eq!(table.slots.len(), super::MAX_EXTERNAL_TEXTURE_SLOTS);
        assert_eq!(table.live_count, super::MAX_EXTERNAL_TEXTURES);

        let fresh = NativeViewId {
            index: 5000,
            generation: 5001,
        };
        assert!(matches!(
            table.precheck_register(fresh),
            Err(FormaError::InvalidOperation { .. })
        ));
        assert!(matches!(
            table.commit_register(fresh, make_test_ext_entry(&gpu, &tex, fresh.generation)),
            Err(FormaError::InvalidOperation { .. })
        ));
        assert_eq!(table.slots.len(), super::MAX_EXTERNAL_TEXTURE_SLOTS);
        assert_eq!(table.retired_floor_generation, 0);
        assert_eq!(table.evicted_index_range, None);

        let tombstoned = NativeViewId {
            index: super::MAX_EXTERNAL_TEXTURES as u32,
            generation: 1,
        };
        assert!(matches!(
            table.precheck_register(tombstoned),
            Err(FormaError::StaleNode)
        ));
    }

    #[test]
    fn external_texture_table_out_of_order_retirement_raises_floor() {
        use forma_kernel::NativeViewId;

        let _adapter = crate::common::assert_gpu_adapter_available(
            "external_texture_table_out_of_order_retirement_raises_floor",
        );
        let gpu = super::GpuBackend::new(16, 16).expect("device");
        let tex = make_quadrant_texture(&gpu.device, &gpu.queue, 4, 4, false);
        let mut table = super::ExternalTextureTable::default();

        let high_early = NativeViewId {
            index: 1,
            generation: 500,
        };
        let low_later = NativeViewId {
            index: 2,
            generation: 2,
        };
        table
            .commit_register(high_early, make_test_ext_entry(&gpu, &tex, 500))
            .expect("register high_early");
        table.unregister(high_early).expect("retire high_early");
        table
            .commit_register(low_later, make_test_ext_entry(&gpu, &tex, 2))
            .expect("register low_later");
        table.unregister(low_later).expect("retire low_later");

        for i in 3..=super::MAX_EXTERNAL_TEXTURE_SLOTS as u32 {
            let id = NativeViewId {
                index: i,
                generation: i,
            };
            table
                .commit_register(id, make_test_ext_entry(&gpu, &tex, id.generation))
                .expect("fill");
            table.unregister(id).expect("retire");
        }
        assert_eq!(table.slots.len(), super::MAX_EXTERNAL_TEXTURE_SLOTS);

        let trigger = NativeViewId {
            index: 2000,
            generation: 2001,
        };
        table
            .commit_register(trigger, make_test_ext_entry(&gpu, &tex, trigger.generation))
            .expect("trigger reclaim");

        assert_eq!(table.retired_floor_generation, 500);
        let (min_idx, max_idx) = table.evicted_index_range.expect("evicted range");
        assert!(min_idx <= 1 && max_idx >= 2);
        for retired in [high_early, low_later] {
            assert!(matches!(
                table.lookup_status(retired),
                Err(FormaError::StaleNode)
            ));
            assert!(matches!(
                table.precheck_register(retired),
                Err(FormaError::StaleNode)
            ));
        }
    }

    #[test]
    fn external_texture_table_native_view_arena_monotonic_indices_and_overlay() {
        use forma_kernel::{NativeViewArena, NativeViewId};

        let _adapter = crate::common::assert_gpu_adapter_available(
            "external_texture_table_native_view_arena_monotonic_indices_and_overlay",
        );
        let gpu = super::GpuBackend::new(16, 16).expect("device");
        let tex = make_quadrant_texture(&gpu.device, &gpu.queue, 4, 4, false);
        let mut arena = NativeViewArena::new();
        let mut table = super::ExternalTextureTable::default();

        let live_id = arena.allocate().expect("live id");
        table
            .commit_register(live_id, make_test_ext_entry(&gpu, &tex, live_id.generation))
            .expect("commit live");

        for _ in 0..2048 {
            let id = arena.allocate().expect("arena id");
            table
                .commit_register(id, make_test_ext_entry(&gpu, &tex, id.generation))
                .expect("commit");
            table.unregister(id).expect("unregister");
            assert!(table.slots.len() <= super::MAX_EXTERNAL_TEXTURE_SLOTS);
        }

        assert_eq!(table.lookup_status(live_id), Ok(true));
        let (min_idx, max_idx) = table.evicted_index_range.expect("evicted range");
        assert_eq!(table.retired_floor_generation, 1);
        assert_eq!(
            table.lookup_status(NativeViewId {
                index: 9999,
                generation: 1,
            }),
            Ok(false)
        );
        assert!(matches!(
            table.lookup_status(NativeViewId {
                index: min_idx,
                generation: 1,
            }),
            Err(FormaError::StaleNode)
        ));
        assert!(matches!(
            table.precheck_register(NativeViewId {
                index: max_idx,
                generation: 1,
            }),
            Err(FormaError::StaleNode)
        ));
    }

    #[test]
    fn external_texture_table_pins_u32_max_tombstones_without_floor_poisoning() {
        use forma_kernel::NativeViewId;

        let _adapter = crate::common::assert_gpu_adapter_available(
            "external_texture_table_pins_u32_max_tombstones_without_floor_poisoning",
        );
        let gpu = super::GpuBackend::new(16, 16).expect("device");
        let tex = make_quadrant_texture(&gpu.device, &gpu.queue, 4, 4, false);

        // Sub-case A: single u32::MAX tombstone retired first stays pinned without poisoning floor.
        let mut table = super::ExternalTextureTable::default();
        let max_id = NativeViewId {
            index: 0,
            generation: u32::MAX,
        };
        table
            .commit_register(max_id, make_test_ext_entry(&gpu, &tex, u32::MAX))
            .expect("register max");
        table.unregister(max_id).expect("retire max");
        for i in 1..super::MAX_EXTERNAL_TEXTURE_SLOTS as u32 {
            let id = NativeViewId {
                index: i,
                generation: i + 1,
            };
            table
                .commit_register(id, make_test_ext_entry(&gpu, &tex, id.generation))
                .expect("fill");
            table.unregister(id).expect("retire");
        }
        table
            .commit_register(
                NativeViewId {
                    index: 2000,
                    generation: 2001,
                },
                make_test_ext_entry(&gpu, &tex, 2001),
            )
            .expect("reclaim skips pinned u32::MAX");
        assert!(table.slots.contains_key(&0));
        assert!(table.retired_floor_generation < u32::MAX);
        assert!(matches!(
            table.lookup_status(max_id),
            Err(FormaError::StaleNode)
        ));
        assert!(matches!(
            table.precheck_register(max_id),
            Err(FormaError::StaleNode)
        ));

        // Sub-case B: all 1024 tombstones pinned at u32::MAX rejects absent index without mutating state.
        let mut pinned = super::ExternalTextureTable::default();
        for i in 0..super::MAX_EXTERNAL_TEXTURE_SLOTS as u32 {
            let id = NativeViewId {
                index: i,
                generation: u32::MAX,
            };
            pinned
                .commit_register(id, make_test_ext_entry(&gpu, &tex, u32::MAX))
                .expect("fill pinned");
            pinned.unregister(id).expect("retire pinned");
        }
        let fresh = NativeViewId {
            index: 5000,
            generation: 1,
        };
        assert!(matches!(
            pinned.precheck_register(fresh),
            Err(FormaError::InvalidOperation { .. })
        ));
        assert!(matches!(
            pinned.commit_register(fresh, make_test_ext_entry(&gpu, &tex, 1)),
            Err(FormaError::InvalidOperation { .. })
        ));
        assert_eq!(pinned.slots.len(), super::MAX_EXTERNAL_TEXTURE_SLOTS);
        assert_eq!(pinned.retired_floor_generation, 0);
        assert_eq!(pinned.evicted_index_range, None);
    }

    #[test]
    fn external_texture_table_sliding_window_enforces_live_cap_and_reclaims() {
        use forma_kernel::NativeViewId;

        let _adapter = crate::common::assert_gpu_adapter_available(
            "external_texture_table_sliding_window_enforces_live_cap_and_reclaims",
        );
        let gpu = super::GpuBackend::new(16, 16).expect("device");
        let tex = make_quadrant_texture(&gpu.device, &gpu.queue, 4, 4, false);
        let mut table = super::ExternalTextureTable::default();

        for i in 0..2048u32 {
            if i >= super::MAX_EXTERNAL_TEXTURES as u32 {
                let oldest = i - super::MAX_EXTERNAL_TEXTURES as u32;
                table
                    .unregister(NativeViewId {
                        index: oldest,
                        generation: oldest + 1,
                    })
                    .expect("evict oldest live");
            }
            let id = NativeViewId {
                index: i,
                generation: i + 1,
            };
            table
                .commit_register(id, make_test_ext_entry(&gpu, &tex, id.generation))
                .expect("register window slot");
            assert!(table.slots.len() <= super::MAX_EXTERNAL_TEXTURE_SLOTS);
            assert!(table.live_count <= super::MAX_EXTERNAL_TEXTURES);
        }
        assert_eq!(table.live_count, super::MAX_EXTERNAL_TEXTURES);
        assert!(matches!(
            table.lookup_status(NativeViewId {
                index: 0,
                generation: 1,
            }),
            Err(FormaError::StaleNode)
        ));
    }

    #[test]
    fn external_texture_table_still_tombstoned_slot_allows_higher_gen_below_floor() {
        use forma_kernel::NativeViewId;

        let _adapter = crate::common::assert_gpu_adapter_available(
            "external_texture_table_still_tombstoned_slot_allows_higher_gen_below_floor",
        );
        let gpu = super::GpuBackend::new(16, 16).expect("device");
        let tex = make_quadrant_texture(&gpu.device, &gpu.queue, 4, 4, false);
        let mut table = super::ExternalTextureTable::default();

        for i in 1..=1022u32 {
            let id = NativeViewId {
                index: i,
                generation: i + 1,
            };
            table
                .commit_register(id, make_test_ext_entry(&gpu, &tex, id.generation))
                .expect("fill");
            table.unregister(id).expect("retire");
        }
        let high_idx_low_gen = NativeViewId {
            index: 9000,
            generation: 10,
        };
        table
            .commit_register(high_idx_low_gen, make_test_ext_entry(&gpu, &tex, 10))
            .expect("register 9000");
        table.unregister(high_idx_low_gen).expect("retire 9000");
        for i in [1023u32, 1024u32] {
            let id = NativeViewId {
                index: i,
                generation: i + 1,
            };
            table
                .commit_register(id, make_test_ext_entry(&gpu, &tex, id.generation))
                .expect("fill/reclaim");
            table.unregister(id).expect("retire");
        }

        assert_eq!(table.retired_floor_generation, 129);
        assert_eq!(table.evicted_index_range, Some((1, 128)));
        assert!(table.slots.contains_key(&9000));
        assert!(matches!(
            table.lookup_status(high_idx_low_gen),
            Err(FormaError::StaleNode)
        ));
        assert!(matches!(
            table.precheck_register(high_idx_low_gen),
            Err(FormaError::StaleNode)
        ));
        let recycled = NativeViewId {
            index: 9000,
            generation: 11,
        };
        assert_eq!(table.lookup_status(recycled), Ok(false));
        assert!(table.precheck_register(recycled).is_ok());
    }

    #[test]
    fn external_texture_rounded_clip_and_occluder_respect_bounds() {
        use forma_kernel::{
            NativeViewId, NativeViewSlot, RecordedSceneFrame, Rect, RenderBackend, SceneItem,
        };

        let _adapter = crate::common::assert_gpu_adapter_available(
            "external_texture_rounded_clip_and_occluder_respect_bounds",
        );
        let mut gpu = super::GpuBackend::new(64, 64).expect("device");
        let ext_tex = make_quadrant_texture(&gpu.device, &gpu.queue, 64, 64, false);
        let bg_tex = gpu.device.create_texture(&wgpu::TextureDescriptor {
            label: Some("bg-solid-tex"),
            size: wgpu::Extent3d {
                width: 64,
                height: 64,
                depth_or_array_layers: 1,
            },
            mip_level_count: 1,
            sample_count: 1,
            dimension: wgpu::TextureDimension::D2,
            format: wgpu::TextureFormat::Rgba8Unorm,
            usage: wgpu::TextureUsages::TEXTURE_BINDING | wgpu::TextureUsages::COPY_DST,
            view_formats: &[],
        });
        let bg_bytes: Vec<u8> = [10u8, 20, 30, 255].repeat(64 * 64);
        gpu.queue.write_texture(
            wgpu::TexelCopyTextureInfo {
                texture: &bg_tex,
                mip_level: 0,
                origin: wgpu::Origin3d::ZERO,
                aspect: wgpu::TextureAspect::All,
            },
            &bg_bytes,
            wgpu::TexelCopyBufferLayout {
                offset: 0,
                bytes_per_row: Some(64 * 4),
                rows_per_image: None,
            },
            wgpu::Extent3d {
                width: 64,
                height: 64,
                depth_or_array_layers: 1,
            },
        );
        let nv_id = NativeViewId {
            index: 5,
            generation: 1,
        };
        gpu.register_external_texture_import(nv_id, &ext_tex)
            .expect("import");
        gpu.submit_frame(&RecordedSceneFrame {
            frame_index: 1,
            items: vec![
                SceneItem::Rect {
                    rect: Rect {
                        x: 0.0,
                        y: 0.0,
                        width: 64.0,
                        height: 64.0,
                    },
                    rgba: [10, 20, 30, 255],
                    clip: None,
                },
                SceneItem::NativeViewSlot(NativeViewSlot {
                    view_id: nv_id,
                    rect: Rect {
                        x: 0.0,
                        y: 0.0,
                        width: 64.0,
                        height: 64.0,
                    },
                    clip_radius: 20.0,
                    clip_rect: Some(Rect {
                        x: 4.0,
                        y: 4.0,
                        width: 56.0,
                        height: 56.0,
                    }),
                    z_order: 0,
                    occluding_rects: vec![Rect {
                        x: 24.0,
                        y: 24.0,
                        width: 16.0,
                        height: 16.0,
                    }],
                }),
            ],
        })
        .expect("submit");
        let offscreen = gpu.offscreen.as_ref().expect("offscreen");
        // Region outside `clip_rect` preserves bg.
        assert_eq!(
            run_compute_mismatch_count(
                &gpu.device,
                &gpu.queue,
                offscreen,
                &bg_tex,
                [0, 0, 4, 4],
                1.5 / 255.0
            ),
            0
        );
        // Corner inside `clip_rect` but outside rounded `clip_radius = 20` preserves bg.
        assert_eq!(
            run_compute_mismatch_count(
                &gpu.device,
                &gpu.queue,
                offscreen,
                &bg_tex,
                [4, 4, 6, 6],
                1.5 / 255.0
            ),
            0
        );
        // Occluder rect preserves bg.
        assert_eq!(
            run_compute_mismatch_count(
                &gpu.device,
                &gpu.queue,
                offscreen,
                &bg_tex,
                [26, 26, 38, 38],
                1.5 / 255.0
            ),
            0
        );
        // Interior unoccluded quadrant matches ext_tex.
        assert_eq!(
            run_compute_mismatch_count(
                &gpu.device,
                &gpu.queue,
                offscreen,
                &ext_tex,
                [12, 12, 22, 22],
                1.5 / 255.0
            ),
            0
        );
        assert_eq!(gpu.external_texture_probe().read_pixels_calls, 0);
    }

    #[test]
    fn wide_color_hdr_and_display_p3_preserve_unclamped_rgba16float() {
        use forma_kernel::{
            ColorSpace, RecordedSceneFrame, Rect, RenderBackend, SceneItem, WideColor,
        };

        let _adapter = crate::common::assert_gpu_adapter_available(
            "wide_color_hdr_and_display_p3_preserve_unclamped_rgba16float",
        );
        let mut gpu = super::GpuBackend::new_with_config(
            64,
            64,
            super::GpuBackendConfig {
                color_space: crate::gpu_window::ColorSpacePreference::HdrExtendedLinear,
            },
        )
        .expect("hdr backend");
        if gpu.hdr_target_format().is_none() {
            return;
        }
        assert_eq!(gpu.offscreen_format(), wgpu::TextureFormat::Rgba16Float);
        gpu.submit_frame(&RecordedSceneFrame {
            frame_index: 1,
            items: vec![
                SceneItem::WideRect {
                    rect: Rect {
                        x: 0.0,
                        y: 0.0,
                        width: 32.0,
                        height: 64.0,
                    },
                    radii: [0.0; 4],
                    color: WideColor {
                        space: ColorSpace::ExtendedLinear,
                        r: 2.5,
                        g: 0.25,
                        b: -0.1,
                        alpha: 1.0,
                    },
                    clip: None,
                },
                SceneItem::WideRect {
                    rect: Rect {
                        x: 32.0,
                        y: 0.0,
                        width: 32.0,
                        height: 64.0,
                    },
                    radii: [0.0; 4],
                    color: WideColor {
                        space: ColorSpace::DisplayP3,
                        r: 1.0,
                        g: 0.0,
                        b: 0.0,
                        alpha: 1.0,
                    },
                    clip: None,
                },
            ],
        })
        .expect("submit hdr");
        let f32_px = gpu.readback_rgba_f32().expect("readback f32");
        let left_i = (32 * 64 + 16) * 4;
        assert!(
            f32_px[left_i] > 2.0,
            "expected HDR r > 2.0, got {}",
            f32_px[left_i]
        );
        assert!(
            f32_px[left_i + 2] < 0.0,
            "expected out-of-gamut b < 0.0, got {}",
            f32_px[left_i + 2]
        );
        let right_i = (32 * 64 + 48) * 4;
        assert!(
            (f32_px[right_i] - 1.0).abs() < 0.02 && f32_px[right_i + 1].abs() < 0.02,
            "expected Display P3 pure red ~(1,0,0), got {:?}",
            &f32_px[right_i..right_i + 4]
        );
        let stats = gpu
            .sample_luminance_stats(Rect {
                x: 0.0,
                y: 0.0,
                width: 32.0,
                height: 64.0,
            })
            .expect("hdr luminance stats");
        assert!(stats.mean > 0.5);
        let sdr = gpu.readback_rgba(None).expect("hdr -> sdr readback");
        assert_eq!(sdr.rgba.len(), 64 * 64 * 4);
    }

    #[test]
    fn gpu_deterministic_atlas_matches_cpu_snapshot_order() {
        use forma_kernel::{
            GlyphRunData, PositionedGlyph, RecordedSceneFrame, Rect, RenderBackend, SceneItem,
        };
        use std::sync::Arc;

        let _adapter = crate::common::assert_gpu_adapter_available(
            "gpu_deterministic_atlas_matches_cpu_snapshot_order",
        );
        let noto: Arc<[u8]> =
            Arc::from(&include_bytes!("../../forma-text/assets/NotoSans-Regular.ttf")[..]);
        let g_a = SceneItem::GlyphRun {
            run: GlyphRunData {
                font_id: 1,
                font_index: 0,
                font_size: 16.0,
                rgba: [10, 20, 30, 255],
                is_color: false,
                variations: Vec::new(),
                glyphs: vec![PositionedGlyph {
                    glyph_id: 68,
                    x: 8.0,
                    y: 32.0,
                }],
            },
            bounds: Rect {
                x: 0.0,
                y: 0.0,
                width: 128.0,
                height: 64.0,
            },
            clip: None,
        };
        let g_b = SceneItem::GlyphRun {
            run: GlyphRunData {
                font_id: 1,
                font_index: 0,
                font_size: 16.0,
                rgba: [10, 20, 30, 255],
                is_color: false,
                variations: Vec::new(),
                glyphs: vec![PositionedGlyph {
                    glyph_id: 69,
                    x: 24.0,
                    y: 32.0,
                }],
            },
            bounds: Rect {
                x: 0.0,
                y: 0.0,
                width: 128.0,
                height: 64.0,
            },
            clip: None,
        };
        let mut cpu = crate::CpuBackend::new(128, 64);
        cpu.set_deterministic_atlas(true);
        cpu.register_font_bytes(1, Arc::clone(&noto)).unwrap();
        cpu.submit_frame(&RecordedSceneFrame {
            frame_index: 1,
            items: vec![g_a.clone(), g_b.clone()],
        })
        .unwrap();

        let mut gpu = super::GpuBackend::new(128, 64).expect("device");
        gpu.set_deterministic_atlas(true);
        assert!(gpu.deterministic_atlas());
        gpu.register_font_bytes(1, noto).unwrap();
        gpu.submit_frame(&RecordedSceneFrame {
            frame_index: 1,
            items: vec![g_b, g_a],
        })
        .unwrap();

        let cpu_snap = cpu.glyph_atlas_snapshot(256, 256).expect("cpu snap");
        let gpu_snap = gpu.glyph_atlas_snapshot(256, 256).expect("gpu snap");
        assert_eq!(gpu_snap, cpu_snap);
    }

    #[test]
    fn gpu_resize_zero_and_nonzero_clears_damage_offscreen() {
        use forma_kernel::{RecordedSceneFrame, Rect, RenderBackend, SceneItem};

        let _adapter = crate::common::assert_gpu_adapter_available(
            "gpu_resize_zero_and_nonzero_clears_damage_offscreen",
        );
        let mut gpu = super::GpuBackend::new(32, 32).expect("device");
        let frame = RecordedSceneFrame {
            frame_index: 1,
            items: vec![SceneItem::Rect {
                rect: Rect {
                    x: 0.0,
                    y: 0.0,
                    width: 32.0,
                    height: 32.0,
                },
                rgba: [100, 120, 140, 255],
                clip: None,
            }],
        };
        gpu.submit_frame(&frame).expect("full");
        gpu.submit_frame_damaged(
            &frame,
            &[Rect {
                x: 4.0,
                y: 4.0,
                width: 8.0,
                height: 8.0,
            }],
        )
        .expect("damaged");
        assert!(gpu.damage_offscreen.is_some());

        gpu.on_resize(0, 0);
        assert!(gpu.damage_offscreen.is_none());
        assert_eq!(gpu.width, 32);
        assert_eq!(gpu.height, 32);

        gpu.submit_frame(&frame).expect("recover after 0x0");
        gpu.submit_frame_damaged(
            &frame,
            &[Rect {
                x: 0.0,
                y: 0.0,
                width: 16.0,
                height: 16.0,
            }],
        )
        .expect("damaged after recover");
        assert!(gpu.damage_offscreen.is_some());

        gpu.on_resize(64, 48);
        assert!(gpu.damage_offscreen.is_none());
        assert!(gpu.offscreen.is_none());
    }

    #[test]
    fn image_blob_cache_patchless_frames_avoid_dirty_storm() {
        use forma_kernel::{
            ImageBuffer, ImageFit, RecordedSceneFrame, Rect, RenderBackend, SceneItem,
        };

        let _adapter = crate::common::assert_gpu_adapter_available(
            "image_blob_cache_patchless_frames_avoid_dirty_storm",
        );
        let mut gpu = super::GpuBackend::new(64, 64).expect("device");
        let img_items: Vec<SceneItem> = (0..16u32)
            .map(|i| SceneItem::Image {
                rect: Rect {
                    x: ((i % 4) * 16) as f32,
                    y: ((i / 4) * 16) as f32,
                    width: 16.0,
                    height: 16.0,
                },
                image: ImageBuffer::with_id(
                    2,
                    2,
                    [(i * 15) as u8, 128, 200, 255].repeat(4),
                    u64::from(i) + 1,
                ),
                fit: ImageFit::Fill,
                radii: [0.0; 4],
                clip: None,
            })
            .collect();
        gpu.submit_frame(&RecordedSceneFrame {
            frame_index: 0,
            items: img_items.clone(),
        })
        .expect("seed images");
        let before = gpu.readback_rgba(None).expect("before rb");

        let patchless = RecordedSceneFrame {
            frame_index: 1,
            items: vec![SceneItem::Rect {
                rect: Rect {
                    x: 0.0,
                    y: 0.0,
                    width: 64.0,
                    height: 64.0,
                },
                rgba: [10, 10, 10, 255],
                clip: None,
            }],
        };
        for _ in 0..100 {
            gpu.submit_frame(&patchless).expect("patchless");
        }
        assert_eq!(gpu.image_cache.dirty_marks_emitted(), 0);
        assert_eq!(gpu.image_cache.keepalive_patches_emitted(), 100);

        gpu.submit_frame(&RecordedSceneFrame {
            frame_index: 102,
            items: img_items,
        })
        .expect("resume images");
        let after = gpu.readback_rgba(None).expect("after rb");
        assert_eq!(
            after.rgba, before.rgba,
            "images must survive 100 patchless frames"
        );
    }

    #[test]
    fn active_atlas_map_lru_bounded_under_10000_glyphs_gpu() {
        use forma_kernel::{
            GlyphRunData, PositionedGlyph, RecordedSceneFrame, Rect, RenderBackend, SceneItem,
        };
        use std::sync::Arc;

        let _adapter = crate::common::assert_gpu_adapter_available(
            "active_atlas_map_lru_bounded_under_10000_glyphs_gpu",
        );
        let noto: Arc<[u8]> =
            Arc::from(&include_bytes!("../../forma-text/assets/NotoSans-Regular.ttf")[..]);
        let mut gpu = super::GpuBackend::new(64, 64).expect("device");
        gpu.register_font_bytes(1, noto).unwrap();
        let glyphs: Vec<PositionedGlyph> = (0..10_000u32)
            .map(|i| PositionedGlyph {
                glyph_id: (i % 64) + 3,
                x: (i as f32) * 0.25,
                y: 20.0 + ((i / 64) as f32),
            })
            .collect();
        let mut items = Vec::new();
        for chunk in 0..40u32 {
            items.push(SceneItem::GlyphRun {
                run: GlyphRunData {
                    font_id: 1,
                    font_index: 0,
                    font_size: 10.0 + (chunk as f32) * 0.25,
                    rgba: [0, 0, 0, 255],
                    is_color: false,
                    variations: Vec::new(),
                    glyphs: glyphs[chunk as usize * 250..(chunk as usize + 1) * 250].to_vec(),
                },
                bounds: Rect {
                    x: 0.0,
                    y: 0.0,
                    width: 64.0,
                    height: 64.0,
                },
                clip: None,
            });
        }
        gpu.set_deterministic_atlas(true);
        gpu.submit_frame(&RecordedSceneFrame {
            frame_index: 1,
            items,
        })
        .expect("10k glyphs gpu");
        assert!(gpu.active_atlas_map_len() <= crate::cache::DEFAULT_ACTIVE_ATLAS_MAX_ENTRIES);
        assert!(
            gpu.active_atlas_map_bytes() <= crate::cache::DEFAULT_ACTIVE_ATLAS_MAP_BUDGET_BYTES
        );
    }

    fn write_solid_texture(
        device: &wgpu::Device,
        queue: &wgpu::Queue,
        format: wgpu::TextureFormat,
        bytes: &[u8],
    ) -> wgpu::Texture {
        let bpp = crate::common::texture_format_bpp(format);
        let tex = device.create_texture(&wgpu::TextureDescriptor {
            label: Some("ext-matrix-src"),
            size: wgpu::Extent3d {
                width: 4,
                height: 4,
                depth_or_array_layers: 1,
            },
            mip_level_count: 1,
            sample_count: 1,
            dimension: wgpu::TextureDimension::D2,
            format,
            usage: wgpu::TextureUsages::TEXTURE_BINDING | wgpu::TextureUsages::COPY_DST,
            view_formats: &[],
        });
        let data = bytes.repeat(16);
        queue.write_texture(
            wgpu::TexelCopyTextureInfo {
                texture: &tex,
                mip_level: 0,
                origin: wgpu::Origin3d::ZERO,
                aspect: wgpu::TextureAspect::All,
            },
            &data,
            wgpu::TexelCopyBufferLayout {
                offset: 0,
                bytes_per_row: Some(4 * bpp),
                rows_per_image: None,
            },
            wgpu::Extent3d {
                width: 4,
                height: 4,
                depth_or_array_layers: 1,
            },
        );
        tex
    }

    #[test]
    fn external_texture_color_space_matrix_sdr_and_hdr_targets() {
        use forma_kernel::{NativeViewId, NativeViewSlot, RecordedSceneFrame, Rect, RenderBackend};

        let _adapter = crate::common::assert_gpu_adapter_available(
            "external_texture_color_space_matrix_sdr_and_hdr_targets",
        );
        // 0.502 in sRGB ≈ 0.214 in linear sRGB.
        // In linear P3, linear sRGB (0.214, 0, 0) ≈ (0.176, 0.007, 0.004).
        let srgb_mid_red = [128u8, 0, 0, 255];
        // f16(1.0) = 0x3c00, f16(0.0) = 0x0000
        let mut p3_red_f16 = [0u8; 8];
        p3_red_f16[0..2].copy_from_slice(&0x3c00u16.to_le_bytes());
        p3_red_f16[6..8].copy_from_slice(&0x3c00u16.to_le_bytes());

        // SDR target matrix: *Srgb (linearized by HW -> re-encoded to sRGB) & Rgba16Float (P3 -> linear sRGB -> sRGB).
        let mut sdr = super::GpuBackend::new(16, 16).expect("sdr");
        let tex_srgb = write_solid_texture(
            &sdr.device,
            &sdr.queue,
            wgpu::TextureFormat::Rgba8UnormSrgb,
            &srgb_mid_red,
        );
        let tex_p3 = write_solid_texture(
            &sdr.device,
            &sdr.queue,
            wgpu::TextureFormat::Rgba16Float,
            &p3_red_f16,
        );
        let id_srgb = NativeViewId {
            index: 0,
            generation: 1,
        };
        let id_p3 = NativeViewId {
            index: 1,
            generation: 1,
        };
        sdr.register_external_texture_import(id_srgb, &tex_srgb)
            .unwrap();
        sdr.register_external_texture_import(id_p3, &tex_p3)
            .unwrap();
        sdr.submit_frame(&RecordedSceneFrame {
            frame_index: 1,
            items: vec![
                forma_kernel::SceneItem::NativeViewSlot(NativeViewSlot {
                    view_id: id_srgb,
                    rect: Rect {
                        x: 0.0,
                        y: 0.0,
                        width: 8.0,
                        height: 16.0,
                    },
                    clip_radius: 0.0,
                    clip_rect: None,
                    z_order: 0,
                    occluding_rects: Vec::new(),
                }),
                forma_kernel::SceneItem::NativeViewSlot(NativeViewSlot {
                    view_id: id_p3,
                    rect: Rect {
                        x: 8.0,
                        y: 0.0,
                        width: 8.0,
                        height: 16.0,
                    },
                    clip_radius: 0.0,
                    clip_rect: None,
                    z_order: 0,
                    occluding_rects: Vec::new(),
                }),
            ],
        })
        .unwrap();
        let px = sdr.readback_rgba(None).unwrap();
        let left = &px.rgba[(8 * 16 + 4) * 4..(8 * 16 + 4) * 4 + 4];
        assert!(
            left[0].abs_diff(128) <= 3 && left[1] <= 2,
            "SDR target + *Srgb source must re-encode to ~128, got {left:?}"
        );
        let right = &px.rgba[(8 * 16 + 12) * 4..(8 * 16 + 12) * 4 + 4];
        assert!(
            right[0] >= 250 && right[1] <= 2,
            "SDR target + P3 red f16 must map to red ~255, got {right:?}"
        );

        // HDR target matrix: Rgba8Unorm, *Srgb, Rgba16Float -> linear P3 + DualKawase tint linearization.
        let mut hdr = super::GpuBackend::new_with_config(
            16,
            16,
            super::GpuBackendConfig {
                color_space: crate::gpu_window::ColorSpacePreference::HdrExtendedLinear,
            },
        )
        .unwrap();
        if hdr.hdr_target_format().is_none() {
            return;
        }
        let h_unorm = write_solid_texture(
            &hdr.device,
            &hdr.queue,
            wgpu::TextureFormat::Rgba8Unorm,
            &srgb_mid_red,
        );
        let h_srgb = write_solid_texture(
            &hdr.device,
            &hdr.queue,
            wgpu::TextureFormat::Rgba8UnormSrgb,
            &srgb_mid_red,
        );
        hdr.register_external_texture_import(
            NativeViewId {
                index: 0,
                generation: 1,
            },
            &h_unorm,
        )
        .unwrap();
        hdr.register_external_texture_import(
            NativeViewId {
                index: 1,
                generation: 1,
            },
            &h_srgb,
        )
        .unwrap();
        hdr.submit_frame(&RecordedSceneFrame {
            frame_index: 1,
            items: vec![
                forma_kernel::SceneItem::NativeViewSlot(NativeViewSlot {
                    view_id: NativeViewId {
                        index: 0,
                        generation: 1,
                    },
                    rect: Rect {
                        x: 0.0,
                        y: 0.0,
                        width: 8.0,
                        height: 16.0,
                    },
                    clip_radius: 0.0,
                    clip_rect: None,
                    z_order: 0,
                    occluding_rects: Vec::new(),
                }),
                forma_kernel::SceneItem::NativeViewSlot(NativeViewSlot {
                    view_id: NativeViewId {
                        index: 1,
                        generation: 1,
                    },
                    rect: Rect {
                        x: 8.0,
                        y: 0.0,
                        width: 8.0,
                        height: 16.0,
                    },
                    clip_radius: 0.0,
                    clip_rect: None,
                    z_order: 0,
                    occluding_rects: Vec::new(),
                }),
            ],
        })
        .unwrap();
        let f32_px = hdr.readback_rgba_f32().unwrap();
        let probe = hdr.external_texture_probe();
        assert_eq!(
            probe.read_pixels_calls, 1,
            "readback_rgba_f32 must record readback counter"
        );
        let l_i = (8 * 16 + 4) * 4;
        let r_i = (8 * 16 + 12) * 4;
        assert!(
            (f32_px[l_i] - 0.178).abs() < 0.02,
            "HDR+Unorm expected ~0.178 linear P3 red, got {:?}",
            &f32_px[l_i..l_i + 4]
        );
        assert!(
            (f32_px[r_i] - f32_px[l_i]).abs() < 0.02,
            "HDR+*Srgb must match HDR+Unorm: {:?} vs {:?}",
            &f32_px[r_i..r_i + 4],
            &f32_px[l_i..l_i + 4]
        );

        // DualKawase tint linearization on Rgba16Float: opaque sRGB 128 gray -> ~0.214 linear P3.
        hdr.submit_frame(&RecordedSceneFrame {
            frame_index: 2,
            items: vec![forma_kernel::SceneItem::BackdropBlur {
                rect: Rect {
                    x: 0.0,
                    y: 0.0,
                    width: 16.0,
                    height: 16.0,
                },
                radii: [0.0; 4],
                sigma: 4.0,
                tint: [128, 128, 128, 255],
                clip: None,
            }],
        })
        .unwrap();
        let blur_px = hdr.readback_rgba_f32().unwrap();
        let bi = (8 * 16 + 8) * 4;
        assert!(
            (blur_px[bi] - 0.214).abs() < 0.03,
            "DualKawase tint on Rgba16Float must be linearized, got {:?}",
            &blur_px[bi..bi + 4]
        );
    }

    #[test]
    fn damaged_external_texture_tracks_push_layer_translation_and_rejects_non_trivial_layer() {
        use forma_kernel::{
            Affine2D, NativeViewId, NativeViewSlot, RecordedSceneFrame, Rect, RenderBackend,
            SceneItem,
        };

        let _adapter = crate::common::assert_gpu_adapter_available(
            "damaged_external_texture_tracks_push_layer_translation_and_rejects_non_trivial_layer",
        );
        let mut gpu = super::GpuBackend::new(64, 64).expect("device");
        let ext_tex = make_quadrant_texture(&gpu.device, &gpu.queue, 32, 32, false);
        let nv_id = NativeViewId {
            index: 7,
            generation: 1,
        };
        gpu.register_external_texture_import(nv_id, &ext_tex)
            .expect("import");

        // Seed full 64x64 background first so `submit_frame_damaged` takes the damaged path.
        let bg = SceneItem::Rect {
            rect: Rect {
                x: 0.0,
                y: 0.0,
                width: 64.0,
                height: 64.0,
            },
            rgba: [10, 20, 30, 255],
            clip: None,
        };
        gpu.submit_frame(&RecordedSceneFrame {
            frame_index: 0,
            items: vec![bg.clone()],
        })
        .expect("seed bg");

        // Translate local (0, 0, 32, 32) by (+32, 0) into world [32..64, 0..32] and damage only world rect.
        let slot = NativeViewSlot {
            view_id: nv_id,
            rect: Rect {
                x: 0.0,
                y: 0.0,
                width: 32.0,
                height: 32.0,
            },
            clip_radius: 0.0,
            clip_rect: None,
            z_order: 0,
            occluding_rects: Vec::new(),
        };
        gpu.submit_frame_damaged(
            &RecordedSceneFrame {
                frame_index: 1,
                items: vec![
                    bg.clone(),
                    SceneItem::PushLayer {
                        clip: None,
                        opacity: 1.0,
                        transform: Affine2D([1.0, 0.0, 0.0, 1.0, 32.0, 0.0]),
                    },
                    SceneItem::NativeViewSlot(slot.clone()),
                    SceneItem::PopLayer,
                ],
            },
            &[Rect {
                x: 32.0,
                y: 0.0,
                width: 32.0,
                height: 32.0,
            }],
        )
        .expect("damaged translated ext texture");
        let offscreen = gpu.offscreen.as_ref().expect("offscreen");
        let ref_tex = gpu.device.create_texture(&wgpu::TextureDescriptor {
            label: Some("translated-ext-ref"),
            size: wgpu::Extent3d {
                width: 64,
                height: 64,
                depth_or_array_layers: 1,
            },
            mip_level_count: 1,
            sample_count: 1,
            dimension: wgpu::TextureDimension::D2,
            format: wgpu::TextureFormat::Rgba8Unorm,
            usage: wgpu::TextureUsages::TEXTURE_BINDING | wgpu::TextureUsages::COPY_DST,
            view_formats: &[],
        });
        let mut ref_px = vec![0u8; 64 * 64 * 4];
        for y in 0..32u32 {
            for x in 0..32u32 {
                let c = match (x >= 16, y >= 16) {
                    (false, false) => [220u8, 40, 40, 255],
                    (true, false) => [40, 210, 60, 255],
                    (false, true) => [50, 90, 230, 255],
                    (true, true) => [240, 210, 30, 255],
                };
                let i = ((y * 64 + (x + 32)) * 4) as usize;
                ref_px[i..i + 4].copy_from_slice(&c);
            }
        }
        gpu.queue.write_texture(
            wgpu::TexelCopyTextureInfo {
                texture: &ref_tex,
                mip_level: 0,
                origin: wgpu::Origin3d::ZERO,
                aspect: wgpu::TextureAspect::All,
            },
            &ref_px,
            wgpu::TexelCopyBufferLayout {
                offset: 0,
                bytes_per_row: Some(64 * 4),
                rows_per_image: None,
            },
            wgpu::Extent3d {
                width: 64,
                height: 64,
                depth_or_array_layers: 1,
            },
        );
        assert_eq!(
            run_compute_mismatch_count(
                &gpu.device,
                &gpu.queue,
                offscreen,
                &ref_tex,
                [32, 0, 64, 32],
                1.5 / 255.0
            ),
            0,
            "translated external texture must composite inside damaged world rect"
        );
        assert_eq!(gpu.external_texture_probe().read_pixels_calls, 0);

        // Translucent PushLayer must return InvalidOperation even when damage misses local slot.rect.
        let disjoint_damage = [Rect {
            x: 48.0,
            y: 48.0,
            width: 8.0,
            height: 8.0,
        }];
        assert!(matches!(
            gpu.submit_frame_damaged(
                &RecordedSceneFrame {
                    frame_index: 2,
                    items: vec![
                        bg.clone(),
                        SceneItem::PushLayer {
                            clip: None,
                            opacity: 0.5,
                            transform: Affine2D::IDENTITY,
                        },
                        SceneItem::NativeViewSlot(slot.clone()),
                        SceneItem::PopLayer,
                    ],
                },
                &disjoint_damage,
            ),
            Err(FormaError::InvalidOperation { .. })
        ));
        // Non-axis-aligned PushLayer must likewise return InvalidOperation even outside damage.
        assert!(matches!(
            gpu.submit_frame_damaged(
                &RecordedSceneFrame {
                    frame_index: 3,
                    items: vec![
                        bg,
                        SceneItem::PushLayer {
                            clip: None,
                            opacity: 1.0,
                            transform: Affine2D([0.707, 0.707, -0.707, 0.707, 0.0, 0.0]),
                        },
                        SceneItem::NativeViewSlot(slot),
                        SceneItem::PopLayer,
                    ],
                },
                &disjoint_damage,
            ),
            Err(FormaError::InvalidOperation { .. })
        ));
    }

    #[test]
    fn prepare_composite_plan_rejects_external_and_wide_color_uniform_overflow() {
        use forma_kernel::{
            ColorSpace, NativeViewId, NativeViewSlot, RecordedSceneFrame, Rect, RenderBackend,
            SceneItem, WideColor,
        };

        let _adapter = crate::common::assert_gpu_adapter_available(
            "prepare_composite_plan_rejects_external_and_wide_color_uniform_overflow",
        );
        let mut sdr = super::GpuBackend::new(32, 32).expect("sdr");
        let ext_tex = make_quadrant_texture(&sdr.device, &sdr.queue, 8, 8, false);
        let nv_id = NativeViewId {
            index: 0,
            generation: 1,
        };
        sdr.register_external_texture_import(nv_id, &ext_tex)
            .expect("import");
        let ext_items: Vec<SceneItem> = (0..=super::MAX_EXT_DRAW_UNIFORMS)
            .map(|_| {
                SceneItem::NativeViewSlot(NativeViewSlot {
                    view_id: nv_id,
                    rect: Rect {
                        x: 0.0,
                        y: 0.0,
                        width: 8.0,
                        height: 8.0,
                    },
                    clip_radius: 0.0,
                    clip_rect: None,
                    z_order: 0,
                    occluding_rects: Vec::new(),
                })
            })
            .collect();
        let ext_err = sdr.submit_frame(&RecordedSceneFrame {
            frame_index: 1,
            items: ext_items,
        });
        assert!(
            matches!(ext_err, Err(FormaError::InvalidOperation { ref reason }) if reason.contains("external texture uniform budget")),
            "expected external texture uniform overflow error, got {ext_err:?}"
        );

        let mut hdr = super::GpuBackend::new_with_config(
            32,
            32,
            super::GpuBackendConfig {
                color_space: crate::gpu_window::ColorSpacePreference::HdrExtendedLinear,
            },
        )
        .expect("hdr");
        if hdr.hdr_target_format().is_none() {
            return;
        }
        let wide_items: Vec<SceneItem> = (0..=super::MAX_WIDE_COLOR_UNIFORMS)
            .map(|_| SceneItem::WideRect {
                rect: Rect {
                    x: 0.0,
                    y: 0.0,
                    width: 8.0,
                    height: 8.0,
                },
                radii: [0.0; 4],
                color: WideColor {
                    space: ColorSpace::ExtendedLinear,
                    r: 1.5,
                    g: 0.5,
                    b: 0.25,
                    alpha: 1.0,
                },
                clip: None,
            })
            .collect();
        let wide_err = hdr.submit_frame(&RecordedSceneFrame {
            frame_index: 1,
            items: wide_items,
        });
        assert!(
            matches!(wide_err, Err(FormaError::InvalidOperation { ref reason }) if reason.contains("WideRect uniform budget")),
            "expected WideRect uniform overflow error, got {wide_err:?}"
        );
    }
}
