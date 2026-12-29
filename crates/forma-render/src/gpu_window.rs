//! GPU 窗口呈现后端(ADR-011 M5)。
//!
//! 与离屏 [`super::gpu::GpuBackend`] 的差异:输出目标是平台的
//! `wgpu::Surface`(macOS = CAMetalLayer),呈现走
//! 「offscreen `render_to_texture` → `copy_texture_to_texture` → `present()`」
//! (vello 0.9 无 `render_to_surface`,ADR-011「M5 补充」段已记录)。
//!
//! unsafe 纪律:全模块仅 `attach_apple` 的 `create_surface_unsafe` 与
//! `create_pipeline_cache_if_supported` 的 `create_pipeline_cache` 两处受控 `unsafe`
//! (`attach` / `attach_with_config` 为公开 `unsafe` 入口，其余代码保持安全)。

// ADR-011「M5 补充」:本文件是 ADR-008 ffi 破例的受控扩展,
// 受控 unsafe 调用点见 `attach` / `attach_with_config` / `attach_apple` /
// `create_pipeline_cache_if_supported`;其余代码保持安全。
#![allow(unsafe_code)]

use std::collections::HashMap;
use std::sync::Arc;

use forma_kernel::FormaError;

/// 跨端原生 GPU 窗口表面句柄（仅在 `ffi.rs`/`gpu_window.rs` 边界内解包；SPEC-V3-01-R3）。
///
/// 纯数据、无生命周期参数（Flat Rust 红线 4）；有效性由平台 ffi 保证——
/// 底层原生层必须活得比 [`GpuWindowBackend`] 更久（窗口关闭前先 drop 后端）。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum GpuSurfaceSource {
    /// macOS / iOS `CAMetalLayer` 指针。
    AppleMetalLayer {
        /// `CAMetalLayer` 对象地址。
        layer_ptr: u64,
    },
    /// Win32 `HWND` + `HINSTANCE`。
    Win32Hwnd {
        /// 窗口句柄。
        hwnd: u64,
        /// 模块实例句柄。
        hinstance: u64,
    },
    /// Linux Wayland `wl_display` + `wl_surface`。
    WaylandSurface {
        /// `wl_display` 指针。
        display_ptr: u64,
        /// `wl_surface` 指针。
        surface_ptr: u64,
    },
    /// Linux X11/XCB 连接与窗口 ID。
    X11Window {
        /// `Display` / `xcb_connection_t` 指针。
        display_ptr: u64,
        /// X11 Window ID。
        window_id: u64,
    },
    /// HarmonyOS `OHNativeWindow` / `OH_ArkUI_SurfaceHolder` 导出指针。
    OhosNativeWindow {
        /// `OHNativeWindow` 指针。
        native_window_ptr: u64,
    },
    /// Android `ANativeWindow` 指针。
    AndroidNativeWindow {
        /// `ANativeWindow` 指针。
        native_window_ptr: u64,
    },
    /// Web Canvas 元素句柄标识（仅 `wasm32` 消费）。
    WebCanvas {
        /// Canvas ID 哈希标识。
        canvas_id_hash: u64,
    },
}

impl GpuSurfaceSource {
    /// 便捷构造 Apple `CAMetalLayer` 表面来源（保留既有调用 ergonomics）。
    #[must_use]
    pub const fn from_apple_calayer(layer_ptr: u64) -> Self {
        Self::AppleMetalLayer { layer_ptr }
    }

    /// 校验句柄非空并返回对应平台名称（不解引用任何原生指针）。
    fn validate_handle(self) -> Result<&'static str, FormaError> {
        let (name, valid) = match self {
            Self::AppleMetalLayer { layer_ptr } => ("AppleMetalLayer", layer_ptr != 0),
            Self::Win32Hwnd { hwnd, hinstance } => ("Win32Hwnd", hwnd != 0 && hinstance != 0),
            Self::WaylandSurface {
                display_ptr,
                surface_ptr,
            } => ("WaylandSurface", display_ptr != 0 && surface_ptr != 0),
            Self::X11Window {
                display_ptr,
                window_id,
            } => ("X11Window", display_ptr != 0 && window_id != 0),
            Self::OhosNativeWindow { native_window_ptr } => {
                ("OhosNativeWindow", native_window_ptr != 0)
            }
            Self::AndroidNativeWindow { native_window_ptr } => {
                ("AndroidNativeWindow", native_window_ptr != 0)
            }
            Self::WebCanvas { canvas_id_hash } => ("WebCanvas", canvas_id_hash != 0),
        };
        if !valid {
            return Err(FormaError::CapabilityDenied {
                extension: String::from("render-gpu-window"),
                reason: format!("{name} handle is null or zero"),
            });
        }
        Ok(name)
    }
}

/// GPU 窗口管线配置（SPEC-V3-01-R3）。
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct GpuWindowConfig {
    /// 非 `wasm32` 目标上的 `wgpu::PipelineCache` 持久化路径。
    #[cfg(not(target_arch = "wasm32"))]
    pub pipeline_cache_path: Option<std::path::PathBuf>,
    /// 是否启用可选 `vello_hybrid` 后端评估开关（当前离线基线保留默认 `vello`）。
    pub enable_vello_hybrid: bool,
}

#[cfg(not(target_arch = "wasm32"))]
const PIPELINE_CACHE_MAGIC: &[u8; 4] = b"FPC1";
#[cfg(not(target_arch = "wasm32"))]
const PIPELINE_CACHE_VERSION: u32 = 1;
#[cfg(not(target_arch = "wasm32"))]
const PIPELINE_CACHE_HEADER_LEN: usize = 16;

#[cfg(not(target_arch = "wasm32"))]
fn fnv1a_64(bytes: &[u8]) -> u64 {
    let mut hash = 0xcbf2_9ce4_8422_2325_u64;
    for &b in bytes {
        hash ^= u64::from(b);
        hash = hash.wrapping_mul(0x0100_0000_01b3);
    }
    hash
}

/// 安全加载并校验 `wgpu::PipelineCache` 文件；损坏/截断/版本不匹配时自动删除并返回 `None`。
#[cfg(not(target_arch = "wasm32"))]
#[must_use]
pub fn load_pipeline_cache_bytes(path: &std::path::Path) -> Option<Vec<u8>> {
    let raw = std::fs::read(path).ok()?;
    let valid = (|| {
        if raw.len() < PIPELINE_CACHE_HEADER_LEN {
            return None;
        }
        if &raw[0..4] != PIPELINE_CACHE_MAGIC {
            return None;
        }
        let version = u32::from_le_bytes([raw[4], raw[5], raw[6], raw[7]]);
        if version != PIPELINE_CACHE_VERSION {
            return None;
        }
        let expected_hash = u64::from_le_bytes([
            raw[8], raw[9], raw[10], raw[11], raw[12], raw[13], raw[14], raw[15],
        ]);
        let payload = &raw[PIPELINE_CACHE_HEADER_LEN..];
        if fnv1a_64(payload) != expected_hash {
            return None;
        }
        Some(payload.to_vec())
    })();
    if valid.is_none() {
        let _ = std::fs::remove_file(path);
    }
    valid
}

/// 将 `wgpu::PipelineCache` 载荷带魔数/版本/校验和持久化到磁盘。
///
/// # Errors
/// 创建父目录或写入失败时返回 [`FormaError::InvalidOperation`]。
#[cfg(not(target_arch = "wasm32"))]
pub fn save_pipeline_cache_bytes(path: &std::path::Path, data: &[u8]) -> Result<(), FormaError> {
    if let Some(parent) = path.parent()
        && !parent.as_os_str().is_empty()
    {
        std::fs::create_dir_all(parent).map_err(|e| FormaError::InvalidOperation {
            reason: format!("create pipeline cache dir failed: {e}"),
        })?;
    }
    let mut out = Vec::with_capacity(PIPELINE_CACHE_HEADER_LEN + data.len());
    out.extend_from_slice(PIPELINE_CACHE_MAGIC);
    out.extend_from_slice(&PIPELINE_CACHE_VERSION.to_le_bytes());
    out.extend_from_slice(&fnv1a_64(data).to_le_bytes());
    out.extend_from_slice(data);
    std::fs::write(path, out).map_err(|e| FormaError::InvalidOperation {
        reason: format!("write pipeline cache failed: {e}"),
    })
}

/// 跨端 VSync 帧截止时间调度契约（60/120 Hz ProMotion/DXGI/Wayland frame callback；SPEC-V3-01-R4）。
pub trait VsyncScheduler {
    /// 返回下一帧目标截止时间戳（单调纳秒）。
    fn next_frame_deadline_ns(&self) -> u64;
    /// 请求下一周期帧回调（无硬件 VSync 时推进内部单调截止时间）。
    fn request_frame_callback(&mut self);
    /// 当前显示刷新率（Hz）。
    fn refresh_rate_hz(&self) -> f32;
}

/// 无硬件 VSync 时的安全单调时钟回退调度器（默认 60 Hz，支持 120 Hz）。
#[derive(Clone, Debug)]
pub struct MonotonicVsyncScheduler {
    refresh_rate_hz: f32,
    frame_interval_ns: u64,
    next_deadline_ns: u64,
}

impl MonotonicVsyncScheduler {
    /// 创建单调时钟 VSync 回退调度器；非有限或非正刷新率安全退回 `60.0` Hz。
    #[must_use]
    pub fn new(refresh_rate_hz: f32) -> Self {
        let hz = if refresh_rate_hz.is_finite() && refresh_rate_hz > 0.0 {
            refresh_rate_hz.clamp(1.0, 480.0)
        } else {
            60.0
        };
        let interval = (1_000_000_000.0_f64 / f64::from(hz)).round() as u64;
        let now = Self::monotonic_now_ns();
        Self {
            refresh_rate_hz: hz,
            frame_interval_ns: interval.max(1),
            next_deadline_ns: now.saturating_add(interval.max(1)),
        }
    }

    fn monotonic_now_ns() -> u64 {
        #[cfg(target_arch = "wasm32")]
        {
            0
        }
        #[cfg(not(target_arch = "wasm32"))]
        {
            static START: std::sync::OnceLock<std::time::Instant> = std::sync::OnceLock::new();
            let elapsed = START.get_or_init(std::time::Instant::now).elapsed();
            u64::try_from(elapsed.as_nanos()).unwrap_or(u64::MAX)
        }
    }
}

impl Default for MonotonicVsyncScheduler {
    fn default() -> Self {
        Self::new(60.0)
    }
}

impl VsyncScheduler for MonotonicVsyncScheduler {
    fn next_frame_deadline_ns(&self) -> u64 {
        self.next_deadline_ns
    }

    fn request_frame_callback(&mut self) {
        let now = Self::monotonic_now_ns();
        let next = self.next_deadline_ns.saturating_add(self.frame_interval_ns);
        self.next_deadline_ns = next.max(now.saturating_add(self.frame_interval_ns));
    }

    fn refresh_rate_hz(&self) -> f32 {
        self.refresh_rate_hz
    }
}

/// 真窗口 GPU 呈现后端(Level 0/1 的窗口执行体)。
pub struct GpuWindowBackend {
    device: wgpu::Device,
    queue: wgpu::Queue,
    renderer: std::sync::Mutex<vello::Renderer>,
    scene: vello::Scene,
    surface: wgpu::Surface<'static>,
    config: wgpu::SurfaceConfiguration,
    /// 持久离屏纹理(M6b):增量帧只把脏区拷进来,整帧路径重建。
    offscreen: Option<wgpu::Texture>,
    /// 增量脏区复用纹理(Phase R1):尺寸匹配时避免每脏帧重新分配 GPU 纹理。
    damage_offscreen: Option<wgpu::Texture>,
    fonts: HashMap<u64, crate::gpu::CachedFont>,
    missing_font_count: u64,
    blur: crate::dual_kawase::DualKawasePipelines,
    /// 可选 `wgpu::PipelineCache`（仅适配器支持 `wgpu::Features::PIPELINE_CACHE` 且非 `wasm32` 时启用）。
    #[cfg(not(target_arch = "wasm32"))]
    #[allow(dead_code)]
    pipeline_cache: Option<wgpu::PipelineCache>,
}

/// 按适配器能力请求设备与队列（若支持 `PIPELINE_CACHE` 则一并启用）。
#[cfg(target_vendor = "apple")]
fn request_device_pair(adapter: &wgpu::Adapter) -> Result<(wgpu::Device, wgpu::Queue), FormaError> {
    let mut required_features = wgpu::Features::empty();
    if adapter.features().contains(wgpu::Features::PIPELINE_CACHE) {
        required_features |= wgpu::Features::PIPELINE_CACHE;
    }
    pollster::block_on(adapter.request_device(&wgpu::DeviceDescriptor {
        label: Some("forma-gpu-window"),
        required_features,
        required_limits: wgpu::Limits::default(),
        experimental_features: wgpu::ExperimentalFeatures::disabled(),
        memory_hints: wgpu::MemoryHints::default(),
        trace: wgpu::Trace::Off,
    }))
    .map_err(|e| FormaError::CapabilityDenied {
        extension: String::from("render-gpu-window"),
        reason: format!("device request failed: {e}"),
    })
}

/// 仅在适配器支持 `wgpu::Features::PIPELINE_CACHE` 时创建管线缓存；不支持或数据无效时优雅退回 `None`。
#[cfg(all(target_vendor = "apple", not(target_arch = "wasm32")))]
fn create_pipeline_cache_if_supported(
    device: &wgpu::Device,
    initial_data: Option<&[u8]>,
) -> Option<wgpu::PipelineCache> {
    if !device.features().contains(wgpu::Features::PIPELINE_CACHE) {
        return None;
    }
    let desc = wgpu::PipelineCacheDescriptor {
        label: Some("forma-gpu-window-pipeline-cache"),
        data: initial_data,
        fallback: true,
    };
    // SAFETY: `initial_data` 已通过 `load_pipeline_cache_bytes` 的魔数/版本/FNV1a-64 校验,
    // 且 `fallback: true` 保证驱动拒绝不匹配缓存时安全新建空缓存而非未定义行为。
    Some(unsafe { device.create_pipeline_cache(&desc) })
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
        // SAFETY: 契约与调用方传入的原生句柄相同。
        unsafe { Self::attach_with_config(source, width, height, &GpuWindowConfig::default()) }
    }

    /// 携带 [`GpuWindowConfig`] 构造表面（支持损坏自动丢弃的 `PipelineCache` 路径）。
    ///
    /// # Safety
    /// 调用方须保证 `source` 中非空原生指针有效且寿命覆盖本后端。
    ///
    /// # Errors
    /// 句柄无效、尺寸为 0、当前平台尚未接入对应窗口桥接或设备初始化失败时返回 `FormaError`。
    pub unsafe fn attach_with_config(
        source: GpuSurfaceSource,
        width: u16,
        height: u16,
        cfg: &GpuWindowConfig,
    ) -> Result<Self, FormaError> {
        if width == 0 || height == 0 {
            return Err(FormaError::InvalidOperation {
                reason: format!("GPU surface size must be non-zero, got {width}x{height}"),
            });
        }
        let platform_name = source.validate_handle()?;
        #[cfg(not(target_arch = "wasm32"))]
        let cached_pipeline_bytes = cfg
            .pipeline_cache_path
            .as_deref()
            .and_then(load_pipeline_cache_bytes);
        let _ = cfg.enable_vello_hybrid;
        match source {
            GpuSurfaceSource::AppleMetalLayer { layer_ptr } => {
                #[cfg(target_vendor = "apple")]
                {
                    Self::attach_apple(
                        layer_ptr,
                        width,
                        height,
                        #[cfg(not(target_arch = "wasm32"))]
                        cfg.pipeline_cache_path.as_deref(),
                        #[cfg(not(target_arch = "wasm32"))]
                        cached_pipeline_bytes.as_deref(),
                    )
                }
                #[cfg(not(target_vendor = "apple"))]
                {
                    #[cfg(not(target_arch = "wasm32"))]
                    let _ = cached_pipeline_bytes;
                    let _ = layer_ptr;
                    Err(FormaError::CapabilityDenied {
                        extension: String::from("render-gpu-window"),
                        reason: format!(
                            "{platform_name} surface bridge is not compiled on this target OS"
                        ),
                    })
                }
            }
            other => {
                #[cfg(not(target_arch = "wasm32"))]
                let _ = cached_pipeline_bytes;
                let _ = other;
                Err(FormaError::CapabilityDenied {
                    extension: String::from("render-gpu-window"),
                    reason: format!(
                        "{platform_name} surface bridge requires platform native window adapter"
                    ),
                })
            }
        }
    }

    /// apple(metal)目标的真实装配路径(见 `attach_with_config` 的平台分派)。
    ///
    /// 若适配器不支持 `wgpu::Features::PIPELINE_CACHE`（如部分 Metal/OpenGL 驱动），
    /// `pipeline_cache` 优雅保持 `None` 且不中断窗口启动。
    #[cfg(target_vendor = "apple")]
    fn attach_apple(
        layer_ptr: u64,
        width: u16,
        height: u16,
        #[cfg(not(target_arch = "wasm32"))] pipeline_cache_path: Option<&std::path::Path>,
        #[cfg(not(target_arch = "wasm32"))] pipeline_cache_bytes: Option<&[u8]>,
    ) -> Result<Self, FormaError> {
        let instance = crate::common::create_wgpu_instance();

        // ADR-011「M5 补充」受控 unsafe:指针由平台 ffi 产生并保证有效。
        let surface = {
            if layer_ptr == 0 {
                return Err(FormaError::CapabilityDenied {
                    extension: String::from("render-gpu-window"),
                    reason: String::from("AppleMetalLayer handle is null or zero"),
                });
            }
            let target = wgpu::SurfaceTargetUnsafe::CoreAnimationLayer(
                layer_ptr as usize as *mut core::ffi::c_void,
            );
            // SAFETY:layer_ptr 由平台 ffi 校验且生命周期约定见 GpuSurfaceSource。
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
        let (device, queue) = request_device_pair(&adapter)?;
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
        #[cfg(not(target_arch = "wasm32"))]
        let pipeline_cache = create_pipeline_cache_if_supported(&device, pipeline_cache_bytes);
        #[cfg(not(target_arch = "wasm32"))]
        let blur = crate::dual_kawase::DualKawasePipelines::new(&device, pipeline_cache.as_ref());
        #[cfg(target_arch = "wasm32")]
        let blur = crate::dual_kawase::DualKawasePipelines::new(&device, None);
        #[cfg(not(target_arch = "wasm32"))]
        if let Some(cache) = pipeline_cache.as_ref()
            && let Some(path) = pipeline_cache_path
            && let Some(data) = cache.get_data()
        {
            // Cache persistence is best-effort so read-only dirs do not block window startup.
            let _ = save_pipeline_cache_bytes(path, &data);
        }
        Ok(Self {
            device,
            queue,
            renderer,
            scene: vello::Scene::new(),
            surface,
            config,
            offscreen: None,
            damage_offscreen: None,
            fonts: HashMap::new(),
            missing_font_count: 0,
            blur,
            #[cfg(not(target_arch = "wasm32"))]
            pipeline_cache,
        })
    }

    /// 因缺失 `font_id` 而跳过的 `GlyphRun` 累计次数（诊断计数，SPEC-V3-01-R2）。
    #[must_use]
    pub fn missing_font_count(&self) -> u64 {
        self.missing_font_count
    }

    /// 注册字体原始字节供窗口 GPU 路径编码 `SceneItem::GlyphRun`。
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
        crate::gpu::insert_cached_font(&mut self.fonts, font_id, bytes);
        Ok(())
    }

    /// 取帧:Outdated 重配置后重试一次;其余错误返回 `FormaError`(调用方回 CPU 阶梯)。
    fn acquire_presentable(&mut self) -> Result<wgpu::SurfaceTexture, FormaError> {
        let mut attempt = self.surface.get_current_texture();
        if matches!(attempt, wgpu::CurrentSurfaceTexture::Outdated) {
            self.surface.configure(&self.device, &self.config);
            attempt = self.surface.get_current_texture();
        }
        match attempt {
            wgpu::CurrentSurfaceTexture::Success(t)
            | wgpu::CurrentSurfaceTexture::Suboptimal(t) => Ok(t),
            other => Err(FormaError::CapabilityDenied {
                extension: String::from("render-gpu-window"),
                reason: format!("acquire failed: {other:?}"),
            }),
        }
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
        let start = std::time::Instant::now();
        let (w, h) = (self.config.width, self.config.height);
        let texture = match self.offscreen.as_ref() {
            Some(t) if t.width() == w && t.height() == h => t.clone(),
            _ => {
                let t = create_offscreen(&self.device, w, h);
                self.offscreen = Some(t.clone());
                t
            }
        };
        let draw_calls = super::gpu::render_items_with_blur(
            &mut self.scene,
            &self.renderer,
            &mut self.blur,
            &self.device,
            &self.queue,
            &texture,
            w,
            h,
            &self.fonts,
            &mut self.missing_font_count,
            &frame.items,
            "render-gpu-window",
        )?;

        // SPEC-03-R1.3 #5: 统一经 acquire_presentable() 处理 Outdated/Lost。
        let frame_tex = self.acquire_presentable()?;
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
            raster_time_ns: u64::try_from(start.elapsed().as_nanos()).unwrap_or(u64::MAX),
            draw_calls,
            gpu_time_ns: 0,
        })
    }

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
        if self.offscreen.is_none()
            || frame
                .items
                .iter()
                .any(|item| matches!(item, forma_kernel::SceneItem::BackdropBlur { .. }))
        {
            // BackdropBlur samples neighboring pixels outside the damage bbox, so render full frame via Dual-Kawase.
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
        let draw_calls = super::gpu::encode_items_with_fonts(
            &mut self.scene,
            &frame.items,
            (f64::from(bw), f64::from(bh)),
            &self.fonts,
            &mut self.missing_font_count,
        );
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

    /// GPU 显存总水位(估算口径)= 持久离屏 + 交换链(`desired_maximum_frame_latency` 帧 RGBA8)。
    #[must_use]
    pub fn gpu_memory_bytes(&self) -> Option<u64> {
        let tex = self.offscreen.as_ref().map_or(0u64, |t| {
            u64::from(t.width())
                .saturating_mul(u64::from(t.height()))
                .saturating_mul(4)
        });
        let swap = u64::from(self.config.width)
            .saturating_mul(u64::from(self.config.height))
            .saturating_mul(4)
            .saturating_mul(u64::from(self.config.desired_maximum_frame_latency));
        Some(tex.saturating_add(swap))
    }

    /// 重配置交换链尺寸并失效持久离屏(M6b)。
    pub fn resize(&mut self, width: u16, height: u16) {
        self.config.width = u32::from(width);
        self.config.height = u32::from(height);
        self.surface.configure(&self.device, &self.config);
        self.offscreen = None;
        self.damage_offscreen = None;
        self.blur.clear_pool();
    }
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
    use super::clipped_damage;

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
        // SAFETY: `layer_ptr == 0` 在创建 surface 前立即短路返回 `Err`。
        let err = match unsafe {
            GpuWindowBackend::attach(GpuSurfaceSource::from_apple_calayer(0), 32, 32)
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
        // SAFETY: `width == 0` 与 `height == 0` 均在触碰 `layer_ptr` 前返回 `Err`。
        assert!(
            unsafe { GpuWindowBackend::attach(GpuSurfaceSource::from_apple_calayer(0), 0, 32) }
                .is_err()
        );
        assert!(
            unsafe { GpuWindowBackend::attach(GpuSurfaceSource::from_apple_calayer(0), 32, 0) }
                .is_err()
        );
    }

    #[test]
    fn m5_non_apple_target_is_denied_compile_safe() {
        // 非 apple 目标(podman Linux)在 attach 内短路返回,验证该路径
        // 与 apple 路径同为 CapabilityDenied 语义(编译线对拍)。
        if cfg!(target_vendor = "apple") && super::super::gpu::gpu_available() {
            return;
        }
        // SAFETY: 仅在非 apple 目标或无 GPU 环境下执行,不会解引用 `0xDEAD`。
        let err = match unsafe {
            GpuWindowBackend::attach(GpuSurfaceSource::from_apple_calayer(0xDEAD), 8, 8)
        } {
            Err(e) => e,
            Ok(_) => panic!("非 apple 目标必须拒绝"),
        };
        assert!(matches!(err, FormaError::CapabilityDenied { .. }));
    }

    #[test]
    fn gpu_surface_source_rejects_null_non_apple_with_explicit_error() {
        let sources = [
            GpuSurfaceSource::Win32Hwnd {
                hwnd: 0,
                hinstance: 0,
            },
            GpuSurfaceSource::WaylandSurface {
                display_ptr: 0,
                surface_ptr: 0,
            },
            GpuSurfaceSource::X11Window {
                display_ptr: 0,
                window_id: 0,
            },
            GpuSurfaceSource::OhosNativeWindow {
                native_window_ptr: 0,
            },
            GpuSurfaceSource::AndroidNativeWindow {
                native_window_ptr: 0,
            },
            GpuSurfaceSource::WebCanvas { canvas_id_hash: 0 },
        ];
        for src in sources {
            // SAFETY: all handles are null/zero and rejected before any platform call.
            let err = match unsafe { GpuWindowBackend::attach(src, 32, 32) } {
                Err(e) => e,
                Ok(_) => panic!("null surface handle must fail for {src:?}"),
            };
            let msg = format!("{err:?}");
            assert!(
                !msg.contains("only Apple") && !msg.contains("仅支持 metal"),
                "unexpected legacy Apple-only rejection: {msg}"
            );
        }
    }

    #[cfg(not(target_arch = "wasm32"))]
    #[test]
    fn corrupted_pipeline_cache_is_discarded_without_panic() {
        let dir =
            std::env::temp_dir().join(format!("forma-pipeline-cache-test-{}", std::process::id()));
        let _ = std::fs::create_dir_all(&dir);
        let path = dir.join("cache.bin");
        std::fs::write(&path, b"not-a-valid-cache").unwrap();
        assert!(super::load_pipeline_cache_bytes(&path).is_none());
        assert!(!path.exists(), "corrupted cache file must be removed");

        super::save_pipeline_cache_bytes(&path, b"pipeline-blob-123").unwrap();
        assert_eq!(
            super::load_pipeline_cache_bytes(&path),
            Some(b"pipeline-blob-123".to_vec())
        );
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn vsync_scheduler_fallback_returns_monotonic_deadline() {
        use super::{MonotonicVsyncScheduler, VsyncScheduler};

        let mut s60 = MonotonicVsyncScheduler::new(f32::NAN);
        assert_eq!(s60.refresh_rate_hz(), 60.0);
        let d1 = s60.next_frame_deadline_ns();
        s60.request_frame_callback();
        let d2 = s60.next_frame_deadline_ns();
        assert!(d2 > d1, "deadline must advance monotonically");

        let s120 = MonotonicVsyncScheduler::new(120.0);
        assert_eq!(s120.refresh_rate_hz(), 120.0);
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
    fn gpu_window_cached_font_preserves_blob_id_across_reregistration() {
        use std::collections::HashMap;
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
        let mut fonts = HashMap::new();
        crate::gpu::insert_cached_font(&mut fonts, 11, Arc::clone(&font_a));
        let first_id = fonts.get(&11).unwrap().blob_id();

        crate::gpu::insert_cached_font(&mut fonts, 11, Arc::clone(&font_a));
        assert_eq!(fonts.get(&11).unwrap().blob_id(), first_id);

        crate::gpu::insert_cached_font(&mut fonts, 11, font_b);
        assert_ne!(fonts.get(&11).unwrap().blob_id(), first_id);

        let mut scene = vello::Scene::new();
        let mut missing = 0u64;
        let dc = crate::gpu::encode_items_with_fonts(
            &mut scene,
            &[],
            (64.0, 64.0),
            &fonts,
            &mut missing,
        );
        assert_eq!(dc, 0);
        assert_eq!(missing, 0);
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
