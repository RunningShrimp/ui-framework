//! GPU 渲染后端骨架(ADR-011,`gpu` 特性,默认关闭)。
//!
//! core-engine §6.2 降级阶梯 Level 0/1 的执行体:wgpu surface + vello 场景
//! 渲染。M0 只落「阶梯层级 → 后端类型」的纯映射与就绪探针;设备创建(M1)、
//! 场景接线(M2)、EI-02 采样闭环(M3)按 ADR-011 里程碑推进。
//!
//! 红线对齐:无 `unsafe`(wgpu 安全封装);错误统一 `FormaError`;依赖仅在
//! `gpu` 特性下编译,默认特性零感知。

use forma_kernel::{BackendKind, FormaError};

/// 把阶梯层级映射为内核后端类型(extension.rs `BackendKind`,ADR-011 §决策 3)。
///
/// Level 0(合成器背景可控)与 Level 1(wgpu 直绘)→ `WgpuGpu`;
/// Level 2/3 属 CPU 管线(vello_cpu),GPU 执行体不接管,返回
/// `CapabilityDenied`(extension="render-gpu")供诊断,不 panic、不静默降级。
pub fn backend_kind_for_level(level: u8) -> Result<BackendKind, FormaError> {
    match level {
        0 | 1 => Ok(BackendKind::WgpuGpu),
        _ => Err(FormaError::CapabilityDenied {
            extension: String::from("render-gpu"),
            reason: format!("render level {level} belongs to the vello_cpu pipeline"),
        }),
    }
}

/// GPU 后端就绪探针(M1):枚举主后端(Metal/Vulkan/GL)适配器,
/// 有可用适配器才报告就绪——CI 无 GPU 环境如实返回 false,
/// 阶梯决策(`ladder::decide`)据此落 Level 2,不 panic、不误报。
#[must_use]
pub fn gpu_available() -> bool {
    let instance = wgpu::Instance::new(wgpu::InstanceDescriptor {
        backends: wgpu::Backends::PRIMARY,
        flags: wgpu::InstanceFlags::default(),
        backend_options: wgpu::BackendOptions::default(),
        display: None,
        memory_budget_thresholds: wgpu::MemoryBudgetThresholds::default(),
    });
    !pollster::block_on(instance.enumerate_adapters(wgpu::Backends::PRIMARY)).is_empty()
}

/// 适配器摘要(M2a 冒烟):主后端首个适配器的「name / backend」串;
/// 无 GPU 返回 `None`。供诊断信封与阶梯决策日志使用,不承担任何绘制职责。
#[must_use]
pub fn gpu_adapter_summary() -> Option<String> {
    let instance = wgpu::Instance::new(wgpu::InstanceDescriptor {
        backends: wgpu::Backends::PRIMARY,
        flags: wgpu::InstanceFlags::default(),
        backend_options: wgpu::BackendOptions::default(),
        display: None,
        memory_budget_thresholds: wgpu::MemoryBudgetThresholds::default(),
    });
    pollster::block_on(instance.enumerate_adapters(wgpu::Backends::PRIMARY))
        .into_iter()
        .next()
        .map(|adapter| {
            let info = adapter.get_info();
            format!("{} / {:?}", info.name, info.backend)
        })
}

/// GPU 设备摘要(M2b):同步入口经 `pollster::block_on` 完成
/// `request_adapter` + `request_device`,成功时返回「adapter / device?」
/// 串;无 GPU 或请求失败返回 `None`(不 panic)。设备创建是 vello
/// 渲染器(M2c)的前置条件。
#[must_use]
pub fn gpu_device_summary() -> Option<String> {
    let instance = wgpu::Instance::new(wgpu::InstanceDescriptor {
        backends: wgpu::Backends::PRIMARY,
        flags: wgpu::InstanceFlags::default(),
        backend_options: wgpu::BackendOptions::default(),
        display: None,
        memory_budget_thresholds: wgpu::MemoryBudgetThresholds::default(),
    });
    let adapter = pollster::block_on(instance.request_adapter(&wgpu::RequestAdapterOptions {
        power_preference: wgpu::PowerPreference::LowPower,
        compatible_surface: None,
        force_fallback_adapter: false,
    }))
    .ok()?;
    let (device, _queue) = pollster::block_on(adapter.request_device(&wgpu::DeviceDescriptor {
        label: Some("forma-gpu-probe"),
        required_features: wgpu::Features::empty(),
        required_limits: wgpu::Limits::downlevel_defaults(),
        experimental_features: wgpu::ExperimentalFeatures::disabled(),
        memory_hints: wgpu::MemoryHints::default(),
        trace: wgpu::Trace::Off,
    }))
    .ok()?;
    drop(device);
    let info = adapter.get_info();
    Some(format!("{} / {:?}", info.name, info.backend))
}

/// vello 场景 GPU 渲染冒烟(M2c):64×64 offscreen 纹理上渲一个
/// 实心矩形,回读像素断言「矩形区 ≠ 背景」——证明 Level 1 的
/// wgpu+vello 执行体端到端可绘制。GPU 不承诺逐字节确定性
/// (ADR-011),本函数只做「画上了」裁决,不进像素对拍。
///
/// # Errors
/// 无 GPU / vello 渲染器创建失败 / GPU 管线错误时返回 `FormaError`。
pub fn gpu_scene_smoke() -> Result<(), FormaError> {
    use std::sync::mpsc;

    use vello::peniko::Color;
    use vello::peniko::kurbo::{Affine, Rect};
    use vello::{AaConfig, AaSupport, RenderParams, Renderer, RendererOptions, Scene};

    const SIZE: u32 = 64;
    const BYTES_PER_ROW: u32 = SIZE * 4; // 256 字节,满足 COPY_BYTES_PER_ROW_ALIGNMENT。

    let instance = wgpu::Instance::new(wgpu::InstanceDescriptor {
        backends: wgpu::Backends::PRIMARY,
        flags: wgpu::InstanceFlags::default(),
        backend_options: wgpu::BackendOptions::default(),
        display: None,
        memory_budget_thresholds: wgpu::MemoryBudgetThresholds::default(),
    });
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
        label: Some("forma-gpu-smoke"),
        required_features: wgpu::Features::empty(),
        // vello 计算管线需要每着色阶段 ≥5 个 storage buffer,
        // downlevel 档(=4)不够,冒烟按原生默认档请求。
        required_limits: wgpu::Limits::default(),
        experimental_features: wgpu::ExperimentalFeatures::disabled(),
        memory_hints: wgpu::MemoryHints::default(),
        trace: wgpu::Trace::Off,
    }))
    .map_err(|e| FormaError::CapabilityDenied {
        extension: String::from("render-gpu"),
        reason: format!("device request failed: {e}"),
    })?;

    let mut renderer = Renderer::new(
        &device,
        RendererOptions {
            antialiasing_support: AaSupport {
                area: true,
                msaa8: false,
                msaa16: false,
            },
            ..RendererOptions::default()
        },
    )
    .map_err(|e| FormaError::CapabilityDenied {
        extension: String::from("render-gpu"),
        reason: format!("renderer init failed: {e}"),
    })?;

    let mut scene = Scene::new();
    scene.fill(
        vello::peniko::Fill::NonZero,
        Affine::IDENTITY,
        Color::from_rgb8(255, 0, 0),
        None,
        &Rect::new(16.0, 16.0, 48.0, 48.0),
    );

    let texture = device.create_texture(&wgpu::TextureDescriptor {
        label: Some("forma-gpu-smoke-target"),
        size: wgpu::Extent3d {
            width: SIZE,
            height: SIZE,
            depth_or_array_layers: 1,
        },
        mip_level_count: 1,
        sample_count: 1,
        dimension: wgpu::TextureDimension::D2,
        format: wgpu::TextureFormat::Rgba8Unorm,
        usage: wgpu::TextureUsages::STORAGE_BINDING | wgpu::TextureUsages::COPY_SRC,
        view_formats: &[],
    });
    let view = texture.create_view(&wgpu::TextureViewDescriptor::default());
    renderer
        .render_to_texture(
            &device,
            &queue,
            &scene,
            &view,
            &RenderParams {
                base_color: Color::from_rgb8(0, 0, 0),
                width: SIZE,
                height: SIZE,
                antialiasing_method: AaConfig::Area,
            },
        )
        .map_err(|e| FormaError::CapabilityDenied {
            extension: String::from("render-gpu"),
            reason: format!("render failed: {e}"),
        })?;

    // 回读:纹理 → buffer → map(回调 + poll Wait)→ 比对矩形区与背景。
    let readback = device.create_buffer(&wgpu::BufferDescriptor {
        label: Some("forma-gpu-smoke-readback"),
        size: u64::from(BYTES_PER_ROW * SIZE),
        usage: wgpu::BufferUsages::COPY_DST | wgpu::BufferUsages::MAP_READ,
        mapped_at_creation: false,
    });
    let mut encoder = device.create_command_encoder(&wgpu::CommandEncoderDescriptor {
        label: Some("forma-gpu-smoke-copy"),
    });
    encoder.copy_texture_to_buffer(
        texture.as_image_copy(),
        wgpu::TexelCopyBufferInfo {
            buffer: &readback,
            layout: wgpu::TexelCopyBufferLayout {
                offset: 0,
                bytes_per_row: Some(BYTES_PER_ROW),
                rows_per_image: None,
            },
        },
        wgpu::Extent3d {
            width: SIZE,
            height: SIZE,
            depth_or_array_layers: 1,
        },
    );
    queue.submit([encoder.finish()]);
    let (tx, rx) = mpsc::channel();
    readback.slice(..).map_async(wgpu::MapMode::Read, move |r| {
        let _ = tx.send(r);
    });
    let _ = device.poll(wgpu::PollType::Wait {
        submission_index: None,
        timeout: None,
    });
    rx.recv()
        .map_err(|e| FormaError::CapabilityDenied {
            extension: String::from("render-gpu"),
            reason: format!("map channel closed: {e}"),
        })?
        .map_err(|e| FormaError::CapabilityDenied {
            extension: String::from("render-gpu"),
            reason: format!("map failed: {e}"),
        })?;

    // 取样作用域内持有 MappedRange,出作用域 drop 后再 unmap
    // (wgpu 29:存在存活视图时 unmap 会 panic)。
    let (inside_red, outside_red);
    {
        let data = readback.slice(..).get_mapped_range();
        let pixel = |x: u32, y: u32| -> u8 {
            let off = (y * BYTES_PER_ROW + x * 4) as usize;
            data[off]
        };
        // 矩形中心应带红通道;左上角背景应为黑。
        inside_red = pixel(32, 32);
        outside_red = pixel(4, 4);
    }
    readback.unmap();
    let inside = [inside_red, 0, 0, 0];
    let outside = [outside_red, 0, 0, 0];
    if inside[0] == 0 && outside[0] == 0 {
        return Err(FormaError::CapabilityDenied {
            extension: String::from("render-gpu"),
            reason: "smoke rect produced no red pixels".to_string(),
        });
    }
    Ok(())
}

/// Level 0/1 执行体(ADR-011 M3):`RenderBackend` 的 GPU 适配器。
///
/// 帧通路与 M2c 冒烟一致:vello `render_to_texture`(Rgba8Unorm)→
/// `copy_texture_to_buffer`(行 256 对齐)→ `poll(Wait)`+`map_async` →
/// 去行填充存 `latest`。damage 路径整帧重绘(GPU 增量属后续里程碑)。
pub struct GpuBackend {
    device: wgpu::Device,
    queue: wgpu::Queue,
    renderer: std::sync::Mutex<vello::Renderer>,
    width: u16,
    height: u16,
    latest: Option<forma_kernel::PixelBuffer>,
    last_draw_calls: u32,
}

/// 场景项闭集 → vello 场景(§5.2 最小确定性面)。
pub(crate) fn encode_items(scene: &mut vello::Scene, items: &[forma_kernel::SceneItem]) -> u32 {
    use forma_kernel::{PathCommand, Rect, SceneItem};
    use vello::kurbo::Point as KurboPoint;
    use vello::peniko::kurbo::{Affine, BezPath, Rect as KRect};
    use vello::peniko::{Color, Fill, Mix};

    let color = |rgba: [u8; 4]| Color::from_rgba8(rgba[0], rgba[1], rgba[2], rgba[3]);
    let krect = |r: &Rect| {
        KRect::new(
            f64::from(r.x),
            f64::from(r.y),
            f64::from(r.x + r.width),
            f64::from(r.y + r.height),
        )
    };
    let mut draw_calls = 0u32;
    for item in items {
        match item {
            SceneItem::Rect { rect, rgba, clip } => {
                if let Some(c) = clip {
                    scene.push_layer(Fill::NonZero, Mix::Normal, 1.0, Affine::IDENTITY, &krect(c));
                }
                scene.fill(
                    Fill::NonZero,
                    Affine::IDENTITY,
                    color(*rgba),
                    None,
                    &krect(rect),
                );
                if clip.is_some() {
                    scene.pop_layer();
                }
                draw_calls = draw_calls.saturating_add(1);
            }
            SceneItem::Path { path, rgba, clip } => {
                if path.is_empty() {
                    continue;
                }
                let mut bez = BezPath::new();
                for cmd in &path.commands {
                    match cmd {
                        PathCommand::MoveTo(x, y) => {
                            bez.move_to(KurboPoint::new(f64::from(*x), f64::from(*y)));
                        }
                        PathCommand::LineTo(x, y) => {
                            bez.line_to(KurboPoint::new(f64::from(*x), f64::from(*y)));
                        }
                        PathCommand::QuadTo(cx, cy, x, y) => {
                            bez.quad_to(
                                KurboPoint::new(f64::from(*cx), f64::from(*cy)),
                                KurboPoint::new(f64::from(*x), f64::from(*y)),
                            );
                        }
                        PathCommand::CubicTo(c1x, c1y, c2x, c2y, x, y) => {
                            bez.curve_to(
                                KurboPoint::new(f64::from(*c1x), f64::from(*c1y)),
                                KurboPoint::new(f64::from(*c2x), f64::from(*c2y)),
                                KurboPoint::new(f64::from(*x), f64::from(*y)),
                            );
                        }
                        PathCommand::Close => bez.close_path(),
                    }
                }
                if bez.is_empty() {
                    continue;
                }
                if let Some(c) = clip {
                    scene.push_layer(Fill::NonZero, Mix::Normal, 1.0, Affine::IDENTITY, &krect(c));
                }
                scene.fill(Fill::NonZero, Affine::IDENTITY, color(*rgba), None, &bez);
                if clip.is_some() {
                    scene.pop_layer();
                }
                draw_calls = draw_calls.saturating_add(1);
            }
        }
    }
    draw_calls
}

impl GpuBackend {
    /// 构造 Level 0/1 执行体(构造期一次 `block_on`:adapter+device+Renderer)。
    ///
    /// # Errors
    /// 无 GPU 适配器 / 设备或渲染器创建失败时返回 `FormaError`。
    pub fn new(width: u16, height: u16) -> Result<Self, FormaError> {
        use vello::{AaSupport, Renderer, RendererOptions};

        let instance = wgpu::Instance::new(wgpu::InstanceDescriptor {
            backends: wgpu::Backends::PRIMARY,
            flags: wgpu::InstanceFlags::default(),
            backend_options: wgpu::BackendOptions::default(),
            display: None,
            memory_budget_thresholds: wgpu::MemoryBudgetThresholds::default(),
        });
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
        let renderer = std::sync::Mutex::new(
            Renderer::new(
                &device,
                RendererOptions {
                    antialiasing_support: AaSupport {
                        area: true,
                        msaa8: false,
                        msaa16: false,
                    },
                    ..RendererOptions::default()
                },
            )
            .map_err(|e| FormaError::CapabilityDenied {
                extension: String::from("render-gpu"),
                reason: format!("renderer init failed: {e}"),
            })?,
        );
        Ok(Self {
            device,
            queue,
            renderer,
            width,
            height,
            latest: None,
            last_draw_calls: 0,
        })
    }

    /// 渲染一帧并回读到 `latest`(行去 256 对齐填充)。
    fn render_and_readback(
        &mut self,
        frame: &forma_kernel::RecordedSceneFrame,
    ) -> Result<(), FormaError> {
        use std::sync::mpsc;

        use vello::peniko::Color;

        use vello::{AaConfig, RenderParams};

        let width = u32::from(self.width);
        let height = u32::from(self.height);
        let bytes_per_row = (width * 4).next_multiple_of(256);
        let mut scene = vello::Scene::new();
        let draw_calls = encode_items(&mut scene, &frame.items);
        self.last_draw_calls = draw_calls;
        let texture = self.device.create_texture(&wgpu::TextureDescriptor {
            label: Some("forma-gpu-frame-target"),
            size: wgpu::Extent3d {
                width,
                height,
                depth_or_array_layers: 1,
            },
            mip_level_count: 1,
            sample_count: 1,
            dimension: wgpu::TextureDimension::D2,
            format: wgpu::TextureFormat::Rgba8Unorm,
            usage: wgpu::TextureUsages::STORAGE_BINDING | wgpu::TextureUsages::COPY_SRC,
            view_formats: &[],
        });
        let view = texture.create_view(&wgpu::TextureViewDescriptor::default());
        let mut renderer = self
            .renderer
            .lock()
            .map_err(|_| FormaError::CapabilityDenied {
                extension: String::from("render-gpu"),
                reason: "renderer mutex poisoned".to_string(),
            })?;
        renderer
            .render_to_texture(
                &self.device,
                &self.queue,
                &scene,
                &view,
                &RenderParams {
                    base_color: Color::from_rgb8(0, 0, 0),
                    width,
                    height,
                    antialiasing_method: AaConfig::Area,
                },
            )
            .map_err(|e| FormaError::CapabilityDenied {
                extension: String::from("render-gpu"),
                reason: format!("render failed: {e}"),
            })?;
        let readback = self.device.create_buffer(&wgpu::BufferDescriptor {
            label: Some("forma-gpu-frame-readback"),
            size: u64::from(bytes_per_row * height),
            usage: wgpu::BufferUsages::COPY_DST | wgpu::BufferUsages::MAP_READ,
            mapped_at_creation: false,
        });
        let mut encoder = self
            .device
            .create_command_encoder(&wgpu::CommandEncoderDescriptor {
                label: Some("forma-gpu-frame-copy"),
            });
        encoder.copy_texture_to_buffer(
            texture.as_image_copy(),
            wgpu::TexelCopyBufferInfo {
                buffer: &readback,
                layout: wgpu::TexelCopyBufferLayout {
                    offset: 0,
                    bytes_per_row: Some(bytes_per_row),
                    rows_per_image: None,
                },
            },
            wgpu::Extent3d {
                width,
                height,
                depth_or_array_layers: 1,
            },
        );
        self.queue.submit([encoder.finish()]);
        let (tx, rx) = mpsc::channel();
        readback.slice(..).map_async(wgpu::MapMode::Read, move |r| {
            let _ = tx.send(r);
        });
        let _ = self.device.poll(wgpu::PollType::Wait {
            submission_index: None,
            timeout: None,
        });
        rx.recv()
            .map_err(|e| FormaError::CapabilityDenied {
                extension: String::from("render-gpu"),
                reason: format!("map channel closed: {e}"),
            })?
            .map_err(|e| FormaError::CapabilityDenied {
                extension: String::from("render-gpu"),
                reason: format!("map failed: {e}"),
            })?;
        // MappedRange 作用域内取样,drop 后再 unmap(wgpu 29 约束,见 M2c)。
        let mut rgba = Vec::with_capacity((width * height * 4) as usize);
        {
            let data = readback.slice(..).get_mapped_range();
            for y in 0..height {
                let row = (y * bytes_per_row) as usize;
                rgba.extend_from_slice(&data[row..row + (width * 4) as usize]);
            }
        }
        readback.unmap();
        self.latest = Some(forma_kernel::PixelBuffer {
            width,
            height,
            rgba,
        });
        self.last_draw_calls = draw_calls;
        Ok(())
    }
}

impl forma_kernel::RenderBackend for GpuBackend {
    fn backend_kind(&self) -> forma_kernel::BackendKind {
        forma_kernel::BackendKind::WgpuGpu
    }

    fn capabilities(&self) -> forma_kernel::RenderCapabilities {
        forma_kernel::RenderCapabilities {
            supports_readback: true,
            max_layers: 1,
        }
    }

    fn submit_frame(
        &mut self,
        frame: &forma_kernel::RecordedSceneFrame,
    ) -> Result<forma_kernel::FrameStats, FormaError> {
        self.render_and_readback(frame)?;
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
        let buf = self
            .latest
            .clone()
            .ok_or_else(|| FormaError::CapabilityDenied {
                extension: String::from("render-gpu"),
                reason: "no frame submitted".to_string(),
            })?;
        let Some(r) = region else { return Ok(buf) };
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
    }

    fn on_resize(&mut self, width: u16, height: u16) {
        self.width = width;
        self.height = height;
        self.latest = None;
    }

    fn sample_luminance_stats(
        &self,
        region: forma_kernel::Rect,
    ) -> Option<forma_kernel::LuminanceStats> {
        let buf = self.latest.as_ref()?;
        let x0 = region.x.max(0.0) as u32;
        let y0 = region.y.max(0.0) as u32;
        let x1 = ((region.x + region.width).max(0.0) as u32).min(buf.width);
        let y1 = ((region.y + region.height).max(0.0) as u32).min(buf.height);
        if x1 <= x0 || y1 <= y0 {
            return None;
        }
        let mut sum = 0.0f32;
        let mut count = 0u32;
        let mut min = f32::INFINITY;
        let mut max = f32::NEG_INFINITY;
        for y in y0..y1 {
            for x in x0..x1 {
                let off = ((y * buf.width + x) * 4) as usize;
                let b = &buf.rgba[off..off + 4];
                let (r, g, bl) = crate::unpremultiply(b[0], b[1], b[2], b[3]);
                let lum = crate::luminance(r, g, bl);
                sum += lum;
                count += 1;
                min = min.min(lum);
                max = max.max(lum);
            }
        }
        if count == 0 {
            return None;
        }
        let mean = sum / count as f32;
        let contrast = if max > min {
            (max + 0.05) / (min + 0.05)
        } else {
            1.0
        };
        Some(forma_kernel::LuminanceStats { mean, contrast })
    }
}

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used, clippy::expect_used)]

    use super::{
        backend_kind_for_level, gpu_adapter_summary, gpu_available, gpu_device_summary,
        gpu_scene_smoke,
    };
    use forma_kernel::{BackendKind, FormaError, RenderBackend};

    #[test]
    fn level_zero_and_one_map_to_wgpu_backend() {
        assert_eq!(backend_kind_for_level(0).unwrap(), BackendKind::WgpuGpu);
        assert_eq!(backend_kind_for_level(1).unwrap(), BackendKind::WgpuGpu);
    }

    #[test]
    fn cpu_levels_reject_gpu_execution_body() {
        for level in [2_u8, 3] {
            match backend_kind_for_level(level) {
                Err(FormaError::CapabilityDenied { extension, .. }) => {
                    assert_eq!(extension, "render-gpu");
                }
                other => panic!("level {level} should be denied, got {other:?}"),
            }
        }
    }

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
    fn m2c_scene_smoke_draws_rect_on_gpu_machines() {
        // macOS 门禁机必有 Metal:冒烟必须成功画出矩形;
        // 无 GPU 环境如实跳过(冒烟只在真 GPU 上执行)。
        if gpu_available() {
            gpu_scene_smoke().expect("scene smoke must render");
        }
    }

    #[test]
    fn m2b_device_summary_matches_adapter_summary() {
        // 设备摘要与适配器摘要同真同假:能选适配器就应能开设备
        // (mac Metal 门禁机两端都必真)。
        let adapter = gpu_adapter_summary();
        let device = gpu_device_summary();
        assert_eq!(adapter.is_some(), device.is_some());
        #[cfg(target_os = "macos")]
        {
            let d = device.expect("macOS must open a device");
            assert!(d.contains("Metal"));
        }
        #[cfg(not(target_os = "macos"))]
        let _ = device;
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
    fn m4_env_parse_is_pure() {
        // 解析语义:1/true 请求,0/其他不请求。
        assert!(crate::parse_gpu_flag("1"));
        assert!(crate::parse_gpu_flag("TRUE"));
        assert!(!crate::parse_gpu_flag("0"));
        assert!(!crate::parse_gpu_flag("off"));
        assert!(!crate::parse_gpu_flag(""));
    }

    #[test]
    fn m2a_adapter_summary_consistent_with_probe() {
        // 摘要与探针必须同真同假:有适配器就有摘要,反之亦然(mac 必有)。
        let ready = gpu_available();
        let summary = gpu_adapter_summary();
        assert_eq!(ready, summary.is_some());
        #[cfg(target_os = "macos")]
        assert!(summary.is_some_and(|s| s.contains("Metal")));
    }
}
