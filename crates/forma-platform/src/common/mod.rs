//! 跨平台原生后端共享的零 `unsafe` 辅助模块。
//!
//! 收口 5 个非 macOS/Web 原生壳层的重复样板:
//! - [`accesskit_decode`]:共享 AccessKit v3 增量线格式解码器;
//! - [`stub`]:非目标平台空壳 `Surface` + `PresentTarget` 宏;
//! - [`blit`]:经过溢出与 `isize::MAX` 边界校验的像素跨距/脏区/格式转换工具;
//! - [`surface_core`]:基于 [`forma_runtime::BaseWindowTable`] 的窗口与事件队列簿记。

pub(crate) mod accesskit_decode;
pub(crate) mod blit;
pub(crate) mod stub;
pub(crate) mod surface_core;

#[cfg(feature = "gpu")]
#[cfg_attr(
    not(any(
        windows,
        target_os = "macos",
        target_os = "ios",
        target_os = "android",
        test
    )),
    allow(dead_code)
)]
const PROBE_BIT_INITIALIZED: u8 = 1 << 0;
#[cfg(feature = "gpu")]
#[cfg_attr(
    not(any(
        windows,
        target_os = "macos",
        target_os = "ios",
        target_os = "android",
        test
    )),
    allow(dead_code)
)]
const PROBE_BIT_ADAPTER_AVAILABLE: u8 = 1 << 1;
#[cfg(feature = "gpu")]
#[cfg_attr(
    not(any(
        windows,
        target_os = "macos",
        target_os = "ios",
        target_os = "android",
        test
    )),
    allow(dead_code)
)]
const PROBE_BIT_SOFTWARE_ADAPTER: u8 = 1 << 2;
#[cfg(feature = "gpu")]
#[cfg_attr(
    not(any(
        windows,
        target_os = "macos",
        target_os = "ios",
        target_os = "android",
        test
    )),
    allow(dead_code)
)]
const PROBE_BIT_COMPOSITOR_MATERIALS: u8 = 1 << 3;

#[cfg(feature = "gpu")]
#[cfg_attr(
    not(any(
        windows,
        target_os = "macos",
        target_os = "ios",
        target_os = "android",
        test
    )),
    allow(dead_code)
)]
static GPU_PROBE_CACHE: std::sync::atomic::AtomicU8 = std::sync::atomic::AtomicU8::new(0);

#[cfg(feature = "gpu")]
#[cfg_attr(
    not(any(
        windows,
        target_os = "macos",
        target_os = "ios",
        target_os = "android",
        test
    )),
    allow(dead_code)
)]
pub(crate) fn cached_gpu_probe() -> forma_render::GpuProbeResult {
    let bits = GPU_PROBE_CACHE.load(std::sync::atomic::Ordering::Acquire);
    if (bits & PROBE_BIT_INITIALIZED) != 0 {
        return forma_render::GpuProbeResult {
            adapter_available: (bits & PROBE_BIT_ADAPTER_AVAILABLE) != 0,
            is_software_adapter: (bits & PROBE_BIT_SOFTWARE_ADAPTER) != 0,
            compositor_materials: (bits & PROBE_BIT_COMPOSITOR_MATERIALS) != 0,
        };
    }
    let probed = forma_render::probe_gpu_capabilities();
    let mut packed = PROBE_BIT_INITIALIZED;
    if probed.adapter_available {
        packed |= PROBE_BIT_ADAPTER_AVAILABLE;
    }
    if probed.is_software_adapter {
        packed |= PROBE_BIT_SOFTWARE_ADAPTER;
    }
    if probed.compositor_materials {
        packed |= PROBE_BIT_COMPOSITOR_MATERIALS;
    }
    GPU_PROBE_CACHE.store(packed, std::sync::atomic::Ordering::Release);
    probed
}

#[cfg(feature = "gpu")]
#[cfg_attr(
    not(any(
        windows,
        target_os = "macos",
        target_os = "ios",
        target_os = "android",
        test
    )),
    allow(dead_code)
)]
pub(crate) fn invalidate_gpu_probe_cache() {
    GPU_PROBE_CACHE.store(0, std::sync::atomic::Ordering::Release);
}

#[cfg(feature = "gpu")]
#[cfg_attr(
    not(any(
        windows,
        target_os = "macos",
        target_os = "ios",
        target_os = "android",
        test
    )),
    allow(dead_code)
)]
pub(crate) fn record_gpu_surface_failure(
    consecutive_failures: &mut u8,
    gpu_fallback_cpu: &mut bool,
    backend_exhausted: bool,
) {
    *consecutive_failures = consecutive_failures.saturating_add(1);
    if backend_exhausted || *consecutive_failures >= forma_render::MAX_RECOVERY_ATTEMPTS {
        *gpu_fallback_cpu = true;
        invalidate_gpu_probe_cache();
    }
}

#[cfg(feature = "gpu")]
#[cfg_attr(
    not(any(
        windows,
        target_os = "macos",
        target_os = "ios",
        target_os = "android",
        test
    )),
    allow(dead_code)
)]
pub(crate) fn scene_direct_from_probe(
    probe: forma_render::GpuProbeResult,
    has_active_surface: bool,
    gpu_lost_unrecoverable: bool,
) -> bool {
    if !has_active_surface {
        return false;
    }
    let decision = forma_render::ladder::decide(&forma_render::ladder::LadderInputs {
        compositor_materials: probe.compositor_materials,
        gpu_available: probe.adapter_available,
        gpu_device_lost_unrecoverable: gpu_lost_unrecoverable,
        ..Default::default()
    });
    matches!(
        decision.level,
        forma_render::ladder::RenderLevel::FullGpu
            | forma_render::ladder::RenderLevel::VelloGpuFallback
    )
}

#[cfg(feature = "gpu")]
#[cfg_attr(
    not(any(
        windows,
        target_os = "macos",
        target_os = "ios",
        target_os = "android",
        test
    )),
    allow(dead_code)
)]
pub(crate) fn scene_direct_supported(
    has_active_surface: bool,
    gpu_lost_unrecoverable: bool,
) -> bool {
    if !has_active_surface || gpu_lost_unrecoverable {
        return false;
    }
    scene_direct_from_probe(
        cached_gpu_probe(),
        has_active_surface,
        gpu_lost_unrecoverable,
    )
}

#[cfg(all(test, feature = "gpu"))]
mod tests {
    use std::sync::atomic::Ordering;

    static PROBE_TEST_LOCK: std::sync::Mutex<()> = std::sync::Mutex::new(());

    #[test]
    fn platform_scene_direct_never_hardcodes_gpu_available() {
        let _guard = PROBE_TEST_LOCK
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        super::invalidate_gpu_probe_cache();

        let no_adapter = forma_render::GpuProbeResult {
            adapter_available: false,
            is_software_adapter: false,
            compositor_materials: false,
        };
        let sw_adapter = forma_render::GpuProbeResult {
            adapter_available: true,
            is_software_adapter: true,
            compositor_materials: false,
        };
        let hw_adapter = forma_render::GpuProbeResult {
            adapter_available: true,
            is_software_adapter: false,
            compositor_materials: true,
        };

        assert!(!super::scene_direct_from_probe(no_adapter, true, false));
        assert!(!super::scene_direct_from_probe(hw_adapter, false, false));
        assert!(!super::scene_direct_from_probe(hw_adapter, true, true));
        assert!(super::scene_direct_from_probe(sw_adapter, true, false));
        assert!(super::scene_direct_from_probe(hw_adapter, true, false));

        let real = forma_render::probe_gpu_capabilities();
        assert_eq!(
            super::scene_direct_supported(true, false),
            real.adapter_available
        );
        assert!(!super::scene_direct_supported(false, false));
        assert!(!super::scene_direct_supported(true, true));
    }

    #[test]
    fn platform_gpu_failure_budget_latches_fallback_and_invalidates_probe_cache() {
        let _guard = PROBE_TEST_LOCK
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        let seeded = super::PROBE_BIT_INITIALIZED | super::PROBE_BIT_ADAPTER_AVAILABLE;
        super::GPU_PROBE_CACHE.store(seeded, Ordering::Release);

        let mut consecutive = 0u8;
        let mut fallback = false;
        super::record_gpu_surface_failure(&mut consecutive, &mut fallback, false);
        assert_eq!(consecutive, 1);
        assert!(!fallback);
        assert_eq!(super::GPU_PROBE_CACHE.load(Ordering::Acquire), seeded);

        super::record_gpu_surface_failure(&mut consecutive, &mut fallback, false);
        assert_eq!(consecutive, 2);
        assert!(fallback);
        assert_eq!(super::GPU_PROBE_CACHE.load(Ordering::Acquire), 0);

        super::GPU_PROBE_CACHE.store(seeded, Ordering::Release);
        let mut consecutive_exhausted = 0u8;
        let mut fallback_exhausted = false;
        super::record_gpu_surface_failure(
            &mut consecutive_exhausted,
            &mut fallback_exhausted,
            true,
        );
        assert_eq!(consecutive_exhausted, 1);
        assert!(fallback_exhausted);
        assert_eq!(super::GPU_PROBE_CACHE.load(Ordering::Acquire), 0);
    }
}
