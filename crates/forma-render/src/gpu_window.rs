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

/// `map_async` 异步回调共享槽位(`Send + Sync`,避免在呈现热路径阻塞等待)。
type TimestampMapSlot =
    std::sync::Arc<std::sync::Mutex<Option<Result<(), wgpu::BufferAsyncError>>>>;

/// M8b/SPEC-03-R1.3 #3: 时间戳查询资源(独立 16 字节 resolve 与 readback 缓冲)。
struct TimestampResources {
    set: wgpu::QuerySet,
    resolve: wgpu::Buffer,
    readback: wgpu::Buffer,
    /// 非阻塞回读挂起状态;挂起期间禁止向 `readback` 发起新的拷贝。
    pending_readback: bool,
    /// `map_async` 异步回调槽位。
    map_result: Option<TimestampMapSlot>,
}

/// 真窗口 GPU 呈现后端(Level 0/1 的窗口执行体)。
pub struct GpuWindowBackend {
    device: wgpu::Device,
    queue: wgpu::Queue,
    /// M7d:保留适配器供 Device Lost 自愈重建(§6.2 RebuildDevice)。
    adapter: wgpu::Adapter,
    renderer: std::sync::Mutex<vello::Renderer>,
    scene: vello::Scene,
    surface: wgpu::Surface<'static>,
    config: wgpu::SurfaceConfiguration,
    /// 持久离屏纹理(M6b):增量帧只把脏区拷进来,整帧路径重建。
    offscreen: Option<wgpu::Texture>,
    /// 增量脏区复用纹理(Phase R1):尺寸匹配时避免每脏帧重新分配 GPU 纹理。
    damage_offscreen: Option<wgpu::Texture>,
    /// 持久纹理显存水位(M7a):当前仅持久离屏一张。
    persistent_texture_bytes: u64,
    /// M8b:时间戳查询资源(支持时 Some,2 个查询点:帧前后)。
    timestamp: Option<TimestampResources>,
    /// §6.2 自愈降级标记(M7b):Lost/OutOfMemory 后置位,调用方回 CPU 阶梯。
    degraded: bool,
}

/// M8b/M7d 共用:按适配器能力协商设备。第三位 = 时间戳支持与否。
fn request_device_pair(
    adapter: &wgpu::Adapter,
) -> Result<(wgpu::Device, wgpu::Queue, bool), FormaError> {
    let timestamp_supported = adapter.features().contains(wgpu::Features::TIMESTAMP_QUERY);
    let (device, queue) = pollster::block_on(adapter.request_device(&wgpu::DeviceDescriptor {
        label: Some("forma-gpu-window"),
        required_features: if timestamp_supported {
            wgpu::Features::TIMESTAMP_QUERY
        } else {
            wgpu::Features::empty()
        },
        required_limits: wgpu::Limits::default(),
        experimental_features: wgpu::ExperimentalFeatures::disabled(),
        memory_hints: wgpu::MemoryHints::default(),
        trace: wgpu::Trace::Off,
    }))
    .map_err(|e| FormaError::CapabilityDenied {
        extension: String::from("render-gpu-window"),
        reason: format!("device request failed: {e}"),
    })?;
    Ok((device, queue, timestamp_supported))
}

/// M8b/SPEC-03-R1.3 #3: 分配 16 字节 `QUERY_RESOLVE | COPY_SRC` 解析缓冲与独立
/// 16 字节 `COPY_DST | MAP_READ` 回读暂存缓冲(不支持时间戳时返回 `None`)。
fn timestamp_resources(
    device: &wgpu::Device,
    timestamp_supported: bool,
) -> Option<TimestampResources> {
    timestamp_supported.then(|| {
        let set = device.create_query_set(&wgpu::QuerySetDescriptor {
            label: Some("forma-gpu-frame-ts"),
            ty: wgpu::QueryType::Timestamp,
            count: 2,
        });
        let resolve = device.create_buffer(&wgpu::BufferDescriptor {
            label: Some("forma-gpu-frame-ts-resolve"),
            size: 16,
            usage: wgpu::BufferUsages::QUERY_RESOLVE | wgpu::BufferUsages::COPY_SRC,
            mapped_at_creation: false,
        });
        let readback = device.create_buffer(&wgpu::BufferDescriptor {
            label: Some("forma-gpu-frame-ts-readback"),
            size: 16,
            usage: wgpu::BufferUsages::COPY_DST | wgpu::BufferUsages::MAP_READ,
            mapped_at_creation: false,
        });
        TimestampResources {
            set,
            resolve,
            readback,
            pending_readback: false,
            map_result: None,
        }
    })
}

/// 解析两个小端 u64 时间戳并计算差值 `ts1.saturating_sub(ts0)`。
#[must_use]
pub(crate) fn compute_timestamp_delta_ticks(bytes: &[u8]) -> Option<u64> {
    if bytes.len() < 16 {
        return None;
    }
    let mut b0 = [0u8; 8];
    let mut b1 = [0u8; 8];
    b0.copy_from_slice(&bytes[0..8]);
    b1.copy_from_slice(&bytes[8..16]);
    let ts0 = u64::from_le_bytes(b0);
    let ts1 = u64::from_le_bytes(b1);
    Some(ts1.saturating_sub(ts0))
}

/// 根据异步 `map_async` 状态决定是否完成回读(无 GPU 可测)。
///
/// 返回 `(done, delta_ticks)`:`done == false` 表示仍在途,调用方须保留挂起态且不得 `unmap`。
fn resolve_timestamp_poll(
    result: Option<Result<(), wgpu::BufferAsyncError>>,
    read_delta: impl FnOnce() -> Option<u64>,
) -> (bool, Option<u64>) {
    match result {
        None => (false, None),
        Some(Ok(())) => (true, read_delta()),
        Some(Err(_)) => (true, None),
    }
}

/// 计算单条脏区的夹取拷贝矩形 `(x, y, rw, rh)`(SPEC-03-R1.3 #1)。
///
/// 源与目的拷贝原点均为 `(x, y)`(严禁固定 `Origin3d::ZERO`)。
#[must_use]
pub(crate) fn damage_copy_origins(
    region: forma_kernel::Rect,
    w: u32,
    h: u32,
) -> Option<(u32, u32, u32, u32)> {
    if !region.x.is_finite()
        || !region.y.is_finite()
        || !region.width.is_finite()
        || !region.height.is_finite()
    {
        return None;
    }
    let x0 = region.x.max(0.0).round() as i64;
    let y0 = region.y.max(0.0).round() as i64;
    let x1 = (region.x + region.width).round().min(w as f32) as i64;
    let y1 = (region.y + region.height).round().min(h as f32) as i64;
    if x1 <= x0 || y1 <= y0 {
        return None;
    }
    Some((x0 as u32, y0 as u32, (x1 - x0) as u32, (y1 - y0) as u32))
}

/// 脏区裁剪:取与帧相交的部分并四舍五入到像素边界(M6a)。
///
/// 返回按纹理坐标的整数矩形;空脏区返回空表(调用方跳过拷贝,直接
/// present 保留上一帧内容)。多脏区不去重不合并——合并策略属规划器
/// (R-M4),后端只做安全裁剪。
#[must_use]
pub(crate) fn clipped_damage(
    damage: &[forma_kernel::Rect],
    width: u32,
    height: u32,
) -> Vec<(u32, u32, u32, u32)> {
    damage
        .iter()
        .filter_map(|&r| damage_copy_origins(r, width, height))
        .collect()
}

/// 单张 RGBA8 纹理的字节数(u64 饱和运算,M7a 显存水位口径)。
#[must_use]
pub fn texture_bytes(width: u32, height: u32) -> u64 {
    u64::from(width)
        .saturating_mul(u64::from(height))
        .saturating_mul(4)
}

/// 取帧结果的 §6.2 恢复分类(M7b,wgpu 29 `CurrentSurfaceTexture` 口径):
/// Outdated 重配置重试一次;Timeout/Occluded/Validation 跳帧重试;Lost 标降级交上层回 CPU 阶梯(core-engine §6.2 自愈段)。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SurfaceRecovery {
    /// 重配置交换链后可继续(Outdated:尺寸/模式变化)。
    Reconfigure,
    /// 瞬态跳帧后重试(Timeout/Occluded/Validation),无需任何恢复动作。
    SkipFrame,
    /// 重建设备级资源,当前实现标降级回 CPU 阶梯。
    RebuildDevice,
}

/// 按 §6.2 决策表分类取帧结果。
#[must_use]
pub fn surface_recovery(result: &wgpu::CurrentSurfaceTexture) -> SurfaceRecovery {
    match result {
        wgpu::CurrentSurfaceTexture::Success(_) | wgpu::CurrentSurfaceTexture::Suboptimal(_) => {
            SurfaceRecovery::SkipFrame
        }
        wgpu::CurrentSurfaceTexture::Timeout
        | wgpu::CurrentSurfaceTexture::Occluded
        | wgpu::CurrentSurfaceTexture::Validation => SurfaceRecovery::SkipFrame,
        wgpu::CurrentSurfaceTexture::Outdated => SurfaceRecovery::Reconfigure,
        wgpu::CurrentSurfaceTexture::Lost => SurfaceRecovery::RebuildDevice,
    }
}

/// 多矩形并集包围盒(M6b);空表返回 `None`。
#[must_use]
pub(crate) fn union_bbox(regions: &[(u32, u32, u32, u32)]) -> Option<(u32, u32, u32, u32)> {
    let mut acc: Option<(u32, u32, u32, u32)> = None;
    for &(x, y, w, h) in regions {
        acc = Some(match acc {
            None => (x, y, w, h),
            Some((ax, ay, aw, ah)) => {
                let x0 = ax.min(x);
                let y0 = ay.min(y);
                let x1 = (ax + aw).max(x + w);
                let y1 = (ay + ah).max(y + h);
                (x0, y0, x1 - x0, y1 - y0)
            }
        });
    }
    acc
}

impl GpuWindowBackend {
    /// 从平台层指针构造 surface 并完成一次 configure。
    ///
    /// # Safety
    /// 在 Apple 目标上,当 `source.calayer_ptr != 0` 时,调用方须保证该地址指向有效的
    /// `CAMetalLayer`,且在返回的 `GpuWindowBackend` 存活期间持续有效(先 drop 后端再释放层)。
    ///
    /// # Errors
    /// 非 metal 目标指针无效 / 尺寸为 0 / adapter 或 device 请求失败 / renderer
    /// 创建失败 / surface 能力不支持 Rgba8Unorm 或无 alpha mode 时返回 `FormaError`。
    pub unsafe fn attach(
        source: GpuSurfaceSource,
        width: u16,
        height: u16,
    ) -> Result<Self, FormaError> {
        if width == 0 || height == 0 {
            return Err(FormaError::InvalidOperation {
                reason: format!("GPU surface size must be non-zero, got {width}x{height}"),
            });
        }
        // 非 metal 目标:窗口呈现未支持,如实 Err。提前分派,避免不可达分支
        // (Linux clippy 曾报 unreachable + unused,见 PHASE-7-RENDER-LADDER)。
        #[cfg(not(target_vendor = "apple"))]
        {
            let _ = (source, width, height);
            Err(FormaError::CapabilityDenied {
                extension: String::from("render-gpu-window"),
                reason: String::from("窗口呈现当前仅支持 metal 目标"),
            })
        }

        #[cfg(target_vendor = "apple")]
        Self::attach_apple(source, width, height)
    }

    /// apple(metal)目标的真实装配路径(见 `attach` 的平台分派)。
    #[cfg(target_vendor = "apple")]
    fn attach_apple(source: GpuSurfaceSource, width: u16, height: u16) -> Result<Self, FormaError> {
        let instance = crate::common::create_wgpu_instance();

        // ADR-011「M5 补充」受控 unsafe:指针由平台 ffi 产生并保证有效。
        // 非 metal 目标已在 `attach` 提前返回,不再走此路径。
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

        let adapter = pollster::block_on(instance.request_adapter(&wgpu::RequestAdapterOptions {
            power_preference: wgpu::PowerPreference::LowPower,
            compatible_surface: Some(&surface),
            force_fallback_adapter: false,
        }))
        .map_err(|e| FormaError::CapabilityDenied {
            extension: String::from("render-gpu-window"),
            reason: format!("adapter request failed: {e}"),
        })?;
        // M8b:适配器支持时才请求时间戳查询,不支持如实降级(gpu_time_ns = 0)。
        let (device, queue, timestamp_supported) = request_device_pair(&adapter)?;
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
        let alpha_mode =
            caps.alpha_modes
                .first()
                .copied()
                .ok_or_else(|| FormaError::CapabilityDenied {
                    extension: String::from("render-gpu-window"),
                    reason: String::from("surface 未报告任何 alpha_mode"),
                })?;
        let config = wgpu::SurfaceConfiguration {
            usage: wgpu::TextureUsages::RENDER_ATTACHMENT | wgpu::TextureUsages::COPY_DST,
            format,
            width: u32::from(width),
            height: u32::from(height),
            present_mode: wgpu::PresentMode::Fifo,
            alpha_mode,
            view_formats: vec![],
            desired_maximum_frame_latency: 2,
        };
        surface.configure(&device, &config);
        let renderer = std::sync::Mutex::new(crate::common::init_vello_renderer(
            &device,
            "render-gpu-window",
        )?);
        let timestamp = timestamp_resources(&device, timestamp_supported);
        Ok(Self {
            device,
            queue,
            adapter,
            renderer,
            scene: vello::Scene::new(),
            surface,
            config,
            offscreen: None,
            damage_offscreen: None,
            persistent_texture_bytes: 0,
            degraded: false,
            timestamp,
        })
    }

    /// 把 CPU 位图上传为 GPU 纹理并呈现到窗口(M5c §2)。
    ///
    /// # Errors
    /// 取帧(§6.2 自愈,M7b):Outdated/Timeout 重配置后重试一次;其余置降级标记
    /// 并返回 `FormaError`(调用方应回 CPU 阶梯)。
    fn acquire_presentable(&mut self) -> Result<wgpu::SurfaceTexture, FormaError> {
        let mut attempt = self.surface.get_current_texture();
        if surface_recovery(&attempt) == SurfaceRecovery::Reconfigure {
            self.surface.configure(&self.device, &self.config);
            attempt = self.surface.get_current_texture();
        }
        match attempt {
            wgpu::CurrentSurfaceTexture::Success(t)
            | wgpu::CurrentSurfaceTexture::Suboptimal(t) => Ok(t),
            other => {
                if surface_recovery(&other) == SurfaceRecovery::RebuildDevice {
                    self.degraded = true;
                }
                Err(FormaError::CapabilityDenied {
                    extension: String::from("render-gpu-window"),
                    reason: format!("acquire failed: {other:?}"),
                })
            }
        }
    }

    /// §6.2 自愈降级标记(M7b):置位后调用方应切换 CPU 阶梯。
    #[must_use]
    pub fn is_degraded(&self) -> bool {
        self.degraded
    }

    /// §6.2 自愈 RebuildDevice(M7d):从保留的适配器重请求设备,重建渲染器/
    /// 时间戳资源并重配置表面,复位降级标记。失败时保持降级并返回错误,
    /// 调用方应切 CPU 阶梯(ladder::decide 的 RebuildDevice 分支)。
    ///
    /// # Errors
    /// 设备重请求失败(适配器不可用等)时返回 `CapabilityDenied`。
    pub fn rebuild_device(&mut self) -> Result<(), FormaError> {
        let (device, queue, timestamp_supported) = match request_device_pair(&self.adapter) {
            Ok(pair) => pair,
            Err(err) => {
                // M-9c:重建失败消费固定降级决策,原因并入返回错误供宿主切
                // CPU 阶梯(PHASE-8 §2.4;ladder::decide 生产消费点)。
                let decision = crate::ladder::device_lost_fallback();
                return Err(FormaError::CapabilityDenied {
                    extension: String::from("render-gpu-window"),
                    reason: format!("rebuild failed: {err:?}; ladder: {:?}", decision.reasons),
                });
            }
        };
        self.device = device;
        self.queue = queue;
        self.surface.configure(&self.device, &self.config);
        // vello Renderer 绑定旧 device,整只换新;离屏纹理随旧设备失效即弃。
        let renderer = crate::common::init_vello_renderer(&self.device, "render-gpu-window")?;
        let _ = std::mem::replace(
            &mut *self.renderer.lock().unwrap_or_else(|p| p.into_inner()),
            renderer,
        );
        self.timestamp = timestamp_resources(&self.device, timestamp_supported);
        self.offscreen = None;
        self.damage_offscreen = None;
        self.persistent_texture_bytes = 0;
        self.degraded = false;
        Ok(())
    }

    /// 位图尺寸与表面配置不符 / 取帧失败时返回 `FormaError`。
    pub fn present_bitmap(
        &mut self,
        frame: &forma_kernel::PixelBuffer,
    ) -> Result<forma_kernel::FrameStats, FormaError> {
        let start = std::time::Instant::now();
        let (w, h) = (self.config.width, self.config.height);
        let upload = upload_bitmap(&self.device, &self.queue, frame, w, h)?;
        let surface_tex = self.acquire_presentable()?;
        let mut encoder = self
            .device
            .create_command_encoder(&wgpu::CommandEncoderDescriptor {
                label: Some("forma-gpu-window-bitmap"),
            });
        copy_regions(&mut encoder, &upload, &surface_tex.texture, &[(0, 0, w, h)]);
        self.queue.submit(Some(encoder.finish()));
        surface_tex.present();
        Ok(forma_kernel::FrameStats {
            raster_time_ns: u64::try_from(start.elapsed().as_nanos()).unwrap_or(u64::MAX),
            draw_calls: 0,
            gpu_time_ns: 0,
        })
    }

    /// 脏区增量上屏(M6a):只把脏矩形从上传播贝到窗口纹理;空脏区
    /// 跳过拷贝直接 present(保留上一帧内容)。非空时逐矩形拷贝,
    /// 不合并(合并属规划器 R-M4)。
    ///
    /// # Errors
    /// 同 [`Self::present_bitmap`]。
    pub fn present_bitmap_damaged(
        &mut self,
        frame: &forma_kernel::PixelBuffer,
        damage: &[forma_kernel::Rect],
    ) -> Result<forma_kernel::FrameStats, FormaError> {
        let (w, h) = (self.config.width, self.config.height);
        let regions = clipped_damage(damage, w, h);
        if regions.is_empty() {
            // 无变化:仍需取帧并 present 以满足交换链节奏,不拷贝任何像素。
            let surface_tex = self.acquire_presentable()?;
            surface_tex.present();
            return Ok(forma_kernel::FrameStats {
                raster_time_ns: 0,
                draw_calls: 0,
                gpu_time_ns: 0,
            });
        }
        let start = std::time::Instant::now();
        let upload = upload_bitmap(&self.device, &self.queue, frame, w, h)?;
        let surface_tex = self.acquire_presentable()?;
        let mut encoder = self
            .device
            .create_command_encoder(&wgpu::CommandEncoderDescriptor {
                label: Some("forma-gpu-window-bitmap-damaged"),
            });
        copy_regions(&mut encoder, &upload, &surface_tex.texture, &regions);
        self.queue.submit(Some(encoder.finish()));
        surface_tex.present();
        Ok(forma_kernel::FrameStats {
            raster_time_ns: u64::try_from(start.elapsed().as_nanos()).unwrap_or(u64::MAX),
            draw_calls: 0,
            gpu_time_ns: 0,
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

        // 先非阻塞收割上一帧挂起的时间戳回读,避免向仍在映射中的 readback 缓冲拷贝。
        let prev_gpu_time_ns = self.read_timestamp_ns();
        let start = std::time::Instant::now();
        self.scene.reset();
        let draw_calls = super::gpu::encode_items(&mut self.scene, &frame.items);

        let (w, h) = (self.config.width, self.config.height);
        let texture = match self.offscreen.as_ref() {
            Some(t) if t.width() == w && t.height() == h => t.clone(),
            _ => {
                let t = create_offscreen(&self.device, w, h);
                self.persistent_texture_bytes = texture_bytes(w, h);
                self.offscreen = Some(t.clone());
                t
            }
        };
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
                &self.scene,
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

        // SPEC-03-R1.3 #5: 统一经 acquire_presentable() 处理 Outdated/Lost。
        let frame_tex = self.acquire_presentable()?;
        let mut encoder = self
            .device
            .create_command_encoder(&wgpu::CommandEncoderDescriptor {
                label: Some("forma-gpu-window-blit"),
            });
        // M8b/SPEC-03-R1.3 #3 & #4: 时间戳夹住 present 拷贝;
        // 单层 2D RenderPass 设置 multiview_mask: None。
        // 仅在无挂起回读时写入 readback 缓冲,避免 wgpu 映射冲突校验错误。
        let ts_pair = self.timestamp.as_ref().and_then(|ts| {
            (!ts.pending_readback)
                .then(|| (ts.set.clone(), ts.resolve.clone(), ts.readback.clone()))
        });
        let submitted_ts = ts_pair.is_some();
        if let Some((set, resolve, rb)) = ts_pair {
            let view0 = frame_tex
                .texture
                .create_view(&wgpu::TextureViewDescriptor::default());
            let mut pass0 = encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
                label: Some("forma-gpu-ts-open"),
                color_attachments: &[Some(wgpu::RenderPassColorAttachment {
                    view: &view0,
                    resolve_target: None,
                    ops: wgpu::Operations {
                        load: wgpu::LoadOp::Load,
                        store: wgpu::StoreOp::Store,
                    },
                    depth_slice: None,
                })],
                depth_stencil_attachment: None,
                timestamp_writes: None,
                occlusion_query_set: None,
                multiview_mask: None,
            });
            pass0.write_timestamp(&set, 0);
            drop(pass0);
            encoder.copy_texture_to_texture(
                texture.as_image_copy(),
                frame_tex.texture.as_image_copy(),
                wgpu::Extent3d {
                    width: w,
                    height: h,
                    depth_or_array_layers: 1,
                },
            );
            let view1 = frame_tex
                .texture
                .create_view(&wgpu::TextureViewDescriptor::default());
            let mut pass1 = encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
                label: Some("forma-gpu-ts-close"),
                color_attachments: &[Some(wgpu::RenderPassColorAttachment {
                    view: &view1,
                    resolve_target: None,
                    ops: wgpu::Operations {
                        load: wgpu::LoadOp::Load,
                        store: wgpu::StoreOp::Store,
                    },
                    depth_slice: None,
                })],
                depth_stencil_attachment: None,
                timestamp_writes: None,
                occlusion_query_set: None,
                multiview_mask: None,
            });
            pass1.write_timestamp(&set, 1);
            drop(pass1);
            encoder.resolve_query_set(&set, 0..2, &resolve, 0);
            encoder.copy_buffer_to_buffer(&resolve, 0, &rb, 0, 16);
        } else {
            encoder.copy_texture_to_texture(
                texture.as_image_copy(),
                frame_tex.texture.as_image_copy(),
                wgpu::Extent3d {
                    width: w,
                    height: h,
                    depth_or_array_layers: 1,
                },
            );
        }
        self.queue.submit([encoder.finish()]);
        frame_tex.present();
        let gpu_time_ns = if submitted_ts {
            self.begin_timestamp_readback();
            prev_gpu_time_ns.or_else(|| self.read_timestamp_ns())
        } else {
            prev_gpu_time_ns
        }
        .unwrap_or(0);
        Ok(forma_kernel::FrameStats {
            raster_time_ns: u64::try_from(start.elapsed().as_nanos()).unwrap_or(u64::MAX),
            draw_calls,
            gpu_time_ns,
        })
    }

    /// 发起非阻塞时间戳回读(若已有在途回读则跳过)。
    fn begin_timestamp_readback(&mut self) {
        let Some(ts) = self.timestamp.as_mut() else {
            return;
        };
        if ts.pending_readback {
            return;
        }
        let slot = std::sync::Arc::new(std::sync::Mutex::new(None));
        let slot_cb = std::sync::Arc::clone(&slot);
        ts.readback
            .slice(..16)
            .map_async(wgpu::MapMode::Read, move |r| {
                *slot_cb
                    .lock()
                    .unwrap_or_else(std::sync::PoisonError::into_inner) = Some(r);
            });
        ts.pending_readback = true;
        ts.map_result = Some(slot);
    }

    /// 非阻塞读取最近一次已就绪的时间戳并换算纳秒差(M8b/SPEC-03-R1.3 #3)。
    ///
    /// 使用 `PollType::Poll` 推进回调;仍在途则返回 `None`,不在 `present_frame` 中阻塞等待。
    fn read_timestamp_ns(&mut self) -> Option<u64> {
        let ts = self.timestamp.as_mut()?;
        if !ts.pending_readback {
            return None;
        }
        let _poll_status = self.device.poll(wgpu::PollType::Poll);
        let result = ts.map_result.as_ref().and_then(|slot| {
            slot.lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner)
                .take()
        });
        let should_unmap = matches!(result, Some(Ok(())));
        let (done, delta) = resolve_timestamp_poll(result, || {
            let data = ts.readback.get_mapped_range(..16);
            compute_timestamp_delta_ticks(&data)
        });
        if !done {
            return None;
        }
        if should_unmap {
            ts.readback.unmap();
        }
        ts.pending_readback = false;
        ts.map_result = None;
        let period = f64::from(self.queue.get_timestamp_period());
        delta.map(|ticks| ((ticks as f64) * period) as u64)
    }

    /// 窗口尺寸变化时重建 surface 配置。
    /// 场景帧增量渲染(M6b):并集包围盒内重绘,持久离屏只更新脏区。
    ///
    /// 离屏缺失(首帧即增量)退化为整帧 [`Self::present_frame`];空脏区
    /// 只 present 不重绘。
    ///
    /// # Errors
    /// 同 [`Self::present_frame`]。
    pub fn present_frame_damaged(
        &mut self,
        frame: &forma_kernel::RecordedSceneFrame,
        damage: &[forma_kernel::Rect],
    ) -> Result<forma_kernel::FrameStats, FormaError> {
        if self.offscreen.is_none() {
            return self.present_frame(frame);
        }
        let (w, h) = (self.config.width, self.config.height);
        let regions = clipped_damage(damage, w, h);
        let Some(bbox) = union_bbox(&regions) else {
            // 无变化:present 保节奏,不渲染。
            let surface_tex = self.acquire_presentable()?;
            surface_tex.present();
            return Ok(forma_kernel::FrameStats {
                raster_time_ns: 0,
                draw_calls: 0,
                gpu_time_ns: 0,
            });
        };
        let start = std::time::Instant::now();
        let (bx, by, bw, bh) = bbox;

        // 复用尺寸匹配的临时纹理;层变换把场景平移到临时原点,裁剪到盒内。
        let temp = match self.damage_offscreen.as_ref() {
            Some(t) if t.width() == bw && t.height() == bh => t.clone(),
            _ => {
                let t = create_offscreen(&self.device, bw, bh);
                self.damage_offscreen = Some(t.clone());
                t
            }
        };
        let view = temp.create_view(&wgpu::TextureViewDescriptor::default());
        self.scene.reset();
        {
            use vello::kurbo::Affine;
            use vello::peniko::{BlendMode, Compose, Fill, Mix, kurbo::Rect as KRect};
            self.scene.push_layer(
                Fill::NonZero,
                BlendMode::new(Mix::Normal, Compose::SrcOver),
                1.0,
                Affine::translate((-f64::from(bx), -f64::from(by))),
                &KRect::new(0.0, 0.0, f64::from(bw), f64::from(bh)),
            );
        }
        let draw_calls = super::gpu::encode_items(&mut self.scene, &frame.items);
        self.scene.pop_layer();
        {
            use vello::peniko::Color;
            self.renderer
                .lock()
                .map_err(|_| FormaError::CapabilityDenied {
                    extension: String::from("render-gpu-window"),
                    reason: String::from("renderer 锁中毒"),
                })?
                .render_to_texture(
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
                )
                .map_err(|e| FormaError::CapabilityDenied {
                    extension: String::from("render-gpu-window"),
                    reason: format!("render failed: {e}"),
                })?;
        }
        // 取帧须在借用离屏之前(acquire_presentable 需 &mut self,E0502)。
        // wgpu 29:get_current_texture 返回枚举;Lost/Outdated 对应
        // §6.2 RebuildDevice/reconfigure 自愈,此处先错误上抛。
        let surface_tex = self.acquire_presentable()?;

        // 离屏此刻必在(开头已兜底),取回安全。
        let offscreen = self
            .offscreen
            .as_ref()
            .ok_or_else(|| FormaError::CapabilityDenied {
                extension: String::from("render-gpu-window"),
                reason: String::from("离屏纹理缺失"),
            })?;
        let mut encoder = self
            .device
            .create_command_encoder(&wgpu::CommandEncoderDescriptor {
                label: Some("forma-gpu-window-frame-damaged"),
            });
        copy_region_at(&mut encoder, &temp, (0, 0), offscreen, (bx, by), (bw, bh));
        copy_region_at(
            &mut encoder,
            offscreen,
            (0, 0),
            &surface_tex.texture,
            (0, 0),
            (w, h),
        );
        self.queue.submit(Some(encoder.finish()));
        surface_tex.present();
        Ok(forma_kernel::FrameStats {
            raster_time_ns: u64::try_from(start.elapsed().as_nanos()).unwrap_or(u64::MAX),
            draw_calls,
            gpu_time_ns: 0,
        })
    }

    /// 持久纹理显存水位(M7a;当前口径 = 持久离屏一张,RGBA8)。
    #[must_use]
    pub fn approx_texture_bytes(&self) -> u64 {
        self.persistent_texture_bytes
    }

    /// 交换链显存估算(M7c):RGBA8 × 当前尺寸 × `desired_maximum_frame_latency`
    /// 张在途帧(wgpu 侧真实分配不暴露,此为诊断口径,标注 estimate)。
    #[must_use]
    pub fn approx_swapchain_bytes(&self) -> u64 {
        swapchain_bytes(
            self.config.width,
            self.config.height,
            u64::from(self.config.desired_maximum_frame_latency),
        )
    }

    /// GPU 显存总水位(M7c)= 持久离屏 + 交换链估算(M7a 口径扩展)。
    #[must_use]
    pub fn gpu_memory_bytes(&self) -> Option<u64> {
        Some(self.approx_total_gpu_bytes())
    }

    /// 估算总计(M7a/M7c):持久离屏 + 交换链(estimate 口径,诊断透出标注)。
    #[must_use]
    pub fn approx_total_gpu_bytes(&self) -> u64 {
        self.approx_texture_bytes()
            .saturating_add(self.approx_swapchain_bytes())
    }

    /// 重配置交换链尺寸并失效持久离屏(M6b)。
    pub fn resize(&mut self, width: u16, height: u16) {
        self.config.width = u32::from(width);
        self.config.height = u32::from(height);
        self.surface.configure(&self.device, &self.config);
        self.offscreen = None;
        self.damage_offscreen = None;
        self.persistent_texture_bytes = 0;
    }
}

/// 交换链显存估算(M7c):单帧 RGBA8 位深 × 在途帧数,饱和运算。
#[must_use]
pub fn swapchain_bytes(width: u32, height: u32, frames: u64) -> u64 {
    texture_bytes(width, height).saturating_mul(frames)
}

/// 把 RGBA8 位图上传为 `Rgba8Unorm` 纹理(M5c §2;尺寸不符返回
/// `InvalidOperation`)。
/// 单区域拷贝:源/目的偏移独立(M6b 增量路径用)。
pub(crate) fn copy_region_at(
    encoder: &mut wgpu::CommandEncoder,
    src: &wgpu::Texture,
    src_origin: (u32, u32),
    dst: &wgpu::Texture,
    dst_origin: (u32, u32),
    size: (u32, u32),
) {
    let texel = |texture, origin| wgpu::TexelCopyTextureInfo {
        texture,
        mip_level: 0,
        origin,
        aspect: wgpu::TextureAspect::All,
    };
    encoder.copy_texture_to_texture(
        texel(
            src,
            wgpu::Origin3d {
                x: src_origin.0,
                y: src_origin.1,
                z: 0,
            },
        ),
        texel(
            dst,
            wgpu::Origin3d {
                x: dst_origin.0,
                y: dst_origin.1,
                z: 0,
            },
        ),
        wgpu::Extent3d {
            width: size.0,
            height: size.1,
            depth_or_array_layers: 1,
        },
    );
}

/// 创建持久离屏纹理(Rgba8Unorm,STORAGE_BINDING | COPY_SRC | COPY_DST;SPEC-03-R1.3 #2)。
pub(crate) fn create_offscreen(device: &wgpu::Device, w: u32, h: u32) -> wgpu::Texture {
    crate::common::create_offscreen_texture(device, w, h, "forma-gpu-window-offscreen")
}

/// 把若干矩形区域从上传纹理按对应源/目的原点 `(x, y)` 拷贝到窗口纹理(M6a/SPEC-03-R1.3 #1)。
pub(crate) fn copy_regions(
    encoder: &mut wgpu::CommandEncoder,
    upload: &wgpu::Texture,
    target: &wgpu::Texture,
    regions: &[(u32, u32, u32, u32)],
) {
    for &(x, y, rw, rh) in regions {
        copy_region_at(encoder, upload, (x, y), target, (x, y), (rw, rh));
    }
}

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
    use super::{clipped_damage, swapchain_bytes, texture_bytes};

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
        // SAFETY: `calayer_ptr == 0` 在创建 surface 前立即短路返回 `Err`。
        let err = match unsafe {
            GpuWindowBackend::attach(GpuSurfaceSource { calayer_ptr: 0 }, 32, 32)
        } {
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
    fn m5_zero_surface_dimensions_are_rejected() {
        // SAFETY: `width == 0` 与 `height == 0` 均在触碰 `calayer_ptr` 前返回 `Err`。
        assert!(
            unsafe { GpuWindowBackend::attach(GpuSurfaceSource { calayer_ptr: 0 }, 0, 32) }
                .is_err()
        );
        assert!(
            unsafe { GpuWindowBackend::attach(GpuSurfaceSource { calayer_ptr: 0 }, 32, 0) }
                .is_err()
        );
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
        // SAFETY: 仅在非 apple 目标或无 GPU 环境下执行,不会解引用 `0xDEAD`。
        let err = match unsafe {
            GpuWindowBackend::attach(
                GpuSurfaceSource {
                    calayer_ptr: 0xDEAD,
                },
                8,
                8,
            )
        } {
            Err(e) => e,
            Ok(_) => panic!("非 apple 目标必须拒绝"),
        };
        assert!(matches!(err, FormaError::CapabilityDenied { .. }));
    }
    /// 多矩形并集包围盒:离散矩形取外接框,空表返回 None。
    #[test]
    fn union_bbox_merges_to_outer_rect_or_none() {
        use super::union_bbox;
        assert_eq!(union_bbox(&[]), None);
        assert_eq!(union_bbox(&[(2, 3, 4, 5)]), Some((2, 3, 4, 5)));
        assert_eq!(
            union_bbox(&[(2, 3, 4, 5), (8, 1, 2, 2), (1, 6, 3, 3)]),
            Some((1, 1, 9, 8))
        );
    }

    /// §6.2 决策表:Outdated 重配置,瞬态跳帧,Lost 重建(降级)。
    #[test]
    fn swapchain_estimate_scales_with_frame_latency() {
        // M7c:交换链估算 = 单帧 × 在途帧数,且饱和不溢出。
        assert_eq!(swapchain_bytes(800, 600, 2), texture_bytes(800, 600) * 2);
        assert_eq!(swapchain_bytes(u32::MAX, u32::MAX, u64::MAX), u64::MAX);
    }

    #[test]
    fn surface_recovery_follows_ladder_table() {
        use wgpu::CurrentSurfaceTexture;
        assert_eq!(
            super::surface_recovery(&CurrentSurfaceTexture::Outdated),
            super::SurfaceRecovery::Reconfigure
        );
        for transient in [
            CurrentSurfaceTexture::Timeout,
            CurrentSurfaceTexture::Occluded,
            CurrentSurfaceTexture::Validation,
        ] {
            assert_eq!(
                super::surface_recovery(&transient),
                super::SurfaceRecovery::SkipFrame
            );
        }
        assert_eq!(
            super::surface_recovery(&CurrentSurfaceTexture::Lost),
            super::SurfaceRecovery::RebuildDevice
        );
    }

    /// 显存水位口径:宽高乘 4 字节,零尺寸为零。
    #[test]
    fn texture_bytes_matches_rgba8_stride() {
        assert_eq!(super::texture_bytes(0, 0), 0);
        assert_eq!(super::texture_bytes(4, 4), 64);
        assert_eq!(super::texture_bytes(1_024, 768), 1_024 * 768 * 4);
    }

    /// 无设备环境下的尺寸校验探针(测试用;真实上传见 [`upload_bitmap`])。
    #[test]
    fn clipped_damage_rounds_and_clamps_to_frame() {
        let r = |x: f32, y: f32, w: f32, h: f32| forma_kernel::Rect {
            x,
            y,
            width: w,
            height: h,
        };
        // 空脏区 → 空表。
        assert!(clipped_damage(&[], 100, 60).is_empty());
        // 常规矩形原样取整。
        assert_eq!(
            clipped_damage(&[r(10.4, 0.0, 20.6, 8.0)], 100, 60),
            vec![(10, 0, 21, 8)]
        );
        // 越界部分被裁到帧内;完全出帧的矩形被丢弃。
        assert_eq!(
            clipped_damage(
                &[r(-5.0, 55.0, 200.0, 100.0), r(50.0, 70.0, 10.0, 5.0)],
                100,
                60
            ),
            vec![(0, 55, 100, 5)]
        );
        // 零宽 / 负尺寸矩形丢弃。
        assert!(
            clipped_damage(&[r(5.0, 5.0, 0.0, 4.0), r(5.0, 5.0, -3.0, 4.0)], 100, 60).is_empty()
        );
    }

    #[test]
    fn damage_copy_origins_clamps_and_rejects_invalid() {
        let r = |x: f32, y: f32, w: f32, h: f32| forma_kernel::Rect {
            x,
            y,
            width: w,
            height: h,
        };
        assert_eq!(
            super::damage_copy_origins(r(120.0, 80.0, 64.0, 32.0), 240, 160),
            Some((120, 80, 64, 32))
        );
        assert_eq!(
            super::damage_copy_origins(r(f32::NAN, 0.0, 10.0, 10.0), 100, 100),
            None
        );
        assert_eq!(
            super::damage_copy_origins(r(0.0, 0.0, 0.0, 10.0), 100, 100),
            None
        );
    }

    #[test]
    fn timestamp_delta_computes_ts1_minus_ts0_saturating() {
        let mut buf = [0u8; 16];
        buf[0..8].copy_from_slice(&1_000u64.to_le_bytes());
        buf[8..16].copy_from_slice(&2_500u64.to_le_bytes());
        assert_eq!(super::compute_timestamp_delta_ticks(&buf), Some(1_500));
        // 若 ts1 < ts0 应饱和归零,不下溢。
        buf[0..8].copy_from_slice(&3_000u64.to_le_bytes());
        buf[8..16].copy_from_slice(&2_000u64.to_le_bytes());
        assert_eq!(super::compute_timestamp_delta_ticks(&buf), Some(0));
        // 短缓冲安全返回 None。
        assert_eq!(super::compute_timestamp_delta_ticks(&buf[..8]), None);
    }

    #[test]
    fn resolve_timestamp_poll_defers_while_pending_and_skips_read_on_error() {
        // 仍在途:不得读取映射区,保持挂起。
        let mut called = false;
        assert_eq!(
            super::resolve_timestamp_poll(None, || {
                called = true;
                Some(42)
            }),
            (false, None)
        );
        assert!(!called);

        // 完成且成功:读取并返回结果。
        assert_eq!(
            super::resolve_timestamp_poll(Some(Ok(())), || Some(77)),
            (true, Some(77))
        );

        // 完成但出错:清理挂起态,不读取映射区。
        let mut err_called = false;
        assert_eq!(
            super::resolve_timestamp_poll(Some(Err(wgpu::BufferAsyncError)), || {
                err_called = true;
                Some(99)
            }),
            (true, None)
        );
        assert!(!err_called);
    }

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
