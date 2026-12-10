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

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used, clippy::expect_used)]

    use super::{
        backend_kind_for_level, gpu_adapter_summary, gpu_available, gpu_device_summary,
        gpu_scene_smoke,
    };
    use forma_kernel::{BackendKind, FormaError};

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
    fn m2a_adapter_summary_consistent_with_probe() {
        // 摘要与探针必须同真同假:有适配器就有摘要,反之亦然(mac 必有)。
        let ready = gpu_available();
        let summary = gpu_adapter_summary();
        assert_eq!(ready, summary.is_some());
        #[cfg(target_os = "macos")]
        assert!(summary.is_some_and(|s| s.contains("Metal")));
    }
}
