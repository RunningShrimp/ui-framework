//! GPU 窗口呈现后端(ADR-011 M5)。
//!
//! 与离屏 [`super::gpu::GpuBackend`] 的差异:输出目标是平台的
//! `wgpu::Surface`(macOS = CAMetalLayer,Windows/Wayland/Android = `wgpu::rwh`),呈现走
//! 「offscreen `render_to_texture` → `copy_texture_to_texture`(Rgba8Unorm) 或
//! WGSL 全屏三角 blit(Bgra8Unorm) → `present()`」
//! (vello 0.9 无 `render_to_surface`,ADR-011「M5 补充」段已记录)。
//!
//! unsafe 纪律:全模块仅 `create_surface_checked` 内的 `create_surface_unsafe` 一处受控
//! `unsafe`（由公开 `unsafe` 入口 `attach` 与内部 `rebuild_gpu_resources` 共用，其余代码保持安全）。

// ADR-011「M5 补充」:本文件是 ADR-008 ffi 破例的受控扩展,
// 全模块仅 `create_surface_checked` 的 `create_surface_unsafe` 单点受控 unsafe。
#![allow(unsafe_code)]

use std::sync::Arc;
use std::sync::atomic::{AtomicBool, AtomicU8, Ordering};

use crate::cache::{ByteBudgetLru, DEFAULT_FONT_CACHE_BUDGET_BYTES};

use forma_kernel::FormaError;

/// 设备丢失后允许的连续重建上限（达到后降级 CPU 并停止重试；SPEC-V4-01-R2）。
pub const MAX_RECOVERY_ATTEMPTS: u8 = 2;

/// 真实 GPU 适配器探测结果（SPEC-V4-01-R2）。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct GpuProbeResult {
    /// 是否实际成功枚举到满足特征的硬件或软件适配器。
    pub adapter_available: bool,
    /// 是否为软件光栅适配器（如 WARP / Lavapipe）。
    pub is_software_adapter: bool,
    /// 合成器材质（模糊/半透明）是否受支持。
    pub compositor_materials: bool,
}

/// GPU 设备生命周期与重建状态机（SPEC-V4-01-R2）。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum DeviceRecoveryState {
    /// 设备与交换链处于健康状态。
    Healthy,
    /// 交换链失面（`Outdated`/`Lost` 重配置重试后仍失败）。
    SurfaceLost,
    /// 设备丢失（`reason_code` 对应 `wgpu::DeviceLostReason as u8`：`0=Unknown`, `1=Destroyed`）。
    DeviceLost {
        /// 底层驱动上报的丢失原因码。
        reason_code: u8,
    },
    /// 已成功重建 `Device`/`Queue`/`Renderer`/`Surface`。
    Recovered {
        /// 累计成功重建代数（首次恢复为 `1`）。
        generation: u64,
    },
    /// 连续重建失败达到 [`MAX_RECOVERY_ATTEMPTS`]，已终止 GPU 重试并回落 CPU。
    FailedFallbackCpu,
}

/// 当前平台是否具备原生合成器模糊/半透明材质能力（仅在非软件 GPU 可用时生效）。
const fn os_supports_compositor_materials() -> bool {
    cfg!(any(target_vendor = "apple", windows))
}

/// 纯分类器：由枚举到的 `wgpu::DeviceType` 列表构造 [`GpuProbeResult`]（无 GPU 可单测）。
///
/// 仅当全部适配器均为 `DeviceType::Cpu` 时标记 `is_software_adapter = true`；
/// 若同时存在 `Cpu` 与 `Other`（如虚拟/未知适配器），保守判定为非纯软件适配器。
fn probe_from_adapter_types(types: &[wgpu::DeviceType]) -> GpuProbeResult {
    let adapter_available = !types.is_empty();
    let is_software_adapter =
        adapter_available && types.iter().all(|t| matches!(t, wgpu::DeviceType::Cpu));
    let compositor_materials =
        adapter_available && !is_software_adapter && os_supports_compositor_materials();
    GpuProbeResult {
        adapter_available,
        is_software_adapter,
        compositor_materials,
    }
}

/// 执行真实 `wgpu` 适配器探测（SPEC-V4-01-R2；仅非 `wasm32` `feature = "gpu"` 编译）。
///
/// 优先枚举 `crate::gpu::selected_backends`；若为空则复用 `common::request_adapter_with_fallback`
/// 发现 WARP / Lavapipe 等软件光栅适配器。无缓存；高频热路径应走 `forma-platform::common::cached_gpu_probe`。
#[must_use]
pub fn probe_gpu_capabilities() -> GpuProbeResult {
    let instance = crate::common::create_wgpu_instance();
    let backends = crate::gpu::selected_backends(true, cfg!(target_arch = "wasm32"));
    // Note: `pollster::block_on` is non-wasm only; `gpu_window.rs` requires `feature = "gpu"` (disabled on wasm32).
    let adapters = pollster::block_on(instance.enumerate_adapters(backends));
    if !adapters.is_empty() {
        let types: Vec<wgpu::DeviceType> =
            adapters.iter().map(|a| a.get_info().device_type).collect();
        return probe_from_adapter_types(&types);
    }
    match crate::common::request_adapter_with_fallback(&instance) {
        Ok(adapter) => probe_from_adapter_types(&[adapter.get_info().device_type]),
        Err(_) => probe_from_adapter_types(&[]),
    }
}

/// 请求与 `surface` 兼容的适配器，主请求失败时以 `force_fallback_adapter: true` 重试一次。
/// 两次均失败时保留并返回主请求的 `RequestAdapterError`（与 Task 1 `common::request_adapter_with_fallback` 语义一致）。
fn request_surface_adapter(
    instance: &wgpu::Instance,
    surface: &wgpu::Surface<'_>,
) -> Result<wgpu::Adapter, FormaError> {
    let primary = pollster::block_on(instance.request_adapter(&wgpu::RequestAdapterOptions {
        power_preference: wgpu::PowerPreference::LowPower,
        compatible_surface: Some(surface),
        force_fallback_adapter: false,
    }));
    match primary {
        Ok(adapter) => Ok(adapter),
        Err(primary_err) => {
            pollster::block_on(instance.request_adapter(&wgpu::RequestAdapterOptions {
                power_preference: wgpu::PowerPreference::LowPower,
                compatible_surface: Some(surface),
                force_fallback_adapter: true,
            }))
            .map_err(|_| FormaError::CapabilityDenied {
                extension: String::from("render-gpu-window"),
                reason: format!("adapter request failed: {primary_err}"),
            })
        }
    }
}

/// 单代 `wgpu::Device` 独占的零锁原子信号槽（每代重建新分配，防止旧设备析构回调污染新代）。
struct RecoverySignals {
    device_lost: AtomicBool,
    device_lost_reason: AtomicU8,
    uncaptured_error: AtomicBool,
    /// `0=None`, `1=OutOfMemory`, `2=Validation`, `3=Internal`.
    last_error_kind: AtomicU8,
}

impl RecoverySignals {
    const fn new() -> Self {
        Self {
            device_lost: AtomicBool::new(false),
            device_lost_reason: AtomicU8::new(0),
            uncaptured_error: AtomicBool::new(false),
            last_error_kind: AtomicU8::new(0),
        }
    }

    fn record_device_lost(&self, reason_code: u8) {
        // Release ordering ensures readers observing `device_lost == true` see `reason_code`.
        self.device_lost_reason
            .store(reason_code, Ordering::Release);
        self.device_lost.store(true, Ordering::Release);
    }

    fn record_uncaptured_error(&self, kind: u8) {
        self.last_error_kind.store(kind, Ordering::Release);
        self.uncaptured_error.store(true, Ordering::Release);
    }

    fn is_device_lost(&self) -> bool {
        self.device_lost.load(Ordering::Acquire)
    }

    fn device_lost_reason(&self) -> u8 {
        self.device_lost_reason.load(Ordering::Acquire)
    }

    fn has_uncaptured_error(&self) -> bool {
        self.uncaptured_error.load(Ordering::Acquire)
    }

    fn last_uncaptured_error_kind(&self) -> u8 {
        self.last_error_kind.load(Ordering::Acquire)
    }
}

fn wire_device_callbacks(device: &wgpu::Device, signals: Arc<RecoverySignals>) {
    let err_signals = Arc::clone(&signals);
    device.on_uncaptured_error(Arc::new(move |err: wgpu::Error| {
        let kind = match err {
            wgpu::Error::OutOfMemory { .. } => 1,
            wgpu::Error::Validation { .. } => 2,
            wgpu::Error::Internal { .. } => 3,
        };
        err_signals.record_uncaptured_error(kind);
    }));
    device.set_device_lost_callback(move |reason: wgpu::DeviceLostReason, _msg: String| {
        let code = match reason {
            wgpu::DeviceLostReason::Unknown => 0,
            wgpu::DeviceLostReason::Destroyed => 1,
        };
        signals.record_device_lost(code);
    });
}

struct DeviceRecoveryController {
    signals: Arc<RecoverySignals>,
    state: DeviceRecoveryState,
    generation: u64,
    consecutive_failures: u8,
}

impl DeviceRecoveryController {
    fn new(signals: Arc<RecoverySignals>) -> Self {
        Self {
            signals,
            state: DeviceRecoveryState::Healthy,
            generation: 0,
            consecutive_failures: 0,
        }
    }

    fn current_state(&self) -> DeviceRecoveryState {
        if self.state != DeviceRecoveryState::FailedFallbackCpu && self.signals.is_device_lost() {
            DeviceRecoveryState::DeviceLost {
                reason_code: self.signals.device_lost_reason(),
            }
        } else {
            self.state
        }
    }

    fn mark_surface_lost(&mut self) {
        if self.state != DeviceRecoveryState::FailedFallbackCpu {
            self.state = DeviceRecoveryState::SurfaceLost;
        }
    }

    fn record_failure<T>(
        &mut self,
        err: FormaError,
    ) -> Result<(DeviceRecoveryState, Option<T>), FormaError> {
        self.consecutive_failures = self.consecutive_failures.saturating_add(1);
        if self.consecutive_failures >= MAX_RECOVERY_ATTEMPTS {
            self.state = DeviceRecoveryState::FailedFallbackCpu;
            Ok((DeviceRecoveryState::FailedFallbackCpu, None))
        } else {
            Err(err)
        }
    }

    fn recover_with<T, F>(
        &mut self,
        mut rebuild: F,
    ) -> Result<(DeviceRecoveryState, Option<T>), FormaError>
    where
        F: FnMut() -> Result<(Arc<RecoverySignals>, T), FormaError>,
    {
        if self.state == DeviceRecoveryState::FailedFallbackCpu {
            return Ok((DeviceRecoveryState::FailedFallbackCpu, None));
        }
        self.state = if self.signals.is_device_lost() {
            DeviceRecoveryState::DeviceLost {
                reason_code: self.signals.device_lost_reason(),
            }
        } else {
            DeviceRecoveryState::SurfaceLost
        };
        match rebuild() {
            Ok((next_signals, payload)) => {
                // Re-entrant loss during rebuild counts as a failed attempt so recovery cannot loop.
                if next_signals.is_device_lost() {
                    let reason_code = next_signals.device_lost_reason();
                    drop(payload);
                    self.state = DeviceRecoveryState::DeviceLost { reason_code };
                    return self.record_failure(FormaError::CapabilityDenied {
                        extension: String::from("render-gpu-window"),
                        reason: format!(
                            "rebuilt GPU device lost immediately (reason_code={reason_code})"
                        ),
                    });
                }
                self.signals = next_signals;
                self.consecutive_failures = 0;
                self.generation = self.generation.saturating_add(1);
                let recovered = DeviceRecoveryState::Recovered {
                    generation: self.generation,
                };
                self.state = recovered;
                Ok((recovered, Some(payload)))
            }
            Err(err) => self.record_failure(err),
        }
    }
}

/// Desired swapchain color space / dynamic range (`SPEC-V4-06-R2`).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub enum ColorSpacePreference {
    /// Standard 8-bit SDR sRGB (default on all platforms).
    #[default]
    SdrSrgb,
    /// Wide-gamut Display P3 (prefers `Rgb10a2Unorm`, falls back through HDR/SDR cleanly).
    DisplayP3,
    /// Extended linear Display P3 HDR/EDR (prefers `Rgba16Float`, falls back cleanly to P3/SDR).
    HdrExtendedLinear,
}

/// Optional configuration passed to [`GpuWindowBackend::attach_with_config`].
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct GpuWindowConfig {
    /// Requested swapchain color space / dynamic range preference.
    pub color_space: ColorSpacePreference,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum BlitTransferMode {
    SrgbPassthrough,
    SrgbToLinearHardwareSrgb,
    SrgbToDisplayP3Encoded,
    SrgbToExtendedLinearP3,
    LinearP3ToDisplayP3Encoded,
    LinearP3ToSrgb,
    LinearP3ToLinearSrgb,
}

/// Maps a swapchain `TextureFormat` to the linear Display P3 source blit transfer mode
/// required when `offscreen_format == Rgba16Float` (`SPEC-V6-02-R1`).
///
/// Returns `None` for unsupported formats instead of silently falling back to passthrough.
#[must_use]
pub(crate) fn linear_p3_blit_mode(surface_format: wgpu::TextureFormat) -> Option<BlitTransferMode> {
    match surface_format {
        // Avoid double-linearizing when both offscreen and swapchain are linear-P3 `Rgba16Float`.
        wgpu::TextureFormat::Rgba16Float => Some(BlitTransferMode::SrgbPassthrough),
        wgpu::TextureFormat::Rgb10a2Unorm => Some(BlitTransferMode::LinearP3ToDisplayP3Encoded),
        wgpu::TextureFormat::Rgba8Unorm | wgpu::TextureFormat::Bgra8Unorm => {
            Some(BlitTransferMode::LinearP3ToSrgb)
        }
        wgpu::TextureFormat::Rgba8UnormSrgb | wgpu::TextureFormat::Bgra8UnormSrgb => {
            Some(BlitTransferMode::LinearP3ToLinearSrgb)
        }
        unsupported => {
            let _ = unsupported;
            None
        }
    }
}

/// Filters out `Rgba16Float` from advertised surface formats when the adapter cannot filter,
/// render, sample, and copy it as an offscreen/present target.
#[must_use]
pub(crate) fn filter_surface_formats_for_adapter(
    formats: &[wgpu::TextureFormat],
    rgba16f_usable: bool,
) -> Vec<wgpu::TextureFormat> {
    formats
        .iter()
        .copied()
        .filter(|fmt| rgba16f_usable || *fmt != wgpu::TextureFormat::Rgba16Float)
        .collect()
}

/// Pure offscreen format selector honoring `ColorSpacePreference` and adapter feature flags.
#[must_use]
pub(crate) fn select_offscreen_format_from_features(
    pref: ColorSpacePreference,
    surface_format: wgpu::TextureFormat,
    rgba16f_filterable: bool,
    rgba16f_usages: wgpu::TextureUsages,
) -> wgpu::TextureFormat {
    let wants_wide = matches!(
        pref,
        ColorSpacePreference::HdrExtendedLinear | ColorSpacePreference::DisplayP3
    ) || surface_format == wgpu::TextureFormat::Rgba16Float;
    let supported =
        rgba16f_filterable && rgba16f_usages.contains(crate::gpu::REQUIRED_OFFSCREEN_HDR_USAGES);
    if wants_wide && supported {
        wgpu::TextureFormat::Rgba16Float
    } else {
        wgpu::TextureFormat::Rgba8Unorm
    }
}

/// Selects the offscreen working target format for `GpuWindowBackend` (`SPEC-V6-02-R1`).
#[must_use]
pub(crate) fn select_offscreen_working_format(
    adapter: &wgpu::Adapter,
    pref: ColorSpacePreference,
    surface_format: wgpu::TextureFormat,
) -> wgpu::TextureFormat {
    let (filterable, _usable) = crate::gpu::rgba16f_format_usable(adapter);
    let features = adapter.get_texture_format_features(wgpu::TextureFormat::Rgba16Float);
    select_offscreen_format_from_features(pref, surface_format, filterable, features.allowed_usages)
}

/// Returns `true` when damaged presentation must take the full composite path instead of
/// the SDR `Rgba8Unorm` fast blit path.
#[must_use]
pub(crate) const fn should_route_damaged_to_full_composite(
    is_hdr: bool,
    blur_hit: bool,
    ext_hit: bool,
) -> bool {
    is_hdr || blur_hit || ext_hit
}

/// Result of pure swapchain format negotiation (`SPEC-V4-06-R2`).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct NegotiatedSurfaceFormat {
    /// Chosen swapchain texture format.
    pub format: wgpu::TextureFormat,
    /// Effective color space after downward fallback.
    pub effective_color_space: ColorSpacePreference,
    pub(crate) transfer_mode: BlitTransferMode,
    /// Whether presentation must run through [`PresentBlitPipeline`] rather than raw copy.
    pub needs_blit: bool,
}

/// Bytes per pixel for swapchain formats supported by `forma-render`.
#[must_use]
pub(crate) const fn bytes_per_pixel(format: wgpu::TextureFormat) -> u64 {
    match format {
        wgpu::TextureFormat::Rgba16Float => 8,
        _ => 4,
    }
}

struct RebuiltGpuStack {
    // Field declaration order is safety-relevant: Rust drops fields top-to-bottom,
    // so `surface` must tear down before `blit`, `scene_blit`, `blur`, `ext_pipeline`,
    // `wide_pipeline`, `renderer`, `queue`, and `device` (including on re-entrant `DeviceLost`).
    surface: wgpu::Surface<'static>,
    blit: Option<PresentBlitPipeline>,
    scene_blit: Option<PresentBlitPipeline>,
    blur: crate::dual_kawase::DualKawasePipelines,
    ext_pipeline: crate::gpu::ExternalTexturePipeline,
    wide_pipeline: crate::gpu::WideColorPipeline,
    renderer: std::sync::Mutex<vello::Renderer>,
    queue: wgpu::Queue,
    device: wgpu::Device,
    config: wgpu::SurfaceConfiguration,
    effective_color_space: ColorSpacePreference,
    offscreen_format: wgpu::TextureFormat,
    rgba16f_filterable: bool,
    signals: Arc<RecoverySignals>,
}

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
        /// X11 screen index (non-negative; e.g. from `xcb_connect(..., &mut screen)`).
        screen: i32,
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
    /// Web Canvas 元素句柄标识（仅 `wasm32` 由 `forma_platform::web::WebGpuCanvasTarget` 消费；
    /// 保留枚举变体以维持 `ADR-025` 兼容，不经 `GpuWindowBackend::attach` 挂接）。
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
                screen,
            } => (
                "X11Window",
                display_ptr != 0 && window_id != 0 && screen >= 0,
            ),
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

/// 真窗口 GPU 呈现后端(Level 0/1 的窗口执行体)。
pub struct GpuWindowBackend {
    // Field declaration order is safety-relevant: Rust drops fields top-to-bottom,
    // so `surface` and derived GPU resources must tear down before `queue`, `device`, and `instance`.
    surface: Option<wgpu::Surface<'static>>,
    /// 持久离屏纹理(M6b):增量帧只把脏区拷进来,整帧路径重建。
    offscreen: Option<wgpu::Texture>,
    /// 增量脏区复用纹理(Phase R1):尺寸匹配时避免每脏帧重新分配 GPU 纹理。
    damage_offscreen: Option<wgpu::Texture>,
    /// 持久位图上传纹理:仅在尺寸变化时重建,避免每帧分配整屏 `wgpu::Texture`。
    upload_tex: Option<wgpu::Texture>,
    /// 当交换链格式非 `Rgba8Unorm`（如 Apple Metal `Bgra8Unorm`）时启用的零分配 blit 管线。
    blit: Option<PresentBlitPipeline>,
    /// Linear Display P3 `Rgba16Float` 离屏 -> 交换链转换管线（仅 `offscreen_format == Rgba16Float` 启用）。
    scene_blit: Option<PresentBlitPipeline>,
    blur: crate::dual_kawase::DualKawasePipelines,
    /// Retained external GPU textures dropped before `ext_pipeline`, `renderer`, `queue`, and `device`.
    ext_table: std::sync::Mutex<crate::gpu::ExternalTextureTable>,
    ext_pipeline: crate::gpu::ExternalTexturePipeline,
    wide_pipeline: crate::gpu::WideColorPipeline,
    renderer: std::sync::Mutex<vello::Renderer>,
    queue: wgpu::Queue,
    device: wgpu::Device,
    instance: wgpu::Instance,
    surface_source: GpuSurfaceSource,
    recovery: DeviceRecoveryController,
    scene: vello::Scene,
    config: wgpu::SurfaceConfiguration,
    requested_config: GpuWindowConfig,
    effective_color_space: ColorSpacePreference,
    offscreen_format: wgpu::TextureFormat,
    rgba16f_filterable: bool,
    texture_counters: forma_kernel::ExternalTextureCounters,
    ext_texture_recovery_drops: u64,
    last_frame_counters: crate::gpu::GpuFrameCounters,
    fonts: ByteBudgetLru<u64, crate::gpu::CachedFont>,
    image_cache: crate::gpu::ImageBlobCache,
    missing_font_count: u64,
    skipped_present_count: u64,
}

/// `wgpu::CurrentSurfaceTexture` 的无纹理分类标签（供纯函数策略单测）。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum SurfaceAcquireKind {
    Success,
    Suboptimal,
    Timeout,
    Occluded,
    Outdated,
    Lost,
    Validation,
}

/// 交换链取帧结果处置策略。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum AcquireDisposition {
    Present,
    ReconfigureAndRetry,
    TransientSkip,
    Fatal,
}

/// 根据取帧状态与是否已重配置重试，判定呈现处置动作。
fn classify_surface_acquire(
    already_retried: bool,
    status: SurfaceAcquireKind,
) -> AcquireDisposition {
    match status {
        SurfaceAcquireKind::Success | SurfaceAcquireKind::Suboptimal => AcquireDisposition::Present,
        SurfaceAcquireKind::Occluded | SurfaceAcquireKind::Timeout => {
            AcquireDisposition::TransientSkip
        }
        SurfaceAcquireKind::Outdated | SurfaceAcquireKind::Lost => {
            if !already_retried {
                AcquireDisposition::ReconfigureAndRetry
            } else {
                AcquireDisposition::Fatal
            }
        }
        SurfaceAcquireKind::Validation => AcquireDisposition::Fatal,
    }
}

/// 解构 `wgpu::CurrentSurfaceTexture` 为分类标签与可选纹理（无通配符以防升级漏判）。
fn split_surface_acquire(
    attempt: wgpu::CurrentSurfaceTexture,
) -> (SurfaceAcquireKind, Option<wgpu::SurfaceTexture>) {
    match attempt {
        wgpu::CurrentSurfaceTexture::Success(tex) => (SurfaceAcquireKind::Success, Some(tex)),
        wgpu::CurrentSurfaceTexture::Suboptimal(tex) => (SurfaceAcquireKind::Suboptimal, Some(tex)),
        wgpu::CurrentSurfaceTexture::Timeout => (SurfaceAcquireKind::Timeout, None),
        wgpu::CurrentSurfaceTexture::Occluded => (SurfaceAcquireKind::Occluded, None),
        wgpu::CurrentSurfaceTexture::Outdated => (SurfaceAcquireKind::Outdated, None),
        wgpu::CurrentSurfaceTexture::Lost => (SurfaceAcquireKind::Lost, None),
        wgpu::CurrentSurfaceTexture::Validation => (SurfaceAcquireKind::Validation, None),
    }
}

const PRESENT_BLIT_WGSL: &str = r#"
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

@group(0) @binding(0) var src_tex: texture_2d<f32>;
@group(0) @binding(1) var src_samp: sampler;

@fragment
fn fs_passthrough(in: VsOut) -> @location(0) vec4<f32> {
    return textureSample(src_tex, src_samp, in.uv);
}

@fragment
fn fs_srgb_to_linear(in: VsOut) -> @location(0) vec4<f32> {
    let c = textureSample(src_tex, src_samp, in.uv);
    return vec4<f32>(srgb_to_linear3(c.rgb), c.a);
}

@fragment
fn fs_srgb_to_p3(in: VsOut) -> @location(0) vec4<f32> {
    let c = textureSample(src_tex, src_samp, in.uv);
    return vec4<f32>(linear_to_srgb3(linear_srgb_to_linear_p3(srgb_to_linear3(c.rgb))), c.a);
}

@fragment
fn fs_srgb_to_linear_p3(in: VsOut) -> @location(0) vec4<f32> {
    let c = textureSample(src_tex, src_samp, in.uv);
    return vec4<f32>(linear_srgb_to_linear_p3(srgb_to_linear3(c.rgb)), c.a);
}

@fragment
fn fs_linear_p3_to_p3(in: VsOut) -> @location(0) vec4<f32> {
    let c = textureSample(src_tex, src_samp, in.uv);
    return vec4<f32>(linear_to_srgb3(clamp(c.rgb, vec3<f32>(0.0), vec3<f32>(1.0))), c.a);
}

@fragment
fn fs_linear_p3_to_srgb(in: VsOut) -> @location(0) vec4<f32> {
    let c = textureSample(src_tex, src_samp, in.uv);
    return vec4<f32>(linear_to_srgb3(clamp(linear_p3_to_linear_srgb(c.rgb), vec3<f32>(0.0), vec3<f32>(1.0))), c.a);
}

@fragment
fn fs_linear_p3_to_linear_srgb(in: VsOut) -> @location(0) vec4<f32> {
    let c = textureSample(src_tex, src_samp, in.uv);
    return vec4<f32>(clamp(linear_p3_to_linear_srgb(c.rgb), vec3<f32>(0.0), vec3<f32>(1.0)), c.a);
}
"#;

/// Fullscreen triangle WGSL blit pipeline converting `Rgba8Unorm` scene/upload textures to the
/// negotiated swapchain format (`Rgba8Unorm`, `Bgra8Unorm`, `*Srgb`, `Rgb10a2Unorm`, `Rgba16Float`).
struct PresentBlitPipeline {
    bgl: wgpu::BindGroupLayout,
    sampler: wgpu::Sampler,
    pipeline: wgpu::RenderPipeline,
    cached_bg: Option<(wgpu::Texture, wgpu::BindGroup)>,
}

impl PresentBlitPipeline {
    #[cfg(test)]
    fn new(device: &wgpu::Device, target_format: wgpu::TextureFormat) -> Self {
        Self::new_with_mode(device, target_format, BlitTransferMode::SrgbPassthrough)
    }

    fn new_with_mode(
        device: &wgpu::Device,
        target_format: wgpu::TextureFormat,
        mode: BlitTransferMode,
    ) -> Self {
        let entry_point = match mode {
            BlitTransferMode::SrgbPassthrough => "fs_passthrough",
            BlitTransferMode::SrgbToLinearHardwareSrgb => "fs_srgb_to_linear",
            BlitTransferMode::SrgbToDisplayP3Encoded => "fs_srgb_to_p3",
            BlitTransferMode::SrgbToExtendedLinearP3 => "fs_srgb_to_linear_p3",
            BlitTransferMode::LinearP3ToDisplayP3Encoded => "fs_linear_p3_to_p3",
            BlitTransferMode::LinearP3ToSrgb => "fs_linear_p3_to_srgb",
            BlitTransferMode::LinearP3ToLinearSrgb => "fs_linear_p3_to_linear_srgb",
        };
        let blit_source = format!("{}\n{}", crate::common::COLOR_MATH_WGSL, PRESENT_BLIT_WGSL);
        let shader = device.create_shader_module(wgpu::ShaderModuleDescriptor {
            label: Some("forma-present-blit-shader"),
            source: wgpu::ShaderSource::Wgsl(blit_source.into()),
        });
        let sampler = device.create_sampler(&wgpu::SamplerDescriptor {
            label: Some("forma-present-blit-sampler"),
            address_mode_u: wgpu::AddressMode::ClampToEdge,
            address_mode_v: wgpu::AddressMode::ClampToEdge,
            address_mode_w: wgpu::AddressMode::ClampToEdge,
            mag_filter: wgpu::FilterMode::Nearest,
            min_filter: wgpu::FilterMode::Nearest,
            mipmap_filter: wgpu::MipmapFilterMode::Nearest,
            ..Default::default()
        });
        let bgl = device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
            label: Some("forma-present-blit-bgl"),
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
        let layout = device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor {
            label: Some("forma-present-blit-layout"),
            bind_group_layouts: &[Some(&bgl)],
            immediate_size: 0,
        });
        let pipeline = device.create_render_pipeline(&wgpu::RenderPipelineDescriptor {
            label: Some("forma-present-blit-pipeline"),
            layout: Some(&layout),
            vertex: wgpu::VertexState {
                module: &shader,
                entry_point: Some("vs_main"),
                compilation_options: wgpu::PipelineCompilationOptions::default(),
                buffers: &[],
            },
            fragment: Some(wgpu::FragmentState {
                module: &shader,
                entry_point: Some(entry_point),
                compilation_options: wgpu::PipelineCompilationOptions::default(),
                targets: &[Some(wgpu::ColorTargetState {
                    format: target_format,
                    blend: None,
                    write_mask: wgpu::ColorWrites::ALL,
                })],
            }),
            primitive: wgpu::PrimitiveState::default(),
            depth_stencil: None,
            multisample: wgpu::MultisampleState::default(),
            multiview_mask: None,
            cache: None,
        });
        Self {
            bgl,
            sampler,
            pipeline,
            cached_bg: None,
        }
    }

    fn clear_cache(&mut self) {
        self.cached_bg = None;
    }

    fn encode(
        &mut self,
        encoder: &mut wgpu::CommandEncoder,
        device: &wgpu::Device,
        src: &wgpu::Texture,
        dst: &wgpu::Texture,
        scissor: Option<(u32, u32, u32, u32)>,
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
                let load = if is_full {
                    // Full-frame opaque overwrite skips TBDR tile load on Apple Silicon.
                    wgpu::LoadOp::Clear(wgpu::Color::TRANSPARENT)
                } else {
                    wgpu::LoadOp::Load
                };
                (load, Some((x0, y0, x1 - x0, y1 - y0)))
            }
            None => (wgpu::LoadOp::Clear(wgpu::Color::TRANSPARENT), None),
        };
        if !self.cached_bg.as_ref().is_some_and(|(tex, _)| tex == src) {
            let src_view = src.create_view(&wgpu::TextureViewDescriptor::default());
            let bg = device.create_bind_group(&wgpu::BindGroupDescriptor {
                label: Some("forma-present-blit-bg"),
                layout: &self.bgl,
                entries: &[
                    wgpu::BindGroupEntry {
                        binding: 0,
                        resource: wgpu::BindingResource::TextureView(&src_view),
                    },
                    wgpu::BindGroupEntry {
                        binding: 1,
                        resource: wgpu::BindingResource::Sampler(&self.sampler),
                    },
                ],
            });
            self.cached_bg = Some((src.clone(), bg));
        }
        let Some((_, bg)) = self.cached_bg.as_ref() else {
            return;
        };
        let dst_view = dst.create_view(&wgpu::TextureViewDescriptor::default());
        let mut rpass = encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
            label: Some("forma-present-blit-pass"),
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
        rpass.set_pipeline(&self.pipeline);
        rpass.set_bind_group(0, bg, &[]);
        rpass.set_viewport(0.0, 0.0, dst_w as f32, dst_h as f32, 0.0, 1.0);
        if let Some((cx, cy, cw, ch)) = clamped_scissor {
            rpass.set_scissor_rect(cx, cy, cw, ch);
        }
        rpass.draw(0..3, 0..1);
    }
}

/// Pure swapchain format negotiation honoring [`ColorSpacePreference`] with graceful SDR fallback (`SPEC-V4-06-R2`).
#[must_use]
pub(crate) fn pick_surface_format_for(
    formats: &[wgpu::TextureFormat],
    pref: ColorSpacePreference,
) -> Option<NegotiatedSurfaceFormat> {
    use wgpu::TextureFormat;

    let candidate = |fmt: TextureFormat| match fmt {
        TextureFormat::Rgba16Float => Some(NegotiatedSurfaceFormat {
            format: fmt,
            effective_color_space: ColorSpacePreference::HdrExtendedLinear,
            transfer_mode: BlitTransferMode::SrgbToExtendedLinearP3,
            needs_blit: true,
        }),
        TextureFormat::Rgb10a2Unorm => Some(NegotiatedSurfaceFormat {
            format: fmt,
            effective_color_space: ColorSpacePreference::DisplayP3,
            transfer_mode: BlitTransferMode::SrgbToDisplayP3Encoded,
            needs_blit: true,
        }),
        TextureFormat::Rgba8Unorm => Some(NegotiatedSurfaceFormat {
            format: fmt,
            effective_color_space: ColorSpacePreference::SdrSrgb,
            transfer_mode: BlitTransferMode::SrgbPassthrough,
            needs_blit: false,
        }),
        TextureFormat::Bgra8Unorm => Some(NegotiatedSurfaceFormat {
            format: fmt,
            effective_color_space: ColorSpacePreference::SdrSrgb,
            transfer_mode: BlitTransferMode::SrgbPassthrough,
            needs_blit: true,
        }),
        TextureFormat::Rgba8UnormSrgb | TextureFormat::Bgra8UnormSrgb => {
            Some(NegotiatedSurfaceFormat {
                format: fmt,
                effective_color_space: ColorSpacePreference::SdrSrgb,
                transfer_mode: BlitTransferMode::SrgbToLinearHardwareSrgb,
                needs_blit: true,
            })
        }
        _ => None,
    };

    let order: &[TextureFormat] = match pref {
        ColorSpacePreference::HdrExtendedLinear => &[
            TextureFormat::Rgba16Float,
            TextureFormat::Rgb10a2Unorm,
            TextureFormat::Rgba8Unorm,
            TextureFormat::Bgra8Unorm,
            TextureFormat::Rgba8UnormSrgb,
            TextureFormat::Bgra8UnormSrgb,
        ],
        ColorSpacePreference::DisplayP3 => &[
            TextureFormat::Rgb10a2Unorm,
            TextureFormat::Rgba16Float,
            TextureFormat::Rgba8Unorm,
            TextureFormat::Bgra8Unorm,
            TextureFormat::Rgba8UnormSrgb,
            TextureFormat::Bgra8UnormSrgb,
        ],
        ColorSpacePreference::SdrSrgb => &[
            TextureFormat::Rgba8Unorm,
            TextureFormat::Bgra8Unorm,
            TextureFormat::Rgba8UnormSrgb,
            TextureFormat::Bgra8UnormSrgb,
            TextureFormat::Rgb10a2Unorm,
            TextureFormat::Rgba16Float,
        ],
    };

    order
        .iter()
        .copied()
        .find(|fmt| formats.contains(fmt))
        .and_then(candidate)
}

/// Resolves swapchain format, usage flags, and composite alpha mode (`SPEC-V4-06-R2`).
fn resolve_surface_config_for(
    formats: &[wgpu::TextureFormat],
    usages: wgpu::TextureUsages,
    alpha_modes: &[wgpu::CompositeAlphaMode],
    pref: ColorSpacePreference,
) -> Result<
    (
        NegotiatedSurfaceFormat,
        wgpu::TextureUsages,
        wgpu::CompositeAlphaMode,
    ),
    FormaError,
> {
    if alpha_modes.is_empty() {
        return Err(FormaError::CapabilityDenied {
            extension: String::from("render-gpu-window"),
            reason: String::from("surface 未报告任何 alpha_mode"),
        });
    }
    let mut neg =
        pick_surface_format_for(formats, pref).ok_or_else(|| FormaError::CapabilityDenied {
            extension: String::from("render-gpu-window"),
            reason: format!(
                "surface does not advertise any supported color format; advertised={formats:?}"
            ),
        })?;
    let usage = if neg.format == wgpu::TextureFormat::Rgba8Unorm
        && usages.contains(wgpu::TextureUsages::COPY_DST)
    {
        neg.needs_blit = false;
        wgpu::TextureUsages::RENDER_ATTACHMENT | wgpu::TextureUsages::COPY_DST
    } else {
        if !usages.contains(wgpu::TextureUsages::RENDER_ATTACHMENT) {
            return Err(FormaError::CapabilityDenied {
                extension: String::from("render-gpu-window"),
                reason: format!(
                    "surface format {:?} requires RENDER_ATTACHMENT when COPY_DST is unavailable; advertised={usages:?}",
                    neg.format
                ),
            });
        }
        if neg.format == wgpu::TextureFormat::Rgba8Unorm
            && pref == ColorSpacePreference::SdrSrgb
            && formats.contains(&wgpu::TextureFormat::Bgra8Unorm)
        {
            neg = NegotiatedSurfaceFormat {
                format: wgpu::TextureFormat::Bgra8Unorm,
                effective_color_space: ColorSpacePreference::SdrSrgb,
                transfer_mode: BlitTransferMode::SrgbPassthrough,
                needs_blit: true,
            };
        } else {
            neg.needs_blit = true;
        }
        wgpu::TextureUsages::RENDER_ATTACHMENT
    };
    let alpha_mode = if neg.format == wgpu::TextureFormat::Rgb10a2Unorm
        && alpha_modes.contains(&wgpu::CompositeAlphaMode::Opaque)
    {
        wgpu::CompositeAlphaMode::Opaque
    } else {
        alpha_modes[0]
    };
    Ok((neg, usage, alpha_mode))
}

/// SDR-default wrapper around [`resolve_surface_config_for`] retained for unit test ergonomics.
#[cfg(test)]
fn resolve_surface_config(
    formats: &[wgpu::TextureFormat],
    usages: wgpu::TextureUsages,
) -> Result<(wgpu::TextureFormat, wgpu::TextureUsages, bool), FormaError> {
    let (neg, usage, _alpha) = resolve_surface_config_for(
        formats,
        usages,
        &[wgpu::CompositeAlphaMode::Auto],
        ColorSpacePreference::SdrSrgb,
    )?;
    Ok((neg.format, usage, neg.needs_blit))
}

/// 将 `GpuSurfaceSource` 映射为 `wgpu::SurfaceTargetUnsafe`（纯映射，不执行 `unsafe` 调用）。
fn map_surface_target(
    source: GpuSurfaceSource,
    platform_name: &str,
) -> Result<wgpu::SurfaceTargetUnsafe, FormaError> {
    let denied = |reason: String| FormaError::CapabilityDenied {
        extension: String::from("render-gpu-window"),
        reason,
    };
    match source {
        GpuSurfaceSource::AppleMetalLayer { layer_ptr } => {
            #[cfg(target_vendor = "apple")]
            {
                Ok(wgpu::SurfaceTargetUnsafe::CoreAnimationLayer(
                    layer_ptr as usize as *mut core::ffi::c_void,
                ))
            }
            #[cfg(not(target_vendor = "apple"))]
            {
                let _ = layer_ptr;
                Err(denied(format!(
                    "{platform_name} surface bridge is not compiled on this target OS"
                )))
            }
        }
        GpuSurfaceSource::Win32Hwnd { hwnd, hinstance } => {
            #[cfg(windows)]
            {
                let hwnd_nz = core::num::NonZeroIsize::new(hwnd as usize as isize)
                    .ok_or_else(|| denied(format!("{platform_name} handle is null or zero")))?;
                let mut win = wgpu::rwh::Win32WindowHandle::new(hwnd_nz);
                win.hinstance = core::num::NonZeroIsize::new(hinstance as usize as isize);
                Ok(wgpu::SurfaceTargetUnsafe::RawHandle {
                    raw_display_handle: Some(wgpu::rwh::RawDisplayHandle::Windows(
                        wgpu::rwh::WindowsDisplayHandle::new(),
                    )),
                    raw_window_handle: wgpu::rwh::RawWindowHandle::Win32(win),
                })
            }
            #[cfg(not(windows))]
            {
                let _ = (hwnd, hinstance);
                Err(denied(format!(
                    "{platform_name} surface bridge is not compiled on this target OS"
                )))
            }
        }
        GpuSurfaceSource::WaylandSurface {
            display_ptr,
            surface_ptr,
        } => {
            #[cfg(all(target_os = "linux", not(target_env = "ohos")))]
            {
                let display =
                    core::ptr::NonNull::new(display_ptr as usize as *mut core::ffi::c_void)
                        .ok_or_else(|| denied(format!("{platform_name} display handle is null")))?;
                let surface =
                    core::ptr::NonNull::new(surface_ptr as usize as *mut core::ffi::c_void)
                        .ok_or_else(|| denied(format!("{platform_name} surface handle is null")))?;
                Ok(wgpu::SurfaceTargetUnsafe::RawHandle {
                    raw_display_handle: Some(wgpu::rwh::RawDisplayHandle::Wayland(
                        wgpu::rwh::WaylandDisplayHandle::new(display),
                    )),
                    raw_window_handle: wgpu::rwh::RawWindowHandle::Wayland(
                        wgpu::rwh::WaylandWindowHandle::new(surface),
                    ),
                })
            }
            #[cfg(not(all(target_os = "linux", not(target_env = "ohos"))))]
            {
                let _ = (display_ptr, surface_ptr);
                Err(denied(format!(
                    "{platform_name} surface bridge is not compiled on this target OS"
                )))
            }
        }
        GpuSurfaceSource::OhosNativeWindow { native_window_ptr } => {
            #[cfg(all(target_os = "linux", target_env = "ohos"))]
            {
                let win =
                    core::ptr::NonNull::new(native_window_ptr as usize as *mut core::ffi::c_void)
                        .ok_or_else(|| denied(format!("{platform_name} handle is null or zero")))?;
                Ok(wgpu::SurfaceTargetUnsafe::RawHandle {
                    raw_display_handle: Some(wgpu::rwh::RawDisplayHandle::Ohos(
                        wgpu::rwh::OhosDisplayHandle::new(),
                    )),
                    raw_window_handle: wgpu::rwh::RawWindowHandle::OhosNdk(
                        wgpu::rwh::OhosNdkWindowHandle::new(win),
                    ),
                })
            }
            #[cfg(not(all(target_os = "linux", target_env = "ohos")))]
            {
                let _ = native_window_ptr;
                Err(denied(format!(
                    "{platform_name} surface bridge is not compiled on this target OS"
                )))
            }
        }
        GpuSurfaceSource::AndroidNativeWindow { native_window_ptr } => {
            #[cfg(target_os = "android")]
            {
                let win =
                    core::ptr::NonNull::new(native_window_ptr as usize as *mut core::ffi::c_void)
                        .ok_or_else(|| denied(format!("{platform_name} handle is null or zero")))?;
                Ok(wgpu::SurfaceTargetUnsafe::RawHandle {
                    raw_display_handle: Some(wgpu::rwh::RawDisplayHandle::Android(
                        wgpu::rwh::AndroidDisplayHandle::new(),
                    )),
                    raw_window_handle: wgpu::rwh::RawWindowHandle::AndroidNdk(
                        wgpu::rwh::AndroidNdkWindowHandle::new(win),
                    ),
                })
            }
            #[cfg(not(target_os = "android"))]
            {
                let _ = native_window_ptr;
                Err(denied(format!(
                    "{platform_name} surface bridge is not compiled on this target OS"
                )))
            }
        }
        GpuSurfaceSource::X11Window {
            display_ptr,
            window_id,
            screen,
        } => {
            #[cfg(all(target_os = "linux", not(target_env = "ohos")))]
            {
                if screen < 0 {
                    return Err(denied(format!(
                        "{platform_name} screen index must be non-negative: {screen}"
                    )));
                }
                let connection =
                    core::ptr::NonNull::new(display_ptr as usize as *mut core::ffi::c_void)
                        .ok_or_else(|| denied(format!("{platform_name} display handle is null")))?;
                let window_u32 = u32::try_from(window_id).map_err(|_| {
                    denied(format!(
                        "{platform_name} window id exceeds u32::MAX: {window_id}"
                    ))
                })?;
                let window_nz = core::num::NonZeroU32::new(window_u32)
                    .ok_or_else(|| denied(format!("{platform_name} window id is zero")))?;
                Ok(wgpu::SurfaceTargetUnsafe::RawHandle {
                    raw_display_handle: Some(wgpu::rwh::RawDisplayHandle::Xcb(
                        wgpu::rwh::XcbDisplayHandle::new(Some(connection), screen),
                    )),
                    raw_window_handle: wgpu::rwh::RawWindowHandle::Xcb(
                        wgpu::rwh::XcbWindowHandle::new(window_nz),
                    ),
                })
            }
            #[cfg(not(all(target_os = "linux", not(target_env = "ohos"))))]
            {
                let _ = (display_ptr, window_id, screen);
                Err(denied(format!(
                    "{platform_name} surface bridge is not compiled on this target OS"
                )))
            }
        }
        GpuSurfaceSource::WebCanvas { canvas_id_hash } => {
            let _ = canvas_id_hash;
            Err(denied(String::from(
                "WebCanvas is routed through forma_platform::web::WebGpuCanvasTarget, not GpuWindowBackend::attach",
            )))
        }
    }
}

/// 按适配器能力请求设备与队列。
fn request_device_pair(adapter: &wgpu::Adapter) -> Result<(wgpu::Device, wgpu::Queue), FormaError> {
    pollster::block_on(adapter.request_device(&wgpu::DeviceDescriptor {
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
    })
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

/// ADR-011「M5 补充」单点受控 unsafe：由 `attach` 与 `rebuild_gpu_resources` 共用。
///
/// # Safety
/// 调用方须保证 `source` 含有的原生窗口/层句柄当前真实有效且未被销毁，并在本函数返回的
/// `wgpu::Surface` 存活期间持续有效；重建时须先 drop 旧 `Surface` 再调用本函数。
// SAFETY: caller guarantees `source`'s native handle outlives the returned `Surface` and prior surfaces are dropped.
unsafe fn create_surface_checked(
    instance: &wgpu::Instance,
    source: GpuSurfaceSource,
) -> Result<wgpu::Surface<'static>, FormaError> {
    let platform_name = source.validate_handle()?;
    let target = map_surface_target(source, platform_name)?;
    // SAFETY: 句柄有效性、存活期与旧 Surface 先析构契约由 `attach` 及调用方保证。
    unsafe { instance.create_surface_unsafe(target) }.map_err(|e| FormaError::CapabilityDenied {
        extension: String::from("render-gpu-window"),
        reason: format!("surface 创建失败: {e}"),
    })
}

struct CoreGpuPipelines {
    blit: Option<PresentBlitPipeline>,
    scene_blit: Option<PresentBlitPipeline>,
    blur: crate::dual_kawase::DualKawasePipelines,
    ext_pipeline: crate::gpu::ExternalTexturePipeline,
    wide_pipeline: crate::gpu::WideColorPipeline,
    renderer: std::sync::Mutex<vello::Renderer>,
}

fn build_core_gpu_pipelines(
    device: &wgpu::Device,
    neg: NegotiatedSurfaceFormat,
    offscreen_format: wgpu::TextureFormat,
) -> Result<CoreGpuPipelines, FormaError> {
    let blit = neg
        .needs_blit
        .then(|| PresentBlitPipeline::new_with_mode(device, neg.format, neg.transfer_mode));
    let scene_blit = if offscreen_format == wgpu::TextureFormat::Rgba16Float {
        let mode = linear_p3_blit_mode(neg.format).ok_or_else(|| FormaError::CapabilityDenied {
            extension: String::from("render-gpu-window"),
            reason: format!(
                "no linear-P3 present blit mode for surface format {:?}",
                neg.format
            ),
        })?;
        Some(PresentBlitPipeline::new_with_mode(device, neg.format, mode))
    } else {
        None
    };
    let renderer = std::sync::Mutex::new(crate::common::init_vello_renderer(
        device,
        "render-gpu-window",
    )?);
    let blur = crate::dual_kawase::DualKawasePipelines::new_for_format(device, offscreen_format);
    let ext_pipeline = crate::gpu::ExternalTexturePipeline::new(device);
    let wide_pipeline = crate::gpu::WideColorPipeline::default();
    Ok(CoreGpuPipelines {
        blit,
        scene_blit,
        blur,
        ext_pipeline,
        wide_pipeline,
        renderer,
    })
}

/// 跨平台共享的 adapter/device/callback/format/config/blit-pipeline 装配路径。
fn build_gpu_stack_for_surface(
    instance: &wgpu::Instance,
    surface: wgpu::Surface<'static>,
    width: u16,
    height: u16,
    requested_config: GpuWindowConfig,
) -> Result<RebuiltGpuStack, FormaError> {
    let adapter = request_surface_adapter(instance, &surface)?;
    let (device, queue) = request_device_pair(&adapter)?;
    let signals = Arc::new(RecoverySignals::new());
    wire_device_callbacks(&device, Arc::clone(&signals));
    let caps = surface.get_capabilities(&adapter);
    let (rgba16f_filterable, rgba16f_usable) = crate::gpu::rgba16f_format_usable(&adapter);
    let usable_formats = filter_surface_formats_for_adapter(&caps.formats, rgba16f_usable);
    // NOTE: Non-Apple OS compositor colorspace metadata (`DXGI_COLOR_SPACE_*` /
    // Wayland `wp_color_management_v1` / Android `ADATASPACE`) is tracked as a follow-up task.
    let (neg, usage, alpha_mode) = resolve_surface_config_for(
        &usable_formats,
        caps.usages,
        &caps.alpha_modes,
        requested_config.color_space,
    )?;
    let offscreen_format =
        select_offscreen_working_format(&adapter, requested_config.color_space, neg.format);
    let config = wgpu::SurfaceConfiguration {
        usage,
        format: neg.format,
        width: u32::from(width),
        height: u32::from(height),
        present_mode: wgpu::PresentMode::Fifo,
        alpha_mode,
        view_formats: vec![],
        desired_maximum_frame_latency: 2,
    };
    surface.configure(&device, &config);
    let pipes = build_core_gpu_pipelines(&device, neg, offscreen_format)?;
    Ok(RebuiltGpuStack {
        surface,
        blit: pipes.blit,
        scene_blit: pipes.scene_blit,
        blur: pipes.blur,
        ext_pipeline: pipes.ext_pipeline,
        wide_pipeline: pipes.wide_pipeline,
        renderer: pipes.renderer,
        queue,
        device,
        config,
        effective_color_space: neg.effective_color_space,
        offscreen_format,
        rgba16f_filterable,
        signals,
    })
}

/// 重建 `Surface` + `Device` + `Queue` + `Renderer` + `PresentBlitPipeline` + `DualKawasePipelines`。
///
/// # Safety
/// 同 [`create_surface_checked`]：调用前须先 drop 旧 `Surface`，且 `source` 含有的原生句柄仍有效。
// SAFETY: caller guarantees prior `Surface` is dropped and `source`'s native handle remains live.
unsafe fn rebuild_gpu_resources(
    instance: &wgpu::Instance,
    source: GpuSurfaceSource,
    width: u32,
    height: u32,
    requested_config: GpuWindowConfig,
) -> Result<RebuiltGpuStack, FormaError> {
    if width == 0 || height == 0 {
        return Err(FormaError::InvalidOperation {
            reason: format!("GPU surface size must be non-zero, got {width}x{height}"),
        });
    }
    let w = u16::try_from(width).map_err(|_| FormaError::InvalidOperation {
        reason: format!("GPU surface width exceeds u16::MAX: {width}"),
    })?;
    let h = u16::try_from(height).map_err(|_| FormaError::InvalidOperation {
        reason: format!("GPU surface height exceeds u16::MAX: {height}"),
    })?;
    // SAFETY: 句柄有效性及旧 Surface 先析构契约由 `recover_device_and_surface` 保证。
    let surface = unsafe { create_surface_checked(instance, source)? };
    build_gpu_stack_for_surface(instance, surface, w, h, requested_config)
}

impl GpuWindowBackend {
    /// 从平台原生窗口句柄构造 surface 并完成一次 configure。
    ///
    /// # Safety
    /// 调用方须保证所传非空原生句柄真实有效,并在返回的 [`GpuWindowBackend`] 存活期间持续有效
    /// (必须先 drop 后端,再销毁底层原生层/窗口/表面):
    /// - [`GpuSurfaceSource::AppleMetalLayer`]: `layer_ptr` 指向存活的 `CAMetalLayer`。
    /// - [`GpuSurfaceSource::Win32Hwnd`]: `hwnd` 与非零 `hinstance` 标识当前进程存活的 Win32 窗口句柄。
    /// - [`GpuSurfaceSource::WaylandSurface`]: `display_ptr` 与 `surface_ptr` 分别指向存活的
    ///   `wl_display` 与 `wl_surface`。
    /// - [`GpuSurfaceSource::X11Window`]: `display_ptr` 指向存活的 `xcb_connection_t`,
    ///   `screen` 为非负 X11 screen 索引,`window_id` 为同一 X server 上存活的非零 `u32` X11 Window XID。
    /// - [`GpuSurfaceSource::OhosNativeWindow`]: `native_window_ptr` 指向存活的 `OHNativeWindow`。
    /// - [`GpuSurfaceSource::AndroidNativeWindow`]: `native_window_ptr` 指向存活的 `ANativeWindow`。
    ///
    /// # Errors
    /// 非当前平台支持的目标 / 指针无效 / 尺寸为 0 / adapter 或 device 请求失败 /
    /// renderer 创建失败 / surface 能力不支持 `Rgba8Unorm`/`Bgra8Unorm` 或无 alpha mode 时返回 `FormaError`。
    // SAFETY: caller guarantees `source`'s native handle is live and dropped after `GpuWindowBackend`.
    pub unsafe fn attach(
        source: GpuSurfaceSource,
        width: u16,
        height: u16,
    ) -> Result<Self, FormaError> {
        // SAFETY: Delegates all handle validity and lifetime preconditions directly to caller.
        unsafe { Self::attach_with_config(source, width, height, GpuWindowConfig::default()) }
    }

    /// Attaches to a platform native window surface with explicit [`GpuWindowConfig`] (`SPEC-V4-06-R2`).
    ///
    /// # Safety
    /// Same handle validity and drop-order preconditions as [`Self::attach`].
    ///
    /// # Errors
    /// Same error conditions as [`Self::attach`].
    // SAFETY: caller guarantees `source`'s native handle is live and dropped after `GpuWindowBackend`.
    pub unsafe fn attach_with_config(
        source: GpuSurfaceSource,
        width: u16,
        height: u16,
        config: GpuWindowConfig,
    ) -> Result<Self, FormaError> {
        if width == 0 || height == 0 {
            return Err(FormaError::InvalidOperation {
                reason: format!("GPU surface size must be non-zero, got {width}x{height}"),
            });
        }
        let instance = crate::common::create_wgpu_instance();
        // SAFETY: 句柄有效性及存活期契约见 GpuSurfaceSource 与 attach 的安全前提。
        let surface = unsafe { create_surface_checked(&instance, source)? };
        Self::attach_surface(instance, source, surface, width, height, config)
    }

    /// 跨平台共享的 adapter/device/format/config/blit-pipeline 装配路径。
    fn attach_surface(
        instance: wgpu::Instance,
        surface_source: GpuSurfaceSource,
        surface: wgpu::Surface<'static>,
        width: u16,
        height: u16,
        requested_config: GpuWindowConfig,
    ) -> Result<Self, FormaError> {
        let stack =
            build_gpu_stack_for_surface(&instance, surface, width, height, requested_config)?;
        Ok(Self {
            surface: Some(stack.surface),
            offscreen: None,
            damage_offscreen: None,
            upload_tex: None,
            blit: stack.blit,
            scene_blit: stack.scene_blit,
            blur: stack.blur,
            ext_table: std::sync::Mutex::new(crate::gpu::ExternalTextureTable::default()),
            ext_pipeline: stack.ext_pipeline,
            wide_pipeline: stack.wide_pipeline,
            renderer: stack.renderer,
            queue: stack.queue,
            device: stack.device,
            instance,
            surface_source,
            recovery: DeviceRecoveryController::new(stack.signals),
            scene: vello::Scene::new(),
            config: stack.config,
            requested_config,
            effective_color_space: stack.effective_color_space,
            offscreen_format: stack.offscreen_format,
            rgba16f_filterable: stack.rgba16f_filterable,
            texture_counters: forma_kernel::ExternalTextureCounters::default(),
            ext_texture_recovery_drops: 0,
            last_frame_counters: crate::gpu::GpuFrameCounters::default(),
            fonts: ByteBudgetLru::new(DEFAULT_FONT_CACHE_BUDGET_BYTES),
            image_cache: crate::gpu::ImageBlobCache::default(),
            missing_font_count: 0,
            skipped_present_count: 0,
        })
    }

    #[cfg(test)]
    fn new_headless_for_test(
        width: u16,
        height: u16,
        requested_config: GpuWindowConfig,
        surface_format: wgpu::TextureFormat,
    ) -> Result<Self, FormaError> {
        let instance = crate::common::create_wgpu_instance();
        let adapter = crate::common::assert_gpu_adapter_available("new_headless_for_test");
        let (device, queue) = request_device_pair(&adapter)?;
        let signals = Arc::new(RecoverySignals::new());
        wire_device_callbacks(&device, Arc::clone(&signals));
        let (rgba16f_filterable, rgba16f_usable) = crate::gpu::rgba16f_format_usable(&adapter);
        let usable_formats = filter_surface_formats_for_adapter(&[surface_format], rgba16f_usable);
        let (neg, usage, alpha_mode) = resolve_surface_config_for(
            &usable_formats,
            wgpu::TextureUsages::RENDER_ATTACHMENT | wgpu::TextureUsages::COPY_DST,
            &[wgpu::CompositeAlphaMode::Opaque],
            requested_config.color_space,
        )?;
        let offscreen_format =
            select_offscreen_working_format(&adapter, requested_config.color_space, neg.format);
        let pipes = build_core_gpu_pipelines(&device, neg, offscreen_format)?;
        let config = wgpu::SurfaceConfiguration {
            usage,
            format: neg.format,
            width: u32::from(width),
            height: u32::from(height),
            present_mode: wgpu::PresentMode::Fifo,
            alpha_mode,
            view_formats: vec![],
            desired_maximum_frame_latency: 2,
        };
        Ok(Self {
            surface: None,
            offscreen: None,
            damage_offscreen: None,
            upload_tex: None,
            blit: pipes.blit,
            scene_blit: pipes.scene_blit,
            blur: pipes.blur,
            ext_table: std::sync::Mutex::new(crate::gpu::ExternalTextureTable::default()),
            ext_pipeline: pipes.ext_pipeline,
            wide_pipeline: pipes.wide_pipeline,
            renderer: pipes.renderer,
            queue,
            device,
            instance,
            // Sentinel null handle: never passed to `create_surface_checked` in headless tests.
            surface_source: GpuSurfaceSource::AppleMetalLayer { layer_ptr: 0 },
            recovery: DeviceRecoveryController::new(signals),
            scene: vello::Scene::new(),
            config,
            requested_config,
            effective_color_space: neg.effective_color_space,
            offscreen_format,
            rgba16f_filterable,
            texture_counters: forma_kernel::ExternalTextureCounters::default(),
            ext_texture_recovery_drops: 0,
            last_frame_counters: crate::gpu::GpuFrameCounters::default(),
            fonts: ByteBudgetLru::new(DEFAULT_FONT_CACHE_BUDGET_BYTES),
            image_cache: crate::gpu::ImageBlobCache::default(),
            missing_font_count: 0,
            skipped_present_count: 0,
        })
    }

    /// Actual offscreen working target format (`Rgba8Unorm` or `Rgba16Float`).
    #[must_use]
    pub fn offscreen_format(&self) -> wgpu::TextureFormat {
        self.offscreen_format
    }

    /// Retain a zero-copy external GPU texture for direct compositing in window frames (`SPEC-V6-02-R1`).
    ///
    /// Callers must unregister before calling `wgpu::Texture::destroy()`. After device-lost recovery,
    /// prior entries are tombstoned and must be re-registered with a strictly greater `generation`.
    ///
    /// # Errors
    /// Same validation and staleness errors as [`crate::gpu::GpuBackend::register_external_texture_import`].
    pub fn register_external_texture(
        &self,
        view_id: forma_kernel::NativeViewId,
        texture: &wgpu::Texture,
    ) -> Result<(), FormaError> {
        crate::gpu::register_external_texture_checked(
            &self.device,
            &self.ext_table,
            &self.ext_pipeline,
            self.rgba16f_filterable,
            &self.texture_counters,
            view_id,
            texture,
        )
    }

    /// Detach and drop the retained external texture for `view_id`, leaving a generation tombstone.
    ///
    /// # Errors
    /// Returns [`FormaError::StaleNode`] if `view_id.generation == 0`, slot is absent, mismatched, or tombstoned.
    pub fn unregister_external_texture(
        &self,
        view_id: forma_kernel::NativeViewId,
    ) -> Result<(), FormaError> {
        let mut guard = self
            .ext_table
            .lock()
            .map_err(|_| FormaError::InvalidOperation {
                reason: String::from("external texture registry mutex poisoned"),
            })?;
        guard.unregister(view_id)
    }

    /// Snapshot of zero-copy external texture counters (`read_pixels_calls`, `cpu_memcpy_bytes`, `gpu_imports`).
    #[must_use]
    pub fn external_texture_probe(&self) -> forma_kernel::ExternalTextureProbe {
        self.texture_counters.snapshot()
    }

    /// Cumulative count of live external textures dropped and tombstoned across device-lost recoveries.
    #[must_use]
    pub fn ext_texture_recovery_drops(&self) -> u64 {
        self.ext_texture_recovery_drops
    }

    /// Effective swapchain color space after downward fallback (`SPEC-V4-06-R2`).
    #[must_use]
    pub fn effective_color_space(&self) -> ColorSpacePreference {
        self.effective_color_space
    }

    /// Negotiated swapchain `wgpu::TextureFormat`.
    #[must_use]
    pub fn surface_format(&self) -> wgpu::TextureFormat {
        self.config.format
    }

    /// Actual GPU pass/submit counters from the most recently presented frame (`SPEC-V4-06-R2`, Ruling 9).
    #[must_use]
    pub fn last_frame_counters(&self) -> crate::gpu::GpuFrameCounters {
        self.last_frame_counters
    }

    /// 当前 GPU 设备/交换链恢复状态（SPEC-V4-01-R2）。
    #[must_use]
    pub fn device_recovery_state(&self) -> DeviceRecoveryState {
        self.recovery.current_state()
    }

    /// 累计成功重建设备与交换链的代数（初始为 `0`，首次恢复后为 `1`）。
    #[must_use]
    pub fn recovery_generation(&self) -> u64 {
        self.recovery.generation
    }

    /// 当前设备代次是否收到过 `wgpu` 未捕获错误。
    #[must_use]
    pub fn has_uncaptured_error(&self) -> bool {
        self.recovery.signals.has_uncaptured_error()
    }

    /// 当前设备代次最近一次未捕获错误类别（`0=None`, `1=OutOfMemory`, `2=Validation`, `3=Internal`）。
    #[must_use]
    pub fn last_uncaptured_error_kind(&self) -> u8 {
        self.recovery.signals.last_uncaptured_error_kind()
    }

    fn clear_gpu_textures_and_surface(&mut self) {
        self.offscreen = None;
        self.damage_offscreen = None;
        self.upload_tex = None;
        self.blit = None;
        self.scene_blit = None;
        self.surface = None;
    }

    /// 完整重建 `Surface`/`Device`/`Queue`/`Renderer`（连续失败达 [`MAX_RECOVERY_ATTEMPTS`] 后回落 CPU；SPEC-V4-01-R2）。
    ///
    /// # Errors
    /// 重建失败且尚未达到 [`MAX_RECOVERY_ATTEMPTS`] 时返回 `FormaError`；达上限后返回 `Ok(DeviceRecoveryState::FailedFallbackCpu)`。
    pub fn recover_device_and_surface(&mut self) -> Result<DeviceRecoveryState, FormaError> {
        if self.recovery.state == DeviceRecoveryState::FailedFallbackCpu {
            return Ok(DeviceRecoveryState::FailedFallbackCpu);
        }
        // Drop old swapchain and transient GPU textures before creating a new surface on the same native handle.
        self.clear_gpu_textures_and_surface();
        let (instance, source, width, height, requested_config) = (
            &self.instance,
            self.surface_source,
            self.config.width,
            self.config.height,
            self.requested_config,
        );
        let (state, payload) = self.recovery.recover_with(|| {
            // SAFETY: `clear_gpu_textures_and_surface` just dropped the previous `Surface`,
            // and `GpuWindowBackend::attach` guarantees `source` remains alive for `self`.
            let stack = unsafe {
                rebuild_gpu_resources(instance, source, width, height, requested_config)?
            };
            Ok((Arc::clone(&stack.signals), stack))
        })?;
        if let Some(stack) = payload {
            // Atomic commit: old device/queue/renderer/blur/ext state stay live until rebuild succeeds.
            let dropped = self
                .ext_table
                .get_mut()
                .unwrap_or_else(std::sync::PoisonError::into_inner)
                .clear_for_device_lost();
            self.ext_texture_recovery_drops = self
                .ext_texture_recovery_drops
                .saturating_add(dropped as u64);
            self.surface = Some(stack.surface);
            self.blit = stack.blit;
            self.scene_blit = stack.scene_blit;
            self.blur = stack.blur;
            self.ext_pipeline = stack.ext_pipeline;
            self.wide_pipeline = stack.wide_pipeline;
            self.renderer = stack.renderer;
            self.queue = stack.queue;
            self.device = stack.device;
            self.config = stack.config;
            self.effective_color_space = stack.effective_color_space;
            self.offscreen_format = stack.offscreen_format;
            self.rgba16f_filterable = stack.rgba16f_filterable;
            self.scene.reset();
            self.image_cache = crate::gpu::ImageBlobCache::default();
        }
        Ok(state)
    }

    /// 因缺失 `font_id` 而跳过的 `GlyphRun` 累计次数（诊断计数，SPEC-V3-01-R2）。
    #[must_use]
    pub fn missing_font_count(&self) -> u64 {
        self.missing_font_count
    }

    /// 因交换链暂时不可用（`Occluded` / `Timeout`）而跳过的呈现帧累计次数。
    #[must_use]
    pub fn skipped_present_count(&self) -> u64 {
        self.skipped_present_count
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

    /// 取帧:Outdated/Lost 重配置后重试一次;仍失败时完整重建一次 `Device`/`Surface` 再取帧;
    /// Occluded/Timeout 瞬态跳过返回 `Ok(None)`; 其余错误返回 `FormaError`(调用方回 CPU 阶梯)。
    fn acquire_presentable(&mut self) -> Result<Option<wgpu::SurfaceTexture>, FormaError> {
        if self.recovery.current_state() == DeviceRecoveryState::FailedFallbackCpu {
            return Err(FormaError::CapabilityDenied {
                extension: String::from("render-gpu-window"),
                reason: String::from("GPU recovery exhausted; fallback to CPU"),
            });
        }
        if self.surface.is_none()
            || self.recovery.signals.is_device_lost()
            || self.recovery.state == DeviceRecoveryState::SurfaceLost
        {
            match self.recover_device_and_surface()? {
                DeviceRecoveryState::Recovered { .. } => {}
                _ => {
                    return Err(FormaError::CapabilityDenied {
                        extension: String::from("render-gpu-window"),
                        reason: String::from("GPU device or surface lost; fallback to CPU"),
                    });
                }
            }
        }
        let (kind, tex) = {
            let surface = self
                .surface
                .as_ref()
                .ok_or_else(|| FormaError::CapabilityDenied {
                    extension: String::from("render-gpu-window"),
                    reason: String::from("GPU surface unavailable after recovery"),
                })?;
            split_surface_acquire(surface.get_current_texture())
        };
        match classify_surface_acquire(false, kind) {
            AcquireDisposition::Present => Ok(tex),
            AcquireDisposition::TransientSkip => {
                self.skipped_present_count = self.skipped_present_count.saturating_add(1);
                Ok(None)
            }
            AcquireDisposition::ReconfigureAndRetry => {
                let (retry_kind, retry_tex) = {
                    let surface =
                        self.surface
                            .as_ref()
                            .ok_or_else(|| FormaError::CapabilityDenied {
                                extension: String::from("render-gpu-window"),
                                reason: String::from("GPU surface unavailable for reconfigure"),
                            })?;
                    surface.configure(&self.device, &self.config);
                    split_surface_acquire(surface.get_current_texture())
                };
                match classify_surface_acquire(true, retry_kind) {
                    AcquireDisposition::Present => Ok(retry_tex),
                    AcquireDisposition::TransientSkip => {
                        self.skipped_present_count = self.skipped_present_count.saturating_add(1);
                        Ok(None)
                    }
                    AcquireDisposition::Fatal | AcquireDisposition::ReconfigureAndRetry => {
                        if !matches!(
                            retry_kind,
                            SurfaceAcquireKind::Outdated | SurfaceAcquireKind::Lost
                        ) {
                            return Err(FormaError::CapabilityDenied {
                                extension: String::from("render-gpu-window"),
                                reason: format!("acquire failed after reconfigure: {retry_kind:?}"),
                            });
                        }
                        self.recovery.mark_surface_lost();
                        match self.recover_device_and_surface()? {
                            DeviceRecoveryState::Recovered { .. } => {}
                            _ => {
                                return Err(FormaError::CapabilityDenied {
                                    extension: String::from("render-gpu-window"),
                                    reason: String::from(
                                        "GPU recovery exhausted after surface loss; fallback to CPU",
                                    ),
                                });
                            }
                        }
                        let surface =
                            self.surface
                                .as_ref()
                                .ok_or_else(|| FormaError::CapabilityDenied {
                                    extension: String::from("render-gpu-window"),
                                    reason: String::from("GPU surface unavailable after rebuild"),
                                })?;
                        let (final_kind, final_tex) =
                            split_surface_acquire(surface.get_current_texture());
                        match classify_surface_acquire(true, final_kind) {
                            AcquireDisposition::Present => Ok(final_tex),
                            AcquireDisposition::TransientSkip => {
                                self.skipped_present_count =
                                    self.skipped_present_count.saturating_add(1);
                                Ok(None)
                            }
                            AcquireDisposition::Fatal | AcquireDisposition::ReconfigureAndRetry => {
                                Err(FormaError::CapabilityDenied {
                                    extension: String::from("render-gpu-window"),
                                    reason: format!("acquire failed after rebuild: {final_kind:?}"),
                                })
                            }
                        }
                    }
                }
            }
            AcquireDisposition::Fatal => Err(FormaError::CapabilityDenied {
                extension: String::from("render-gpu-window"),
                reason: format!("acquire failed: {kind:?}"),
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
        let bytes_per_row = validate_bitmap_upload(frame, w, h)?;
        let Some(surface_tex) = self.acquire_presentable()? else {
            return Ok(forma_kernel::FrameStats {
                raster_time_ns: 0,
                draw_calls: 0,
                gpu_time_ns: 0,
            });
        };
        let upload = upload_bitmap_into(
            &self.device,
            &self.queue,
            &mut self.upload_tex,
            frame,
            w,
            h,
            bytes_per_row,
        );
        let mut encoder = self
            .device
            .create_command_encoder(&wgpu::CommandEncoderDescriptor {
                label: Some("forma-gpu-window-bitmap"),
            });
        encode_present_to_surface(
            &mut encoder,
            &self.device,
            &mut self.blit,
            self.config.format,
            &upload,
            &surface_tex.texture,
            None,
        )?;
        self.queue.submit(Some(encoder.finish()));
        surface_tex.present();
        Ok(forma_kernel::FrameStats {
            raster_time_ns: u64::try_from(start.elapsed().as_nanos()).unwrap_or(u64::MAX),
            draw_calls: 0,
            gpu_time_ns: 0,
        })
    }

    /// 脏区增量上屏(M6a):空脏区直接跳过取帧与 present（绝不呈现未写入的交换链后缓冲）；
    /// 非空时复用持久 `upload_tex` 并整帧拷入当前后缓冲，确保多缓冲交换链未触及像素不陈旧。
    ///
    /// # Errors
    /// 同 [`Self::present_bitmap`]。
    pub fn present_bitmap_damaged(
        &mut self,
        frame: &forma_kernel::PixelBuffer,
        damage: &[forma_kernel::Rect],
    ) -> Result<forma_kernel::FrameStats, FormaError> {
        let (w, h) = (self.config.width, self.config.height);
        if clipped_damage(damage, w, h).is_empty() {
            return Ok(forma_kernel::FrameStats {
                raster_time_ns: 0,
                draw_calls: 0,
                gpu_time_ns: 0,
            });
        }
        let start = std::time::Instant::now();
        let bytes_per_row = validate_bitmap_upload(frame, w, h)?;
        let Some(surface_tex) = self.acquire_presentable()? else {
            return Ok(forma_kernel::FrameStats {
                raster_time_ns: 0,
                draw_calls: 0,
                gpu_time_ns: 0,
            });
        };
        let upload = upload_bitmap_into(
            &self.device,
            &self.queue,
            &mut self.upload_tex,
            frame,
            w,
            h,
            bytes_per_row,
        );
        let mut encoder = self
            .device
            .create_command_encoder(&wgpu::CommandEncoderDescriptor {
                label: Some("forma-gpu-window-bitmap-damaged"),
            });
        encode_present_to_surface(
            &mut encoder,
            &self.device,
            &mut self.blit,
            self.config.format,
            &upload,
            &surface_tex.texture,
            None,
        )?;
        self.queue.submit(Some(encoder.finish()));
        surface_tex.present();
        Ok(forma_kernel::FrameStats {
            raster_time_ns: u64::try_from(start.elapsed().as_nanos()).unwrap_or(u64::MAX),
            draw_calls: 0,
            gpu_time_ns: 0,
        })
    }

    fn render_frame_to_target(
        &mut self,
        frame: &forma_kernel::RecordedSceneFrame,
        target: &wgpu::Texture,
        dirty_rect: Option<forma_kernel::Rect>,
        start: std::time::Instant,
    ) -> Result<forma_kernel::FrameStats, FormaError> {
        let (w, h) = (self.config.width, self.config.height);
        let texture = match self.offscreen.as_ref() {
            Some(t) if t.width() == w && t.height() == h && t.format() == self.offscreen_format => {
                t.clone()
            }
            _ => {
                let t = crate::common::create_offscreen_texture_with_format(
                    &self.device,
                    w,
                    h,
                    self.offscreen_format,
                    "forma-gpu-window-offscreen",
                );
                self.offscreen = Some(t.clone());
                t
            }
        };
        let dirty_scissor = dirty_rect.and_then(|r| {
            let x0 = (r.x.floor().max(0.0) as u32).min(w);
            let y0 = (r.y.floor().max(0.0) as u32).min(h);
            let x1 = ((r.x + r.width).ceil().max(0.0) as u32).min(w);
            let y1 = ((r.y + r.height).ceil().max(0.0) as u32).min(h);
            (x1 > x0 && y1 > y0).then_some((x0, y0, x1 - x0, y1 - y0))
        });
        let is_hdr = self.offscreen_format == wgpu::TextureFormat::Rgba16Float;
        let mut counters = crate::gpu::GpuFrameCounters::default();
        let ext_table = self
            .ext_table
            .get_mut()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        let plan = crate::gpu::prepare_composite_plan(
            &mut self.scene,
            &self.renderer,
            &mut self.blur,
            &self.device,
            &self.queue,
            w,
            h,
            self.offscreen_format,
            Some(&*ext_table),
            &mut self.fonts,
            &mut self.image_cache,
            &mut self.missing_font_count,
            &frame.items,
            dirty_scissor,
            &mut counters,
            "render-gpu-window",
        )?;

        let mut encoder = crate::gpu::create_counted_encoder(
            &self.device,
            "forma-gpu-window-frame-enc",
            &mut counters,
        );
        let mut blur_slot = 0usize;
        let mut comp_slot = 0usize;
        let encoded = self.blur.encode_all(
            &self.device,
            &self.queue,
            &mut encoder,
            &texture,
            &plan.ops,
            dirty_rect,
            &mut blur_slot,
            &mut comp_slot,
            Some((&mut self.ext_pipeline, &*ext_table)),
            is_hdr.then_some((&mut self.wide_pipeline, plan.wide_ops.as_slice())),
        );
        counters.encoded_blurs_per_frame = encoded.blurs;
        counters.encoded_ext_textures = encoded.ext_textures;
        counters.encoded_wide_rects = encoded.wide_rects;
        let present_blit = if self.scene_blit.is_some() {
            &mut self.scene_blit
        } else {
            &mut self.blit
        };
        encode_present_to_surface(
            &mut encoder,
            &self.device,
            present_blit,
            self.config.format,
            &texture,
            target,
            None,
        )?;
        crate::gpu::submit_counted_encoder(&self.queue, encoder, &mut counters);
        self.last_frame_counters = counters;
        Ok(forma_kernel::FrameStats {
            raster_time_ns: u64::try_from(start.elapsed().as_nanos()).unwrap_or(u64::MAX),
            draw_calls: plan.draw_calls,
            gpu_time_ns: 0,
        })
    }

    fn render_and_present_with_blur(
        &mut self,
        frame: &forma_kernel::RecordedSceneFrame,
        frame_tex: wgpu::SurfaceTexture,
        dirty_rect: Option<forma_kernel::Rect>,
        start: std::time::Instant,
    ) -> Result<forma_kernel::FrameStats, FormaError> {
        let stats = self.render_frame_to_target(frame, &frame_tex.texture, dirty_rect, start)?;
        frame_tex.present();
        Ok(stats)
    }

    fn render_and_present_full(
        &mut self,
        frame: &forma_kernel::RecordedSceneFrame,
        frame_tex: wgpu::SurfaceTexture,
        start: std::time::Instant,
    ) -> Result<forma_kernel::FrameStats, FormaError> {
        self.render_and_present_with_blur(frame, frame_tex, None, start)
    }

    /// 渲染一帧并呈现到窗口(offscreen → copy/blit → present)。
    ///
    /// # Errors
    /// vello 渲染失败 / 取帧失败时返回 `FormaError`。
    pub fn present_frame(
        &mut self,
        frame: &forma_kernel::RecordedSceneFrame,
    ) -> Result<forma_kernel::FrameStats, FormaError> {
        if self.config.width == 0 || self.config.height == 0 {
            self.last_frame_counters = crate::gpu::GpuFrameCounters::default();
            return Ok(forma_kernel::FrameStats {
                raster_time_ns: 0,
                draw_calls: 0,
                gpu_time_ns: 0,
            });
        }
        let start = std::time::Instant::now();
        // Acquire before allocating offscreen or rasterizing so occluded/timeout frames burn zero GPU work.
        let Some(frame_tex) = self.acquire_presentable()? else {
            self.last_frame_counters = crate::gpu::GpuFrameCounters::default();
            return Ok(forma_kernel::FrameStats {
                raster_time_ns: 0,
                draw_calls: 0,
                gpu_time_ns: 0,
            });
        };
        self.render_and_present_full(frame, frame_tex, start)
    }

    /// 场景帧增量渲染(M6b, `SPEC-V4-06-R2`): 并集包围盒经 Dual-Kawase 光晕传递闭包展开，
    /// 光晕外脏区跳过全部模糊 Pass，光晕内脏区以 `expanded_bbox` 裁剪所有分段与模糊。
    ///
    /// # Errors
    /// 同 [`Self::present_frame`]。
    pub fn present_frame_damaged(
        &mut self,
        frame: &forma_kernel::RecordedSceneFrame,
        damage: &[forma_kernel::Rect],
    ) -> Result<forma_kernel::FrameStats, FormaError> {
        let (w, h) = (self.config.width, self.config.height);
        if w == 0 || h == 0 {
            self.last_frame_counters = crate::gpu::GpuFrameCounters::default();
            return Ok(forma_kernel::FrameStats {
                raster_time_ns: 0,
                draw_calls: 0,
                gpu_time_ns: 0,
            });
        }
        let offscreen_ready = matches!(
            self.offscreen.as_ref(),
            Some(t) if t.width() == w && t.height() == h && t.format() == self.offscreen_format
        );
        if !offscreen_ready {
            return self.present_frame(frame);
        }
        let regions = clipped_damage(damage, w, h);
        let Some(bbox) = union_bbox(&regions) else {
            // Skip acquire/present on empty damage so an unwritten swapchain backbuffer is never displayed.
            self.last_frame_counters = crate::gpu::GpuFrameCounters::default();
            return Ok(forma_kernel::FrameStats {
                raster_time_ns: 0,
                draw_calls: 0,
                gpu_time_ns: 0,
            });
        };
        let start = std::time::Instant::now();
        let gen_before = self.recovery.generation;
        let Some(surface_tex) = self.acquire_presentable()? else {
            // Invalidate persistent offscreen so the next visible frame redraws full content instead of dropping skipped damage rects.
            self.offscreen = None;
            self.last_frame_counters = crate::gpu::GpuFrameCounters::default();
            return Ok(forma_kernel::FrameStats {
                raster_time_ns: 0,
                draw_calls: 0,
                gpu_time_ns: 0,
            });
        };
        if self.recovery.generation != gen_before || self.offscreen.is_none() {
            return self.render_and_present_full(frame, surface_tex, start);
        }
        let (bx, by, bw, bh) = bbox;
        let initial_bbox = forma_kernel::Rect {
            x: bx as f32,
            y: by as f32,
            width: bw as f32,
            height: bh as f32,
        };
        let is_hdr = self.offscreen_format == wgpu::TextureFormat::Rgba16Float;
        let ext_hit = {
            let ext_table = self
                .ext_table
                .get_mut()
                .unwrap_or_else(std::sync::PoisonError::into_inner);
            crate::gpu::damage_touches_live_ext_texture(&frame.items, ext_table, initial_bbox)?
        };
        let blurs = crate::gpu::collect_blur_ops(&frame.items);
        let (expanded_bbox, blur_hit) = crate::gpu::expand_dirty_for_blurs(initial_bbox, &blurs);
        if should_route_damaged_to_full_composite(is_hdr, blur_hit, ext_hit) {
            return self.render_and_present_with_blur(
                frame,
                surface_tex,
                Some(expanded_bbox),
                start,
            );
        }

        // Fast damaged path when no blur halo intersects `bbox`: 0 blur passes.
        let temp = match self.damage_offscreen.as_ref() {
            Some(t) if t.width() == bw && t.height() == bh => t.clone(),
            _ => {
                let t = create_offscreen(&self.device, bw, bh);
                self.damage_offscreen = Some(t.clone());
                t
            }
        };
        let view = temp.create_view(&wgpu::TextureViewDescriptor::default());
        let mut child = vello::Scene::new();
        // Keep `skip_blurs = false`: every promoted blur has `eff ⊂ halo` disjoint from `bbox`
        // (so it is clipped out by `(0, 0, bw, bh)`), while non-promoted fallback blurs
        // (translucent/rotated/distinct rounded-in-rounded) must still paint their tinted rect.
        let draw_calls = super::gpu::encode_items_with_bounds_inner(
            &mut child,
            &frame.items,
            (f64::from(w), f64::from(h)),
            &mut self.fonts,
            &mut self.image_cache,
            &mut self.missing_font_count,
            0,
            false,
        );
        self.scene.reset();
        {
            use vello::kurbo::Affine;
            use vello::peniko::{BlendMode, Compose, Fill, Mix, kurbo::Rect as KRect};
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
        let mut counters = crate::gpu::GpuFrameCounters::default();
        {
            use vello::peniko::Color;
            self.image_cache
                .preserve_atlas_if_patchless(&mut self.scene);
            let mut renderer = self
                .renderer
                .lock()
                .map_err(|_| FormaError::CapabilityDenied {
                    extension: String::from("render-gpu-window"),
                    reason: String::from("renderer 锁中毒"),
                })?;
            crate::gpu::render_to_texture_counted(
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
                "render-gpu-window",
            )?;
        }
        // 离屏此刻必在(开头已兜底),取回安全。
        let offscreen = self
            .offscreen
            .as_ref()
            .ok_or_else(|| FormaError::CapabilityDenied {
                extension: String::from("render-gpu-window"),
                reason: String::from("离屏纹理缺失"),
            })?;
        let mut encoder = crate::gpu::create_counted_encoder(
            &self.device,
            "forma-gpu-window-frame-damaged",
            &mut counters,
        );
        copy_region_at(&mut encoder, &temp, (0, 0), offscreen, (bx, by), (bw, bh));
        encode_present_to_surface(
            &mut encoder,
            &self.device,
            &mut self.blit,
            self.config.format,
            offscreen,
            &surface_tex.texture,
            None,
        )?;
        crate::gpu::submit_counted_encoder(&self.queue, encoder, &mut counters);
        self.last_frame_counters = counters;
        surface_tex.present();
        Ok(forma_kernel::FrameStats {
            raster_time_ns: u64::try_from(start.elapsed().as_nanos()).unwrap_or(u64::MAX),
            draw_calls,
            gpu_time_ns: 0,
        })
    }

    /// GPU 显存总水位(估算口径)= 持久离屏 + 交换链 + 脏区/上传/模糊池/外部纹理/宽色域管线纹理与 uniform 缓冲。
    #[must_use]
    pub fn gpu_memory_bytes(&self) -> Option<u64> {
        let offscreen_bytes = self.offscreen.as_ref().map_or(0u64, |t| {
            crate::common::texture_bytes(t.width(), t.height(), t.format()) as u64
        });
        let tex_bytes = |opt: &Option<wgpu::Texture>| {
            opt.as_ref().map_or(0u64, |t| {
                crate::cache::rgba8_texture_bytes(t.width(), t.height()) as u64
            })
        };
        let swap = u64::from(self.config.width)
            .saturating_mul(u64::from(self.config.height))
            .saturating_mul(bytes_per_pixel(self.config.format))
            .saturating_mul(u64::from(self.config.desired_maximum_frame_latency));
        let ext_bytes = self
            .ext_table
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .allocated_bytes();
        Some(
            offscreen_bytes
                .saturating_add(swap)
                .saturating_add(tex_bytes(&self.damage_offscreen))
                .saturating_add(tex_bytes(&self.upload_tex))
                .saturating_add(self.blur.allocated_bytes())
                .saturating_add(ext_bytes)
                .saturating_add(self.ext_pipeline.allocated_bytes())
                .saturating_add(self.wide_pipeline.allocated_bytes()),
        )
    }

    /// 重配置交换链尺寸并失效持久离屏(M6b)；零尺寸（窗口最小化）时清除瞬态缓存并跳过零尺寸配置。
    pub fn resize(&mut self, width: u16, height: u16) {
        if width == 0 || height == 0 {
            self.damage_offscreen = None;
            self.blur.clear_pool();
            return;
        }
        self.config.width = u32::from(width);
        self.config.height = u32::from(height);
        if let Some(surface) = self.surface.as_ref() {
            surface.configure(&self.device, &self.config);
        }
        self.offscreen = None;
        self.damage_offscreen = None;
        self.upload_tex = None;
        if let Some(blit) = self.blit.as_mut() {
            blit.clear_cache();
        }
        if let Some(blit) = self.scene_blit.as_mut() {
            blit.clear_cache();
        }
        self.blur.clear_pool();
    }
}

/// 将 `Rgba8Unorm` 源纹理编码进交换链目标：`Rgba8Unorm` 直拷，其余格式（如 `Bgra8Unorm`）走 WGSL blit。
fn encode_present_to_surface(
    encoder: &mut wgpu::CommandEncoder,
    device: &wgpu::Device,
    blit: &mut Option<PresentBlitPipeline>,
    surface_format: wgpu::TextureFormat,
    src: &wgpu::Texture,
    dst: &wgpu::Texture,
    scissor: Option<(u32, u32, u32, u32)>,
) -> Result<(), FormaError> {
    if let Some(pipeline) = blit.as_mut() {
        pipeline.encode(encoder, device, src, dst, scissor);
        return Ok(());
    }
    if surface_format == wgpu::TextureFormat::Rgba8Unorm {
        let (x, y, rw, rh) = scissor.unwrap_or((0, 0, dst.width(), dst.height()));
        copy_region_at(encoder, src, (x, y), dst, (x, y), (rw, rh));
        return Ok(());
    }
    Err(FormaError::CapabilityDenied {
        extension: String::from("render-gpu-window"),
        reason: format!("blit pipeline missing for surface format {surface_format:?}"),
    })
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

/// 校验位图尺寸与字节长度，防止零尺寸或整数溢出传入 wgpu。
fn validate_bitmap_upload(
    frame: &forma_kernel::PixelBuffer,
    width: u32,
    height: u32,
) -> Result<u32, FormaError> {
    if width == 0 || height == 0 {
        return Err(FormaError::InvalidOperation {
            reason: format!("bitmap surface size must be non-zero, got {width}x{height}"),
        });
    }
    if frame.width != width || frame.height != height {
        return Err(FormaError::InvalidOperation {
            reason: format!(
                "bitmap {}x{} != surface {width}x{height}",
                frame.width, frame.height
            ),
        });
    }
    let expect = usize::try_from(width)
        .ok()
        .and_then(|w| usize::try_from(height).ok().and_then(|h| w.checked_mul(h)))
        .and_then(|px| px.checked_mul(4))
        .ok_or_else(|| FormaError::InvalidOperation {
            reason: format!("bitmap dimensions overflow: {width}x{height}x4"),
        })?;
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
    width
        .checked_mul(4)
        .ok_or_else(|| FormaError::InvalidOperation {
            reason: format!("bitmap row stride overflow: {width}x4"),
        })
}

fn upload_bitmap_into(
    device: &wgpu::Device,
    queue: &wgpu::Queue,
    cache: &mut Option<wgpu::Texture>,
    frame: &forma_kernel::PixelBuffer,
    width: u32,
    height: u32,
    bytes_per_row: u32,
) -> wgpu::Texture {
    let texture = match cache.as_ref() {
        Some(t) if t.width() == width && t.height() == height => t.clone(),
        _ => {
            let t = device.create_texture(&wgpu::TextureDescriptor {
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
                // TEXTURE_BINDING required when presenting to Bgra8Unorm swapchains via WGSL blit.
                usage: wgpu::TextureUsages::COPY_DST
                    | wgpu::TextureUsages::COPY_SRC
                    | wgpu::TextureUsages::TEXTURE_BINDING,
                view_formats: &[],
            });
            *cache = Some(t.clone());
            t
        }
    };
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
            bytes_per_row: Some(bytes_per_row),
            rows_per_image: None,
        },
        wgpu::Extent3d {
            width,
            height,
            depth_or_array_layers: 1,
        },
    );
    texture
}

#[cfg(test)]
#[allow(clippy::unwrap_used, clippy::expect_used)]
mod tests {
    use super::clipped_damage;

    #[test]
    fn classify_surface_acquire_handles_transient_retry_and_fatal_states() {
        use super::{AcquireDisposition, SurfaceAcquireKind, classify_surface_acquire};

        assert_eq!(
            classify_surface_acquire(false, SurfaceAcquireKind::Success),
            AcquireDisposition::Present
        );
        assert_eq!(
            classify_surface_acquire(true, SurfaceAcquireKind::Success),
            AcquireDisposition::Present
        );
        assert_eq!(
            classify_surface_acquire(false, SurfaceAcquireKind::Suboptimal),
            AcquireDisposition::Present
        );
        assert_eq!(
            classify_surface_acquire(true, SurfaceAcquireKind::Suboptimal),
            AcquireDisposition::Present
        );

        assert_eq!(
            classify_surface_acquire(false, SurfaceAcquireKind::Occluded),
            AcquireDisposition::TransientSkip
        );
        assert_eq!(
            classify_surface_acquire(true, SurfaceAcquireKind::Occluded),
            AcquireDisposition::TransientSkip
        );
        assert_eq!(
            classify_surface_acquire(false, SurfaceAcquireKind::Timeout),
            AcquireDisposition::TransientSkip
        );
        assert_eq!(
            classify_surface_acquire(true, SurfaceAcquireKind::Timeout),
            AcquireDisposition::TransientSkip
        );

        assert_eq!(
            classify_surface_acquire(false, SurfaceAcquireKind::Outdated),
            AcquireDisposition::ReconfigureAndRetry
        );
        assert_eq!(
            classify_surface_acquire(false, SurfaceAcquireKind::Lost),
            AcquireDisposition::ReconfigureAndRetry
        );
        assert_eq!(
            classify_surface_acquire(true, SurfaceAcquireKind::Outdated),
            AcquireDisposition::Fatal
        );
        assert_eq!(
            classify_surface_acquire(true, SurfaceAcquireKind::Lost),
            AcquireDisposition::Fatal
        );

        assert_eq!(
            classify_surface_acquire(false, SurfaceAcquireKind::Validation),
            AcquireDisposition::Fatal
        );
        assert_eq!(
            classify_surface_acquire(true, SurfaceAcquireKind::Validation),
            AcquireDisposition::Fatal
        );
    }

    #[test]
    fn bitmap_upload_rejects_dimension_mismatch_zero_and_overflow_without_device() {
        let frame = forma_kernel::PixelBuffer {
            width: 2,
            height: 2,
            rgba: vec![0; 16],
        };
        assert!(matches!(
            super::validate_bitmap_upload(&frame, 4, 4),
            Err(FormaError::InvalidOperation { .. })
        ));
        assert!(matches!(
            super::validate_bitmap_upload(&frame, 0, 2),
            Err(FormaError::InvalidOperation { .. })
        ));
        assert!(matches!(
            super::validate_bitmap_upload(&frame, 2, 0),
            Err(FormaError::InvalidOperation { .. })
        ));
        let overflow = forma_kernel::PixelBuffer {
            width: u32::MAX,
            height: 2,
            rgba: Vec::new(),
        };
        assert!(matches!(
            super::validate_bitmap_upload(&overflow, u32::MAX, 2),
            Err(FormaError::InvalidOperation { .. })
        ));
        assert_eq!(super::validate_bitmap_upload(&frame, 2, 2).unwrap(), 8);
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
        // Apple targets compile `attach_apple`, which would pass `0xDEAD` straight to
        // `create_surface_unsafe`; verify non-Apple source denial instead of returning empty.
        if cfg!(target_vendor = "apple") {
            // SAFETY: Win32Hwnd is always rejected with `CapabilityDenied` on Apple targets.
            let err = match unsafe {
                GpuWindowBackend::attach(
                    GpuSurfaceSource::Win32Hwnd {
                        hwnd: 1,
                        hinstance: 1,
                    },
                    8,
                    8,
                )
            } {
                Err(e) => e,
                Ok(_) => panic!("non-Apple surface source must be denied on Apple target"),
            };
            assert!(matches!(err, FormaError::CapabilityDenied { .. }));
            return;
        }
        // SAFETY: unreachable on Apple targets; non-Apple targets return `CapabilityDenied` before dereferencing.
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
                screen: 0,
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

    #[test]
    fn x11_vulkan_surface_source_is_handled() {
        let valid = super::map_surface_target(
            GpuSurfaceSource::X11Window {
                display_ptr: 0x1000,
                window_id: 0x42,
                screen: 1,
            },
            "X11Window",
        );
        #[cfg(all(target_os = "linux", not(target_env = "ohos")))]
        {
            match valid.expect("Linux non-OHOS must map X11Window to XCB handles") {
                wgpu::SurfaceTargetUnsafe::RawHandle {
                    raw_display_handle: Some(wgpu::rwh::RawDisplayHandle::Xcb(disp)),
                    raw_window_handle: wgpu::rwh::RawWindowHandle::Xcb(win),
                } => {
                    assert_eq!(disp.screen, 1);
                    assert_eq!(disp.connection.map(|p| p.as_ptr() as usize), Some(0x1000));
                    assert_eq!(win.window.get(), 0x42);
                    assert_eq!(win.visual_id, None);
                }
                _other => panic!("unexpected X11 SurfaceTargetUnsafe variant"),
            }
            for bad in [
                GpuSurfaceSource::X11Window {
                    display_ptr: 0,
                    window_id: 0x42,
                    screen: 0,
                },
                GpuSurfaceSource::X11Window {
                    display_ptr: 0x1000,
                    window_id: 0,
                    screen: 0,
                },
                GpuSurfaceSource::X11Window {
                    display_ptr: 0x1000,
                    window_id: u64::from(u32::MAX) + 1,
                    screen: 0,
                },
                GpuSurfaceSource::X11Window {
                    display_ptr: 0x1000,
                    window_id: 0x42,
                    screen: -1,
                },
            ] {
                assert!(matches!(
                    super::map_surface_target(bad, "X11Window"),
                    Err(FormaError::CapabilityDenied { .. })
                ));
            }
        }
        #[cfg(not(all(target_os = "linux", not(target_env = "ohos"))))]
        {
            let err = match valid {
                Err(e) => e,
                Ok(_) => panic!("non-Linux target must reject X11Window mapping"),
            };
            assert!(
                matches!(&err, FormaError::CapabilityDenied { reason, .. } if reason.contains("not compiled on this target OS")),
                "unexpected X11Window rejection: {err:?}"
            );
        }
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
        let mut fonts =
            crate::cache::ByteBudgetLru::new(crate::cache::DEFAULT_FONT_CACHE_BUDGET_BYTES);
        crate::gpu::insert_cached_font(&mut fonts, 11, Arc::clone(&font_a));
        let first_id = fonts.get(&11).unwrap().blob_id();

        crate::gpu::insert_cached_font(&mut fonts, 11, Arc::clone(&font_a));
        assert_eq!(fonts.get(&11).unwrap().blob_id(), first_id);

        crate::gpu::insert_cached_font(&mut fonts, 11, font_b);
        assert_ne!(fonts.get(&11).unwrap().blob_id(), first_id);

        let mut scene = vello::Scene::new();
        let mut image_cache = crate::gpu::ImageBlobCache::default();
        let mut missing = 0u64;
        let dc = crate::gpu::encode_items_with_fonts(
            &mut scene,
            &[],
            (64.0, 64.0),
            &mut fonts,
            &mut image_cache,
            &mut missing,
        );
        assert_eq!(dc, 0);
        assert_eq!(missing, 0);
    }

    #[test]
    fn hdr_format_negotiates_down_to_sdr_cleanly() {
        use super::{
            BlitTransferMode, ColorSpacePreference, NegotiatedSurfaceFormat, bytes_per_pixel,
            pick_surface_format_for, resolve_surface_config_for,
        };
        use wgpu::{CompositeAlphaMode, TextureFormat, TextureUsages};

        let ra_and_copy = TextureUsages::RENDER_ATTACHMENT | TextureUsages::COPY_DST;
        let alphas = [
            CompositeAlphaMode::PostMultiplied,
            CompositeAlphaMode::Opaque,
        ];

        // HdrExtendedLinear prefers Rgba16Float -> SrgbToExtendedLinearP3.
        assert_eq!(
            pick_surface_format_for(
                &[
                    TextureFormat::Bgra8Unorm,
                    TextureFormat::Bgra8UnormSrgb,
                    TextureFormat::Rgba16Float,
                ],
                ColorSpacePreference::HdrExtendedLinear,
            ),
            Some(NegotiatedSurfaceFormat {
                format: TextureFormat::Rgba16Float,
                effective_color_space: ColorSpacePreference::HdrExtendedLinear,
                transfer_mode: BlitTransferMode::SrgbToExtendedLinearP3,
                needs_blit: true,
            })
        );

        // HdrExtendedLinear falls back cleanly to Bgra8Unorm SDR when HDR/10-bit are absent.
        assert_eq!(
            pick_surface_format_for(
                &[TextureFormat::Bgra8Unorm, TextureFormat::Bgra8UnormSrgb],
                ColorSpacePreference::HdrExtendedLinear,
            ),
            Some(NegotiatedSurfaceFormat {
                format: TextureFormat::Bgra8Unorm,
                effective_color_space: ColorSpacePreference::SdrSrgb,
                transfer_mode: BlitTransferMode::SrgbPassthrough,
                needs_blit: true,
            })
        );

        // HdrExtendedLinear falls back cleanly to Bgra8UnormSrgb with linearizing shader.
        assert_eq!(
            pick_surface_format_for(
                &[TextureFormat::Bgra8UnormSrgb],
                ColorSpacePreference::HdrExtendedLinear,
            ),
            Some(NegotiatedSurfaceFormat {
                format: TextureFormat::Bgra8UnormSrgb,
                effective_color_space: ColorSpacePreference::SdrSrgb,
                transfer_mode: BlitTransferMode::SrgbToLinearHardwareSrgb,
                needs_blit: true,
            })
        );

        // DisplayP3 prefers Rgb10a2Unorm and selects CompositeAlphaMode::Opaque.
        let (p3_neg, p3_usage, p3_alpha) = resolve_surface_config_for(
            &[TextureFormat::Bgra8Unorm, TextureFormat::Rgb10a2Unorm],
            TextureUsages::RENDER_ATTACHMENT,
            &alphas,
            ColorSpacePreference::DisplayP3,
        )
        .unwrap();
        assert_eq!(
            p3_neg,
            NegotiatedSurfaceFormat {
                format: TextureFormat::Rgb10a2Unorm,
                effective_color_space: ColorSpacePreference::DisplayP3,
                transfer_mode: BlitTransferMode::SrgbToDisplayP3Encoded,
                needs_blit: true,
            }
        );
        assert_eq!(p3_usage, TextureUsages::RENDER_ATTACHMENT);
        assert_eq!(p3_alpha, CompositeAlphaMode::Opaque);

        // DisplayP3 on Rgba8Unorm-only surface with COPY_DST uses direct copy.
        let (sdr_neg, sdr_usage, sdr_alpha) = resolve_surface_config_for(
            &[TextureFormat::Rgba8Unorm],
            ra_and_copy,
            &[CompositeAlphaMode::Auto],
            ColorSpacePreference::DisplayP3,
        )
        .unwrap();
        assert_eq!(sdr_neg.format, TextureFormat::Rgba8Unorm);
        assert_eq!(sdr_neg.effective_color_space, ColorSpacePreference::SdrSrgb);
        assert!(!sdr_neg.needs_blit);
        assert_eq!(sdr_usage, ra_and_copy);
        assert_eq!(sdr_alpha, CompositeAlphaMode::Auto);

        // Empty formats or empty alpha_modes fail closed with CapabilityDenied.
        assert!(matches!(
            resolve_surface_config_for(&[], ra_and_copy, &alphas, ColorSpacePreference::SdrSrgb),
            Err(FormaError::CapabilityDenied { .. })
        ));
        assert!(matches!(
            resolve_surface_config_for(
                &[TextureFormat::Rgba8Unorm],
                ra_and_copy,
                &[],
                ColorSpacePreference::SdrSrgb,
            ),
            Err(FormaError::CapabilityDenied { .. })
        ));

        assert_eq!(bytes_per_pixel(TextureFormat::Rgba16Float), 8);
        assert_eq!(bytes_per_pixel(TextureFormat::Rgb10a2Unorm), 4);
        assert_eq!(bytes_per_pixel(TextureFormat::Rgba8Unorm), 4);
    }

    #[test]
    fn present_blit_srgb_and_hdr_targets_avoid_washout() {
        let (_adapter, device, queue) =
            crate::common::require_test_device("present_blit_srgb_and_hdr_targets_avoid_washout");

        let (w, h) = (4u32, 4u32);
        // 1. Mid-gray [128,128,128,255] into Bgra8UnormSrgb stays near 128 (not ~186).
        let gray = forma_kernel::PixelBuffer {
            width: w,
            height: h,
            rgba: [128u8, 128, 128, 255].repeat((w * h) as usize),
        };
        let mut upload_cache = None;
        let stride = super::validate_bitmap_upload(&gray, w, h).unwrap();
        let src_gray =
            super::upload_bitmap_into(&device, &queue, &mut upload_cache, &gray, w, h, stride);
        let dst_srgb = device.create_texture(&wgpu::TextureDescriptor {
            label: Some("forma-blit-test-srgb"),
            size: wgpu::Extent3d {
                width: w,
                height: h,
                depth_or_array_layers: 1,
            },
            mip_level_count: 1,
            sample_count: 1,
            dimension: wgpu::TextureDimension::D2,
            format: wgpu::TextureFormat::Bgra8UnormSrgb,
            usage: wgpu::TextureUsages::RENDER_ATTACHMENT | wgpu::TextureUsages::COPY_SRC,
            view_formats: &[],
        });
        let mut blit_srgb = super::PresentBlitPipeline::new_with_mode(
            &device,
            wgpu::TextureFormat::Bgra8UnormSrgb,
            super::BlitTransferMode::SrgbToLinearHardwareSrgb,
        );
        let mut enc = device.create_command_encoder(&wgpu::CommandEncoderDescriptor {
            label: Some("forma-blit-srgb-enc"),
        });
        blit_srgb.encode(&mut enc, &device, &src_gray, &dst_srgb, None);
        queue.submit([enc.finish()]);
        let staging = crate::common::create_readback_buffer(&device, w, h, "forma-blit-srgb-rb");
        let srgb_bytes = crate::common::readback_texture(
            &device,
            &queue,
            &dst_srgb,
            w,
            h,
            &staging,
            "render-gpu-window",
        )
        .unwrap();
        for px in srgb_bytes.as_chunks::<4>().0 {
            for ch in &px[..3] {
                assert!(
                    (i16::from(*ch) - 128).abs() <= 2,
                    "expected ~128 without washout, got {px:?}"
                );
            }
            assert_eq!(px[3], 255);
        }

        // 2. Pure sRGB red [255,0,0,255] into Rgba16Float via SrgbToExtendedLinearP3.
        let red = forma_kernel::PixelBuffer {
            width: w,
            height: h,
            rgba: [255u8, 0, 0, 255].repeat((w * h) as usize),
        };
        let mut red_cache = None;
        let src_red =
            super::upload_bitmap_into(&device, &queue, &mut red_cache, &red, w, h, stride);
        let dst_hdr = device.create_texture(&wgpu::TextureDescriptor {
            label: Some("forma-blit-test-hdr"),
            size: wgpu::Extent3d {
                width: w,
                height: h,
                depth_or_array_layers: 1,
            },
            mip_level_count: 1,
            sample_count: 1,
            dimension: wgpu::TextureDimension::D2,
            format: wgpu::TextureFormat::Rgba16Float,
            usage: wgpu::TextureUsages::RENDER_ATTACHMENT | wgpu::TextureUsages::COPY_SRC,
            view_formats: &[],
        });
        let mut blit_hdr = super::PresentBlitPipeline::new_with_mode(
            &device,
            wgpu::TextureFormat::Rgba16Float,
            super::BlitTransferMode::SrgbToExtendedLinearP3,
        );
        let mut enc = device.create_command_encoder(&wgpu::CommandEncoderDescriptor {
            label: Some("forma-blit-hdr-enc"),
        });
        blit_hdr.encode(&mut enc, &device, &src_red, &dst_hdr, None);
        queue.submit([enc.finish()]);
        let bpr = (w * 8).next_multiple_of(256);
        let hdr_staging = device.create_buffer(&wgpu::BufferDescriptor {
            label: Some("forma-blit-hdr-rb"),
            size: u64::from(bpr) * u64::from(h),
            usage: wgpu::BufferUsages::MAP_READ | wgpu::BufferUsages::COPY_DST,
            mapped_at_creation: false,
        });
        let mut enc = device.create_command_encoder(&wgpu::CommandEncoderDescriptor {
            label: Some("forma-blit-hdr-copy"),
        });
        enc.copy_texture_to_buffer(
            dst_hdr.as_image_copy(),
            wgpu::TexelCopyBufferInfo {
                buffer: &hdr_staging,
                layout: wgpu::TexelCopyBufferLayout {
                    offset: 0,
                    bytes_per_row: Some(bpr),
                    rows_per_image: Some(h),
                },
            },
            wgpu::Extent3d {
                width: w,
                height: h,
                depth_or_array_layers: 1,
            },
        );
        queue.submit([enc.finish()]);
        let slice = hdr_staging.slice(..);
        let (tx, rx) = std::sync::mpsc::channel();
        slice.map_async(wgpu::MapMode::Read, move |res| {
            let _ = tx.send(res);
        });
        let _ = device.poll(wgpu::PollType::wait_indefinitely());
        rx.recv().unwrap().unwrap();
        let data = slice.get_mapped_range();
        let r = crate::common::f16_to_f32(u16::from_le_bytes([data[0], data[1]]));
        let g = crate::common::f16_to_f32(u16::from_le_bytes([data[2], data[3]]));
        let b = crate::common::f16_to_f32(u16::from_le_bytes([data[4], data[5]]));
        let a = crate::common::f16_to_f32(u16::from_le_bytes([data[6], data[7]]));
        drop(data);
        hdr_staging.unmap();
        assert!((r - 0.822_462_1).abs() < 0.02, "r={r}");
        assert!((g - 0.033_194_1).abs() < 0.02, "g={g}");
        assert!((b - 0.017_082_7).abs() < 0.02, "b={b}");
        assert!((a - 1.0).abs() < 0.01, "a={a}");
    }

    #[test]
    fn resolve_surface_config_checks_copy_dst_before_direct_copy() {
        use super::resolve_surface_config;
        use wgpu::{TextureFormat, TextureUsages};

        let ra_and_copy = TextureUsages::RENDER_ATTACHMENT | TextureUsages::COPY_DST;
        assert_eq!(
            resolve_surface_config(&[TextureFormat::Rgba8Unorm], ra_and_copy).unwrap(),
            (TextureFormat::Rgba8Unorm, ra_and_copy, false)
        );
        // Without COPY_DST, fall back to Bgra8Unorm blit if advertised.
        assert_eq!(
            resolve_surface_config(
                &[TextureFormat::Rgba8Unorm, TextureFormat::Bgra8Unorm],
                TextureUsages::RENDER_ATTACHMENT
            )
            .unwrap(),
            (
                TextureFormat::Bgra8Unorm,
                TextureUsages::RENDER_ATTACHMENT,
                true
            )
        );
        // Without COPY_DST or Bgra8Unorm, still blit into Rgba8Unorm via RENDER_ATTACHMENT.
        assert_eq!(
            resolve_surface_config(
                &[TextureFormat::Rgba8Unorm],
                TextureUsages::RENDER_ATTACHMENT
            )
            .unwrap(),
            (
                TextureFormat::Rgba8Unorm,
                TextureUsages::RENDER_ATTACHMENT,
                true
            )
        );
        assert!(matches!(
            resolve_surface_config(&[TextureFormat::Rgba8Unorm], TextureUsages::COPY_SRC),
            Err(FormaError::CapabilityDenied { .. })
        ));
    }

    #[test]
    fn present_blit_pipeline_copies_rgba8_into_bgra8_full_and_scissored() {
        let (_adapter, device, queue) = crate::common::require_test_device(
            "present_blit_pipeline_copies_rgba8_into_bgra8_full_and_scissored",
        );

        let (w, h) = (4u32, 4u32);
        let full_frame = forma_kernel::PixelBuffer {
            width: w,
            height: h,
            rgba: [255u8, 16, 32, 255].repeat((w * h) as usize),
        };
        let mut upload_cache = None;
        let stride = super::validate_bitmap_upload(&full_frame, w, h).unwrap();
        let src_full = super::upload_bitmap_into(
            &device,
            &queue,
            &mut upload_cache,
            &full_frame,
            w,
            h,
            stride,
        );

        let dst = device.create_texture(&wgpu::TextureDescriptor {
            label: Some("forma-blit-test-bgra"),
            size: wgpu::Extent3d {
                width: w,
                height: h,
                depth_or_array_layers: 1,
            },
            mip_level_count: 1,
            sample_count: 1,
            dimension: wgpu::TextureDimension::D2,
            format: wgpu::TextureFormat::Bgra8Unorm,
            usage: wgpu::TextureUsages::RENDER_ATTACHMENT | wgpu::TextureUsages::COPY_SRC,
            view_formats: &[],
        });

        let mut blit = Some(super::PresentBlitPipeline::new(
            &device,
            wgpu::TextureFormat::Bgra8Unorm,
        ));
        let mut encoder = device.create_command_encoder(&wgpu::CommandEncoderDescriptor {
            label: Some("forma-blit-test-full"),
        });
        super::encode_present_to_surface(
            &mut encoder,
            &device,
            &mut blit,
            wgpu::TextureFormat::Bgra8Unorm,
            &src_full,
            &dst,
            None,
        )
        .unwrap();
        queue.submit([encoder.finish()]);

        let staging = crate::common::create_readback_buffer(&device, w, h, "forma-blit-rb");
        let bgra_full = crate::common::readback_texture(
            &device,
            &queue,
            &dst,
            w,
            h,
            &staging,
            "render-gpu-window",
        )
        .unwrap();
        let (pixels, tail) = bgra_full.as_chunks::<4>();
        assert!(tail.is_empty());
        for px in pixels {
            assert_eq!(px, &[32, 16, 255, 255]);
        }

        // Damaged scissor blit with a distinct source texture verifies 1:1 sub-rect update and bind group cache swap.
        let patch_frame = forma_kernel::PixelBuffer {
            width: w,
            height: h,
            rgba: [10u8, 200, 50, 255].repeat((w * h) as usize),
        };
        let mut patch_cache = None;
        let patch_stride = super::validate_bitmap_upload(&patch_frame, w, h).unwrap();
        let src_patch = super::upload_bitmap_into(
            &device,
            &queue,
            &mut patch_cache,
            &patch_frame,
            w,
            h,
            patch_stride,
        );
        let mut encoder = device.create_command_encoder(&wgpu::CommandEncoderDescriptor {
            label: Some("forma-blit-test-scissor"),
        });
        super::encode_present_to_surface(
            &mut encoder,
            &device,
            &mut blit,
            wgpu::TextureFormat::Bgra8Unorm,
            &src_patch,
            &dst,
            Some((2, 1, 2, 2)),
        )
        .unwrap();
        queue.submit([encoder.finish()]);

        let bgra_damaged = crate::common::readback_texture(
            &device,
            &queue,
            &dst,
            w,
            h,
            &staging,
            "render-gpu-window",
        )
        .unwrap();
        for y in 0..h {
            for x in 0..w {
                let off = ((y * w + x) * 4) as usize;
                let expected = if (2..4).contains(&x) && (1..3).contains(&y) {
                    [50, 200, 10, 255]
                } else {
                    [32, 16, 255, 255]
                };
                assert_eq!(&bgra_damaged[off..off + 4], &expected, "at ({x}, {y})");
            }
        }
    }

    #[test]
    fn device_lost_recreates_device_and_increments_generation() {
        use std::sync::Arc;
        let (_adapter, device, _queue) = crate::common::require_test_device(
            "device_lost_recreates_device_and_increments_generation",
        );
        let signals = Arc::new(super::RecoverySignals::new());
        super::wire_device_callbacks(&device, Arc::clone(&signals));

        assert_eq!(signals.last_uncaptured_error_kind(), 0);
        signals.record_uncaptured_error(2);
        assert!(signals.has_uncaptured_error());
        assert_eq!(signals.last_uncaptured_error_kind(), 2);

        device.destroy();
        let _ = device.poll(wgpu::PollType::Wait {
            submission_index: None,
            timeout: None,
        });
        assert!(signals.is_device_lost());
        assert_eq!(
            signals.device_lost_reason(),
            wgpu::DeviceLostReason::Destroyed as u8
        );

        let mut controller = super::DeviceRecoveryController::new(signals);
        assert_eq!(
            controller.current_state(),
            super::DeviceRecoveryState::DeviceLost { reason_code: 1 }
        );

        let (state, payload) = controller
            .recover_with(|| {
                let (_new_adapter, new_dev, _new_q) = crate::common::require_test_device(
                    "device_lost_recreates_device_and_increments_generation",
                );
                let next = Arc::new(super::RecoverySignals::new());
                super::wire_device_callbacks(&new_dev, Arc::clone(&next));
                let _renderer = crate::common::init_vello_renderer(&new_dev, "render-gpu-window")?;
                Ok((Arc::clone(&next), (new_dev, next)))
            })
            .unwrap();
        let (_new_dev, next_signals) = payload.unwrap();

        // Explicit drop verifies the old device's destroyed callback cannot poison the new generation.
        drop(device);
        assert!(!next_signals.is_device_lost());
        assert_eq!(next_signals.last_uncaptured_error_kind(), 0);
        assert_eq!(
            state,
            super::DeviceRecoveryState::Recovered { generation: 1 }
        );
        assert_eq!(
            controller.current_state(),
            super::DeviceRecoveryState::Recovered { generation: 1 }
        );
        assert_eq!(controller.generation, 1);

        let none = super::probe_from_adapter_types(&[]);
        assert!(!none.adapter_available);
        assert!(!none.is_software_adapter);
        assert!(!none.compositor_materials);

        let cpu = super::probe_from_adapter_types(&[wgpu::DeviceType::Cpu]);
        assert!(cpu.adapter_available);
        assert!(cpu.is_software_adapter);
        assert!(!cpu.compositor_materials);

        let hw = super::probe_from_adapter_types(&[wgpu::DeviceType::DiscreteGpu]);
        assert!(hw.adapter_available);
        assert!(!hw.is_software_adapter);
        assert_eq!(
            hw.compositor_materials,
            super::os_supports_compositor_materials()
        );

        let mixed =
            super::probe_from_adapter_types(&[wgpu::DeviceType::Cpu, wgpu::DeviceType::Other]);
        assert!(mixed.adapter_available);
        assert!(!mixed.is_software_adapter);
    }

    #[test]
    fn surface_lost_rebuilds_and_increments_generation() {
        use std::sync::Arc;
        let mut controller =
            super::DeviceRecoveryController::new(Arc::new(super::RecoverySignals::new()));
        controller.mark_surface_lost();
        assert_eq!(
            controller.current_state(),
            super::DeviceRecoveryState::SurfaceLost
        );
        let res = controller.recover_with(|| Ok((Arc::new(super::RecoverySignals::new()), ())));
        assert_eq!(
            res.unwrap(),
            (
                super::DeviceRecoveryState::Recovered { generation: 1 },
                Some(())
            )
        );
        assert_eq!(controller.generation, 1);
    }

    #[test]
    fn reentrant_device_lost_during_recovery_falls_back_without_looping() {
        use std::sync::Arc;
        let signals = Arc::new(super::RecoverySignals::new());
        signals.record_device_lost(0);
        let mut controller = super::DeviceRecoveryController::new(signals);
        let mut attempts = 0u32;

        let first = controller.recover_with(|| {
            attempts += 1;
            let next = Arc::new(super::RecoverySignals::new());
            next.record_device_lost(0);
            Ok((next, ()))
        });
        assert!(matches!(first, Err(FormaError::CapabilityDenied { .. })));
        assert_eq!(attempts, 1);
        assert_eq!(controller.generation, 0);
        assert_eq!(controller.consecutive_failures, 1);
        assert_eq!(
            controller.current_state(),
            super::DeviceRecoveryState::DeviceLost { reason_code: 0 }
        );

        let second = controller.recover_with(|| {
            attempts += 1;
            let next = Arc::new(super::RecoverySignals::new());
            next.record_device_lost(0);
            Ok((next, ()))
        });
        assert_eq!(
            second.unwrap(),
            (super::DeviceRecoveryState::FailedFallbackCpu, None)
        );
        assert_eq!(attempts, 2);
        assert_eq!(controller.generation, 0);
        assert_eq!(controller.consecutive_failures, 2);
        assert_eq!(
            controller.current_state(),
            super::DeviceRecoveryState::FailedFallbackCpu
        );

        let third = controller.recover_with(|| {
            attempts += 1;
            Ok((Arc::new(super::RecoverySignals::new()), ()))
        });
        assert_eq!(
            third.unwrap(),
            (super::DeviceRecoveryState::FailedFallbackCpu, None)
        );
        assert_eq!(attempts, 2);
    }

    #[test]
    fn repeated_device_loss_falls_back_to_cpu_without_looping() {
        use std::sync::Arc;
        let signals = Arc::new(super::RecoverySignals::new());
        signals.record_device_lost(0);
        let mut controller = super::DeviceRecoveryController::new(signals);
        let mut attempts = 0u32;

        let first = controller.recover_with(|| {
            attempts += 1;
            Err::<(Arc<super::RecoverySignals>, ()), FormaError>(FormaError::CapabilityDenied {
                extension: String::from("render-gpu-window"),
                reason: String::from("simulated failure 1"),
            })
        });
        assert!(matches!(first, Err(FormaError::CapabilityDenied { .. })));
        assert_eq!(attempts, 1);
        assert_eq!(
            controller.current_state(),
            super::DeviceRecoveryState::DeviceLost { reason_code: 0 }
        );

        let second = controller.recover_with(|| {
            attempts += 1;
            Err::<(Arc<super::RecoverySignals>, ()), FormaError>(FormaError::CapabilityDenied {
                extension: String::from("render-gpu-window"),
                reason: String::from("simulated failure 2"),
            })
        });
        assert_eq!(
            second.unwrap(),
            (super::DeviceRecoveryState::FailedFallbackCpu, None)
        );
        assert_eq!(attempts, 2);

        let third = controller.recover_with(|| {
            attempts += 1;
            Ok((Arc::new(super::RecoverySignals::new()), ()))
        });
        assert_eq!(
            third.unwrap(),
            (super::DeviceRecoveryState::FailedFallbackCpu, None)
        );
        assert_eq!(attempts, 2);
    }

    fn f32_to_f16_test(value: f32) -> u16 {
        let bits = value.to_bits();
        let sign = ((bits >> 16) & 0x8000) as u16;
        let exp = ((bits >> 23) & 0xff) as i32;
        let mant = bits & 0x007f_ffff;
        if exp <= 102 {
            return sign;
        }
        if exp >= 143 {
            return sign | 0x7c00;
        }
        if exp <= 112 {
            let m = mant | 0x0080_0000;
            let shift = 113 - exp;
            return sign | ((m >> (shift + 13)) as u16);
        }
        let h_exp = ((exp - 112) as u16) << 10;
        let h_mant = (mant >> 13) as u16;
        sign | h_exp | h_mant
    }

    #[test]
    fn gpu_window_renders_external_texture_and_wide_rect_without_readback() {
        use forma_kernel::{
            ColorSpace, NativeViewId, NativeViewSlot, RecordedSceneFrame, Rect, SceneItem,
            WideColor,
        };

        let mut backend = GpuWindowBackend::new_headless_for_test(
            64,
            64,
            super::GpuWindowConfig {
                color_space: super::ColorSpacePreference::HdrExtendedLinear,
            },
            wgpu::TextureFormat::Rgba8Unorm,
        )
        .expect("headless backend");
        let mem_init = backend.gpu_memory_bytes().unwrap();

        let ext_tex = backend.device.create_texture(&wgpu::TextureDescriptor {
            label: Some("forma-gpu-window-test-ext-tex"),
            size: wgpu::Extent3d {
                width: 16,
                height: 16,
                depth_or_array_layers: 1,
            },
            mip_level_count: 1,
            sample_count: 1,
            dimension: wgpu::TextureDimension::D2,
            format: wgpu::TextureFormat::Rgba8Unorm,
            usage: wgpu::TextureUsages::TEXTURE_BINDING | wgpu::TextureUsages::COPY_DST,
            view_formats: &[],
        });
        let green_px = [0u8, 220, 40, 255].repeat(16 * 16);
        backend.queue.write_texture(
            ext_tex.as_image_copy(),
            &green_px,
            wgpu::TexelCopyBufferLayout {
                offset: 0,
                bytes_per_row: Some(16 * 4),
                rows_per_image: Some(16),
            },
            wgpu::Extent3d {
                width: 16,
                height: 16,
                depth_or_array_layers: 1,
            },
        );
        let nv_id = NativeViewId {
            index: 0,
            generation: 1,
        };
        backend
            .register_external_texture(nv_id, &ext_tex)
            .expect("register external texture");
        let mem_after_register = backend.gpu_memory_bytes().unwrap();
        assert!(
            mem_after_register > mem_init,
            "mem_after_register={mem_after_register} mem_init={mem_init}"
        );
        assert_eq!(backend.external_texture_probe().gpu_imports, 1);

        let target = backend.device.create_texture(&wgpu::TextureDescriptor {
            label: Some("forma-gpu-window-test-target"),
            size: wgpu::Extent3d {
                width: 64,
                height: 64,
                depth_or_array_layers: 1,
            },
            mip_level_count: 1,
            sample_count: 1,
            dimension: wgpu::TextureDimension::D2,
            format: backend.surface_format(),
            usage: wgpu::TextureUsages::RENDER_ATTACHMENT | wgpu::TextureUsages::COPY_SRC,
            view_formats: &[],
        });
        let frame = RecordedSceneFrame {
            frame_index: 1,
            items: vec![
                SceneItem::NativeViewSlot(NativeViewSlot {
                    view_id: nv_id,
                    rect: Rect {
                        x: 4.0,
                        y: 4.0,
                        width: 24.0,
                        height: 24.0,
                    },
                    clip_radius: 0.0,
                    clip_rect: None,
                    z_order: 0,
                    occluding_rects: Vec::new(),
                }),
                SceneItem::WideRect {
                    rect: Rect {
                        x: 34.0,
                        y: 4.0,
                        width: 24.0,
                        height: 24.0,
                    },
                    radii: [0.0; 4],
                    color: WideColor {
                        space: ColorSpace::DisplayP3,
                        r: 1.0,
                        g: 0.5,
                        b: 0.0,
                        alpha: 1.0,
                    },
                    clip: None,
                },
            ],
        };
        backend
            .render_frame_to_target(&frame, &target, None, std::time::Instant::now())
            .expect("render_frame_to_target");

        // Assert zero-copy probe & frame counters BEFORE test-side readback.
        let probe = backend.external_texture_probe();
        let counters = backend.last_frame_counters();
        assert_eq!(probe.read_pixels_calls, 0);
        assert_eq!(probe.cpu_memcpy_bytes, 0);
        assert!(
            counters.encoded_ext_textures >= 1,
            "expected encoded_ext_textures >= 1, got {}",
            counters.encoded_ext_textures
        );
        assert_eq!(
            backend.offscreen_format(),
            wgpu::TextureFormat::Rgba16Float,
            "adapter should negotiate Rgba16Float offscreen target for HdrExtendedLinear"
        );
        assert!(
            counters.encoded_wide_rects >= 1,
            "expected encoded_wide_rects >= 1, got {}",
            counters.encoded_wide_rects
        );
        let mem_after_render = backend.gpu_memory_bytes().unwrap();
        assert!(
            mem_after_render > mem_after_register,
            "mem_after_render={mem_after_render} mem_after_register={mem_after_register}"
        );

        let staging = crate::common::create_readback_buffer(&backend.device, 64, 64, "gw-test-rb");
        let pixels = crate::common::readback_texture(
            &backend.device,
            &backend.queue,
            &target,
            64,
            64,
            &staging,
            "gw-test-rb",
        )
        .expect("readback target");
        let ext_px = &pixels[((16 * 64) + 16) * 4..((16 * 64) + 16) * 4 + 4];
        assert!(
            ext_px[1] >= 200 && ext_px[0] <= 25 && ext_px[3] >= 245,
            "external texture pixel must be vivid green (not black/washed out), got {ext_px:?}"
        );
        let wide_px = &pixels[((16 * 64) + 46) * 4..((16 * 64) + 46) * 4 + 4];
        assert!(
            wide_px[0] >= 220 && (20..=150).contains(&wide_px[1]) && wide_px[3] >= 245,
            "wide rect pixel must be vivid DisplayP3 orange (not black/washed out), got {wide_px:?}"
        );

        backend
            .unregister_external_texture(nv_id)
            .expect("unregister");
        assert!(matches!(
            backend.unregister_external_texture(nv_id),
            Err(FormaError::StaleNode)
        ));
    }

    #[test]
    fn color_space_negotiation_selects_rgba16float_on_non_apple_when_supported() {
        let full = crate::gpu::REQUIRED_OFFSCREEN_HDR_USAGES;
        assert_eq!(
            super::select_offscreen_format_from_features(
                super::ColorSpacePreference::HdrExtendedLinear,
                wgpu::TextureFormat::Bgra8Unorm,
                true,
                full,
            ),
            wgpu::TextureFormat::Rgba16Float
        );
        assert_eq!(
            super::select_offscreen_format_from_features(
                super::ColorSpacePreference::DisplayP3,
                wgpu::TextureFormat::Rgb10a2Unorm,
                true,
                full,
            ),
            wgpu::TextureFormat::Rgba16Float
        );
        assert_eq!(
            super::select_offscreen_format_from_features(
                super::ColorSpacePreference::HdrExtendedLinear,
                wgpu::TextureFormat::Bgra8Unorm,
                false,
                full,
            ),
            wgpu::TextureFormat::Rgba8Unorm
        );
        assert_eq!(
            super::select_offscreen_format_from_features(
                super::ColorSpacePreference::HdrExtendedLinear,
                wgpu::TextureFormat::Bgra8Unorm,
                true,
                full ^ wgpu::TextureUsages::RENDER_ATTACHMENT,
            ),
            wgpu::TextureFormat::Rgba8Unorm
        );
        assert_eq!(
            super::select_offscreen_format_from_features(
                super::ColorSpacePreference::HdrExtendedLinear,
                wgpu::TextureFormat::Bgra8Unorm,
                true,
                full ^ wgpu::TextureUsages::COPY_SRC,
            ),
            wgpu::TextureFormat::Rgba8Unorm
        );
        assert_eq!(
            super::select_offscreen_format_from_features(
                super::ColorSpacePreference::SdrSrgb,
                wgpu::TextureFormat::Rgba8Unorm,
                true,
                full,
            ),
            wgpu::TextureFormat::Rgba8Unorm
        );
        assert_eq!(
            super::select_offscreen_format_from_features(
                super::ColorSpacePreference::SdrSrgb,
                wgpu::TextureFormat::Rgba16Float,
                true,
                full,
            ),
            wgpu::TextureFormat::Rgba16Float
        );

        let filtered =
            super::filter_surface_formats_for_adapter(&[wgpu::TextureFormat::Rgba16Float], false);
        assert!(filtered.is_empty());
        assert!(matches!(
            super::resolve_surface_config_for(
                &filtered,
                wgpu::TextureUsages::RENDER_ATTACHMENT,
                &[wgpu::CompositeAlphaMode::Opaque],
                super::ColorSpacePreference::HdrExtendedLinear,
            ),
            Err(FormaError::CapabilityDenied { .. })
        ));

        assert_eq!(
            super::linear_p3_blit_mode(wgpu::TextureFormat::Rgba16Float),
            Some(super::BlitTransferMode::SrgbPassthrough)
        );
        assert_eq!(
            super::linear_p3_blit_mode(wgpu::TextureFormat::Rgb10a2Unorm),
            Some(super::BlitTransferMode::LinearP3ToDisplayP3Encoded)
        );
        assert_eq!(
            super::linear_p3_blit_mode(wgpu::TextureFormat::Rgba8Unorm),
            Some(super::BlitTransferMode::LinearP3ToSrgb)
        );
        assert_eq!(
            super::linear_p3_blit_mode(wgpu::TextureFormat::Bgra8Unorm),
            Some(super::BlitTransferMode::LinearP3ToSrgb)
        );
        assert_eq!(
            super::linear_p3_blit_mode(wgpu::TextureFormat::Rgba8UnormSrgb),
            Some(super::BlitTransferMode::LinearP3ToLinearSrgb)
        );
        assert_eq!(
            super::linear_p3_blit_mode(wgpu::TextureFormat::Bgra8UnormSrgb),
            Some(super::BlitTransferMode::LinearP3ToLinearSrgb)
        );
        assert_eq!(
            super::linear_p3_blit_mode(wgpu::TextureFormat::R8Unorm),
            None
        );

        let web_err = match super::map_surface_target(
            GpuSurfaceSource::WebCanvas { canvas_id_hash: 1 },
            "WebCanvas",
        ) {
            Err(err) => err,
            Ok(_) => panic!("WebCanvas must be rejected by GpuWindowBackend::attach"),
        };
        match web_err {
            FormaError::CapabilityDenied { reason, .. } => {
                assert!(
                    reason.contains("WebGpuCanvasTarget"),
                    "expected WebGpuCanvasTarget guidance, got: {reason}"
                );
            }
            other => panic!("unexpected error: {other:?}"),
        }
    }

    #[test]
    fn gpu_window_device_lost_tombstones_external_textures() {
        let mut backend = GpuWindowBackend::new_headless_for_test(
            32,
            32,
            super::GpuWindowConfig::default(),
            wgpu::TextureFormat::Rgba8Unorm,
        )
        .expect("headless backend");
        let ext_tex = backend.device.create_texture(&wgpu::TextureDescriptor {
            label: Some("forma-gw-lost-ext"),
            size: wgpu::Extent3d {
                width: 8,
                height: 8,
                depth_or_array_layers: 1,
            },
            mip_level_count: 1,
            sample_count: 1,
            dimension: wgpu::TextureDimension::D2,
            format: wgpu::TextureFormat::Rgba8Unorm,
            usage: wgpu::TextureUsages::TEXTURE_BINDING,
            view_formats: &[],
        });
        let id = forma_kernel::NativeViewId {
            index: 2,
            generation: 1,
        };
        backend.register_external_texture(id, &ext_tex).unwrap();
        let dropped = backend
            .ext_table
            .get_mut()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .clear_for_device_lost();
        assert_eq!(dropped, 1);
        let table = backend
            .ext_table
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        assert_eq!(table.lookup_status(id), Err(FormaError::StaleNode));
        assert_eq!(table.allocated_bytes(), 0);
        drop(table);
        assert_eq!(
            backend.register_external_texture(id, &ext_tex),
            Err(FormaError::StaleNode)
        );
    }

    #[test]
    fn damage_touches_live_ext_texture_and_hdr_guard() {
        use forma_kernel::{NativeViewId, NativeViewSlot, Rect, SceneItem};

        assert!(super::should_route_damaged_to_full_composite(
            true, false, false
        ));
        assert!(super::should_route_damaged_to_full_composite(
            false, true, false
        ));
        assert!(super::should_route_damaged_to_full_composite(
            false, false, true
        ));
        assert!(!super::should_route_damaged_to_full_composite(
            false, false, false
        ));

        let backend = GpuWindowBackend::new_headless_for_test(
            64,
            64,
            super::GpuWindowConfig::default(),
            wgpu::TextureFormat::Rgba8Unorm,
        )
        .expect("headless backend");
        let ext_tex = backend.device.create_texture(&wgpu::TextureDescriptor {
            label: Some("forma-gw-damage-ext"),
            size: wgpu::Extent3d {
                width: 8,
                height: 8,
                depth_or_array_layers: 1,
            },
            mip_level_count: 1,
            sample_count: 1,
            dimension: wgpu::TextureDimension::D2,
            format: wgpu::TextureFormat::Rgba8Unorm,
            usage: wgpu::TextureUsages::TEXTURE_BINDING,
            view_formats: &[],
        });
        let id = NativeViewId {
            index: 1,
            generation: 1,
        };
        backend.register_external_texture(id, &ext_tex).unwrap();
        let items = [SceneItem::NativeViewSlot(NativeViewSlot {
            view_id: id,
            rect: Rect {
                x: 10.0,
                y: 10.0,
                width: 20.0,
                height: 20.0,
            },
            clip_radius: 0.0,
            clip_rect: None,
            z_order: 0,
            occluding_rects: Vec::new(),
        })];
        {
            let table = backend
                .ext_table
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner);
            assert_eq!(
                crate::gpu::damage_touches_live_ext_texture(
                    &items,
                    &table,
                    Rect {
                        x: 15.0,
                        y: 15.0,
                        width: 10.0,
                        height: 10.0,
                    },
                ),
                Ok(true)
            );
            assert_eq!(
                crate::gpu::damage_touches_live_ext_texture(
                    &items,
                    &table,
                    Rect {
                        x: 40.0,
                        y: 40.0,
                        width: 10.0,
                        height: 10.0,
                    },
                ),
                Ok(false)
            );
        }
        backend.unregister_external_texture(id).unwrap();
        let table = backend
            .ext_table
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        assert_eq!(
            crate::gpu::damage_touches_live_ext_texture(
                &items,
                &table,
                Rect {
                    x: 40.0,
                    y: 40.0,
                    width: 10.0,
                    height: 10.0,
                },
            ),
            Err(FormaError::StaleNode)
        );
    }

    #[test]
    fn present_blit_linear_p3_to_srgb_and_hdr_roundtrip() {
        let (_adapter, device, queue) =
            crate::common::require_test_device("present_blit_linear_p3_to_srgb_and_hdr_roundtrip");
        let (w, h) = (4u32, 4u32);
        let src = device.create_texture(&wgpu::TextureDescriptor {
            label: Some("forma-blit-linear-p3-src"),
            size: wgpu::Extent3d {
                width: w,
                height: h,
                depth_or_array_layers: 1,
            },
            mip_level_count: 1,
            sample_count: 1,
            dimension: wgpu::TextureDimension::D2,
            format: wgpu::TextureFormat::Rgba16Float,
            usage: wgpu::TextureUsages::TEXTURE_BINDING | wgpu::TextureUsages::COPY_DST,
            view_formats: &[],
        });
        let px_f16: [u16; 4] = [
            f32_to_f16_test(0.822_462_1),
            f32_to_f16_test(0.033_194_1),
            f32_to_f16_test(0.017_082_7),
            f32_to_f16_test(1.0),
        ];
        let mut src_bytes = Vec::with_capacity((w * h * 8) as usize);
        for _ in 0..(w * h) {
            for ch in px_f16 {
                src_bytes.extend_from_slice(&ch.to_le_bytes());
            }
        }
        queue.write_texture(
            src.as_image_copy(),
            &src_bytes,
            wgpu::TexelCopyBufferLayout {
                offset: 0,
                bytes_per_row: Some(w * 8),
                rows_per_image: Some(h),
            },
            wgpu::Extent3d {
                width: w,
                height: h,
                depth_or_array_layers: 1,
            },
        );

        let dst_srgb = device.create_texture(&wgpu::TextureDescriptor {
            label: Some("forma-blit-linear-p3-dst-srgb"),
            size: wgpu::Extent3d {
                width: w,
                height: h,
                depth_or_array_layers: 1,
            },
            mip_level_count: 1,
            sample_count: 1,
            dimension: wgpu::TextureDimension::D2,
            format: wgpu::TextureFormat::Rgba8Unorm,
            usage: wgpu::TextureUsages::RENDER_ATTACHMENT | wgpu::TextureUsages::COPY_SRC,
            view_formats: &[],
        });
        let mut blit_srgb = super::PresentBlitPipeline::new_with_mode(
            &device,
            wgpu::TextureFormat::Rgba8Unorm,
            super::BlitTransferMode::LinearP3ToSrgb,
        );
        let mut enc = device.create_command_encoder(&wgpu::CommandEncoderDescriptor {
            label: Some("forma-blit-linear-p3-srgb-enc"),
        });
        blit_srgb.encode(&mut enc, &device, &src, &dst_srgb, None);
        queue.submit([enc.finish()]);
        let staging_srgb = crate::common::create_readback_buffer(&device, w, h, "blit-p3-srgb");
        let srgb_out = crate::common::readback_texture(
            &device,
            &queue,
            &dst_srgb,
            w,
            h,
            &staging_srgb,
            "blit-p3-srgb",
        )
        .unwrap();
        assert!(srgb_out[0].abs_diff(255) <= 2, "r={}", srgb_out[0]);
        assert!(srgb_out[1] <= 2, "g={}", srgb_out[1]);
        assert!(srgb_out[2] <= 2, "b={}", srgb_out[2]);
        assert!(srgb_out[3].abs_diff(255) <= 2, "a={}", srgb_out[3]);

        let dst_hdr = device.create_texture(&wgpu::TextureDescriptor {
            label: Some("forma-blit-linear-p3-dst-hdr"),
            size: wgpu::Extent3d {
                width: w,
                height: h,
                depth_or_array_layers: 1,
            },
            mip_level_count: 1,
            sample_count: 1,
            dimension: wgpu::TextureDimension::D2,
            format: wgpu::TextureFormat::Rgba16Float,
            usage: wgpu::TextureUsages::RENDER_ATTACHMENT | wgpu::TextureUsages::COPY_SRC,
            view_formats: &[],
        });
        let mut blit_hdr = super::PresentBlitPipeline::new_with_mode(
            &device,
            wgpu::TextureFormat::Rgba16Float,
            super::BlitTransferMode::SrgbPassthrough,
        );
        let mut enc_hdr = device.create_command_encoder(&wgpu::CommandEncoderDescriptor {
            label: Some("forma-blit-linear-p3-hdr-enc"),
        });
        blit_hdr.encode(&mut enc_hdr, &device, &src, &dst_hdr, None);
        queue.submit([enc_hdr.finish()]);
        let staging_hdr =
            crate::common::create_readback_buffer_with_bpp(&device, w, h, 8, "p3-hdr");
        let hdr_out = crate::common::readback_texture_raw(
            &device,
            &queue,
            &dst_hdr,
            w,
            h,
            8,
            &staging_hdr,
            "p3-hdr",
        )
        .unwrap();
        let r = crate::common::f16_to_f32(u16::from_le_bytes([hdr_out[0], hdr_out[1]]));
        let g = crate::common::f16_to_f32(u16::from_le_bytes([hdr_out[2], hdr_out[3]]));
        let b = crate::common::f16_to_f32(u16::from_le_bytes([hdr_out[4], hdr_out[5]]));
        let a = crate::common::f16_to_f32(u16::from_le_bytes([hdr_out[6], hdr_out[7]]));
        assert!((r - 0.822_462_1).abs() < 0.02, "r={r}");
        assert!((g - 0.033_194_1).abs() < 0.02, "g={g}");
        assert!((b - 0.017_082_7).abs() < 0.02, "b={b}");
        assert!((a - 1.0).abs() < 0.01, "a={a}");
    }

    #[cfg(not(all(target_os = "linux", target_env = "ohos")))]
    #[test]
    fn ohos_native_window_target_denied_off_ohos() {
        let non_null_err = match super::map_surface_target(
            GpuSurfaceSource::OhosNativeWindow {
                native_window_ptr: 0x1000,
            },
            "OhosNativeWindow",
        ) {
            Err(err) => err,
            Ok(_) => panic!("OhosNativeWindow must be denied off OHOS targets"),
        };
        match non_null_err {
            FormaError::CapabilityDenied { reason, .. } => {
                assert!(
                    reason.contains("not compiled on this target OS"),
                    "expected target-OS denial reason, got: {reason}"
                );
            }
            other => panic!("unexpected error: {other:?}"),
        }

        // SAFETY: null handle is rejected by `validate_handle` before any platform call.
        let null_err = match unsafe {
            GpuWindowBackend::attach(
                GpuSurfaceSource::OhosNativeWindow {
                    native_window_ptr: 0,
                },
                32,
                32,
            )
        } {
            Err(err) => err,
            Ok(_) => panic!("null OhosNativeWindow handle must be denied"),
        };
        match null_err {
            FormaError::CapabilityDenied { reason, .. } => {
                assert!(
                    reason.contains("null"),
                    "expected null-handle denial reason, got: {reason}"
                );
            }
            other => panic!("unexpected error: {other:?}"),
        }
    }

    #[cfg(all(target_os = "linux", target_env = "ohos"))]
    #[test]
    fn ohos_native_window_target_rejects_null_and_maps_valid_ptr() {
        let null_err = match super::map_surface_target(
            GpuSurfaceSource::OhosNativeWindow {
                native_window_ptr: 0,
            },
            "OhosNativeWindow",
        ) {
            Err(err) => err,
            Ok(_) => panic!("null OhosNativeWindow must be rejected on OHOS"),
        };
        assert!(matches!(null_err, FormaError::CapabilityDenied { .. }));

        // SAFETY: null handle is rejected by `validate_handle` before any platform call.
        let attach_null_err = match unsafe {
            GpuWindowBackend::attach(
                GpuSurfaceSource::OhosNativeWindow {
                    native_window_ptr: 0,
                },
                32,
                32,
            )
        } {
            Err(err) => err,
            Ok(_) => panic!("null OhosNativeWindow attach must be denied on OHOS"),
        };
        assert!(matches!(
            attach_null_err,
            FormaError::CapabilityDenied { .. }
        ));

        let valid = super::map_surface_target(
            GpuSurfaceSource::OhosNativeWindow {
                native_window_ptr: 0x1000,
            },
            "OhosNativeWindow",
        )
        .expect("non-null OhosNativeWindow must map on OHOS");
        match valid {
            wgpu::SurfaceTargetUnsafe::RawHandle {
                raw_display_handle: Some(wgpu::rwh::RawDisplayHandle::Ohos(_)),
                raw_window_handle: wgpu::rwh::RawWindowHandle::OhosNdk(win),
            } => {
                assert_eq!(win.native_window.as_ptr() as usize, 0x1000);
            }
            _ => panic!("unexpected OHOS SurfaceTargetUnsafe variant"),
        }
    }
}
