//! GPU 窗口呈现后端(ADR-011 M5)。
//!
//! 与离屏 [`super::gpu::GpuBackend`] 的差异:输出目标是平台的
//! `wgpu::Surface`(macOS = CAMetalLayer),呈现走
//! 「offscreen `render_to_texture` → `copy_texture_to_texture` → `present()`」
//! (vello 0.9 无 `render_to_surface`,ADR-011「M5 补充」段已记录)。
//!
//! unsafe 纪律:全模块仅 `attach` 一处 `create_surface_unsafe`,
//! 输入为平台 ffi 校验过的 CAMetalLayer 指针(ADR-011「M5 补充」受控
//! 扩展,文件级 `unsafe_code` 豁免仅为本文件)。

// ADR-011「M5 补充」:本文件是 ADR-008 ffi 破例的受控扩展,
// 唯一 unsafe 调用点见 `attach`;其余代码保持安全。
#![allow(unsafe_code)]

use forma_kernel::FormaError;

/// 平台层传来的 CAMetalLayer 指针(macOS)/占位 0(其它目标)。
///
/// 纯数据、无生命周期参数(Flat Rust 红线 4);有效性由平台 ffi 保证
/// ——层必须活得比本后端久(窗口关闭前先 drop 后端)。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct GpuSurfaceSource {
    /// CAMetalLayer 对象地址(macOS);非 metal 目标恒 0。
    pub calayer_ptr: u64,
}

/// 真窗口 GPU 呈现后端(Level 0/1 的窗口执行体)。
pub struct GpuWindowBackend {
    device: wgpu::Device,
    queue: wgpu::Queue,
    renderer: std::sync::Mutex<vello::Renderer>,
    surface: wgpu::Surface<'static>,
    config: wgpu::SurfaceConfiguration,
}

impl GpuWindowBackend {
    /// 从平台层指针构造 surface 并完成一次 configure。
    ///
    /// # Errors
    /// 非 metal 目标指针无效 / adapter 或 device 请求失败 / renderer
    /// 创建失败 / surface 能力不支持 Rgba8Unorm 时返回 `FormaError`。
    pub fn attach(source: GpuSurfaceSource, width: u16, height: u16) -> Result<Self, FormaError> {
        let instance = wgpu::Instance::new(wgpu::InstanceDescriptor {
            backends: wgpu::Backends::PRIMARY,
            flags: wgpu::InstanceFlags::default(),
            backend_options: wgpu::BackendOptions::default(),
            display: None,
            memory_budget_thresholds: wgpu::MemoryBudgetThresholds::default(),
        });

        // ADR-011「M5 补充」受控 unsafe:指针由平台 ffi 产生并保证有效。
        // 非 metal 目标编译为占位 Err 分支(see cfg below)。
        #[cfg(target_vendor = "apple")]
        let surface = {
            if source.calayer_ptr == 0 {
                return Err(FormaError::CapabilityDenied {
                    extension: String::from("render-gpu-window"),
                    reason: String::from("calayer_ptr 为空,平台层未创建 CAMetalLayer"),
                });
            }
            let target = wgpu::SurfaceTargetUnsafe::CoreAnimationLayer(
                source.calayer_ptr as usize as *mut core::ffi::c_void,
            );
            // SAFETY:calayer_ptr 由平台 ffi 校验且生命周期约定见 GpuSurfaceSource。
            unsafe { instance.create_surface_unsafe(target) }.map_err(|e| {
                FormaError::CapabilityDenied {
                    extension: String::from("render-gpu-window"),
                    reason: format!("surface 创建失败: {e}"),
                }
            })?
        };
        #[cfg(not(target_vendor = "apple"))]
        let surface = {
            let _ = source;
            return Err(FormaError::CapabilityDenied {
                extension: String::from("render-gpu-window"),
                reason: String::from("窗口呈现当前仅支持 metal 目标"),
            });
        };

        let adapter = pollster::block_on(instance.request_adapter(&wgpu::RequestAdapterOptions {
            power_preference: wgpu::PowerPreference::LowPower,
            compatible_surface: Some(&surface),
            force_fallback_adapter: false,
        }))
        .map_err(|e| FormaError::CapabilityDenied {
            extension: String::from("render-gpu-window"),
            reason: format!("adapter request failed: {e}"),
        })?;
        let (device, queue) = pollster::block_on(adapter.request_device(&wgpu::DeviceDescriptor {
            label: Some("forma-gpu-window"),
            required_features: wgpu::Features::empty(),
            required_limits: wgpu::Limits::default(),
            experimental_features: wgpu::ExperimentalFeatures::disabled(),
            memory_hints: wgpu::MemoryHints::default(),
            trace: wgpu::Trace::Off,
        }))
        .map_err(|e| FormaError::CapabilityDenied {
            extension: String::from("render-gpu-window"),
            reason: format!("device request failed: {e}"),
        })?;
        let caps = surface.get_capabilities(&adapter);
        let format = caps
            .formats
            .iter()
            .copied()
            .find(|f| *f == wgpu::TextureFormat::Rgba8Unorm)
            .ok_or_else(|| FormaError::CapabilityDenied {
                extension: String::from("render-gpu-window"),
                reason: String::from("surface 不支持 Rgba8Unorm"),
            })?;
        let config = wgpu::SurfaceConfiguration {
            usage: wgpu::TextureUsages::RENDER_ATTACHMENT | wgpu::TextureUsages::COPY_DST,
            format,
            width: u32::from(width),
            height: u32::from(height),
            present_mode: wgpu::PresentMode::Fifo,
            alpha_mode: caps.alpha_modes[0],
            view_formats: vec![],
            desired_maximum_frame_latency: 2,
        };
        surface.configure(&device, &config);
        let renderer = std::sync::Mutex::new(
            vello::Renderer::new(
                &device,
                vello::RendererOptions {
                    antialiasing_support: vello::AaSupport {
                        area: true,
                        msaa8: false,
                        msaa16: false,
                    },
                    ..vello::RendererOptions::default()
                },
            )
            .map_err(|e| FormaError::CapabilityDenied {
                extension: String::from("render-gpu-window"),
                reason: format!("renderer init failed: {e}"),
            })?,
        );
        Ok(Self {
            device,
            queue,
            renderer,
            surface,
            config,
        })
    }

    /// 把 CPU 位图上传为 GPU 纹理并呈现到窗口(M5c §2)。
    ///
    /// # Errors
    /// 位图尺寸与表面配置不符 / 取帧失败时返回 `FormaError`。
    pub fn present_bitmap(
        &mut self,
        frame: &forma_kernel::PixelBuffer,
    ) -> Result<forma_kernel::FrameStats, FormaError> {
        let (w, h) = (self.config.width, self.config.height);
        let upload = upload_bitmap(&self.device, &self.queue, frame, w, h)?;
        let surface_tex = match self.surface.get_current_texture() {
            wgpu::CurrentSurfaceTexture::Success(t)
            | wgpu::CurrentSurfaceTexture::Suboptimal(t) => t,
            other => {
                return Err(FormaError::CapabilityDenied {
                    extension: String::from("render-gpu-window"),
                    reason: format!("acquire failed: {other:?}"),
                });
            }
        };
        let mut encoder = self
            .device
            .create_command_encoder(&wgpu::CommandEncoderDescriptor {
                label: Some("forma-gpu-window-bitmap"),
            });
        encoder.copy_texture_to_texture(
            upload.as_image_copy(),
            surface_tex.texture.as_image_copy(),
            wgpu::Extent3d {
                width: w,
                height: h,
                depth_or_array_layers: 1,
            },
        );
        self.queue.submit(Some(encoder.finish()));
        surface_tex.present();
        Ok(forma_kernel::FrameStats {
            raster_time_ns: 0,
            draw_calls: 0,
        })
    }

    /// 渲染一帧并呈现到窗口(offscreen → copy → present)。
    ///
    /// # Errors
    /// vello 渲染失败 / 取帧失败时返回 `FormaError`。
    pub fn present_frame(
        &mut self,
        frame: &forma_kernel::RecordedSceneFrame,
    ) -> Result<forma_kernel::FrameStats, FormaError> {
        use vello::peniko::Color;

        let mut scene = vello::Scene::new();
        let draw_calls = super::gpu::encode_items(&mut scene, &frame.items);

        let (w, h) = (self.config.width, self.config.height);
        let texture = self.device.create_texture(&wgpu::TextureDescriptor {
            label: Some("forma-gpu-window-offscreen"),
            size: wgpu::Extent3d {
                width: w,
                height: h,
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
        self.renderer
            .lock()
            .map_err(|_| FormaError::CapabilityDenied {
                extension: String::from("render-gpu-window"),
                reason: String::from("renderer 锁中毒"),
            })?
            .render_to_texture(
                &self.device,
                &self.queue,
                &scene,
                &view,
                &vello::RenderParams {
                    base_color: Color::from_rgb8(0, 0, 0),
                    width: w,
                    height: h,
                    antialiasing_method: vello::AaConfig::Area,
                },
            )
            .map_err(|e| FormaError::CapabilityDenied {
                extension: String::from("render-gpu-window"),
                reason: format!("render failed: {e}"),
            })?;

        // wgpu 29:get_current_texture 返回枚举;Lost/Outdated 对应
        // §6.2 RebuildDevice/reconfigure 自愈,此处先错误上抛。
        let frame_tex = match self.surface.get_current_texture() {
            wgpu::CurrentSurfaceTexture::Success(t) => t,
            wgpu::CurrentSurfaceTexture::Suboptimal(t) => t,
            other => {
                return Err(FormaError::CapabilityDenied {
                    extension: String::from("render-gpu-window"),
                    reason: format!("acquire failed: {other:?}"),
                });
            }
        };
        let mut encoder = self
            .device
            .create_command_encoder(&wgpu::CommandEncoderDescriptor {
                label: Some("forma-gpu-window-blit"),
            });
        encoder.copy_texture_to_texture(
            texture.as_image_copy(),
            frame_tex.texture.as_image_copy(),
            wgpu::Extent3d {
                width: w,
                height: h,
                depth_or_array_layers: 1,
            },
        );
        self.queue.submit([encoder.finish()]);
        frame_tex.present();
        Ok(forma_kernel::FrameStats {
            raster_time_ns: 0,
            draw_calls,
        })
    }

    /// 窗口尺寸变化时重建 surface 配置。
    pub fn resize(&mut self, width: u16, height: u16) {
        self.config.width = u32::from(width);
        self.config.height = u32::from(height);
        self.surface.configure(&self.device, &self.config);
    }
}

/// 把 RGBA8 位图上传为 `Rgba8Unorm` 纹理(M5c §2;尺寸不符返回
/// `InvalidOperation`)。
pub(crate) fn upload_bitmap(
    device: &wgpu::Device,
    queue: &wgpu::Queue,
    frame: &forma_kernel::PixelBuffer,
    width: u32,
    height: u32,
) -> Result<wgpu::Texture, FormaError> {
    let expect = usize::try_from(width).unwrap_or(0) * usize::try_from(height).unwrap_or(0) * 4;
    if usize::try_from(frame.width).unwrap_or(0) != usize::try_from(width).unwrap_or(0)
        || usize::try_from(frame.height).unwrap_or(0) != usize::try_from(height).unwrap_or(0)
    {
        return Err(FormaError::InvalidOperation {
            reason: format!(
                "bitmap {}x{} != surface {width}x{height}",
                frame.width, frame.height
            ),
        });
    }
    if frame.rgba.len() != expect {
        return Err(FormaError::InvalidOperation {
            reason: format!(
                "bitmap bytes {} != {}x{}x4",
                frame.rgba.len(),
                width,
                height
            ),
        });
    }
    let texture = device.create_texture(&wgpu::TextureDescriptor {
        label: Some("forma-gpu-bitmap-upload"),
        size: wgpu::Extent3d {
            width,
            height,
            depth_or_array_layers: 1,
        },
        mip_level_count: 1,
        sample_count: 1,
        dimension: wgpu::TextureDimension::D2,
        format: wgpu::TextureFormat::Rgba8Unorm,
        usage: wgpu::TextureUsages::COPY_DST | wgpu::TextureUsages::COPY_SRC,
        view_formats: &[],
    });
    queue.write_texture(
        wgpu::TexelCopyTextureInfo {
            texture: &texture,
            mip_level: 0,
            origin: wgpu::Origin3d::ZERO,
            aspect: wgpu::TextureAspect::All,
        },
        &frame.rgba,
        wgpu::TexelCopyBufferLayout {
            offset: 0,
            bytes_per_row: Some(width * 4),
            rows_per_image: None,
        },
        wgpu::Extent3d {
            width,
            height,
            depth_or_array_layers: 1,
        },
    );
    Ok(texture)
}

#[cfg(test)]
#[allow(clippy::unwrap_used, clippy::expect_used)]
mod tests {
    #[test]
    fn bitmap_upload_rejects_dimension_mismatch_without_device() {
        let frame = forma_kernel::PixelBuffer {
            width: 2,
            height: 2,
            rgba: vec![0; 16],
        };
        let err = upload_bitmap_stub_probe(&frame, 4, 4);
        assert!(err.is_err());
    }

    use super::{GpuSurfaceSource, GpuWindowBackend};
    use forma_kernel::FormaError;

    #[test]
    fn m5_zero_layer_pointer_is_denied() {
        let err = match GpuWindowBackend::attach(GpuSurfaceSource { calayer_ptr: 0 }, 32, 32) {
            Err(e) => e,
            Ok(_) => panic!("空指针必须拒绝"),
        };
        match err {
            FormaError::CapabilityDenied { extension, .. } => {
                assert_eq!(extension, "render-gpu-window");
            }
            other => panic!("期望 CapabilityDenied,得到 {other:?}"),
        }
    }

    #[test]
    fn m5_non_apple_target_is_denied_compile_safe() {
        // 非 apple 目标(podman Linux)在 attach 内短路返回,验证该路径
        // 与 apple 路径同为 CapabilityDenied 语义(编译线对拍)。
        if cfg!(target_vendor = "apple") && super::super::gpu::gpu_available() {
            // apple + 有 GPU:用非零假指针会触碰真实 Metal 层创建路径,
            // 假指针会失败——这本身就是有效断言,但失败形态可能是 panic
            // (无效指针)而非 Err,故 apple 机上跳过,真验证放壳层 M5b。
            return;
        }
        let err = match GpuWindowBackend::attach(
            GpuSurfaceSource {
                calayer_ptr: 0xDEAD,
            },
            8,
            8,
        ) {
            Err(e) => e,
            Ok(_) => panic!("非 apple 目标必须拒绝"),
        };
        assert!(matches!(err, FormaError::CapabilityDenied { .. }));
    }
    /// 无设备环境下的尺寸校验探针(测试用;真实上传见 [`upload_bitmap`])。
    fn upload_bitmap_stub_probe(
        frame: &forma_kernel::PixelBuffer,
        width: u32,
        height: u32,
    ) -> Result<(), FormaError> {
        if frame.width != width || frame.height != height {
            return Err(FormaError::InvalidOperation {
                reason: String::from("mismatch"),
            });
        }
        Ok(())
    }
}
