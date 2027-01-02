//! 跨平台原生后端共享的零 `unsafe` 辅助模块。
//!
//! 收口 5 个非 macOS/Web 原生壳层的重复样板:
//! - [`accesskit_decode`]:共享 AccessKit v3 增量线格式解码器;
//! - [`stub`]:非目标平台空壳 `Surface` + `PresentTarget` 宏;
//! - [`blit`]:经过溢出与 `isize::MAX` 边界校验的像素跨距/脏区/格式转换工具;
//! - [`surface_core`]:基于 [`forma_runtime::BaseWindowTable`] 的窗口与事件队列簿记。

pub(crate) mod accesskit_decode;
pub(crate) mod blit;
pub(crate) mod clipboard_codec;
pub(crate) mod drag_drop;
pub(crate) mod locale;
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

#[cfg(feature = "gpu")]
#[cfg_attr(
    not(any(target_os = "macos", target_os = "ios", test)),
    allow(dead_code)
)]
pub(crate) fn apple_gpu_window_config(
    supports_display_p3: bool,
    supports_edr: bool,
    env_override: Option<&str>,
) -> forma_render::GpuWindowConfig {
    let color_space = match env_override
        .map(|s| s.trim().to_ascii_lowercase())
        .as_deref()
    {
        Some("sdr" | "srgb") => forma_render::ColorSpacePreference::SdrSrgb,
        Some("p3" | "display-p3" | "displayp3") => forma_render::ColorSpacePreference::DisplayP3,
        Some("hdr" | "edr" | "extended-linear" | "extended_linear") => {
            forma_render::ColorSpacePreference::HdrExtendedLinear
        }
        _ if supports_edr => forma_render::ColorSpacePreference::HdrExtendedLinear,
        _ if supports_display_p3 => forma_render::ColorSpacePreference::DisplayP3,
        _ => forma_render::ColorSpacePreference::SdrSrgb,
    };
    forma_render::GpuWindowConfig { color_space }
}

#[cfg(feature = "gpu")]
#[cfg_attr(
    not(any(target_os = "macos", target_os = "ios", test)),
    allow(dead_code)
)]
pub(crate) fn resolve_apple_gpu_window_config(
    supports_display_p3: bool,
    supports_edr: bool,
) -> forma_render::GpuWindowConfig {
    let env_val = std::env::var("FORMA_COLOR_SPACE").ok();
    apple_gpu_window_config(supports_display_p3, supports_edr, env_val.as_deref())
}

#[cfg(all(feature = "cpu", not(target_arch = "wasm32")))]
/// Source that resolved the active LCD subpixel order (`SPEC-V6-05-R3`, `IC-02`).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SubpixelSource {
    /// Explicit caller override or `FORMA_SUBPIXEL_ORDER` configuration.
    ExplicitConfig,
    /// OS display configuration reported pixel geometry or ClearType state.
    OsDisplayConfig,
    /// OS did not expose hardware subpixel geometry; fell back honestly to grayscale.
    UnavailableFallback,
}

#[cfg(all(feature = "cpu", not(target_arch = "wasm32")))]
/// Resolved LCD subpixel antialiasing configuration plus diagnostic fallback flag.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct DisplaySubpixelInfo {
    /// Effective subpixel order applied to CPU text rasterization.
    pub order: forma_render::subpixel::SubpixelOrder,
    /// Origin of `order`.
    pub source: SubpixelSource,
    /// `true` when falling back to `Grayscale` because OS geometry was unavailable.
    pub fallback_diagnostic: bool,
}

#[cfg(all(feature = "cpu", not(target_arch = "wasm32")))]
pub(crate) fn parse_subpixel_order_str(raw: &str) -> Option<forma_render::subpixel::SubpixelOrder> {
    match raw.trim().to_ascii_lowercase().as_str() {
        "rgb" => Some(forma_render::subpixel::SubpixelOrder::Rgb),
        "bgr" => Some(forma_render::subpixel::SubpixelOrder::Bgr),
        "none" | "gray" | "grayscale" => Some(forma_render::subpixel::SubpixelOrder::Grayscale),
        _ => None,
    }
}

#[cfg(all(feature = "cpu", not(target_arch = "wasm32")))]
pub(crate) fn resolve_display_subpixel_info(
    os_reported: Option<forma_render::subpixel::SubpixelOrder>,
    explicit: Option<forma_render::subpixel::SubpixelOrder>,
    env_override: Option<&str>,
) -> DisplaySubpixelInfo {
    if let Some(order) = explicit {
        return DisplaySubpixelInfo {
            order,
            source: SubpixelSource::ExplicitConfig,
            fallback_diagnostic: false,
        };
    }
    if let Some(order) = env_override.and_then(parse_subpixel_order_str) {
        return DisplaySubpixelInfo {
            order,
            source: SubpixelSource::ExplicitConfig,
            fallback_diagnostic: false,
        };
    }
    if let Some(order) = os_reported {
        return DisplaySubpixelInfo {
            order,
            source: SubpixelSource::OsDisplayConfig,
            fallback_diagnostic: false,
        };
    }
    DisplaySubpixelInfo {
        order: forma_render::subpixel::SubpixelOrder::Grayscale,
        source: SubpixelSource::UnavailableFallback,
        fallback_diagnostic: true,
    }
}

#[cfg(all(feature = "cpu", not(target_arch = "wasm32")))]
pub(crate) fn apply_subpixel_order(
    backend: &mut forma_render::CpuBackend,
    info: DisplaySubpixelInfo,
) -> DisplaySubpixelInfo {
    backend.set_subpixel_order(info.order);
    info
}

#[cfg(all(test, feature = "cpu", not(target_arch = "wasm32")))]
mod subpixel_tests {
    use forma_render::subpixel::SubpixelOrder;

    use super::{
        SubpixelSource, apply_subpixel_order, parse_subpixel_order_str,
        resolve_display_subpixel_info,
    };

    #[test]
    fn subpixel_config_precedence_and_backend_wiring() {
        assert_eq!(parse_subpixel_order_str("RGB"), Some(SubpixelOrder::Rgb));
        assert_eq!(parse_subpixel_order_str(" bgr "), Some(SubpixelOrder::Bgr));
        assert_eq!(
            parse_subpixel_order_str("none"),
            Some(SubpixelOrder::Grayscale)
        );
        assert_eq!(parse_subpixel_order_str("vrgb"), None);

        let fallback = resolve_display_subpixel_info(None, None, None);
        assert_eq!(fallback.order, SubpixelOrder::Grayscale);
        assert_eq!(fallback.source, SubpixelSource::UnavailableFallback);
        assert!(fallback.fallback_diagnostic);

        let os = resolve_display_subpixel_info(Some(SubpixelOrder::Bgr), None, None);
        assert_eq!(os.order, SubpixelOrder::Bgr);
        assert_eq!(os.source, SubpixelSource::OsDisplayConfig);
        assert!(!os.fallback_diagnostic);

        let env = resolve_display_subpixel_info(Some(SubpixelOrder::Bgr), None, Some("rgb"));
        assert_eq!(env.order, SubpixelOrder::Rgb);
        assert_eq!(env.source, SubpixelSource::ExplicitConfig);

        let explicit = resolve_display_subpixel_info(
            Some(SubpixelOrder::Bgr),
            Some(SubpixelOrder::Grayscale),
            Some("rgb"),
        );
        assert_eq!(explicit.order, SubpixelOrder::Grayscale);
        assert_eq!(explicit.source, SubpixelSource::ExplicitConfig);

        let mut backend = forma_render::CpuBackend::new(16, 16);
        let applied = apply_subpixel_order(&mut backend, os);
        assert_eq!(applied, os);
        assert_eq!(backend.subpixel_order(), SubpixelOrder::Bgr);
    }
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
    fn apple_gpu_window_config_selects_display_p3_hdr_and_env_override() {
        use forma_render::ColorSpacePreference;

        assert_eq!(
            super::apple_gpu_window_config(false, false, None).color_space,
            ColorSpacePreference::SdrSrgb
        );
        assert_eq!(
            super::apple_gpu_window_config(true, false, None).color_space,
            ColorSpacePreference::DisplayP3
        );
        assert_eq!(
            super::apple_gpu_window_config(true, true, None).color_space,
            ColorSpacePreference::HdrExtendedLinear
        );
        assert_eq!(
            super::apple_gpu_window_config(false, false, Some("p3")).color_space,
            ColorSpacePreference::DisplayP3
        );
        assert_eq!(
            super::apple_gpu_window_config(true, true, Some("sdr")).color_space,
            ColorSpacePreference::SdrSrgb
        );
        assert_eq!(
            super::apple_gpu_window_config(true, false, Some("hdr")).color_space,
            ColorSpacePreference::HdrExtendedLinear
        );
        assert_eq!(
            super::apple_gpu_window_config(true, false, Some("unknown")).color_space,
            ColorSpacePreference::DisplayP3
        );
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

#[cfg(test)]
mod clipboard_dnd_tests {
    #![allow(clippy::unwrap_used, clippy::expect_used)]

    use forma_kernel::{
        ClipboardPayload, DragDropEvent, FormaError, ImageBuffer, MAX_CLIPBOARD_BYTES,
    };

    #[test]
    fn clipboard_payload_text_html_image_roundtrip() {
        let html = "<p>hello <b>世界</b></p>";
        let cf_html = super::clipboard_codec::encode_cf_html(html).unwrap();
        assert_eq!(
            super::clipboard_codec::decode_cf_html(&cf_html).unwrap(),
            html
        );

        let img = ImageBuffer::new(
            2,
            2,
            vec![255, 0, 0, 255, 0, 255, 0, 128, 0, 0, 255, 64, 10, 20, 30, 0],
        );
        let bmp = super::clipboard_codec::encode_bmp_rgba32(&img).unwrap();
        let decoded_bmp = super::clipboard_codec::decode_bmp_rgba32(&bmp).unwrap();
        assert_eq!(decoded_bmp.width, 2);
        assert_eq!(decoded_bmp.height, 2);
        assert_eq!(decoded_bmp.rgba, img.rgba);

        let dib = super::clipboard_codec::encode_dib_v5(&img).unwrap();
        let decoded_dib = super::clipboard_codec::decode_dib(&dib).unwrap();
        assert_eq!(decoded_dib.rgba, img.rgba);

        #[cfg(feature = "clipboard-png")]
        {
            let png = super::clipboard_codec::encode_png_rgba(&img).unwrap();
            let decoded_png = super::clipboard_codec::decode_png_rgba(&png).unwrap();
            assert_eq!(decoded_png.rgba, img.rgba);
        }
        #[cfg(not(feature = "clipboard-png"))]
        {
            assert!(matches!(
                super::clipboard_codec::encode_png_rgba(&img),
                Err(FormaError::CapabilityDenied { .. })
            ));
            assert!(matches!(
                super::clipboard_codec::decode_png_rgba(&[]),
                Err(FormaError::CapabilityDenied { .. })
            ));
        }

        // Container overhead (> 4 MiB total wire, <= 4 MiB decoded HTML) allowed.
        let max_html = "h".repeat(MAX_CLIPBOARD_BYTES);
        let max_cf_html = super::clipboard_codec::encode_cf_html(&max_html).unwrap();
        assert!(max_cf_html.len() > MAX_CLIPBOARD_BYTES);
        assert_eq!(
            super::clipboard_codec::decode_cf_html(&max_cf_html)
                .unwrap()
                .len(),
            MAX_CLIPBOARD_BYTES
        );

        // URI round-trip & remote/double-scheme rejection.
        let unix_uri = super::clipboard_codec::path_to_file_uri("/tmp/a b/中文.txt");
        assert_eq!(unix_uri, "file:///tmp/a%20b/%E4%B8%AD%E6%96%87.txt");
        assert_eq!(
            super::clipboard_codec::file_uri_to_local_path(&unix_uri, false).as_deref(),
            Some("/tmp/a b/中文.txt")
        );
        let win_uri = super::clipboard_codec::path_to_file_uri(r"C:\a b\file.txt");
        assert_eq!(win_uri, "file:///C:/a%20b/file.txt");
        assert_eq!(
            super::clipboard_codec::file_uri_to_local_path(&win_uri, true).as_deref(),
            Some(r"C:\a b\file.txt")
        );
        assert_eq!(
            super::clipboard_codec::file_uri_to_local_path("file://evil/share/a.txt", false),
            None
        );
        assert_eq!(
            super::clipboard_codec::file_uri_to_local_path("file://file:///tmp/a.txt", false),
            None
        );
        let uri_list =
            super::clipboard_codec::encode_uri_list(std::slice::from_ref(&unix_uri)).unwrap();
        assert_eq!(
            super::clipboard_codec::parse_uri_list_uris(&uri_list).unwrap(),
            vec![unix_uri]
        );
    }

    #[test]
    fn drag_drop_event_sequence_delivers_uris() {
        let mut tracker = super::drag_drop::DragDropTracker::new();
        // Orphan events before Enter are ignored.
        tracker.push(DragDropEvent::Over(1.0, 2.0)).unwrap();
        tracker.push(DragDropEvent::Leave).unwrap();
        assert!(tracker.drain().is_empty());

        let uris = vec![
            "file:///tmp/a.txt".to_owned(),
            "file:///tmp/b.png".to_owned(),
        ];
        tracker
            .push(DragDropEvent::Enter(uris.clone(), 10.0, 20.0))
            .unwrap();
        tracker.push(DragDropEvent::Over(30.0, 40.0)).unwrap();
        tracker
            .push(DragDropEvent::Drop(
                ClipboardPayload {
                    file_uris: uris.clone(),
                    ..ClipboardPayload::default()
                },
                30.0,
                40.0,
            ))
            .unwrap();
        assert!(!tracker.is_active());
        let events = tracker.drain();
        assert_eq!(events.len(), 3);
        assert!(matches!(&events[0], DragDropEvent::Enter(u, 10.0, 20.0) if u == &uris));
        assert!(matches!(&events[1], DragDropEvent::Over(30.0, 40.0)));
        assert!(matches!(&events[2], DragDropEvent::Drop(p, 30.0, 40.0) if p.file_uris == uris));

        // Re-entrant Enter auto-emits Leave before the new Enter.
        tracker
            .push(DragDropEvent::Enter(vec!["file:///1".to_owned()], 0.0, 0.0))
            .unwrap();
        tracker
            .push(DragDropEvent::Enter(vec!["file:///2".to_owned()], 5.0, 5.0))
            .unwrap();
        let reent = tracker.drain();
        assert_eq!(reent.len(), 3);
        assert!(matches!(reent[1], DragDropEvent::Leave));

        // NaN coordinate rejected cleanly.
        assert!(matches!(
            tracker.push(DragDropEvent::Over(f32::NAN, 0.0)),
            Err(FormaError::InvalidOperation { .. })
        ));
        // Bounded FIFO at 256.
        for i in 0..300usize {
            tracker.push(DragDropEvent::Over(i as f32, 0.0)).unwrap();
        }
        let capped = tracker.drain();
        assert_eq!(capped.len(), super::drag_drop::MAX_DRAG_DROP_QUEUE);
    }
}
